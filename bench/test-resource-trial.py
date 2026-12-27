"""Resource trial provisioning, sampling and training checks."""

import hashlib
import json
import os
import runpy
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

HERE = Path(__file__).resolve().parent
Trial = runpy.run_path(str(HERE / "resource-trial.py"))["Trial"]
sample = runpy.run_path(str(HERE / "node/resource-sample.py"))["sample"]
with patch.object(sys, "path", [str(HERE), *sys.path]):
    rounds = runpy.run_path(str(HERE / "resource-rounds.py"))
summary = rounds["summary"]
observation = summary.observation


class Provision(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        self.shim = root / "litek8s-shim"
        self.receipt = root / "node-shim.sha256"
        binary = root / "litek8s"
        binary.write_bytes(b"server")
        with patch.dict(os.environ, BENCH_VERIFY_HPA="1", BENCH_WORK=str(root), clear=True):
            self.trial = Trial("single", "node", 2222, binary, root)
        self.trial.vm = Mock()
        self.trial.ssh = Mock(side_effect=self.ssh)

    def ssh(self, node, script, **kwargs):
        if "stdout" in kwargs:
            kwargs["stdout"].write(b"fixture\n")

    def provision(self, **env):
        with patch.dict(os.environ, env, clear=True):
            self.trial.expected_shim_sha = env.get("BENCH_EXPECTED_SHIM_SHA256")
            self.trial.provision("node")

    def test_ordinary_trial_verifies_sibling_before_and_after_install(self):
        self.shim.write_bytes(b"monitor")
        sha = hashlib.sha256(b"monitor").hexdigest()
        self.provision()
        self.trial.vm.assert_any_call("scp", "node", self.shim, "/tmp/litek8s-shim")
        self.trial.ssh.assert_any_call(
            "node", f"echo '{sha}  /tmp/litek8s-shim' | sha256sum -c && "
            "sudo install /tmp/litek8s-shim /usr/local/bin/litek8s-shim && "
            f"echo '{sha}  /usr/local/bin/litek8s-shim' | sha256sum -c")
        self.assertEqual(self.receipt.read_text(), sha + "\n")

    def test_single_binary_baseline(self):
        self.provision()
        self.assertNotIn("litek8s-shim", str(self.trial.vm.call_args_list))
        self.assertNotIn("litek8s-shim", str(self.trial.ssh.call_args_list))
        self.assertFalse(self.receipt.exists())

    def test_failed_guest_checksum_does_not_create_a_receipt(self):
        self.shim.write_bytes(b"monitor")
        self.trial.ssh.side_effect = [None, RuntimeError("checksum failed")]
        with self.assertRaisesRegex(RuntimeError, "checksum failed"):
            self.provision()
        self.assertFalse(self.receipt.exists())

    def test_required_shim_must_exist_and_match_the_pin(self):
        for key in ("BENCH_VOLUME_RECOVERY", "BENCH_ROLLOUT_HEALTH", "BENCH_EXPECTED_SHIM_SHA256"):
            with self.subTest(key=key):
                with self.assertRaisesRegex(FileNotFoundError, "litek8s-shim"):
                    self.provision(**{key: "1"})
                self.shim.write_bytes(b"monitor")
                with self.assertRaisesRegex(RuntimeError, "BENCH_EXPECTED_SHIM_SHA256"):
                    self.provision(**{key: "1"})
                self.shim.unlink()
        self.trial.vm.assert_not_called()
        self.assertFalse(self.receipt.exists())

    def test_qualification_accepts_matching_pin(self):
        self.shim.write_bytes(b"monitor")
        sha = hashlib.sha256(b"monitor").hexdigest()
        self.provision(BENCH_VOLUME_RECOVERY="1", BENCH_EXPECTED_SHIM_SHA256=sha)
        self.assertEqual(self.receipt.read_text(), sha + "\n")

    def test_attempt_records_installed_and_expected_shim(self):
        for installed, pinned in [(False, False), (True, False), (True, True)]:
            with self.subTest(installed=installed, pinned=pinned), patch.dict(
                    os.environ, BENCH_VERIFY_HPA="1", BENCH_WORK=str(self.trial.output), clear=True):
                sha = None
                if installed:
                    self.shim.write_bytes(b"monitor")
                    sha = hashlib.sha256(b"monitor").hexdigest()
                if pinned:
                    os.environ["BENCH_EXPECTED_SHIM_SHA256"] = sha
                trial = Trial("single", "node", 2222, self.shim.with_name("litek8s"), self.trial.output)
                trial.vm = self.trial.vm
                trial.ssh = self.trial.ssh
                trial.attempt = lambda: trial.provision("node")
                trial.run()
                attempt = summary.read(trial.output / "attempt.json")
                self.assertEqual(attempt["shim_sha256"], sha)
                self.assertEqual(attempt["expected_shim_sha256"], sha if pinned else None)


class Verification(unittest.TestCase):
    def test_shim_approval_checks_attempt_and_each_available_receipt(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            sha, shim = "a" * 64, "b" * 64
            attempt = dict(nodes=["lk1", "lk2"], teardown="completed", expected_binary_sha256=sha)
            for node in attempt["nodes"]:
                receipt = dict(node=node, pid=42, installed_sha256=sha, running_sha256=sha)
                for stage in ("installed", "before-sampling", "after-sampling"):
                    (root / f"{node}-{stage}-identity.json").write_text(json.dumps(receipt))
            self.assertEqual(summary.check_trial(root, attempt, sha), {"lk1": 42, "lk2": 42})
            for evidence in (attempt, dict(attempt, shim_sha256=sha)):
                with self.assertRaisesRegex(ValueError, "trial shim"):
                    summary.check_trial(root, evidence, sha, shim)
            attempt["shim_sha256"] = shim
            (root / "lk1-shim.sha256").write_text(shim + "\n")
            summary.check_trial(root, attempt, sha, shim)
            (root / "lk2-shim.sha256").write_text(sha + "\n")
            with self.assertRaisesRegex(ValueError, "guest shim.*lk2"):
                summary.check_trial(root, attempt, sha, shim)

    def test_matrix_scopes_shim_pin_to_each_build(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            sha = hashlib.sha256(b"fixture").hexdigest()
            shim = "b" * 64
            releases = {"paired": ("paired", "rev"), "legacy": ("legacy", "rev")}
            for key in releases:
                build = root / "raw/build" / key
                build.mkdir(parents=True)
                record = dict(approved=True, binary_sha256=sha, revision="rev")
                if key == "paired":
                    record["shim_sha256"] = shim
                (build / "provenance.json").write_text(json.dumps(record))
                (build / "litek8s").write_bytes(b"fixture")
            (root / "raw/fixture.json").write_text(json.dumps(dict(
                guest_image_sha256=sha, workload_image="image", image_cache_sha256=sha, runtime_debs_sha256=sha)))
            for name in ("resource-images.tar.gz", "runtime-debs.tar.gz"):
                (root / name).write_bytes(b"fixture")
            pins = []

            def run(cmd, env, **kwargs):
                pins.append(env.get("BENCH_EXPECTED_SHIM_SHA256"))
                (Path(env["OUT"]) / "attempt.json").write_text('{"status":"completed"}')
                return Mock(returncode=0)

            report = {"releases": [dict(key=key, completed={"single": 1}) for key in releases]}
            with patch.dict(os.environ, BENCH_EXPECTED_SHIM_SHA256="inherited", clear=True), \
                    patch.object(summary, "check_approval"), patch.object(summary, "generate", return_value=report), \
                    patch.object(summary, "write_files"), patch("subprocess.run", run), patch("builtins.print"):
                rounds["run_matrix"](root, root / "raw/build", root, verified=True, rounds=1,
                                     topologies=["single"], releases=releases)
            self.assertEqual(pins, [shim, None])


class Sampling(unittest.TestCase):
    def collect(self, members):
        # Include a transient child, an unrelated command and both shim binaries.
        def cmdline(path):
            if path.parent.name == "44":
                raise FileNotFoundError(path)
            return {"11": b"litek8s-shim\0crun-shim\0", "22": b"litek8s\0crun-shim\0",
                    "33": b"litek8s-shim\0crun-pause\0"}.get(path.parent.name, b"")

        def read(path):
            if path.name == "cgroup.procs":
                return next(members)
            if path.name == "stat":
                return "1 (comm) " + " ".join(map(str, range(20)))
            if path.name == "smaps_rollup":
                pss = int(path.parent.name) * 1024
                return f"Pss: {pss} kB\nPss_Anon: 2 kB\nPss_File: 3 kB\n"
            return {"cpu.stat": "usage_usec 4", "memory.current": "5",
                    "memory.events": "oom 0", "meminfo": "MemAvailable: 6 kB"}[path.name]

        clock = Mock()
        clock.time_ns.return_value = 0
        clock.monotonic_ns.side_effect = [0, 0, 0, 1, 1, 1_000_000_001]
        output = Mock()
        with patch.dict(sample.__globals__, time=clock, print=output,
                        property_of=Mock(side_effect=["55", "/unit"])), \
                patch.object(Path, "read_text", read), patch.object(Path, "read_bytes", cmdline):
            sample("unit", "node", "single", "peak", 1, 1)
        return [json.loads(call.args[0]) for call in output.call_args_list]

    def test_tick_tracks_all_shims_and_preserves_resident_observation(self):
        rows = self.collect(iter(["22", "22 11 33 11 44", "22"]))
        self.assertEqual([[s["pid"] for s in row["shims"]] for row in rows], [[11, 22], [22]])
        self.assertEqual([row["shims_pss_kib"] for row in rows], [33 * 1024, 22 * 1024])
        self.assertEqual([row["shim"]["pid"] for row in rows], [22, 22])
        self.assertEqual(observation(rows, "shim", "peak"), (22, 0))
        for proc in [rows[0]["process"], *rows[0]["shims"]]:
            self.assertEqual((proc["pss_anon_kib"], proc["pss_file_kib"]), (2, 3))
            self.assertEqual((proc["start_ticks"], proc["cpu_ticks"]), (19, 23))

    def test_replacement_cannot_stand_in_for_resident_shim(self):
        with self.assertRaisesRegex(RuntimeError, "resident shim exited"):
            self.collect(iter(["22", "22", "11"]))


class Training(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.output = Path(folder.name)
        self.node = "kubecrun"
        self.trial = Trial.__new__(Trial)
        self.trial.profile = self.output
        self.trial.training_leader = None
        self.trial.nodes = [self.node]
        self.trial.output = self.output
        self.trial.topology = "single"
        self.trial.units = {self.node: "litek8s-apiserver"}
        self.trial.ssh = Mock()
        self.receipt("before", 21)
        self.receipt("after", 21)

    def receipt(self, stage, pid):
        path = self.output / f"{self.node}-{stage}-rollout-identity.json"
        path.write_text(json.dumps({"pid": pid}))

    def test_only_verified_main_pid_is_archived_after_stop(self):
        self.trial.capture_profile(self.node, "rollout")
        verify, stop, archive = [c.args[1] for c in self.trial.ssh.call_args_list]
        self.assertIn("MainPID", verify)
        self.assertIn("= 21", verify)
        self.assertEqual(stop, "sudo systemctl stop litek8s-apiserver")
        self.assertTrue(archive.endswith(" 21-*.profraw"))

    def test_pid_change_rejects_the_training_run(self):
        self.receipt("after", 22)
        with self.assertRaisesRegex(RuntimeError, "training server changed"):
            self.trial.capture_profile(self.node, "rollout")
        self.trial.ssh.assert_not_called()

    def test_existing_archive_on_last_node_rejects_before_provisioning(self):
        dest = self.output / "six-lk6.tar.gz"
        dest.write_bytes(b"original")
        binary = self.output / "litek8s"
        binary.write_bytes(b"server")
        with patch.dict(os.environ, BENCH_TRAIN_PROFILES=str(self.output), clear=True):
            trial = Trial("six", "lk1", 2222, binary, self.output)
            trial.vm = Mock()
            with self.assertRaisesRegex(FileExistsError, dest.name):
                trial.run()
        trial.vm.assert_not_called()
        self.assertEqual(summary.read(self.output / "attempt.json")["status"], "failed")
        self.assertEqual(dest.read_bytes(), b"original")

    def test_failed_tar_leaves_no_partial_file_and_allows_retry(self):
        dest = self.output / f"single-{self.node}.tar.gz"
        before = set(self.output.iterdir())

        def archive(node, script, stdout=None):
            if stdout:
                self.assertFalse(dest.exists())
                stdout.write(b"partial")
                raise RuntimeError("tar failed")

        self.trial.ssh.side_effect = archive
        with self.assertRaisesRegex(RuntimeError, "tar failed"):
            self.trial.capture_profile(self.node, "sampling")
        self.assertEqual(set(self.output.iterdir()), before)
        self.trial.ssh.side_effect = lambda *args, stdout=None: stdout and stdout.write(b"complete")
        self.trial.capture_profile(self.node, "sampling")
        self.assertEqual(dest.read_bytes(), b"complete")
        with self.assertRaises(FileExistsError):
            self.trial.capture_profile(self.node, "sampling")
        self.assertEqual(dest.read_bytes(), b"complete")

    def test_training_never_becomes_a_resource_measurement(self):
        self.trial.vm = Mock()
        with patch.dict(os.environ, BENCH_RESOURCE_MEASUREMENT="1"), self.assertRaisesRegex(RuntimeError, "training only"):
            self.trial.attempt()
        self.trial.vm.assert_not_called()


if __name__ == "__main__":
    unittest.main()
