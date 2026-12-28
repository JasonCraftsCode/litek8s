"""Resource trial provisioning, sampling and training checks."""

import argparse
import gzip
import hashlib
import json
import os
import runpy
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

HERE = Path(__file__).resolve().parent
sample = runpy.run_path(str(HERE / "node/resource-sample.py"))["sample"]
with patch.object(sys, "path", [str(HERE), *sys.path]):
    Trial = runpy.run_path(str(HERE / "resource-trial.py"))["Trial"]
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

    def test_missing_explicit_shim_dangling_sibling_and_legacy_override(self):
        for env in (dict(LITEK8S_SHIM="/missing"), dict(BENCH_REQUIRE_SHIM="1")):
            with self.assertRaisesRegex(FileNotFoundError, "litek8s-shim"):
                self.provision(**env)
        self.shim.symlink_to("missing")
        with self.assertRaisesRegex(FileNotFoundError, "litek8s-shim"):
            self.provision()
        self.trial.vm.assert_not_called()
        self.shim.unlink()
        self.shim.write_bytes(b"shim")
        self.provision(BENCH_LEGACY_SINGLE_BINARY="1")
        self.assertFalse(self.receipt.exists())
        with self.assertRaisesRegex(RuntimeError, "conflicts"):
            self.provision(BENCH_LEGACY_SINGLE_BINARY="1", BENCH_EXPECTED_SHIM_SHA256="x")

    def test_override_wins_and_disappearing_sibling_fails(self):
        self.shim.write_bytes(b"shim")
        custom = self.shim.with_name("train.shim")
        custom.write_bytes(b"other")
        self.provision(LITEK8S_SHIM=str(custom))
        self.assertEqual(self.receipt.read_text().strip(), hashlib.sha256(b"other").hexdigest())
        with patch.dict(os.environ, BENCH_VERIFY_HPA="1", clear=True):
            trial = Trial("single", "node", 2222, self.shim.with_name("litek8s"), self.trial.output)
            self.shim.unlink()
            with self.assertRaisesRegex(FileNotFoundError, "litek8s-shim"):
                trial.provision("node")

    def test_pgo_stage_uses_its_own_shim(self):
        binary = self.shim.with_name("train")
        paired = binary.with_name("train.shim")
        binary.write_bytes(b"server")
        paired.write_bytes(b"instrumented")
        self.shim.write_bytes(b"other")
        with patch.dict(os.environ, BENCH_VERIFY_HPA="1", clear=True):
            trial = Trial("single", "node", 2222, binary, self.trial.output)
            trial.vm, trial.ssh = self.trial.vm, self.trial.ssh
            trial.provision("node")
        trial.vm.assert_any_call("scp", "node", paired, "/tmp/litek8s-shim")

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
    def test_shim_approval_requires_a_matching_receipt_from_every_node(self):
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
            with self.assertRaisesRegex(ValueError, "missing guest shim.*lk2"):
                summary.check_trial(root, attempt, sha, shim)
            (root / "lk2-shim.sha256").write_text(shim + "\n")
            summary.check_trial(root, attempt, sha, shim)
            (root / "lk2-shim.sha256").write_text(sha + "\n")
            with self.assertRaisesRegex(ValueError, "guest shim.*lk2"):
                summary.check_trial(root, attempt, sha, shim)

    def matrix_fixture(self, root, **builds):
        sha = hashlib.sha256(b"fixture").hexdigest()
        for key, fields in builds.items():
            build = root / "raw/build" / key
            build.mkdir(parents=True)
            record = dict(approved=True, binary_sha256=sha, revision="rev", stripped_bytes=7, **fields)
            (build / "provenance.json").write_text(json.dumps(record))
            (build / "litek8s").write_bytes(b"fixture")
        (root / "raw/fixture.json").write_text(json.dumps(dict(
            guest_image_sha256=sha, workload_image="image", image_cache_sha256=sha, runtime_debs_sha256=sha)))
        for name in ("resource-images.tar.gz", "runtime-debs.tar.gz"):
            (root / name).write_bytes(b"fixture")
        return sha

    def test_matrix_scopes_shim_pin_to_each_build(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            shim = "b" * 64
            releases = {"paired": ("paired", "rev"), "legacy": ("legacy", "rev")}
            self.matrix_fixture(root, paired=dict(shim_sha256=shim), legacy={})
            pins = []

            def run(cmd, env, **kwargs):
                pins.append(env.get("BENCH_EXPECTED_SHIM_SHA256"))
                self.assertEqual([env["BENCH_" + field.upper()] for field in summary.TIMING],
                                 ["7200", "30", "60", "3", "600"])
                (Path(env["OUT"]) / "attempt.json").write_text('{"status":"completed"}')
                return Mock(returncode=0)

            with patch.dict(os.environ, BENCH_EXPECTED_SHIM_SHA256="inherited", clear=True), \
                    patch.object(summary, "check_approval"), patch.object(summary, "generate") as generate, \
                    patch.object(summary, "write_files"), patch("subprocess.run", run), patch("builtins.print"):
                rounds["run_matrix"](root, root / "raw/build", root, verified=True, rounds=1,
                                     topologies=["single"], releases=releases, idle_seconds=7200,
                                     settle_seconds=30, recovery_seconds=60, churn_cycles=3, checkpoint_seconds=600)
            self.assertEqual(pins, [shim, None])
            self.assertEqual(generate.call_args.kwargs["rounds"], 5)
            self.assertIsNone(generate.call_args.kwargs["report_topologies"])

    def test_partial_rerun_preserves_full_matrix_and_completes_only_requested_rounds(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            releases = {"public": ("Public", "rev")}
            sha = self.matrix_fixture(root, public={})

            def record(out, role):
                out.mkdir(parents=True, exist_ok=True)
                (out / "attempt.json").write_text(json.dumps(dict(
                    status="completed", binary_sha256=sha, nodes=["node"], idle_s=1, peak_s=1)))
                (out / "exercise.json").write_text("{}")
                for phase in ("idle", "peak"):
                    samples = [dict(node="node", role=role, phase=phase, tick=tick, monotonic_ns=tick * 10**9,
                                    process=dict(pid=42, pss_kib=1024, cpu_ticks=tick),
                                    clock_ticks_per_second=100, mem_available_kib=2048) for tick in range(2)]
                    (out / f"node-{phase}.jsonl").write_text("\n".join(map(json.dumps, samples)))

            record(root / "raw/trials/six/public/round-01/run", "leader")
            record(root / "raw/trials/single/public/round-05/run", "single")

            def run(cmd, env, **kwargs):
                self.assertEqual(cmd, [HERE / "run.sh", "kube-crun"])
                record(Path(env["OUT"]), "single")
                return Mock(returncode=0)

            with patch.dict(os.environ, clear=True), patch.object(summary, "check_approval"), \
                    patch.object(summary, "check_trial", return_value={"node": 42}), \
                    patch.object(summary, "check_workload", return_value=0.5), \
                    patch("subprocess.run", run), patch("builtins.print") as output:
                before = summary.generate(root, verified=True, releases=releases)
                summary.write_files(root, before)
                rounds["run_matrix"](root, root / "raw/build", root, verified=True, releases=releases,
                                     topologies=["single"], rounds=2, idle_seconds=1)

            report = summary.read_summary(root)
            self.assertEqual(report["planned_trials"], 10)
            self.assertEqual(report["releases"][0]["completed"], {"single": 3, "six": 1})
            self.assertEqual([row for row in report["summary"] if row["fixture"] == "six"],
                             [row for row in before["summary"] if row["fixture"] == "six"])
            self.assertIn("Public,six,leader,memory,idle,MiB,process PSS,recorded", (root / "summary.csv").read_text())
            self.assertIn("Cluster raft leader | 1.00", (root / "measurements.md").read_text())
            messages = [call.args[0] for call in output.call_args_list]
            self.assertEqual(messages.count("RELEASE COMPLETE Public"), 1)
            self.assertEqual(messages[-2:], ["completed public single 2", "RELEASE COMPLETE Public"])


class Sampling(unittest.TestCase):
    def collect(self, members, strict=False, accessible=True, checkpoints=0, resident_pid=None):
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
            if path.name == "status":
                if not accessible:
                    raise PermissionError(path)
                return "Name: litek8s\nGroups:\nThreads:\t7\n"
            return {"cpu.stat": "usage_usec 4", "memory.current": "5",
                    "memory.events": "oom 0", "meminfo": "MemAvailable: 6 kB"}[path.name]

        clock = Mock()
        clock.time_ns.return_value = 0
        clock.monotonic_ns.side_effect = [0, 0, 0, 1, 1, 1_000_000_001]
        output = Mock()
        with patch.dict(sample.__globals__, time=clock, print=output, server_metrics=lambda: {"test": 1},
                        property_of=Mock(side_effect=["55", "/unit"])), \
                patch.object(Path, "iterdir", side_effect=lambda: iter(range(8)) if accessible else self.denied()), \
                patch.object(Path, "read_text", read), patch.object(Path, "read_bytes", cmdline):
            sample("unit", "node", "single", "peak", 1, 1, strict, checkpoints, resident_pid)
        return [json.loads(call.args[0]) for call in output.call_args_list]

    def denied(self):
        raise PermissionError()

    def test_tick_tracks_all_shims_and_preserves_resident_observation(self):
        rows = self.collect(iter(["22", "22 11 33 11 44", "22"]))
        self.assertEqual([[s["pid"] for s in row["shims"]] for row in rows], [[11, 22], [22]])
        self.assertEqual([row["shims_pss_kib"] for row in rows], [33 * 1024, 22 * 1024])
        self.assertEqual([row["shims_pss_anon_kib"] for row in rows], [4, 2])
        self.assertEqual([row["shims_pss_file_kib"] for row in rows], [6, 3])
        self.assertEqual((rows[0]["process"]["threads"], rows[0]["process"]["fds"]), (7, 8))
        self.assertEqual([row["shim"]["pid"] for row in rows], [22, 22])
        self.assertEqual(observation(rows, "shim", "peak"), (22, 0))
        for proc in [rows[0]["process"], *rows[0]["shims"]]:
            self.assertEqual((proc["pss_anon_kib"], proc["pss_file_kib"]), (2, 3))
            self.assertEqual((proc["start_ticks"], proc["cpu_ticks"]), (19, 23))

    def test_replacement_cannot_stand_in_for_resident_shim(self):
        with self.assertRaisesRegex(RuntimeError, "resident shim exited"):
            self.collect(iter(["22", "22", "11"]), strict=True)
        self.assertIsNone(self.collect(iter(["22", "22", "11"]))[-1]["shim"])
        rows = self.collect(iter(["22 11", "22 11", "22"]), resident_pid=22)
        self.assertEqual([row["shim"]["pid"] for row in rows], [22, 22])
        with self.assertRaisesRegex(RuntimeError, "missing resident shim"):
            self.collect(iter(["11"]), resident_pid=22)

    def test_empty_and_multi_shim_startup_and_missing_optional_counters(self):
        for initial in ("", "22 11"):
            with self.subTest(initial=initial):
                rows = self.collect(iter([initial, "22 11", ""]), accessible=False, checkpoints=300)
                self.assertEqual([row["shim"] for row in rows], [None, None])
                self.assertEqual([row["shims_pss_kib"] for row in rows], [33 * 1024, 0])
                self.assertEqual([row["shims_pss_file_kib"] for row in rows], [6, 0])
                self.assertEqual([row["shims_pss_anon_kib"] for row in rows], [4, 0])
                for row in rows:
                    self.assertNotIn("fds", row["process"])
                    self.assertNotIn("threads", row["process"])
                    self.assertTrue(row["checkpoint"])
                    self.assertEqual(row["metrics"], {"test": 1})
                with self.assertRaisesRegex(RuntimeError, "expected one resident"):
                    self.collect(iter([initial]), strict=True)

    def test_server_gauges_include_current_local_tsdb_stats(self):
        probe = Mock()
        probe.kube.side_effect = [b"# HELP ...\nlitek8s_store_history_bytes 10\nlitek8s_agent_streams 2\n",
                                  {"store": {"series": 30, "index_bytes": 400}}]
        with patch.dict(sys.modules, probe=probe):
            gauges = sample.__globals__["server_metrics"]()
        self.assertEqual(gauges, dict(litek8s_store_history_bytes=10, litek8s_agent_streams=2,
                                      litek8s_tsdb_series=30, litek8s_tsdb_index_bytes=400))


class TrialWindows(unittest.TestCase):
    def test_defaults_env_and_cli(self):
        parser = argparse.ArgumentParser()
        summary.add_timing_options(parser)
        with patch.dict(os.environ, clear=True):
            timing = summary.trial_timing()
            self.assertEqual(timing, dict(idle_s=15, settle_s=15, recovery_s=0, churn_cycles=1, checkpoint_s=300))
            self.assertEqual(list(summary.phase_windows(timing)), [("idle", 15), ("peak", 24)])
            self.assertFalse(summary.has_checkpoints(timing, "idle"))
            self.assertEqual(summary.trial_timing(churn_cycles=1)["recovery_s"], 15)
            for bad in (dict(idle_seconds=0), dict(settle_seconds=-1), dict(checkpoint_seconds=0),
                        dict(recovery_seconds=-1), dict(churn_cycles=0), dict(churn_cycles=2, recovery_seconds=0)):
                with self.assertRaisesRegex(ValueError, "invalid trial timing"):
                    summary.trial_timing(**bad)
            os.environ.update(BENCH_IDLE_SECONDS="3600", BENCH_CHURN_CYCLES="2", BENCH_SETTLE_SECONDS="0")
            timing = summary.trial_timing(**vars(parser.parse_args(["--idle-seconds", "21600",
                                                                    "--recovery-seconds", "60"])))
            self.assertEqual(timing["settle_s"], 0)
            self.assertTrue(summary.has_checkpoints(timing, "idle"))
            self.assertEqual(list(summary.phase_windows(timing)),
                             [("idle", 21600), ("peak", 24), ("recovery", 60), ("peak-2", 24), ("recovery-2", 60)])

    def test_shims_and_process_are_summed_before_the_peak(self):
        rows = [
            dict(role="leader", tick=0, process=dict(pss_kib=10240, pss_file_kib=8192),
                 shims=[dict(pss_kib=1024, pss_file_kib=512)]),
            dict(role="leader", tick=1, process=dict(pss_kib=1024, pss_file_kib=512),
                 shims_pss_kib=8192, shims_pss_file_kib=4096),
        ]
        metrics = {(s, m): value for s, m, _, value in summary.telemetry(rows, "six", "peak")}
        self.assertEqual(metrics["total", "memory"], 11)
        self.assertEqual(metrics["shims", "memory"], 8)
        self.assertEqual(metrics["total", "pss_file"], 8.5)
        self.assertNotIn(("shims", "pss_anon"), metrics)
        legacy = dict(role="leader", process=dict(pss_kib=1024), shim=dict(pss_kib=1024))
        self.assertEqual(list(summary.telemetry([legacy], "six", "idle")), [])
        with self.assertRaisesRegex(ValueError, "inconsistent all-shim"):
            summary.shim_sum(dict(rows[0], shims_pss_kib=99), "pss_kib")
        alternating = {("total", "memory"): [[5, 1], [1, 5]] * 3}
        self.assertEqual(list(summary.cluster_totals(alternating, "peak", 1, [])),
                         [("six-total", "memory", "peak", 18)])
        alternating["total", "memory"].pop()
        self.assertEqual(list(summary.cluster_totals(alternating, "peak", 1, [])), [])

    def test_six_node_churn_and_verified_regeneration(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        out = root / "raw/trials/six/public/round-01/run"
        build = root / "raw/build/public"
        for path in (out, build):
            path.mkdir(parents=True)
        sha = summary.PINNED_BINARIES["public"]
        image = "image@sha256:test"
        (build / "expected.sha256").write_text(f"{sha}  litek8s")
        (build / "provenance.json").write_text(json.dumps(dict(approved=True, binary_sha256=sha, revision="rev", stripped_bytes=1024)))
        (root / "raw/fixture.json").write_text(json.dumps(dict(workload_image=image)))
        with patch.dict(os.environ, BENCH_VERIFY_HPA="1", clear=True):
            trial = Trial("six", "lk1", 2222, build / "expected.sha256", out, idle_seconds=3,
                          settle_seconds=0, recovery_seconds=2, churn_cycles=2, checkpoint_seconds=2)
        trial.expected_sha = sha
        trial.expected_image = image
        trial.verify_binary = Mock()
        trial.delete_load = Mock(wraps=trial.delete_load)
        trial.per_node = lambda f: [f(node) for node in trial.nodes]
        ready = dict(conditions=[dict(type="Ready", status="True")],
                     containerStatuses=[dict(imageID=image, restartCount=0)])
        nodes = [dict(metadata=dict(name=node), status=ready) for node in trial.nodes]
        pods = [dict(metadata=dict(name=f"resident-{n}", uid=n, labels=dict(app="resident")),
                     status=ready) for n in trial.nodes]
        prepare = dict(raft_term=1, raft=[dict(name=n, leader=n == "lk1") for n in trial.nodes[:3]],
                       events=[], nodes=nodes, pods=pods)
        (out / "prepare.json").write_text(json.dumps(prepare))
        for node in trial.nodes:
            receipt = dict(node=node, pid=42, installed_sha256=sha, running_sha256=sha)
            for stage in ("installed", "before-sampling", "after-sampling"):
                (out / f"{node}-{stage}-identity.json").write_text(json.dumps(receipt))
        traffic = dict(utc_ns=0, ready_utc_ns=1_000_000_000, deployment_replicas=6,
                       http_requests={n: 120 for n in trial.nodes})
        phases = []

        def ssh(node, command, **kwargs):
            if "kube-delete" in command:
                self.assertTrue(command.endswith("kube-delete https://127.0.0.1:6443 load"))
                return
            if "systemd-run" in command:
                phases.append(command)
                return
            if "resource-sample.py" not in command:
                kwargs["stdout"].write(json.dumps(traffic).encode())
                return
            _, _, _, _, _, role, phase, duration, _, *options = command.split()
            if phase == "idle":
                self.assertIn("--require-resident-shim", options)
            else:
                self.assertEqual(options[:2], ["--resident-pid", "43"])
            for tick in range(int(duration) + 1):
                proc = dict(pid=42, start_ticks=1, cpu_ticks=tick, threads=7, fds=10 + tick,
                            pss_kib=10240, pss_anon_kib=8192, pss_file_kib=2048)
                shim = dict(pid=43, start_ticks=2, cpu_ticks=tick, pss_kib=2048,
                            pss_anon_kib=512, pss_file_kib=1536)
                shims = [shim, dict(shim, pid=44)] if phase.startswith("peak") else [shim]
                row = dict(node=node, role=role, phase=phase, tick=tick, monotonic_ns=tick * 10**9,
                           process=proc, shim=shim, shims=shims, clock_ticks_per_second=100, mem_available_kib=1024)
                if "--checkpoint-seconds" in options and (tick % 2 == 0 or tick == int(duration)):
                    row["checkpoint"] = True
                    if role != "worker":
                        row["metrics"] = dict.fromkeys(summary.SERVER_METRICS, 100 + tick)
                kwargs["stdout"].write((json.dumps(row) + "\n").encode())

        def workload(action):
            self.assertEqual(action, "snapshot")
            loaded = len(phases) > trial.delete_load.call_count
            snapshot = dict(prepare, pods=pods + [dict(metadata={}, status=ready)] * (6 if loaded else 0))
            (out / "snapshot.json").write_text(json.dumps(snapshot))
            return snapshot

        trial.ssh = ssh
        trial.workload = workload
        trial.measure(prepare)
        self.assertEqual(trial.delete_load.call_count, 2)
        self.assertEqual(len(set(phases)), 2)
        metadata = dict(trial.timing, status="completed", nodes=trial.nodes, binary_sha256=sha,
                        expected_binary_sha256=sha, teardown="completed")
        (out / "attempt.json").write_text(json.dumps(metadata))

        def regenerate():
            return summary.generate(root, verified=True, releases={"public": ("Public", "rev")},
                                    report_topologies=["six"], rounds=1)

        result = regenerate()
        rows = {(p["scenario"], p["metric"], p["phase"]): p for p in result["summary"]}
        self.assertEqual(rows["shim", "memory", "peak"]["median"], 2)
        self.assertEqual(rows["shims", "memory", "peak"]["median"], 4)
        self.assertEqual(rows["shims", "pss_file", "peak-2"]["median"], 3)
        self.assertEqual(rows["total", "pss_anon", "peak"]["median"], 9)
        self.assertEqual(rows["total", "memory", "recovery-2"]["median"], 12)
        self.assertEqual(rows["six-total", "memory", "recovery-2@2s"]["median"], 72)
        self.assertEqual(rows["six-shims", "pss_file", "peak-2"]["median"], 18)
        self.assertEqual(len(rows["six-total", "memory", "idle"]["observations"][0]["sources"]), 6)
        self.assertEqual(rows["worker", "threads", "recovery"]["n"], 3)
        self.assertEqual(rows["follower", "fds", "recovery-2@2s"]["median"], 12)
        self.assertEqual(rows["six-readiness", "readiness", "peak-2"]["median"], 1)
        self.assertEqual(rows["leader", "litek8s_tsdb_series", "idle@2s"]["median"], 102)
        self.assertEqual(rows["leader", "litek8s_store_history_bytes", "idle@3s"]["median"], 103)
        self.assertEqual(rows["follower", "litek8s_agent_streams", "recovery-2@2s"]["n"], 2)
        self.assertNotIn(("worker", "litek8s_tsdb_series", "idle@2s"), rows)
        summary.write_files(root, result)
        self.assertIn("all live shims", (root / "measurements.md").read_text())
        self.assertIn("recovery-2@2s", (root / "summary.csv").read_text())
        (out / "exercise-2.json").write_text(json.dumps(dict(traffic, http_requests={})))
        with self.assertRaisesRegex(ValueError, "incomplete workload"):
            regenerate()
        (out / "exercise-2.json").write_text(json.dumps(traffic))
        path = out / "lk1-recovery-2.jsonl"
        samples = list(map(json.loads, path.read_text().splitlines()))
        samples[-1].pop("metrics")
        path.write_text("".join(json.dumps(row) + "\n" for row in samples))
        with self.assertRaisesRegex(ValueError, "missing recovery-2 checkpoint"):
            regenerate()


class MemoryAttribution(unittest.TestCase):
    tool = HERE / "memory-attribution.py"

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.smaps = self.root / "leader.smaps"
        self.smaps.write_text(
            "a000-e000 r-xp 00001000 08:01 1 /usr/local/bin/litek8s\n"
            "Rss: 12 kB\nPss: 10 kB\nPss_Anon: 4 kB\nPss_File: 6 kB\n"
            "f000-11000 rw-p 00000000 00:00 0 [heap]\nRss: 8 kB\nPss: 8 kB\nAnonymous: 8 kB\n")

    def report(self, *options):
        output = subprocess.check_output([sys.executable, self.tool, "--smaps", f"leader={self.smaps}", *options])
        return json.loads(output)

    def test_vmas_role_means_and_counter_differences(self):
        rollup = self.root / "leader.rollup"
        rollup.write_text("Pss: 19 kB\nPss_Anon: 12 kB\nPss_File: 7 kB\n")
        options = ["--rollup", f"leader={rollup}"]
        for name, pss, series in [("leader", None, 10), ("follower:a", 2, 4), ("follower:b", 4, 6)]:
            if pss:
                smaps = self.root / f"{name}.smaps"
                smaps.write_text("1000-3000 rw-p 00000000 00:00 0\n"
                                 f"Rss: 8 kB\nPss: {pss} kB\nAnonymous: 8 kB\n")
                options.extend(["--smaps", f"{name}={smaps}"])
            metrics = self.root / f"{name}.metrics"
            if pss:
                metrics.write_text(f"# HELP ...\nlitek8s_tsdb_series {series}\nlitek8s_agent_streams 1\n")
            else:
                metrics.write_text('{"metrics":{"litek8s_tsdb_series":5}}\n{"metrics":{"litek8s_tsdb_series":10}}\n')
            options.extend(["--metrics", f"{name}={metrics}"])
        report = self.report(*options)
        self.assertEqual(report["samples"]["leader"]["vmas"][0]["split"], "reported")
        self.assertEqual(report["role_means"]["leader"]["rollup_kib"]["Pss_File"], 7)
        self.assertEqual(report["role_means"]["leader"]["totals_kib"]["Pss_File"], 6)
        self.assertNotIn("rollup_kib", report["leader_minus_follower"])
        self.assertEqual(report["role_means"]["follower"]["totals_kib"]["Pss_Anon"], 3)
        diff = report["leader_minus_follower"]
        self.assertEqual(diff["totals_kib"], dict(Pss=15, Pss_Anon=9, Pss_File=6, Pss_Shmem=0))
        self.assertEqual(diff["mappings_kib"]["[anonymous]"]["Pss_Anon"], -3)
        self.assertEqual(diff["mappings_kib"]["[heap]"]["Pss_Anon"], 8)
        self.assertEqual(diff["metrics"], {"litek8s_tsdb_series": 5})

    def elf(self):
        # File offsets differ from both link addresses and runtime addresses.
        headers = [(0,) * 10]
        strings = bytearray(b"\0")
        for i, name in enumerate((".text", ".rodata", ".eh_frame", ".data.rel.ro", ".data")):
            off = 0x1000 + i * 0x800
            headers.append((len(strings), 1, 6 if i == 0 else 2, off + 0x400000, off, 0x800, 0, 0, 0, 0))
            strings.extend(name.encode() + b"\0")
        headers.append((0, 3, 0, 0, 1024, len(strings), 0, 0, 0, 0))
        blob = bytearray(0x4000)
        blob[:6] = b"\x7fELF\x02\x01"
        struct.pack_into("<Q", blob, 40, 64)
        struct.pack_into("<HHH", blob, 58, 64, len(headers), len(headers) - 1)
        for index, header in enumerate(headers):
            struct.pack_into("<IIQQQQIIQQ", blob, 64 * (index + 1), *header)
        blob[1024:1024 + len(strings)] = strings
        elf = self.root / "litek8s"
        elf.write_bytes(blob)
        return elf

    def test_residency_section_boundaries_cow_aliases_and_profile_matches(self):
        elf = self.elf()
        pagemap = self.root / "pagemap"
        present, file = 1 << 63, 1 << 61
        pagemap.write_bytes(bytes(10 * 8) + struct.pack("<4Q", present | file, present, present | file, 0))
        nm = self.root / "nm"
        nm.write_text("401000 200 t alias\n401000 200 T _Rrust\n401200 200 t aws_lc_foo\n"
                      "401400 200 T __udivti3\n401600 200 T memcpy\n")
        roles = self.root / "pgo.roles.gz"
        roles.write_bytes(gzip.compress(b"_Rrust leader follower\n"))
        leader = self.report("--elf", elf, "--pagemap", f"leader={pagemap}", "--nm-output", nm,
                             "--profile-symbols", roles)["samples"]["leader"]
        sections = leader["section_resident_bytes"]
        self.assertEqual(sum(sections.values()), 8192)
        self.assertEqual(sections[".text"], 2048)
        self.assertEqual(sections[".rodata"], 2048)
        self.assertEqual(sections[".data"], 2048)
        self.assertNotIn(".eh_frame", sections)
        self.assertEqual(sum(leader["section_estimated_file_pss_kib"].values()), 6)
        groups = leader["symbol_group_resident_bytes"]
        for group in ("rust/profiled", "aws-lc/no-profile-match", "compiler-builtins/no-profile-match",
                      "musl/no-profile-match"):
            self.assertEqual(groups[group], 512)
        self.assertEqual(sum(groups.values()), 2048)
        estimate = self.report("--elf", elf)["samples"]["leader"]
        self.assertNotIn("section_resident_bytes", estimate)
        for section in (".text", ".rodata", ".eh_frame", ".data.rel.ro"):
            self.assertEqual(estimate["section_estimated_file_pss_kib"][section], 0.75)

    def test_mixed_vma_and_missing_inputs(self):
        tool = runpy.run_path(str(self.tool))
        vma, = tool["parse_smaps"]("a000-c000 rw-p 0 00:00 1 /file name (deleted)\n"
                                  "Pss: 4 kB\nRss: 8 kB\nAnonymous: 2 kB\n")
        self.assertEqual((vma["split"], vma["path"]), ("estimated", "/file name"))
        self.assertEqual((vma["kib"]["Pss_Anon"], vma["kib"]["Pss_File"]), (1, 3))
        for invalid in ("", "invalid", "a000-c000 rw-p 0 00:00 1 /file\nRss: 0 kB"):
            with self.assertRaises(ValueError):
                tool["parse_smaps"](invalid)
        with self.assertRaisesRegex(ValueError, "ELF64"):
            tool["elf_sections"](self.smaps)
        with self.assertRaisesRegex(ValueError, "no matching"):
            tool["parse_metrics"]("# HELP ...\n")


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
