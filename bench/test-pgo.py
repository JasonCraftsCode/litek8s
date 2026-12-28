"""Regression checks for profile generation, release identity and the busy API workload."""

import gzip
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

HERE = Path(__file__).resolve().parent
retail = runpy.run_path(str(HERE / "verify_retail.py"))
identity = retail["benchmark_identity"]
AMD64 = retail["AMD64"]
workload = runpy.run_path(str(HERE / "node/pgo_workload.py"))


class PluginTraining(unittest.TestCase):
    def setUp(self):
        self.enabled = {"csi": True, "dra": True, "devicePlugins": True}
        self.work = object.__new__(workload["Workload"])
        self.nodes = [{
            "metadata": {"name": name, "annotations": {
                "litek8s.dev/plugin-policy": "configured",
                "litek8s.dev/plugin-capabilities": json.dumps(self.enabled),
            }},
            "status": {"conditions": [{"type": "Ready", "status": "True"}]},
        } for name in ("pgo1", "pgo2")]
        self.work.k = Mock(side_effect=lambda *args: json.dumps({"items": self.nodes}))

    def test_records_all_training_nodes(self):
        self.assertEqual(self.work.wait_for_nodes(2, training=True), ["pgo1", "pgo2"])
        self.assertEqual(self.work.plugin_capabilities, {"pgo1": self.enabled, "pgo2": self.enabled})

    def test_rejects_inactive_peer_even_when_ready(self):
        annotations = self.nodes[1]["metadata"]["annotations"]
        for key in self.enabled:
            for value in (False, 1, "true", None):
                with self.subTest(key=key, value=value), self.assertRaisesRegex(RuntimeError, "pgo2"):
                    annotations["litek8s.dev/plugin-capabilities"] = json.dumps({**self.enabled, key: value})
                    self.work.wait_for_nodes(2, training=True)
        annotations["litek8s.dev/plugin-capabilities"] = json.dumps(self.enabled)
        annotations["litek8s.dev/plugin-policy"] = "CSI/DRA inactive: unowned plugin directory"
        with self.assertRaisesRegex(RuntimeError, "unowned plugin directory"):
            self.work.wait_for_nodes(2, training=True)

    def test_training_requires_capabilities_even_for_a_single_node(self):
        del self.nodes[1]
        annotations = self.nodes[0]["metadata"]["annotations"]
        for raw in ("{", "[]", "{}", None):
            with self.subTest(raw=raw), self.assertRaisesRegex(RuntimeError, "pgo1"):
                annotations["litek8s.dev/plugin-capabilities"] = raw
                self.work.wait_for_nodes(1, training=True)
        annotations.clear()
        with self.assertRaisesRegex(RuntimeError, "pgo1"):
            self.work.wait_for_nodes(1, training=True)
        # Historical baselines predate the annotations.
        self.assertEqual(self.work.wait_for_nodes(1), ["pgo1"])


class RecoveryLogs(unittest.TestCase):
    def test_only_count_new_replies_even_if_the_log_was_replaced(self):
        work = object.__new__(workload["Workload"])
        before = "2026-12-28T17:58:01.999999999Z dns v2 old\n"
        after = ("2026-12-28T17:58:02.000000000Z dns error\n"
                 "2026-12-28T17:58:02.123456789Z cluster-ip v2 new\n")
        since = datetime(2026, 12, 28, 17, 58, 2, tzinfo=timezone.utc)
        work.in_namespace = Mock(side_effect=[before, before + after, after])
        self.assertEqual(work.probe_logs(since), [])
        for _ in range(2):
            self.assertEqual(work.probe_logs(since), ["dns error", "cluster-ip v2 new"])
        work.in_namespace.assert_called_with("logs", "probe", "--timestamps=true")


