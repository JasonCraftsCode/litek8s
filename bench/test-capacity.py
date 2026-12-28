"""Offline tests for the Spec 16a release gate."""
from contextlib import redirect_stdout
from io import StringIO
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import capacity as cap


def fixture(phase, pods, nodes):
    point = {"pid": 1, "core_kib": 18*1024, "all_kib": 20*1024, "processes": 1,
             "cgroup_bytes": 24*2**20, "available_kib": 100*1024, "mesh_tx_bytes": 0, "archive_bytes": 0}
    group = [dict(point, time=i, cpu_us=i*5000) for i in range(63 if phase == "idle" else 23)]
    before = dict.fromkeys(cap.METRICS, 0)
    for key in cap.METRICS[3:]:
        before[key[:-5]+"sum"] = 0
    roles = ["single"] if len(nodes) == 1 else ["leader", "follower", "follower"]+["worker"]*(len(nodes)-3)
    return {"nodes": dict.fromkeys(nodes, group), "roles": dict(zip(nodes, roles)),
            "ready_ms": [120]*pods, "traffic": {"latencies_ms": [2]*100, "failures": [], "writes": 32,
            "before": before, "after": {k: 1 for k in before}}}


class Capacity(unittest.TestCase):
    def test_matching_monitor_and_separate_release_directories(self):
        with tempfile.TemporaryDirectory() as folder:
            binary = Path(folder)/"litek8s"
            old = binary.with_name("old")
            self.assertIsNone(cap.monitor(old))
            shim = binary.with_name("litek8s-shim")
            shim.write_bytes(b"standalone")
            shim.chmod(0o600)
            with self.assertRaisesRegex(ValueError, "invalid standalone"):
                cap.monitor(binary)
            shim.chmod(0o700)
            self.assertEqual(cap.monitor(binary), cap.sha256(shim))
            with self.assertRaisesRegex(ValueError, "separate directory"):
                cap.check_pairs(old, binary)

    def test_includes_monitor_cpu_and_rejects_partial_or_reset_counters(self):
        row = fixture("churn", 1, ["cap0"])
        samples = row["nodes"]["cap0"]
        for s in samples:
            s["monitor_cpu_us"] = s["time"]*5000
        self.assertEqual(cap.summarize(row, "churn", 1, True)["cpu_pct"], 1)
        samples[3]["monitor_cpu_us"] = 0
        with self.assertRaisesRegex(ValueError, "counter reset"):
            cap.summarize(row, "churn", 1, True)
        del samples[3]["monitor_cpu_us"]
        with self.assertRaisesRegex(ValueError, "incomplete monitor"):
            cap.summarize(row, "churn", 1, True)

    def test_nearest_rank_and_growth(self):
        self.assertEqual(cap.percentile(list(range(1, 101)), .99), 99)
        self.assertFalse(cap.scaling([2, 4, 8])["superlinear"])
        self.assertFalse(cap.scaling([2, 7, 8])["superlinear"])
        self.assertEqual(cap.scaling([1, 4, 16]), {"marginal": [3, 6], "superlinear": True})
        with self.assertRaises(ValueError):
            cap.percentile([float("nan")], .95)

    def test_accounting(self):
        row = fixture("churn", 1, ["cap0", "cap1"])
        result = cap.summarize(row, "churn", 1, True)
        self.assertEqual(result["core_mib"], 18)
        self.assertEqual(result["all_mib"], 40)
        self.assertEqual(result["peak_cpu_pct"], .5)
        self.assertEqual(result["cpu_pct"], 1)
        self.assertEqual(result["queue_age_ms"], 1000)
        self.assertEqual(result["reconcile_ms"], 1000)
        self.assertAlmostEqual(result["cpu_us_per_request"], 220000/132)

    def test_evidence_is_mandatory(self):
        row = fixture("churn", 1, ["cap0"])
        row["traffic"]["before"] = {}
        cap.summarize(row, "churn", 1, False)  # historical releases lack the counters
        with self.assertRaisesRegex(ValueError, "controller"):
            cap.summarize(row, "churn", 1, True)
        row["nodes"]["cap0"].pop()
        with self.assertRaisesRegex(ValueError, "sampling"):
            cap.summarize(row, "churn", 1, False)
        row = fixture("released", 0, ["cap0"])
        row["nodes"]["cap0"][-1]["archive_bytes"] = 1
        with self.assertRaisesRegex(ValueError, "retention"):
            cap.summarize(row, "released", 0, True)

    def test_matched_report_and_limits(self):
        settings = {"image": "f"*64, "hardware": "test", "workers": [0, 1, 2, 4], "candidate": "a"*64, "previous": "b"*64, "profile": "release",
                    "feature": ["--pod-security-baseline"], "ready_ms": 200, "api_ms": 5, "floor_mib": 80}
        size = {name: pods for name, _, _, pods, _ in cap.scenarios()}
        matrix = {folder: (nodes, lane) for _, nodes, _, lane, folder in cap.matrix(settings)}
        self.assertEqual(len(matrix), 36)

        def read(path):
            if path.name == "run.json":
                return json.dumps(settings)
            nodes, lane = matrix[path.parent.name]
            if path.name == "trial.json":
                return json.dumps({"roles": dict.fromkeys(nodes, "worker"), "profiles": ["linux"]*len(nodes),
                                   "sha256": settings["previous" if lane == "previous" else "candidate"],
                                   "flags": settings["feature"] if lane == "enabled" else [], "startup_ms": 12})
            if path.name == "restart.json":
                return '{"ms": 10}'
            row = fixture(path.stem, size.get(path.stem, 0), nodes)
            if path.stem == "warm-20":
                row["traffic"]["failures"] = ["timeout"]
            return json.dumps(row)

        with tempfile.TemporaryDirectory() as tmp:
            with patch.object(Path, "read_text", read), patch.object(cap, "save"), redirect_stdout(StringIO()):
                self.assertFalse(cap.report(Path(tmp)))
                settings["candidate"] = "bad"
                with self.assertRaises(ValueError):
                    cap.report(Path(tmp))
            output = (Path(tmp)/"report.md").read_text()
            self.assertIn("| single | enabled | 18.00 | 20.00 | 0.500 | 5 | 20 |", output)


if __name__ == "__main__":
    unittest.main()
