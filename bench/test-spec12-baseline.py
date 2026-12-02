#!/usr/bin/env python3
"""Exercise baseline guards without launching a VM or compiling the benchmark."""

import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

BENCH = Path(__file__).resolve().parent
HARNESSES = {"bundled": "spec12-cluster.sh", "reference": "spec12-upstream.sh"}


class FixtureOwnership(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.work = self.root / "work"
        self.work.mkdir()
        self.trace = self.root / "vm-called"
        self.kubeconfig = self.work / "spec12.kubeconfig"
        self.env = {
            **{key: value for key, value in os.environ.items() if not key.startswith("BENCH_HOST_")},
            "PATH": f"{self.root}{os.pathsep}{os.environ['PATH']}",
            "BENCH_WORK": str(self.work),
            "LITEK8S_BIN": sys.executable,
            "KUBECONFIG": str(self.kubeconfig),
            "VM_TRACE": str(self.trace),
        }
        for name in (*HARNESSES.values(), "spec12-vm-state.sh"):
            shutil.copy2(BENCH / name, self.root / name)
        for name, script in (
            ("vm.sh", 'touch "$VM_TRACE"; exit 91'),
            ("kubectl", 'test "$1" = --kubeconfig && cat "$2"'),
        ):
            path = self.root / name
            path.write_text(f"#!/usr/bin/env bash\n{script}\n")
            path.chmod(0o755)

    def call(self, profile, *args):
        return subprocess.run(
            [str(self.root / HARNESSES[profile]), *args], env=self.env, text=True,
            capture_output=True, timeout=10,
        )

    def test_up_rejects_unclaimed_guest_state(self):
        guest = self.work / "vms/lk1"
        guest.mkdir(parents=True)
        for profile in HARNESSES:
            with self.subTest(profile=profile):
                self.assertNotEqual(self.call(profile, "up").returncode, 0)
                self.assertEqual(self.call(profile, "down").returncode, 0)
                self.assertTrue(guest.is_dir())
                self.assertFalse((self.work / "spec12-profile").exists())
                self.assertFalse(self.trace.exists())

    def test_down_leaves_the_other_fixture_owned(self):
        marker = self.work / "spec12-profile"
        for profile, other in (("bundled", "reference"), ("reference", "bundled")):
            with self.subTest(profile=profile):
                marker.write_text(other)
                self.assertNotEqual(self.call(profile, "up").returncode, 0)
                self.assertEqual(self.call(profile, "down").returncode, 0)
                self.assertEqual(marker.read_text(), other)
                self.assertFalse(self.trace.exists())

    def test_restart_checks_api_identity_even_with_the_original_file(self):
        (self.work / "spec12-cluster.uid").write_text("provisioned")
        (self.work / "spec12-upstream").mkdir()
        for profile in HARNESSES:
            (self.work / "spec12-profile").write_text(profile)
            for action in (("agent", "lk2"), ("server",)):
                with self.subTest(profile=profile, action=action):
                    self.kubeconfig.write_text("different")
                    self.assertNotEqual(self.call(profile, *action).returncode, 0)
                    self.assertFalse(self.trace.exists())
                    self.kubeconfig.write_text("provisioned")
                    self.assertEqual(self.call(profile, *action).returncode, 91)
                    self.trace.unlink()

    def test_bundled_startup_rolls_back_partial_boot(self):
        vm = self.root / "vm.sh"
        for failure, status in (("exit 91", 91), ('kill -TERM "$PPID"', 143)):
            with self.subTest(failure=failure):
                vm.write_text(f"""#!/usr/bin/env bash
printf '%s %s\n' "$1" "${{2:-}}" >> "$VM_TRACE"
case "$1" in
    up)
        mkdir -p "$BENCH_WORK/vms/$2"
        if [[ "$2" == lk2 ]]; then {failure}; fi
        ;;
    down) rm -rf "$BENCH_WORK/vms/$2" ;;
esac
""")
                process = self.call("bundled", "up")
                self.assertEqual(process.returncode, status, process.stderr)
                self.assertEqual(self.trace.read_text().splitlines(),
                                 ["up lk1", "ssh lk1", "up lk2", "down lk1",
                                  "down lk2", "down lk3", "lanhub-stop "])
                self.assertFalse((self.work / "spec12-profile").exists())
                self.assertEqual(list((self.work / "vms").iterdir()), [])
                self.trace.unlink()


class RunValidation(unittest.TestCase):
    def test_default_profile_rejects_opt_in_autoscaling(self):
        path = BENCH.parent / "compat/workflow-coverage.py"
        spec = importlib.util.spec_from_file_location("workflow_coverage", path)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        metadata = {
            "profile": "bundled",
            "versions": {"clientVersion": {"gitVersion": module.KUBERNETES},
                         "serverVersion": {"gitVersion": "v1.33.0+litek8s"}},
            "helm": module.HELM,
            "integrations": dict(module.BUNDLED_COMPONENTS),
            "default_provisioners": ["litek8s.dev/local-path"],
            "nodes": [{"name": name, "network": "builtin/builtin", "runtime": "crun://1"}
                      for name in ("lk1", "lk2", "lk3")],
        }
        module.validate_profile(metadata)
        metadata["integrations"]["hpaController"] = "builtin"
        with self.assertRaisesRegex(ValueError, "bundled hpaController must be disabled"):
            module.validate_profile(metadata)

    def test_api_comparison_rejects_empty_or_invalid_samples(self):
        scenarios = ("create", "get", "list_all", "list_selector", "list_table",
                     "patch", "rollout_under_load", "schedule", "watch_latency")
        outcome = dict.fromkeys(("ops_per_sec", "p50_ms", "p90_ms", "p99_ms", "p999_ms", "max_ms"), 1.0)
        outcome.update(count=10, errors=0, total_ms=4.0)
        with tempfile.TemporaryDirectory() as scratch:
            raw = Path(scratch) / "base-1.json"
            command = [sys.executable, str(BENCH / "perf-report.py"), "--validate", str(raw)]
            for field, update in (
                (None, lambda get: None),
                ("count", lambda get: get.pop("count")),
                ("count", lambda get: get.update(count=0, ops_per_sec=0, p99_ms=0)),
                ("errors", lambda get: get.pop("errors")),
                ("errors", lambda get: get.update(errors=2)),
                ("max_ms", lambda get: get.pop("max_ms")),
            ):
                with self.subTest(field=field):
                    result = {scenario: dict(outcome) for scenario in scenarios}
                    update(result["get"])
                    raw.write_text(json.dumps(result))
                    process = subprocess.run(command, capture_output=True, text=True, timeout=10)
                    if field is None:
                        self.assertEqual(process.returncode, 0, process.stderr)
                    else:
                        self.assertNotEqual(process.returncode, 0)
                        self.assertIn(f"get.{field}", process.stderr)


if __name__ == "__main__":
    unittest.main()