class RoleMap(unittest.TestCase):
    def test_wrapper_selects_roles_by_profile_content(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            roles = root / "dev/pgo/roles"
            roles.mkdir(parents=True)
            wrapper = root / "dev/cargo"
            wrapper.symlink_to(HERE.parent / "dev/cargo")
            profile = root / "custom.profdata"
            profile.write_bytes(b"original")
            bundled = roles / (hashlib.sha256(profile.read_bytes()).hexdigest() + ".gz")
            bundled.write_bytes(b"map")
            tools = root / "lib/rustlib/test/bin"
            tools.mkdir(parents=True)
            for path, body in [
                    (root / "rustc", 'if [ "$1" = -vV ]; then echo "host: test"; else pwd; fi'),
                    (root / "cargo", 'echo "${LITEK8S_PGO_ROLES-unset}"'),
                    (tools / "llvm-profdata", "exit 1"), (tools / "rust-lld", "exit 1")]:
                path.write_text("#!/bin/sh\n" + body + "\n")
                path.chmod(0o755)

            def selected(**overrides):
                env = dict(PATH=f"{root}{os.pathsep}{os.environ['PATH']}", CARGO_BUILD_TARGET=AMD64,
                           LITEK8S_PGO_PROFILE=str(profile), **overrides)
                return subprocess.run(["bash", wrapper, "install"], cwd=root, env=env,
                                      check=True, capture_output=True, text=True).stdout.strip()

            self.assertEqual(selected(), str(bundled))
            self.assertEqual(selected(LITEK8S_PGO_ROLES="off"), "off")
            self.assertEqual(selected(LITEK8S_PGO_ROLES="custom.gz"), "custom.gz")
            self.assertEqual(selected(RUSTFLAGS="-Cprofile-generate=raw"), "unset")
            profile.write_bytes(b"retrained")
            self.assertEqual(selected(), "unset")

    def build_fixture(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name).resolve()
        out = root / "out"
        (out / "raw").mkdir(parents=True)
        for role in ("worker", "follower", "single", "leader", "shim"):
            (out / "raw" / f"{role}-1.profraw").touch()
        (root / "bench").mkdir()
        script = root / "bench/pgo-build.sh"
        script.symlink_to(HERE / "pgo-build.sh")

        def tool(name, body):
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("#!/bin/sh\nset -eu\n" + body + "\n")
            path.chmod(0o755)

        tool("uname", "echo Linux")
        tool("rustc", 'if [ "$1" = -vV ]; then echo "host: test"; else pwd; fi')
        tool("lib/rustlib/test/bin/llvm-profdata", """
if [ "$1" = merge ]; then touch "$3"; else
    echo 'Total count: 1'
    echo '  shared:'
    echo '    Block counts: [1]'
fi""")
        tool("dev/cargo", """
if [ "$1" = --print-target ]; then echo test; exit; fi
dir=$CARGO_TARGET_DIR/test/release
mkdir -p "$dir"
echo "${LITEK8S_PGO_ROLES-unset}" > "$dir/litek8s"
echo "${CARGO_PROFILE_RELEASE_CODEGEN_UNITS-unset} ${CARGO_PROFILE_RELEASE_LTO-unset}" > "$dir/litek8s-shim"
""")
        (root / "dev/pgo").symlink_to(HERE.parent / "dev/pgo")
        return script, out, f"{root}{os.pathsep}{os.environ['PATH']}"

    def test_optimize_uses_fresh_roles_unless_overridden(self):
        script, out, path = self.build_fixture()
        roles = out / "kubernetes.roles.gz"
        for value, expected in [(None, str(roles)), ("off", "off"), ("auto", str(roles)), ("custom.gz", "custom.gz")]:
            with self.subTest(value=value):
                env = {"PATH": path}
                if value is not None:
                    env["LITEK8S_PGO_ROLES"] = value
                subprocess.run(["bash", script, "optimize", out], env=env, check=True, stdout=subprocess.PIPE)
                self.assertEqual(gzip.decompress(roles.read_bytes()), b"shared follower leader single worker\n")
                self.assertEqual((out / "optimize").read_text().strip(), expected)
                self.assertEqual((out / "optimize.shim").read_text().strip(), "unset unset")
                roles.unlink()

    def test_release_codegen_experiments_apply_to_training_and_optimization(self):
        script, out, path = self.build_fixture()
        for mode in ("train", "optimize"):
            for cgu, lto in [("", ""), ("1", ""), ("", "fat"), ("2", "thin"), ("1", "off")]:
                with self.subTest(mode=mode, cgu=cgu, lto=lto):
                    env = dict(PATH=path, LITEK8S_PGO_CGU=cgu, LITEK8S_PGO_LTO=lto)
                    result = subprocess.run(["bash", script, mode, out], env=env,
                                            check=True, capture_output=True, text=True)
                    self.assertEqual((out / f"{mode}.shim").read_text().strip(),
                                     f"{cgu or 'unset'} {lto or 'unset'}")
                    if cgu or lto:
                        self.assertIn(f"codegen-units={cgu or 'default'} lto={lto or 'default'}", result.stdout)
                    else:
                        self.assertNotIn("codegen-units=", result.stdout)
        for name, value in [("CGU", "0"), ("CGU", "-1"), ("LTO", "full")]:
            key = f"LITEK8S_PGO_{name}"
            result = subprocess.run(["bash", script, "train", out], env={"PATH": path, key: value},
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, 2)
            self.assertIn(key, result.stderr)

    def test_repeated_merge_uses_current_workloads_and_rejects_missing_counts(self):
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            tool = out / "llvm-profdata"
            tool.write_text('#!/bin/sh\ncat "$4"\n')
            tool.chmod(0o755)
            path = out / "kubernetes.roles.gz"
            command = [sys.executable, HERE.parent / "dev/pgo/order.py", "--llvm-profdata", tool,
                       "--output", path, "worker", "leader"]
            for role in ("worker", "leader", "microvm"):
                (out / f"{role}.profdata").write_text(
                    f"  shared:\n    Block counts: [1]\n  {role}:\n    Block counts: [3]\n"
                )
            subprocess.run([*command, "microvm"], check=True)
            self.assertIn(b"shared leader microvm worker\n", gzip.decompress(path.read_bytes()))
            subprocess.run(command, check=True)
            current = path.read_bytes()
            self.assertEqual(gzip.decompress(current), b"leader leader\nshared leader worker\nworker worker\n")
            (out / "worker.profdata").write_text("  worker:\n    Block counts: [0]\n")
            failed = subprocess.run(command, capture_output=True, text=True)
            self.assertNotEqual(failed.returncode, 0)
            self.assertIn("nonzero block counts", failed.stderr)
            self.assertEqual(path.read_bytes(), current)


class Receipt(unittest.TestCase):
    def test_native_target_is_explicit_and_bound_to_evidence(self):
        path = HERE / "results/2026-12-16-release-pgo/qualification/receipt.json"
        record = json.loads(path.read_text())
        binary = record["binary_sha256"]
        self.assertEqual(binary, identity(binary, path))
        with self.assertRaisesRegex(ValueError, "release configuration"):
            identity(binary, path, target=AMD64)
        with self.assertRaisesRegex(ValueError, "explicit receipt"):
            identity(binary, target=AMD64)
        with tempfile.TemporaryDirectory() as folder:
            test = Path(folder) / "receipt.json"
            for key in ("replay_identity", "llvm_probe", "release_provenance"):
                record[key] = str(path.parent / record[key])
            record["target"] = AMD64
            test.write_text(json.dumps(record))
            with self.assertRaisesRegex(ValueError, "native x86_64"):
                identity(binary, test, target=AMD64)
            provenance = test.with_suffix(".txt")
            provenance.write_text(Path(record["release_provenance"]).read_text().replace(retail["ARM64"], AMD64))
            record["release_provenance"] = str(provenance)
            test.write_text(json.dumps(record))
            self.assertEqual(binary, identity(binary, test, target=AMD64))
            with self.assertRaisesRegex(ValueError, "release configuration"):
                identity(binary, test)
            record["opt_level"] = "s"
            test.write_text(json.dumps(record))
            with self.assertRaisesRegex(ValueError, "release configuration"):
                identity(binary, test, target=AMD64)
            record["codegen_units"] = 1
            test.write_text(json.dumps(record))
            with self.assertRaisesRegex(ValueError, "code generation settings"):
                identity(binary, test, target=AMD64)

    def test_size_optimized_native_releases(self):
        for arch, target in (("arm64", retail["ARM64"]), ("amd64", AMD64)):
            with self.subTest(target=target):
                path = HERE / "results/2026-12-27-cgu-pgo" / arch / "receipt.json"
                record = json.loads(path.read_text())
                self.assertEqual((record["opt_level"], record["codegen_units"]), ("s", 1))
                binary = record["binary_sha256"]
                self.assertEqual(binary, identity(binary, path, target=target))

    def test_bundled_profiles_match_native_receipts(self):
        for arch, target in (("arm64", retail["ARM64"]), ("amd64", AMD64)):
            with self.subTest(target=target):
                path = HERE / "results/2026-12-28-plugin-pgo" / arch / "receipt.json"
                record = json.loads(path.read_text())
                binary = identity(record["binary_sha256"], path, target=target)
                pgo = HERE.parent / "pgo"
                self.assertEqual((pgo / f"{target}.binary.sha256").read_text().split()[0], binary)
                digest = record["profile_sha256"]
                self.assertEqual((pgo / f"{target}.profdata.sha256").read_text().split()[0], digest)
                profile = hashlib.sha256()
                with gzip.open(pgo / f"{target}.profdata.gz", "rb") as source:
                    for chunk in iter(lambda: source.read(1024 * 1024), b""):
                        profile.update(chunk)
                self.assertEqual(profile.hexdigest(), digest)
                roles = HERE.parent / "dev/pgo/roles" / f"{digest}.gz"
                self.assertEqual(hashlib.sha256(roles.read_bytes()).hexdigest(), record["role_map_sha256"])


class Batch(unittest.TestCase):
    def test_paced_samples_exclude_warmup_and_cpu_batch(self):
        connection = Mock()
        response = connection.getresponse.return_value
        response.status = 200
        response.read.return_value = b'{"items":[{}]}'
        work = Mock(pid=5, list_samples=250)
        work.k.return_value = json.dumps({
            "clusters": [{"cluster": {"server": "https://localhost", "certificate-authority-data": ""}}],
            "users": [{"user": {"client-certificate-data": "", "client-key-data": ""}}],
        })
        latency = workload["Workload"].latency
        boundaries = []

        def cpu(group, pid):
            boundaries.append(connection.request.call_count)
            return 100 * len(boundaries)

        with tempfile.TemporaryDirectory() as folder, patch("ssl.create_default_context"), \
                patch("http.client.HTTPSConnection", return_value=connection), \
                patch("time.sleep") as pause, patch.dict(latency.__globals__, server_cpu_usec=cpu):
            work.directory = Path(folder)
            result = latency(work, 12)
            self.assertEqual(boundaries, [270, 282])
            self.assertEqual(pause.call_count, 270)
            self.assertEqual(result["samples"], 250)
            self.assertEqual(len(result["paced_ms"]), 250)
            self.assertEqual(result["batch_cpu_usec"], 100)
            self.assertEqual(result["p99_ms"], sorted(result["paced_ms"])[247])
            work.list_samples = 200
            self.assertNotIn("paced_ms", latency(work))

    def test_rejects_invalid_paced_count_before_starting_a_client(self):
        for value in ("0", "199", "10001"):
            with self.subTest(value=value), patch.object(sys, "argv", ["run", "dir", "k", "unit",
                    "head", "single", "test", "0", value]), self.assertRaisesRegex(ValueError, "paced"):
                workload["main"]()

    def test_counter_only_accepts_the_server(self):
        cpu = workload["server_cpu_usec"]
        with tempfile.TemporaryDirectory() as folder:
            group = Path(folder)
            (group / "cpu.stat").write_text("usage_usec 425\nuser_usec 380\n")
            (group / "cgroup.procs").write_text("14\n")
            self.assertEqual(cpu(group, 14), 425)
            for members in ("", "21\n", "14\n21\n"):
                (group / "cgroup.procs").write_text(members)
                with self.assertRaisesRegex(RuntimeError, "only the measured server"):
                    cpu(group, 14)

    def report(self, *batches):
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            (out / "results").mkdir()
            for name in ("base", "head"):
                (out / name).write_text(name)
            mem = {"Pss": 512, "Pss_Anon": 256, "Pss_File": 256}
            for i, batch in enumerate(batches, 1):
                row = dict(stage="head" if i in (2, 3, 6) else "base", topology="single",
                           idle_pss_kib=mem, peak_pss_kib=mem, settled_pss_kib=mem,
                           list_pods=dict(batch, p50_ms=.1, p99_ms=.5), deploy_ms=50,
                           rollout_ms=500, pod_recovery_ms=800, service_errors=0, service_requests=25)
                (out / "results" / f"test-single-{i}.json").write_text(json.dumps(row))
            return subprocess.run([sys.executable, HERE / "pgo-report.py", "--paired", out, "test"],
                                  capture_output=True, text=True, timeout=10)

    def test_report_uses_service_counter_per_request(self):
        current = self.report(*[dict(batch_requests=3000, batch_cpu_usec=37500, batch_ms=142)] * 6)
        self.assertEqual(current.returncode, 0, current.stderr)
        self.assertIn("CPU per LIST over 3000 requests (µs) | 12.500", current.stdout)
        prior = self.report(*[{}] * 6)
        self.assertEqual(prior.returncode, 0, prior.stderr)
        self.assertNotIn("CPU per LIST", prior.stdout)

    def test_no_mixed_missing_or_invalid_samples(self):
        batch = dict(batch_requests=3000, batch_cpu_usec=37500, batch_ms=142)
        for invalid in ({}, dict(batch, batch_requests=100), dict(batch, batch_cpu_usec=-1),
                        dict(batch, batch_ms=0), dict(batch, batch_ms=float("nan"))):
            with self.subTest(invalid=invalid):
                result = self.report(invalid, *[batch] * 5)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("matching Pod LIST batches", result.stderr)

    def test_report_rejects_different_latency_sample_counts(self):
        for first in ({}, {"samples": 200}):
            result = self.report(first, *[{"samples": 1500}] * 5)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("matching paced Pod LIST counts", result.stderr)


class Capacity(unittest.TestCase):
    def run_steps(self, remains=False, monitor="sha"):
        work = Mock(pid=5, list_batch=0)
        work.in_namespace.return_value = json.dumps({"items": [{}] if remains else []})
        work.shim_memory.side_effect = lambda n: {"count": n, "shim_sha256": monitor}
        work.latency.side_effect = lambda batch, expected_items: (batch, expected_items)
        with tempfile.TemporaryDirectory() as folder:
            group = Path(folder)
            (group / "memory.current").write_text("5000")
            work.unit_cgroup.return_value = group
            capacity = workload["capacity"]
            with patch.dict(capacity.__globals__, cpu_usec=lambda _: 0, server_cpu_usec=lambda *_: 10), \
                    patch("time.sleep"):
                result = capacity(work)
        self.assertEqual([len(c.args) for c in work.apply.call_args_list], [1, 4, 15])
        work.shim_memory.assert_called_with(0)
        return result

    def test_grows_in_place_and_measures_the_intended_list_sizes(self):
        rows = self.run_steps()["steps"]
        self.assertEqual([r["list_pods"] for r in rows], [(1000, 1), (1000, 5), (1000, 20)])

    def test_requires_a_standalone_monitor_and_empty_teardown(self):
        with self.assertRaisesRegex(RuntimeError, "standalone monitor"):
            self.run_steps(monitor=None)
        with self.assertRaisesRegex(RuntimeError, "remained after deletion"):
            self.run_steps(remains=True)


if __name__ == "__main__":
    unittest.main()
