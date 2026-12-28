import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import oci_monitors as bench


class MonitorSample(unittest.TestCase):
    def test_deleted_shared_inode_counted_once_across_pause_and_app(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            (root / "meminfo").write_text("MemAvailable: 1000 kB\n")
            (root / "memory.current").write_text("32000")
            old = root / "shim (deleted)"
            old.write_bytes(b"previous")
            for pid in [11, 12, 13]:
                proc = root / str(pid)
                proc.mkdir()
                (proc / "exe").symlink_to(old)
                (proc / "smaps_rollup").write_text("Pss: 123 kB\n")
                (proc / "stat").write_text(f"{pid} (name ) spaces) S " + "0 " * 10 + "3 4")
                (proc / "cgroup").write_text("0::/\n")
            with patch.object(bench, "PROC", root), patch.object(bench, "CGROUP", root):
                data = bench.sample("standalone", "multi", [11, 12, 13], "upgrade-1")
                self.assertEqual(data["retainedBytes"], len(b"previous"))
                self.assertEqual(data["pssKiB"], 369)
                self.assertEqual(data["processes"][0]["cpuTicks"], 7)
                self.assertEqual(data["groupBytes"], 32000)
                self.assertEqual(data["memAvailableKiB"], 1000)
                with self.assertRaises(RuntimeError):
                    bench.sample("standalone", "multi", [11, 11], "upgrade-1")
                os.unlink(root / "11" / "exe")
                with self.assertRaises(FileNotFoundError):
                    bench.sample("standalone", "single", [11], "upgrade-2")

    def test_multi_container_case_and_resize_protocol(self):
        self.assertFalse(bench.pod("single", 1)["spec"]["shareProcessNamespace"])
        multi = bench.pod("multi", 2)["spec"]
        self.assertTrue(multi["shareProcessNamespace"])
        self.assertEqual([c["name"] for c in multi["containers"]], ["c0", "c1"])
        self.assertEqual(bench.frame(2, b"37 91"), b"\x02\0\0\0\x0537 91")
