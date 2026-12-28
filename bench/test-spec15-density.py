"""Exercise the cross-runtime checks separately from the six-run PGO reports."""

from contextlib import redirect_stdout, redirect_stderr
import io
import json
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch

density = runpy.run_path(str(Path(__file__).with_name("spec15-density.py")))


class Density(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.build = Path(scratch.name)
        (self.build / "results").mkdir()

    def inputs(self, shared_peak=60, shared_idle=30):
        def sample(amount):
            return {"host_agent_cgroup": {"working_set_bytes": 2**20},
                    "host_runtime_cgroup": {"working_set_bytes": amount * 2**20}}

        for cache in ("cold", "warm"):
            for count in (1, 3):
                for runtime, topology in density["TOPOLOGIES"].items():
                    idle = shared_idle if runtime == "shared" else 20 * count
                    peak = shared_peak if runtime == "shared" else 30 * count
                    for index in range(1, 7):
                        path = self.build / "results" / f"{runtime}-{cache}-{count}-{topology}-{index}.json"
                        row = {
                            "cache": cache, "replicas": count, "image_pull_events": 0,
                            "cold_pull_manifest": "digest" if cache == "cold" else None,
                            "stage": "optimize-microvm" if index in (2, 3, 6) else "optimize",
                            "provenance": {"node_mem_total_kib": 512 * 1024, "node_cpus": 1,
                                           "image": "app", "image_ids": ["app@digest"], "memory_limit": "12Mi",
                                           "linux_release": "test", "helper_sha256": "helper",
                                           "shared_class_sha256": "template",
                                           "guest_manifest": {"guestProtocolVersion": 1, "kernelRelease": "kernel",
                                                              "sha256": {"initrd.gz": "a", "vmlinux": "b",
                                                                         "PACKAGES.txt": "c", "root.img": "d"}}},
                            "idle": sample(idle), "loaded": [sample(idle + 1), sample(idle + 2)],
                            "rollout": {"max_active_pods": count + 1, "samples": [sample(peak)],
                                        "service": {"errors": 0}},
                        }
                        path.write_text(json.dumps(row))

    def check_matrix(self):
        with patch("subprocess.run") as report, patch("sys.argv", ["density", str(self.build), "--budget-mib", "100"]):
            with redirect_stdout(io.StringIO()) as output, redirect_stderr(io.StringIO()):
                density["main"]()
            self.assertEqual(report.call_count, 12)
            self.assertIn("| cold | 3 | shared | 31.00 | 33.00 | 61.00 |", output.getvalue())

    def test_single_replica_cost_does_not_block_multi_pod_savings(self):
        self.inputs()
        self.check_matrix()

    def test_budget_includes_agent_and_requires_multi_pod_savings(self):
        for change in ({"shared_peak": 100}, {"shared_idle": 60}):
            self.inputs(**change)
            with self.assertRaises(SystemExit):
                self.check_matrix()

    def test_entire_cell_changed(self):
        for field in ("template", "root.img", "memory"):
            self.inputs()
            for path in (self.build / "results").glob("shared-cold-3-*.json"):
                row = json.loads(path.read_text())
                provenance = row["provenance"]
                if field == "template":
                    provenance["shared_class_sha256"] = "larger"
                elif field == "root.img":
                    provenance["guest_manifest"]["sha256"]["root.img"] = "changed"
                else:
                    provenance["node_mem_total_kib"] *= 2
                path.write_text(json.dumps(row))
            with self.assertRaisesRegex(ValueError, "mismatched"):
                self.check_matrix()

    def test_cross_runtime_mismatch(self):
        self.inputs()
        path = self.build / "results/shared-cold-3-microvm-shared-1.json"
        row = json.loads(path.read_text())
        row["provenance"]["image_ids"] = ["other@digest"]
        path.write_text(json.dumps(row))
        with self.assertRaisesRegex(ValueError, "mismatched"):
            self.check_matrix()


if __name__ == "__main__":
    unittest.main()
