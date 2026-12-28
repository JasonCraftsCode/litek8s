import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

from planner import plan


class Fleet(unittest.TestCase):
    def setUp(self):
        self.host = dict(machineId="box1", nodeName="worker1", revision=8, online=True, confirmedAt=900,
                         membership=dict(clusterId="A", nodeUid="worker1-before-reinstall"))
        self.calls = []

    def ask(self, cluster, body):
        self.calls.append((cluster, body["action"]))
        return dict(request=body, clusterId=cluster, decision="Accept", reason="Preview", preview=True)

    def run_plan(self, target, ask=None):
        return plan(self.host, "move-42", 1, target, 1000, 120, ask or self.ask)

    def test_check_destination_before_source(self):
        self.assertEqual(self.run_plan("B")["next"], "RequestDrain")
        self.assertEqual(self.calls, [("B","Join"), ("A","Leave")])
        self.assertEqual(self.host["membership"]["clusterId"], "A")

    def test_blockers_and_mismatched_results(self):
        for decision in ("Warn", "Defer", "Refuse"):
            self.calls.clear()
            def blocked(cluster, body):
                return dict(self.ask(cluster, body), decision=decision)
            self.assertEqual(self.run_plan("B", blocked)["next"], "Hold")
            self.assertEqual(self.calls, [("B","Join")])
        with self.assertRaises(ValueError):
            self.run_plan("B", lambda c, b: dict(self.ask(c, b), request=dict(b, generation=0)))

    def test_standalone_does_not_require_a_cluster_for_maintenance(self):
        self.host["membership"] = "standalone"
        self.assertEqual(self.run_plan("maintenance")["next"], "ReviewHostMaintenanceWindow")
        self.assertEqual(self.calls, [])
        self.assertEqual(self.run_plan("A")["next"], "RequestEnrollment")
        self.assertEqual(self.calls, [("A","Join")])

    def test_unconfirmed_or_busy_machine_never_moves(self):
        for change in [dict(online=False), dict(membership=None), dict(confirmedAt=700),
                       dict(confirmedAt=1200), dict(activeOperation="os-update")]:
            with self.assertRaises(ValueError):
                plan(dict(self.host, **change), "move", 1, "B", 1000, 120, self.ask)
        self.assertEqual(self.calls, [])

    def test_cli_accepts_standalone_maintenance_without_cluster_credentials(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "host.json"
            path.write_text(json.dumps(dict(self.host, confirmedAt=time.time(), membership="standalone")))
            args = [sys.executable, Path(__file__).with_name("planner.py").resolve(), path, "update", "1"]
            result = subprocess.run([*args, "maintenance"], cwd=work, capture_output=True, check=True)
            self.assertEqual(json.loads(result.stdout)["next"], "ReviewHostMaintenanceWindow")
            blocked = subprocess.run([*args, "A", "--cluster", "A=site"], cwd=work, capture_output=True)
            self.assertNotEqual(blocked.returncode, 0)
            self.assertIn(b"requires --kubeconfig", blocked.stderr)


if __name__ == "__main__":
    unittest.main()
