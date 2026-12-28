import copy
import json
import tempfile
import unittest
from pathlib import Path

from cost import host, parse_pids, sample, summary
from matrix import compare
from live import check_pod, runner_permissions
from render import render


class Evidence(unittest.TestCase):
    def test_median_of_sums_and_pid_ownership(self):
        with self.assertRaises(ValueError):
            parse_pids("trusted-http", ["coordinator=1", "runner=2", "connector=3"])
        with self.assertRaises(ValueError):
            parse_pids("trusted-http", ["coordinator=1", "runner=2", "connector=3", "gateway=3"])
        rows = [{"elapsed": n, "roles": {
            "a": {"startTicks": 10, "cpuTicks": n, "reapedChildTicks": 0, "pssKiB": a},
            "b": {"startTicks": 11, "cpuTicks": n * 2, "reapedChildTicks": n, "pssKiB": b},
        }} for n, (a, b) in enumerate([(1, 7), (7, 1), (1, 1)])]
        result = summary(rows, 100)
        self.assertEqual(result["medianPssKiB"], 8)
        self.assertEqual(result["corePercent"], 3)
        self.assertEqual(result["corePercentWithReapedChildren"], 4)
        rows[1]["roles"]["b"]["startTicks"] = 12
        with self.assertRaises(ValueError):
            summary(rows, 100)

    def test_combined_profile_counts_native_server_and_probes(self):
        pids = ["coordinator=2", "gateway=3", "inventory=4", "litek8s=5"]
        for i in range(len(pids)):
            with self.assertRaises(ValueError):
                parse_pids("trusted-http", pids[:i] + pids[i + 1:])
        roles = parse_pids("trusted-http", pids)
        rows = [{"elapsed": n, "roles": {
            name: {"startTicks": pid, "cpuTicks": n, "reapedChildTicks": n if name == "litek8s" else 0,
                   "pssKiB": pid} for name, pid in roles.items()}} for n in range(3)]
        summary_ = summary(rows, 100)
        self.assertEqual(summary_["extensionMedianPssKiB"], 5)
        self.assertEqual(summary_["withServerMedianPssKiB"], 10)
        self.assertEqual(summary_["withServerCorePercentWithReapedChildren"], 4)
        self.assertEqual(summary_["medianPssKiB"], 14)

    def test_read_proc_with_complex_name(self):
        with tempfile.TemporaryDirectory() as root:
            directory = Path(root) / "44"
            directory.mkdir()
            (directory / "stat").write_text("44 (a ) sample) S " + " ".join(map(str, range(4, 23))))
            (directory / "smaps_rollup").write_text("Rss: 300 kB\nPss: 120 kB\n")
            self.assertEqual(sample(Path(root), 44), {"pssKiB": 120, "startTicks": 22, "cpuTicks": 29, "reapedChildTicks": 33})

    def test_full_profile_keeps_verifier_inventory_and_gateway_cost_visible(self):
        roles = ["coordinator", "runner", "connector", "gateway", "verifier", "inventory", "bridge"]
        pids = [f"{role}={i}" for i, role in enumerate(roles, 1)]
        for i in range(len(roles)):
            with self.assertRaises(ValueError):
                parse_pids("trusted-http-adapter", pids[:i] + pids[i + 1:])
        with self.assertRaises(ValueError):
            parse_pids("trusted-http-adapter", pids, ["monitor=4"])
        mapping = parse_pids("trusted-http-adapter", pids, ["monitor=8"])
        rows = [{"elapsed": n, "roles": {
            k: {"startTicks": pid, "cpuTicks": n, "reapedChildTicks": n if k == "verifier" else 0,
                "pssKiB": pid} for k, pid in mapping.items()},
            "host": {"totalTicks": 10 + n * 4, "busyTicks": n, "usedKiB": 200 + n}} for n in range(3)]
        measured = summary(rows, 100)
        self.assertEqual(measured["medianPssKiB"], 36)
        self.assertEqual(measured["fourRoleMedianPssKiB"], 10)
        self.assertEqual(measured["extensionMedianPssKiB"], 22)
        self.assertEqual(measured["extensionCorePercentWithReapedChildren"], 7)
        self.assertEqual(measured["host"], {"medianUsedKiB": 201, "peakUsedKiB": 202, "busyPercent": 25})
        del rows[1]["roles"]["gateway"]
        with self.assertRaises(ValueError):
            summary(rows, 100)

    def test_host_counters_do_not_add_guest_ticks_twice(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "stat").write_text("cpu 12 1 2 5 5 1 1 1 2 1\n")
            (root / "meminfo").write_text("MemTotal: 1200 kB\nMemAvailable: 900 kB\n")
            self.assertEqual(host(root), {"totalTicks": 28, "busyTicks": 18, "usedKiB": 300})

    def test_matrix_requires_three_matched_trials_with_full_windows_and_workloads(self):
        rows = [{"elapsed": second} for second in range(301)]
        window = {"machine": "x86_64", "kernel": "fixture", "measurements": rows,
                  "summary": {"medianPssKiB": 16, "peakPssKiB": 17, "corePercentWithReapedChildren": 1}}
        timing = {"busyProposals": 1, "busyReads": 0, "seconds": 1}
        trial = {"startupToAuthenticatedReadSeconds": 0.1, "journalAndEnrollmentBytes": [10, 20],
                 "workloads": [{"tasks": n, "proposalAndRead": [timing] * n} for n in (1, 5, 20)],
                 "idle": window, "drained": window, "removed": {
                     "host": {"medianUsedKiB": 77, "busyPercent": 3}, "measurements": rows}}
        self.assertEqual(compare([trial] * 3)["busyResponsesPerTrial"], 26)
        variants = [dict(trial, drained=dict(window, machine="aarch64")),
                    dict(trial, removed=dict(trial["removed"], measurements=rows[:-1])),
                    dict(trial, workloads=trial["workloads"][:-1]),
                    dict(trial, workloads=[dict(trial["workloads"][0], proposalAndRead=[]),
                                          *trial["workloads"][1:]])]
        for invalid in [[trial, trial], *[[trial, trial, row] for row in variants]]:
            with self.assertRaises(RuntimeError):
                compare(invalid)

    def test_probe_detects_extra_mount_and_forbidden_grants(self):
        settings = Path(__file__).resolve().parents[2] / "deploy" / "site.example.json"
        items = render(json.loads(settings.read_text()), "management")["items"]
        deployment = next(item for item in items if item["kind"] == "Deployment")
        pod = copy.deepcopy(deployment["spec"]["template"])
        pod["status"] = {"phase": "Running", "conditions": [{"type": "Ready", "status": "True"}]}
        check_pod(pod, deployment)
        pod["spec"]["volumes"].append({"name": "unexpected"})
        with self.assertRaises(ValueError):
            check_pod(pod, deployment)
        grants = list(runner_permissions())
        self.assertIn(("watch", "pods", "actors-jobs", False), grants)
        self.assertIn(("get", "pods/log", "actors-jobs", False), grants)
        self.assertIn(("watch", "configmaps", "actors-jobs", False), grants)
        self.assertIn(("create", "pods/exec", "actors-jobs", False), grants)
        self.assertIn(("patch", "jobs.batch", "actors-jobs", True), grants)
        self.assertIn(("get", "secrets", "actors-system", False), grants)


if __name__ == "__main__":
    unittest.main()
