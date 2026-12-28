import copy
import json
import tempfile
import unittest
from pathlib import Path

from cost import parse_pids, sample, summary
from live import check_pod, runner_permissions
from render import render


class Evidence(unittest.TestCase):
    def test_median_of_sums_and_pid_ownership(self):
        with self.assertRaises(ValueError):
            parse_pids("trusted-http", ["coordinator=1", "runner=2", "connector=3"])
        with self.assertRaises(ValueError):
            parse_pids("trusted-http", ["coordinator=1", "runner=2", "connector=3", "gateway=3"])
        rows = [{"elapsed": n, "roles": {
            "a": {"startTicks": 10, "cpuTicks": n, "pssKiB": a},
            "b": {"startTicks": 11, "cpuTicks": n * 2, "pssKiB": b},
        }} for n, (a, b) in enumerate([(1, 7), (7, 1), (1, 1)])]
        result = summary(rows, 100)
        self.assertEqual(result["medianPssKiB"], 8)
        self.assertEqual(result["corePercent"], 3)
        rows[1]["roles"]["b"]["startTicks"] = 12
        with self.assertRaises(ValueError):
            summary(rows, 100)

    def test_read_proc_with_complex_name(self):
        with tempfile.TemporaryDirectory() as root:
            directory = Path(root) / "44"
            directory.mkdir()
            (directory / "stat").write_text("44 (a ) sample) S " + " ".join(map(str, range(4, 23))))
            (directory / "smaps_rollup").write_text("Rss: 300 kB\nPss: 120 kB\n")
            self.assertEqual(sample(Path(root), 44), {"pssKiB": 120, "startTicks": 22, "cpuTicks": 29})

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
