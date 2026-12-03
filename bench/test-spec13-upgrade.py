#!/usr/bin/env python3
"""Check the upgrade assertions and startup rollback with offline fixtures."""

from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

BENCH = Path(__file__).resolve().parent
SCRIPT = BENCH / "spec13-upgrade.sh"


class UpgradeFixtures(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def write_json(self, name, value):
        file = self.root / name
        file.write_text(json.dumps(value))
        return file

    def call(self, command, *args):
        return subprocess.run(
            ["bash", "-c", f'source "$1"; shift; {command}', "test", str(SCRIPT),
             *map(str, args)], text=True, capture_output=True, timeout=10,
        )

    def test_shipping_metadata_requires_exact_version(self):
        version = self.write_json("version.json", {
            "major": "1", "minor": "37", "gitVersion": "v1.37.3+litek8s",
        })
        self.assertEqual(self.call('version_profile "$shipping_version" 37 "$1"', version).returncode, 0)
        for patch in ("v1.37.2+litek8s", "v1.37.3", "v1.37.3+litek8s.dev"):
            with self.subTest(patch=patch):
                version = self.write_json("version.json", {"major": "1", "minor": "37", "gitVersion": patch})
                self.assertNotEqual(self.call('version_profile "$shipping_version" 37 "$1"', version).returncode, 0)

        nodes = {"items": [
            {"metadata": {"name": name}, "status": {
                "nodeInfo": {"kubeletVersion": "v1.37.3+litek8s", "containerRuntimeVersion": "crun://1",
                             "operatingSystem": "linux", "architecture": "amd64"},
                "conditions": [{"type": "Ready", "status": "True"}],
            }} for name in ("lk1", "lk2", "lk3")
        ]}
        command = 'node_profile "$shipping_version" amd64 "$1"'
        self.assertEqual(self.call(command, self.write_json("nodes.json", nodes)).returncode, 0)
        nodes["items"][1]["status"]["nodeInfo"]["kubeletVersion"] = "v1.33.0+litek8s"
        self.assertNotEqual(self.call(command, self.write_json("nodes.json", nodes)).returncode, 0)

    def test_legacy_pod_requires_missing_generation_and_resize_fields(self):
        pod = {"status": {"conditions": [{"type": "Ready"}], "containerStatuses": [{"name": "app"}]}}
        file = self.write_json("pod.json", pod)
        self.assertEqual(self.call('legacy_pod "$1"', file).returncode, 0)
        for status in (
            {"observedGeneration": 1}, {"resize": None},
            {"conditions": [{"type": "PodResizePending"}]},
            {"conditions": [{"type": "Ready", "observedGeneration": 1}]},
            {"containerStatuses": [{"name": "app", "allocatedResources": {}}]},
        ):
            with self.subTest(status=status):
                file = self.write_json("pod.json", {"status": {**pod["status"], **status}})
                self.assertNotEqual(self.call('legacy_pod "$1"', file).returncode, 0)

    def test_pod_identity_detects_lost_container_and_restart(self):
        pod = {"metadata": {"uid": "pod1"}, "spec": {"nodeName": "lk2"}, "status": {
            "phase": "Running", "conditions": [{"type": "Ready", "status": "True"}],
            "containerStatuses": [{"name": "app", "ready": True, "containerID": "crun://first",
                                   "restartCount": 0, "state": {"running": {"startedAt": "2026-01-01T00:00:00Z"}}}],
        }}
        command = 'pod_identity "$1"'
        baseline = self.call(command, self.write_json("pod.json", pod))
        self.assertEqual(baseline.returncode, 0, baseline.stderr)
        changed = deepcopy(pod)
        changed["status"]["containerStatuses"][0]["containerID"] = "crun://second"
        identity = self.call(command, self.write_json("pod.json", changed))
        self.assertEqual(identity.returncode, 0, identity.stderr)
        self.assertNotEqual(baseline.stdout, identity.stdout)
        changed["status"]["containerStatuses"][0]["restartCount"] = 1
        self.assertNotEqual(self.call(command, self.write_json("pod.json", changed)).returncode, 0)

    def test_volume_identity_checks_claim_ref_and_exposes_backing_changes(self):
        claim = self.write_json("pvc.json", {
            "metadata": {"uid": "claim", "namespace": "spec13-upgrade", "name": "data"},
            "status": {"phase": "Bound"}, "spec": {"storageClassName": "local-path", "volumeName": "local"},
        })
        volume = {
            "metadata": {"uid": "volume", "name": "local", "annotations": {
                "pv.kubernetes.io/provisioned-by": "litek8s.dev/local-path",
            }}, "status": {"phase": "Bound"}, "spec": {
                "storageClassName": "local-path", "local": {"path": "/data/local"},
                "claimRef": {"uid": "claim", "namespace": "spec13-upgrade", "name": "data"},
            },
        }
        command = 'volume_identity "$1" "$2"'
        baseline = self.call(command, claim, self.write_json("pv.json", volume))
        self.assertEqual(baseline.returncode, 0, baseline.stderr)
        volume["spec"]["local"]["path"] = "/data/replaced"
        moved = self.call(command, claim, self.write_json("pv.json", volume))
        self.assertEqual(moved.returncode, 0, moved.stderr)
        self.assertNotEqual(baseline.stdout, moved.stdout)
        volume["spec"]["claimRef"]["uid"] = "another-claim"
        self.assertNotEqual(self.call(command, claim, self.write_json("pv.json", volume)).returncode, 0)

    def test_crd_negative_control_requires_a_schema_rejection(self):
        command = ('output=$2; status=$3; k() { cat >/dev/null; printf "%s\\n" "$output"; return "$status"; }; '
                   'require_crd_validation "$1"')
        for status, error, expected in (
            (1, "Error from server (Invalid): spec.replicas: above maximum", 0),
            (1, 'The UpgradeRecord "invalid" is invalid: spec.replicas: above maximum', 0),
            (1, "Error from server (Invalid): spec.message: required value", 1),
            (1, "Error from server (Forbidden): spec.replicas: access denied", 1),
            (0, "", 1),
        ):
            with self.subTest(error=error):
                self.assertEqual(self.call(command, self.root, error, status).returncode, expected)

    def test_process_checks_installed_and_live_digests(self):
        command = ('expected=$2; installed_fixture=$3; running_fixture=$4; '
                   'r() { printf "123\\n%s installed\\n%s running\\n" "$installed_fixture" "$running_fixture"; }; '
                   'inspect_node lk2 "$expected" "$1"')
        for installed, running, expected in (("a", "a", 0), ("a", "b", 1), ("b", "a", 1)):
            with self.subTest(installed=installed, running=running):
                self.assertEqual(self.call(command, self.root, "a", installed, running).returncode, expected)

    def mock_command(self, name, script):
        path = self.root / name
        path.write_text(f"#!/usr/bin/env bash\nset -euo pipefail\n{script}\n")
        path.chmod(0o755)
        return path

    def test_ownership_checks_vm_disk_and_api_uid(self):
        (self.root / "spec12-profile").write_text("bundled\n")
        (self.root / "spec12-cluster.uid").write_text("expected-uid\n")
        config = self.root / "spec12.kubeconfig"
        config.write_text("expected-uid")
        for index in (1, 2, 3):
            node = self.root / "vms" / f"lk{index}"
            node.mkdir(parents=True)
            (node / "qemu.pid").write_text(f"10{index}\n")
            (node / "port").write_text(f"345{index}\n")
            (node / "disk.qcow2").touch()
        self.mock_command("ps", '''
node="$BENCH_WORK/vms/lk${3#10}"
printf 'qemu-system-x86_64 -pidfile %s/qemu.pid -drive file=%s/disk.qcow2\\n' "$node" "$node"
''')
        self.mock_command("kubectl", '[[ "$1" == --kubeconfig ]]; cat "$2"')
        command = ('export PATH="$1:$PATH" BENCH_WORK="$1" KUBECONFIG="$1/spec12.kubeconfig"; '
                   'work=$1; SPEC12_SSH_BASE=3450; timeout_bin=$(command -v timeout || command -v gtimeout); owned_cluster')
        owned = self.call(command, self.root)
        self.assertEqual(owned.returncode, 0, owned.stderr)
        config.write_text("other-uid")
        self.assertNotEqual(self.call(command, self.root).returncode, 0)
        config.write_text("expected-uid")
        (self.root / "vms/lk2/qemu.pid").write_text("103\n")
        self.assertNotEqual(self.call(command, self.root).returncode, 0)

    def test_sha_preflight_and_owned_startup_rollback(self):
        for name in (SCRIPT.name, "spec12-vm-state.sh"):
            shutil.copy2(BENCH / name, self.root / name)
        trace = self.root / "fixture-trace"
        self.mock_command("kubectl", '''
[[ "$*" == "version --client -o json" ]]
printf '%s\\n' '{"clientVersion":{"gitVersion":"v1.33.13"}}'
''')
        self.mock_command("spec12-cluster.sh", '''
printf '%s %s\\n' "$1" "$BENCH_WORK" >> "$FIXTURE_TRACE"
case "$1" in
    up)
        [[ "$KUBECONFIG" == "$BENCH_WORK/spec12.kubeconfig" ]]
        printf 'bundled\\n' > "$BENCH_WORK/spec12-profile"
        mkdir -p "$BENCH_WORK/vms/lk1"
        exit 91
        ;;
    down)
        rmdir "$BENCH_WORK/vms/lk1"
        rm "$BENCH_WORK/spec12-profile"
        ;;
esac
''')
        outside = self.root / "user-cluster"
        outside.mkdir()
        config = outside / "config"
        config.write_text("unrelated")
        env = {
            **{key: val for key, val in os.environ.items() if not key.startswith(("BENCH_", "SPEC12_"))},
            "PATH": f"{self.root}{os.pathsep}{os.environ['PATH']}", "FIXTURE_TRACE": str(trace),
            "BENCH_WORK": str(outside), "KUBECONFIG": str(config),
        }
        starting = self.mock_command("old", "exit 1")
        candidate = self.mock_command("new", "exit 2")
        old_hash, new_hash = (hashlib.sha256(path.read_bytes()).hexdigest() for path in (starting, candidate))
        out = self.root / "results"

        def invoke(candidate_hash=new_hash, **extra_env):
            return subprocess.run(
                [str(self.root / SCRIPT.name), str(starting), old_hash, str(candidate), candidate_hash, "f" * 40, str(out)],
                env={**env, **extra_env}, capture_output=True, text=True, timeout=15,
            )

        for result, message in (
            (invoke(old_hash), "distinct lowercase SHA-256"),
            (invoke("0" * 64), "candidate binary SHA-256"),
            (invoke(BENCH_HOST_lk2="someone@elsewhere"), "external VM attachment"),
        ):
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(message, result.stderr)
        self.assertFalse(trace.exists())
        self.assertFalse(out.exists())

        result = invoke()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("baseline cluster startup failed", result.stderr)
        up, down = trace.read_text().splitlines()
        scratch = up.split()[1]
        self.assertEqual(down, f"down {scratch}")
        self.assertFalse(Path(scratch).exists())
        self.assertEqual(config.read_text(), "unrelated")
        self.assertEqual((out / "result.txt").read_text(), "phase=startup\ncheck_exit=1\nteardown_exit=0\n")


if __name__ == "__main__":
    unittest.main()
