#!/usr/bin/env python3
"""Exercise baseline guards without launching a VM or compiling the benchmark."""

import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

BENCH = Path(__file__).resolve().parent
COMPAT = BENCH.parent / "compat"
UPSTREAM = BENCH / "node/spec12-upstream"
sys.path.insert(0, str(COMPAT))
HARNESSES = {"bundled": "spec12-cluster.sh", "reference": "spec12-upstream.sh"}


def load_runner():
    path = COMPAT / "workflow-coverage.py"
    spec = importlib.util.spec_from_file_location("workflow_coverage", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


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
            **{key: value for key, value in os.environ.items()
               if not key.startswith(("BENCH_HOST_", "SPEC12_"))},
            "PATH": f"{self.root}{os.pathsep}{os.environ['PATH']}",
            "BENCH_WORK": str(self.work),
            "LITEK8S_BIN": sys.executable,
            "KUBECONFIG": str(self.kubeconfig),
            "VM_TRACE": str(self.trace),
        }
        for name in (*HARNESSES.values(), "spec12-vm-state.sh", "bundled-vm-defaults.sh", "stage-shim.sh"):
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

    def test_litek8s_teardown_uses_the_saved_backend_profile(self):
        marker = self.work / "spec12-profile"
        marker.write_text("delegated\n")
        stub = self.root / "vm.sh"
        stub.write_text('#!/usr/bin/env bash\nprintf "%s\\n" "$*" >> "$VM_TRACE"\n')
        self.assertEqual(self.call("reference", "down").returncode, 0)
        self.assertTrue(marker.exists())
        self.assertEqual(self.call("bundled", "down").returncode, 0)
        self.assertFalse(marker.exists())
        self.assertEqual(self.trace.read_text().splitlines(),
                         ["down lk1", "down lk2", "down lk3", "lanhub-stop"])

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

    def test_versioned_reference_uses_separate_ownership(self):
        marker = self.work / "spec12-profile"
        marker.write_text("reference-v1.37.3")
        self.assertEqual(self.call("reference", "down").returncode, 0)
        self.env["SPEC12_UPSTREAM_PROFILE"] = "v1.37.3"
        marker.write_text("reference")
        self.assertEqual(self.call("reference", "down").returncode, 0)
        self.assertNotEqual(self.call("reference", "up").returncode, 0)
        self.assertEqual(marker.read_text(), "reference")
        self.assertFalse(self.trace.exists())

    def mock_reference_downloads(self):
        # A runnable stand-in for kubectl that also serves as the checksum input
        # for the other downloads. The VM stub stops setup before any guest work.
        payload = b"#!/usr/bin/env bash\ntest \"$1\" = kustomize\n"
        (self.root / "payload").write_bytes(payload)
        fixtures = self.root / "node/spec12-upstream"
        shutil.copytree(UPSTREAM, fixtures)
        lock = fixtures / "v1.37.3/downloads.tsv"
        entries = [line.split() for line in lock.read_text().splitlines() if not line.startswith("#")]
        checksum = hashlib.sha256(payload).hexdigest()
        lock.write_text("".join(f"{target}\t{path}\t{checksum}\t{url}\n"
                                for target, path, _, url in entries))
        self.env.update(SPEC12_UPSTREAM_PROFILE="v1.37.3", FETCH_TRACE=str(self.root / "fetched"))
        for name, script in (
            ("curl", '''while [[ "$1" != -o ]]; do url=$1; shift; done
printf '%s\\n' "$url" >> "$FETCH_TRACE"
cp "$(dirname "$0")/payload" "$2"
if [[ "$url" == "${CORRUPT_URL:-}" ]]; then echo corrupt >> "$2"; fi'''),
            ("uname", '''case "$1" in
    -s) echo "$FIXTURE_HOST_OS" ;;
    -m) echo "$FIXTURE_HOST_ARCH" ;;
esac'''),
            ("vm.sh", '''printf '%s\\n' "$*" >> "$VM_TRACE"
case "$1" in
    up|down|lanhub-stop) exit 0 ;;
    *) exit 91 ;;
esac'''),
        ):
            path = self.root / name
            path.write_text(f"#!/usr/bin/env bash\n{script}\n")
            path.chmod(0o755)
        return entries

    def test_versioned_reference_selects_guest_and_host_artifacts_independently(self):
        entries = self.mock_reference_downloads()
        for guest, host_os, host_arch, client in (
            ("amd64", "Darwin", "arm64", "darwin-arm64"),
            ("arm64", "Linux", "aarch64", "linux-arm64"),
        ):
            with self.subTest(guest=guest, client=client):
                self.env.update(BENCH_VM_ARCH=guest, FIXTURE_HOST_OS=host_os, FIXTURE_HOST_ARCH=host_arch,
                                SPEC12_VM_MEM="4096", SPEC12_VM_CPUS="4")
                result = self.call("reference", "up")
                self.assertNotEqual(result.returncode, 0, result.stderr)
                fetched = Path(self.env["FETCH_TRACE"])
                self.assertEqual(fetched.read_text().splitlines(), [
                    url for target, _, _, url in entries if target in ("all", f"client-{client}", f"node-{guest}")
                ])
                self.assertEqual([line for line in self.trace.read_text().splitlines() if line.startswith("up ")], [
                    f"up lk{i} {2900 + i} 4096 4 192.168.77.{10 + i}" for i in (1, 2, 3)
                ])
                self.assertFalse((self.work / "spec12-profile").exists())
                self.trace.unlink()
                fetched.unlink()

    def test_versioned_reference_rejects_bad_checksum_before_vm_boot(self):
        entries = self.mock_reference_downloads()
        self.env.update(BENCH_VM_ARCH="arm64", FIXTURE_HOST_OS="Darwin", FIXTURE_HOST_ARCH="arm64",
                        CORRUPT_URL=entries[0][3])
        result = self.call("reference", "up")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("calico.yaml: FAILED", result.stderr)
        self.assertNotIn("up ", self.trace.read_text())
        self.assertFalse((self.work / "spec12-profile").exists())

    def test_default_reference_keeps_spec12_manifests_and_vm_shape(self):
        self.mock_reference_downloads()
        del self.env["SPEC12_UPSTREAM_PROFILE"]
        self.env.update(SPEC12_VM_MEM="8192", SPEC12_VM_CPUS="8")
        checksum = self.root / "shasum"
        checksum.write_text("#!/usr/bin/env bash\ncat >/dev/null\n")
        checksum.chmod(0o755)
        result = self.call("reference", "up")
        self.assertNotEqual(result.returncode, 0, result.stderr)
        fetched = Path(self.env["FETCH_TRACE"]).read_text().splitlines()
        self.assertEqual([url.split("/")[-2:] for url in fetched], [
            ["manifests", "calico-vxlan.yaml"], ["v0.8.1", "components.yaml"],
            ["deploy", "local-path-storage.yaml"],
        ])
        self.assertIn("/v3.30.7/", fetched[0])
        self.assertIn("/v0.0.32/", fetched[2])
        self.assertEqual([line for line in self.trace.read_text().splitlines() if line.startswith("up ")], [
            "up lk1 2901 4096 2 192.168.77.11", "up lk2 2902 3072 2 192.168.77.12",
            "up lk3 2903 3072 2 192.168.77.13",
        ])

    def test_restart_checks_api_identity_in_the_selected_config(self):
        (self.work / "spec12-cluster.uid").write_text("provisioned")
        (self.work / "spec12-upstream").mkdir()
        self.kubeconfig.write_text("unselected")
        snapshot = self.root / "pinned-config"
        self.env["KUBECONFIG"] = str(snapshot)
        for profile in HARNESSES:
            (self.work / "spec12-profile").write_text(profile)
            for action in (("agent", "lk2"), ("server",)):
                with self.subTest(profile=profile, action=action):
                    snapshot.write_text("different")
                    self.assertNotEqual(self.call(profile, *action).returncode, 0)
                    self.assertFalse(self.trace.exists())
                    snapshot.write_text("provisioned")
                    self.assertEqual(self.call(profile, *action).returncode, 91)
                    self.trace.unlink()

    def test_down_recovers_from_stale_or_missing_tunnel(self):
        (self.root / "vm.sh").write_text("#!/usr/bin/env bash\nexit 0\n")
        ssh = self.root / "ssh"
        ssh.write_text("#!/usr/bin/env bash\nexit 255\n")
        ssh.chmod(0o755)
        for profile in HARNESSES:
            work_state = self.work
            if profile == "reference":
                work_state = self.work / "spec12-upstream"
            for socket_state in ("missing", "stale", "listening"):
                with self.subTest(profile=profile, socket_state=socket_state):
                    directory = Path(subprocess.check_output(
                        ["mktemp", "-d", "/tmp/spec12-ssh.XXXXXX"], text=True).strip())
                    self.addCleanup(shutil.rmtree, directory, ignore_errors=True)
                    marker = self.work / "spec12-profile"
                    marker.write_text(profile)
                    work_state.mkdir(exist_ok=True)
                    state_name = "spec12-tunnel-dir" if profile == "bundled" else "tunnel-dir"
                    (work_state / state_name).write_text(str(directory))
                    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                        if socket_state == "missing":
                            directory.rmdir()
                        else:
                            listener.bind(str(directory / "tunnel.sock"))
                        if socket_state == "listening":
                            listener.listen()
                            self.assertNotEqual(self.call(profile, "down").returncode, 0)
                            self.assertTrue(marker.is_file())
                            self.assertTrue((directory / "tunnel.sock").is_socket())
                    self.assertEqual(self.call(profile, "down").returncode, 0)
                    self.assertFalse(marker.exists())
                    self.assertFalse(directory.exists())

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
    def test_bundled_profiles_require_their_own_autoscaling_mode(self):
        module = load_runner()
        metadata = {
            "profile": "bundled",
            "versions": {"clientVersion": {"gitVersion": module.KUBERNETES},
                         "serverVersion": {"gitVersion": "v1.33.0+litek8s"}},
            "helm": module.HELM,
            "integrations": dict(module.BUNDLED_COMPONENTS, hpaController="disabled"),
            "default_provisioners": ["litek8s.dev/local-path"],
            "nodes": [{"name": name, "network": "builtin/builtin", "runtime": "crun://1"}
                      for name in ("lk1", "lk2", "lk3")],
        }
        module.validate_profile(metadata)
        metadata["integrations"]["hpaController"] = "builtin"
        with self.assertRaisesRegex(ValueError, "bundled hpaController must be disabled"):
            module.validate_profile(metadata)
        metadata["profile"] = "bundled-hpa"
        module.validate_profile(metadata)
        workflows = module.catalog()
        misses = {"workflow_topology", "workflow_affinity"}
        results = "\n".join(
            json.dumps(dict(id=case, status="fail" if case in misses else "pass"))
            for case in sorted({case for workflow in workflows for case in workflow["cases"]})
        )
        report, passed = module.score(results, metadata["profile"], workflows)
        self.assertIn("**93/100 (93%)**", report)
        self.assertTrue(passed)
        metadata["integrations"]["hpaController"] = "disabled"
        with self.assertRaisesRegex(ValueError, "bundled-hpa hpaController must be builtin"):
            module.validate_profile(metadata)

    def test_reference_rejects_identical_but_unpinned_commits(self):
        module = load_runner()
        metadata = {
            "profile": "reference", "helm": module.HELM,
            "versions": {kind: {"gitVersion": module.KUBERNETES, "gitCommit": module.KUBERNETES_COMMIT}
                         for kind in ("clientVersion", "serverVersion")},
            "nodes": [{"name": name, "kubelet": module.KUBERNETES} for name in ("lk1", "lk2", "lk3")],
        }
        module.validate_profile(metadata)
        for version in metadata["versions"].values():
            version["gitCommit"] = "a" * 40
        with self.assertRaisesRegex(ValueError, "must use Kubernetes commit"):
            module.validate_profile(metadata)

    def test_workflow_execution_uses_private_snapshot_after_original_changes(self):
        module = load_runner()
        with tempfile.TemporaryDirectory() as scratch:
            directory = Path(scratch)
            args = module.argparse.Namespace(
                kubeconfig=directory / "source", restart_hook=BENCH / HARNESSES["bundled"],
                output=directory / "results",
            )
            args.kubeconfig.write_text("qualified")
            snapshots = []

            def run_snapshot(*passed):
                env = passed[-1]
                pinned = Path(env["KUBECONFIG"])
                snapshots.append(pinned)
                self.assertNotEqual(pinned, args.kubeconfig)
                self.assertEqual(stat.S_IMODE(pinned.stat().st_mode), 0o600)
                args.kubeconfig.write_text("changed")
                self.assertEqual(pinned.read_text(), "qualified")
                self.assertNotIn("HELM_KUBECONTEXT", env)
                return True

            with patch.dict(os.environ, {"HELM_KUBECONTEXT": "different"}), \
                    patch.object(module, "command", return_value="qualified") as view, \
                    patch.object(module, "run_pinned", side_effect=run_snapshot):
                self.assertTrue(module.run(args, []))
                self.assertEqual(view.call_args.args[0], [
                    "kubectl", "--kubeconfig", str(args.kubeconfig.resolve()),
                    "config", "view", "--minify", "--raw", "--flatten", "-o", "json",
                ])
            self.assertFalse(snapshots[0].exists())

    def test_web_endpoints_require_ready_matched_addresses(self):
        script = BENCH.parent / "compat/cases/L3-network.sh"
        addresses = ["10.0.0.1", "10.0.0.2"]
        pods = {"items": [
            {"metadata": {}, "status": {"podIP": ip, "conditions": [{"type": "Ready", "status": "True"}]}}
            for ip in addresses
        ]}
        first, second = [([address], {"ready": True}) for address in addresses]
        for groups, expected in (
            ([[first, second]], 0),
            ([[first, second], [first]], 0),
            ([[([addresses[0]], {}), ([addresses[1]], {"ready": None})]], 0),
            ([[(addresses, {"ready": True})]], 1),
            ([[first], [first]], 1),
            ([[first, second], [(["10.0.0.3"], {})]], 1),
            ([[first, ([addresses[1]], {"ready": False})]], 1),
        ):
            with self.subTest(groups=groups):
                slices = {"items": [{"endpoints": [
                    {"addresses": endpoint_addresses, "conditions": conditions}
                    for endpoint_addresses, conditions in records
                ]} for records in groups]}
                process = subprocess.run(
                    ["bash", "-ec", """
case_def() { :; }
k() {
    if [[ "$5" == pods ]]; then echo "$PODS"; else echo "$SLICES"; fi
}
source "$1"
NS=compat-svc-endpoints web_endpoints_match
""", "test", str(script)], timeout=10, capture_output=True, text=True,
                    env={**os.environ, "PODS": json.dumps(pods), "SLICES": json.dumps(slices)},
                )
                self.assertEqual(process.returncode, expected, process.stderr)

    def test_sigterm_stops_the_corpus_and_removes_its_snapshot(self):
        self.check_cancellation("case")

    def test_sigterm_preserves_an_inflight_peer_namespace_delete(self):
        self.check_cancellation("deleting")

    def check_cancellation(self, phase):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            for name in ("workflow-coverage.py", "process_group.py", "run.sh", "run-case.py", "lib.sh"):
                shutil.copy2(COMPAT / name, root / name)
            (root / "workflows.json").write_text(json.dumps([
                {"id": "cancel", "name": "cancel", "cases": ["cancel"], "weight": 100, "required": True}
            ]))
            (root / "cases").mkdir()
            (root / "cases/L2-cancel.sh").write_text("""case_def cancel L2 60 cancel
t_cancel() {
    kubectl create namespace compat-cancel
    use_case_peer_namespace compat-cancel-peer
    if [[ "$CANCEL_DURING" == deleting ]]; then return 0; fi
    python3 "$COMPAT_DIR/case-child.py" &
    wait
}
""")
            (root / "case-child.py").write_text("""import json
import os
from pathlib import Path
import signal
import time

signal.signal(signal.SIGTERM, signal.SIG_IGN)
root = Path(__file__).parent
started = root / "started"
pending = started.with_suffix(".tmp")
pending.write_text(json.dumps([os.getpid(), os.getpgid(0), os.environ["KUBECONFIG"]]))
pending.replace(started)
while True:
    time.sleep(1)
""")
            module = load_runner()
            versions = {
                kind: {"gitVersion": module.KUBERNETES, "gitCommit": module.KUBERNETES_COMMIT}
                for kind in ("clientVersion", "serverVersion")
            }
            nodes = {"items": [
                {"metadata": {"name": f"lk{i}"}, "spec": {},
                 "status": {"nodeInfo": {"containerRuntimeVersion": "containerd://2.2.1",
                                         "kubeletVersion": module.KUBERNETES, "operatingSystem": "linux"},
                            "conditions": [{"type": "Ready", "status": "True"}]}}
                for i in range(1, 4)
            ]}
            for name, script in (
                ("kubectl", f'''case "$*" in
    *"version -o json") echo '{json.dumps(versions)}' ;;
    *"get nodes -o json") echo '{json.dumps(nodes)}' ;;
    "create namespace compat-cancel") touch "$(dirname "$0")/active-namespace" ;;
    "create namespace compat-cancel-peer") touch "$(dirname "$0")/peer-namespace" ;;
    *"delete namespace compat-cancel compat-cancel-peer "*)
        directory=$(dirname "$0")
        test -f "$KUBECONFIG" && rm "$directory/active-namespace" || exit 1
        if [[ "$CANCEL_DURING" == deleting ]]; then
            printf '%s\n' "$KUBECONFIG" > "$directory/deleting.tmp"
            mv "$directory/deleting.tmp" "$directory/deleting"
            sleep 0.75
        fi
        test -f "$KUBECONFIG" && rm "$directory/peer-namespace" &&
            printf '%s\n' "$KUBECONFIG" > "$directory/deleted-with"
        ;;
    *) echo fixture ;;
esac'''),
                ("helm", f"echo {module.HELM}"),
                ("git", "echo test-commit"),
            ):
                helper = root / name
                helper.write_text(f"#!/usr/bin/env bash\n{script}\n")
                helper.chmod(0o755)
            source = root / "source"
            source.write_text("fixture")
            process = subprocess.Popen(
                [sys.executable, str(root / "workflow-coverage.py"), "run",
                 "--profile", "reference", "--kubeconfig", str(source),
                 "--restart-hook", str(root / "git"), "--output", str(root / "result")],
                env={**os.environ, "PATH": f"{root}{os.pathsep}{os.environ['PATH']}",
                     "TMPDIR": str(root), "CANCEL_DURING": phase},
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
            )
            started = root / ("started" if phase == "case" else "deleting")
            try:
                deadline = time.monotonic() + 5
                while not started.exists() and process.poll() is None and time.monotonic() < deadline:
                    time.sleep(0.05)
                self.assertTrue(started.exists(), f"the scorer did not reach {phase}")
                children = ()
                if phase == "case":
                    pid, pgid, config = json.loads(started.read_text())
                    children = (pid, pgid)
                else:
                    config = started.read_text().strip()
                self.assertTrue(Path(config).is_file())
                process.terminate()
                _, stderr = process.communicate(timeout=6)
                self.assertEqual(process.returncode, 143, stderr)
                self.assertFalse((root / "active-namespace").exists())
                self.assertFalse((root / "peer-namespace").exists())
                self.assertEqual((root / "deleted-with").read_text().strip(), config)
                self.assertFalse(Path(config).exists())
                for child in children:
                    state = subprocess.run(["ps", "-o", "stat=", "-p", str(child)],
                                           capture_output=True, text=True, timeout=2).stdout.strip()
                    self.assertTrue(not state or state.startswith("Z"), f"{child} still active: {state}")
                self.assertFalse((root / "result/coverage.md").exists())
            finally:
                if process.poll() is None:
                    process.terminate()
                    process.communicate(timeout=6)

    def test_case_reports_pass_failure_and_timeout(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            shutil.copy2(COMPAT / "lib.sh", root / "lib.sh")
            (root / "cases").mkdir()
            (root / "cases/L2-fixture.sh").write_text("""t_pass() { true; }
t_fail() { false; }
t_timeout() { sleep 10; }
""")
            for status in ("pass", "fail", "timeout"):
                with self.subTest(status=status):
                    result = subprocess.check_output(
                        [sys.executable, str(COMPAT / "run-case.py"), "L2", status, "1",
                         str(root / f"{status}.log")],
                        env={**os.environ, "COMPAT_DIR": str(root)}, timeout=5, text=True,
                    )
                    self.assertEqual(result.strip(), status)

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
