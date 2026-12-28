"""Exercise the monitor sampler and compatibility with earlier PGO records."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock

from pgo_workload import Workload


class ShimMemory(unittest.TestCase):
    def test_memfd_pages_are_a_component_of_total_pss(self):
        work = Workload.__new__(Workload)
        work.directory = Path("/fixture")
        work.command = Mock(side_effect=[
            "100\n101\n",
            "litek8s\0crun-shim\0--bundle\0/fixture/node/a\0",
            "Pss: 150 kB\nPss_Anon: 50 kB\nPss_File: 0 kB\nPss_Shmem: 100 kB\n",
            "litek8s\0crun-shim\0--bundle\0/fixture/node/b\0",
            "Pss: 130 kB\nPss_Anon: 25 kB\nPss_File: 5 kB\nPss_Shmem: 100 kB\n",
        ])
        self.assertEqual(work.shim_memory(2), {
            "count": 2, "Pss": 280, "Pss_Anon": 75, "Pss_File": 5, "Pss_Shmem": 200,
        })

    def test_monitor_must_be_running_from_measured_inode(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Workload.__new__(Workload)
            work.directory = Path(tmp)
            monitor = work.directory / "litek8s-shim"
            monitor.write_bytes(b"monitor")
            work.command = Mock(side_effect=[
                "101", f"litek8s\0crun-shim\0--bundle\0{tmp}/node/b\0", "",
                "Pss: 42 kB\nPss_Anon: 30 kB\nPss_File: 12 kB\nPss_Shmem: 0 kB\n",
            ])
            result = work.shim_memory(1)
            work.command.assert_any_call("sudo", "test", "/proc/101/exe", "-ef", str(monitor))
            self.assertEqual(result["shim_sha256"], hashlib.sha256(b"monitor").hexdigest())

    def test_report_only_shows_measured_components(self):
        report = Path(__file__).resolve().parents[1] / "pgo-report.py"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "results").mkdir()
            for measured in (True, False):
                for n in range(1, 7):
                    stage = "optimize-core" if n % 2 else "optimize"
                    (root / stage).touch()
                    sample = {"Pss": 150, "Pss_File": 0, "Pss_Anon": 50}
                    if measured:
                        sample["Pss_Shmem"] = 100
                    row = {"stage": stage, "topology": "shim", "shims": {
                        "one": dict(sample, count=1), "eight": dict(sample, count=8)}}
                    (root / "results" / f"trial-shim-{n}.json").write_text(json.dumps(row))
                output = subprocess.check_output([sys.executable, report, "--shim", root, "trial"], text=True)
                self.assertEqual("shared-memory PSS" in output, measured)


if __name__ == "__main__":
    unittest.main()
