#!/usr/bin/env python3
"""Offline tests for the Spec 13 footprint fixture. No QEMU, SSH or Kubernetes."""

import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "node"))


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, HERE / path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


guest = load("workload", "node/spec13-footprint-workload.py")
report = load("report", "spec13-footprint-report.py")


class ShellTests(unittest.TestCase):
    def test_validates_profile_before_launch(self):
        runner = str(HERE / "spec13-footprint.sh")
        help_text = subprocess.run([runner, "--help"], check=True, text=True, capture_output=True).stdout
        self.assertIn("SPEC13_MEM_FLOOR_MIB", help_text)
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "run"
            executable = Path(tmp) / "never-run"
            executable.write_text("#!/bin/sh\nexit 99\n")
            executable.chmod(0o700)
            cmd = [runner, "run", "1", str(target), str(executable), "1" * 40, str(executable)]
            env = {**os.environ, "BENCH_WORK": tmp, "BENCH_IMAGE_SHA256": "a" * 64,
                   "SPEC13_KUBECTL": str(executable), "BENCH_HOST_spec13": "bench@localhost",
                   "BENCH_VM_FUNCTIONAL_TCG": "0", "SPEC13_SSH_PORT": "22453", "SPEC13_IDLE_SECS": "120"}
            for overrides, expected in (
                ({"SPEC13_MEM_FLOOR_MIB": "0"}, "positive SPEC13_MEM_FLOOR_MIB"),
                ({"SPEC13_MEM_FLOOR_MIB": "10", "SPEC13_CYCLES": "1"}, "two lifecycle cycles"),
                ({"SPEC13_MEM_FLOOR_MIB": "10", "SPEC13_CYCLES": "2"}, "disposable"),
            ):
                with self.subTest(expected=expected):
                    result = subprocess.run(cmd, env={**env, **overrides}, text=True, capture_output=True)
                    self.assertEqual(result.returncode, 2)
                    self.assertIn(expected, result.stderr)
                    self.assertFalse(target.exists())

    def test_qemu_wrapper_appends_a_second_block_device(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake = Path(tmp) / "fake qemu"
            fake.write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n')
            fake.chmod(0o700)
            disk = f"{tmp}/disk with spaces.qcow2"
            env = {**os.environ, "SPEC13_QEMU": str(fake), "SPEC13_DISK": disk, "BENCH_DISK_CACHE": "none"}
            args = [str(HERE / "node/spec13-footprint-qemu"), "-m", "512", "-smp", "2", "-drive", "root disk"]
            observed = subprocess.check_output(args, env=env, text=True).splitlines()
            self.assertEqual(observed, [*args[1:], "-drive", f"if=none,id=spec13,format=qcow2,file={disk},cache=none",
                                        "-device", "virtio-blk-pci,drive=spec13,serial=litek8s-spec13"])

    def test_failed_guest_returns_status_and_preserves_evidence(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "bin").mkdir()
            (root / "node").symlink_to(HERE / "node", target_is_directory=True)
            for name in ("spec13-footprint.sh", "spec13-footprint-report.py"):
                shutil.copy2(HERE / name, root)
            stubs = {
                "bin/uname": 'case $1 in -s) echo Darwin;; -m) echo arm64;; *) echo fake-host;; esac',
                "bin/qemu-system-aarch64": 'test "$1" = --version && echo fake-qemu',
                "bin/qemu-img": 'test "$1" = create && touch "$5"',
                "bin/git": 'printf "0000000000000000000000000000000000000000\\n"',
                "bin/sysctl": 'echo fake-cpu',
                "vm.sh": '''
printf '%s\\n' "$*" >> "$TRACE"
case $1 in
    key) mkdir -p "$BENCH_WORK/images" ;;
    up) test "$*" = 'up spec13 22453 512 2'
        test -f "$SPEC13_DISK"
        mkdir -p "$BENCH_WORK/vms/$2"
        touch "$BENCH_WORK/vms/$2/port" ;;
    ssh) case $3 in
        *'sudo bash'*) echo 'injected workload failure'; exit 19 ;;
        *'sudo tar'*) tar -czf - -C "$FAKE_EVIDENCE" . ;;
        mkdir*) ;;
        *) exit 99 ;;
        esac ;;
    scp|down) ;;
    *) exit 99 ;;
esac
''',
            }
            for name, body in stubs.items():
                path = root / name
                path.write_text(f"#!/usr/bin/env bash\nset -eu\n{body}\n")
                path.chmod(0o700)
            evidence = root / "evidence"
            evidence.mkdir()
            (evidence / "samples.jsonl").write_text('{"partial": true}\n')
            work, trace = root / "vm-cache", root / "trace"
            env = {**os.environ, "PATH": f"{root / 'bin'}:{os.environ['PATH']}", "BENCH_WORK": str(work),
                   "BENCH_IMAGE_SHA256": "a" * 64, "BENCH_VM_ARCH": "arm64", "BENCH_DISK_CACHE": "none",
                   "BENCH_VM_FUNCTIONAL_TCG": "0", "BENCH_HOST_spec13": "", "SPEC13_KUBECTL": str(root / "bin/uname"),
                   "SPEC13_MEM_FLOOR_MIB": "64", "SPEC13_SSH_PORT": "22453", "SPEC13_IDLE_SECS": "120",
                   "SPEC13_CYCLES": "2", "TRACE": str(trace), "FAKE_EVIDENCE": str(evidence)}
            command = ["./spec13-footprint.sh", "run", "2", "out", "bin/uname", "1" * 40, "vm.sh"]
            result = subprocess.run(command, env=env, cwd=root, text=True, capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 19, result.stderr)
            self.assertIn("injected workload failure", (root / "out/workload.log").read_text())
            self.assertEqual((root / "out/samples.jsonl").read_text(), '{"partial": true}\n')
            self.assertEqual(trace.read_text().splitlines()[-1], "down spec13")
            self.assertEqual(list(work.glob("spec13.*")), [])


class GuestTests(unittest.TestCase):
    def test_headroom_oom_swap_and_idle_pss_are_independent_gates(self):
        sample = {"mem_available_kib": 128 * 1024, "oom_kill": 0, "swap_total_kib": 0, "cgroups": {}}
        self.assertTrue(all(guest.gates([sample], 65 * 1024, 127).values()))
        self.assertFalse(guest.gates([sample], 65 * 1024, 128)["mem_available_above_floor"])
        self.assertFalse(guest.gates([sample], 65 * 1024 + 1, 127)["idle_pss_at_most_65_mib"])
        self.assertFalse(guest.gates([{**sample, "oom_kill": 1}], 100, 1)["no_oom_kills"])
        self.assertFalse(guest.gates([{**sample, "swap_total_kib": 1}], 100, 1)["no_swap"])
        cgroup = {"runtime": {"memory_events": {"oom_kill": 1}}}
        self.assertFalse(guest.gates([{**sample, "cgroups": cgroup}], 100, 1)["no_oom_kills"])

    def test_failed_persistent_checksum_is_recorded_before_network_probes(self):
        pod = {"metadata": {"name": "web-2", "uid": "pod-2"}, "status": {"containerStatuses": [{"imageID": "image"}]}}
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            (path / "payload").write_bytes(b"corrupt")
            claim = {"claim_uid": "pvc", "volume_uid": "pv", "path": tmp}
            expected = hashlib.sha256(b"payload").hexdigest()
            workload = guest.Workload()
            with patch.object(workload, "available"), patch.object(workload, "claim", return_value=claim), \
                    patch.object(guest, "EVIDENCE", path), patch.object(guest, "kubectl", return_value=expected) as k:
                with self.assertRaisesRegex(RuntimeError, "checksum mismatch"):
                    workload.prove("footprint-1", "replacement", pod, claim, "10.43.0.3", expected)
            self.assertEqual(k.call_count, 1)
            row = json.loads((path / "checksums.jsonl").read_text())
            self.assertEqual(row["pod_uid"], "pod-2")
            self.assertEqual(row["pod_sha256"], expected)
            self.assertNotEqual(row["disk_sha256"], expected)

    def test_lifecycle_writes_once_before_replacement_and_restart(self):
        workload = guest.Workload()
        initial = {"metadata": {"name": "initial", "uid": "initial-uid"}}
        replacement = {"metadata": {"name": "new", "uid": "new-uid"}}
        claim = {"path": "/unused"}
        with tempfile.TemporaryDirectory() as tmp, patch.object(guest, "EVIDENCE", Path(tmp)), \
                patch.object(guest, "kubectl") as k, patch.object(workload, "get", return_value={"spec": {"clusterIP": "10.43.0.3"}}), \
                patch.object(workload, "pod", side_effect=[initial, {}, replacement, replacement, {}]) as pod, \
                patch.object(workload, "claim", return_value=claim), patch.object(workload, "wait"), \
                patch.object(workload, "node_checkpoint"), patch.object(workload, "watch_node"), \
                patch.object(workload, "prove") as prove, patch.object(workload, "start") as start:
            workload.cycle(1)
        start.assert_called_once_with("restart")
        writes = [call for call in k.call_args_list if "cat > /data/payload; sync" in call.args]
        self.assertEqual(len(writes), 1)
        self.assertIn("initial", writes[0].args)
        self.assertEqual([call.args[1:4] for call in prove.call_args_list],
                         [("initial", initial, claim), ("replacement", replacement, claim), ("restart", replacement, claim)])
        self.assertEqual(len({call.args[-1] for call in prove.call_args_list}), 1)
        self.assertEqual([call.kwargs["excluded_uid"] for call in pod.call_args_list if call.kwargs], ["initial-uid"] * 2)

    def test_restart_requires_same_ready_node_and_reads_named_systemd_properties(self):
        workload = guest.Workload()
        workload.uid = "old"
        workload.api_context = object()
        node = {"metadata": {"uid": "old", "resourceVersion": "42"},
                "status": {"conditions": [{"type": "Ready", "status": "True"}]}}
        with patch.object(guest, "command", side_effect=["12", "", "ExecMainStartTimestampMonotonic=8\nMainPID=15\n"]), \
                patch.object(workload, "probe_api", side_effect=[(200, b"ok"), (200, json.dumps(node).encode())]), \
                patch.object(workload, "get", side_effect=[{"metadata": {"resourceVersion": rv}} for rv in ("39", "43")]), \
                patch.object(guest, "timestamp", side_effect=[1008, 2008]), patch.object(guest, "record"):
            workload.start("restart")
        self.assertEqual(workload.startups[0]["api_ready_ms"], 1)
        self.assertEqual(workload.startups[0]["node_ready_ms"], 2)
        node["metadata"]["uid"] = "different"
        with patch.object(guest, "record"), self.assertRaisesRegex(RuntimeError, "lost readiness or identity"):
            workload.node(node, "restart")


class ReportTests(unittest.TestCase):
    def test_measured_base_pairs_and_mismatches(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for index in range(1, 4):
                for lane in ("base", "head"):
                    path = root / f"{index}-{lane}"
                    path.mkdir()
                    row = {key: 1 for _, key, _ in report.METRICS}
                    row.update({"schema": 1, "passed": True, "gates": dict.fromkeys(report.GATES, True),
                                "profile": {"ram_mib": 512, "vcpus": 1, "floor_mib": 5, "cycles": 2},
                                "oom_kills_since_boot": 0, "lifecycles": [{}, {}], "service_dns_http_probes": 30,
                                "min_mem_available_kib": 100 * 1024,
                                "cold_deploy_ms": index * 100 + (4 if lane == "head" else 0)})
                    for file, value in {"lane.txt": lane, "revision.txt": "1" * 40, "binary-sha256.txt": "a" * 64,
                                        "binary.txt": f"12345\n{'a' * 64}  litek8s\nlitek8s 0.2.1\n",
                                        "guest-profile.txt": "same guest", "vm-profile.txt": "same qemu",
                                        "result.json": json.dumps(row)}.items():
                        (path / file).write_text(value)
            summary = report.report(root)
            self.assertIn("base against base", summary)
            self.assertIn("| Cold deploy (ms) | 200.000 [100.000, 300.000] | 204.000 [104.000, 304.000] | 4.000 [4.000, 4.000] |", summary)
            (path / "guest-profile.txt").write_text("different guest")
            with self.assertRaisesRegex(ValueError, "test settings vary"):
                report.report(root)
            (path / "guest-profile.txt").write_text("same guest")
            row["gates"]["no_oom_kills"] = False
            (path / "result.json").write_text(json.dumps(row))
            with self.assertRaisesRegex(ValueError, "failed or unsupported trial"):
                report.report(root)
            (path / "result.json").unlink()
            with self.assertRaises(FileNotFoundError):
                report.report(root)


if __name__ == "__main__":
    unittest.main()
