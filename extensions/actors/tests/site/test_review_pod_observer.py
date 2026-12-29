"""Check resource collection independently of the SDK and guest launcher."""
import importlib.util
import tempfile
import unittest
from pathlib import Path
from threading import Event
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("observer", Path(__file__).with_name("review_pod_observer.py"))
observer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(observer)


class ObserverTests(unittest.TestCase):
    def test_samples_require_network_and_exit_of_the_observed_pod(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            pod, proc = root / "poda_b", root / "proc"
            pod.mkdir()
            (proc / "1/net").mkdir(parents=True)
            (pod / "cpu.stat").write_text("usage_usec 2501\n")
            (pod / "memory.peak").write_text("4096")
            (pod / "cgroup.procs").write_text("1")
            (pod / "cgroup.events").write_text("populated 1")
            net = proc / "1/net/dev"
            net.write_text("header\nheader\neth0: 123 0 0 0 0 0 0 0 456 0\n")
            rows = {}
            observer.sample(root, proc, rows)
            with self.assertRaises(ValueError):
                observer.report(rows, "a-b")
            net.unlink()
            (pod / "cgroup.events").write_text("populated 0")
            observer.sample(root, proc, rows)
            with self.assertRaises(KeyError):
                observer.report(rows, "other")
            self.assertEqual(observer.report(rows, "a-b")["workerResources"], {
                "scope": observer.SCOPE, "cpuMillis": 3, "peakMemoryBytes": 4096, "outboundBytes": 456,
            })

    def test_sampler_failure_is_surfaced_at_exit(self):
        called = Event()

        def fail(*_):
            called.set()
            raise OSError("counter unavailable")

        with (
            patch.object(observer, "sample", fail),
            self.assertRaisesRegex(OSError, "counter unavailable"),
            observer.observe(),
        ):
            self.assertTrue(called.wait(2))
