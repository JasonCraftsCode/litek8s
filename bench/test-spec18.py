import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest

import spec18
from node import spec18_diagnostics as diag


class Paired(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.plan = []
        binaries = {k: dict(binary=k, shim=k + "-shim") for k in ("A", "B")}
        for n, item in enumerate(spec18.schedule(["noise", "matched", "cost"], None)):
            item.update(n=n, settle=60, seconds=300, offsets=[150, 300], watches=1, **binaries[item["build"]])
            self.plan.append(item)
            trial = self.root / f"{n:03d}"
            trial.mkdir()
            samples = [dict(time=t, core_kib=2000, available_kib=5000, cpu_us=t * 10000,
                            all_kib=2020, cgroup_bytes=3000000, watches=1, tasks=3, fds=10,
                            core_pss_kib={"Pss_Anon": 400, "Pss_File": 1600},
                            monitor_cpu_us=0, pid=1, oom=0, oom_kill=0) for t in (0, 150, 300)]
            spec18.save(trial / "spec18.json", dict(config=item, observed=item["bits"],
                        samples=samples, arch="x86_64", kernel="test", crun="1", image="test@sha256:123",
                        api_s=[0.1] * 100, ready_s=1, watch_s=[0.5]))
        spec18.save(self.root / "manifest.json", dict(plan=self.plan, binaries=binaries))

    def test_masks_and_order(self):
        for n in range(8):
            a = spec18.selection(f"A{n}")
            b = spec18.selection(f"B{n}")
            self.assertEqual(a["bits"], b["bits"])
            self.assertEqual(len(a["flags"]), bin(n).count("1"))
            self.assertEqual(len(b["flags"]), 3)
        self.assertEqual([t["side"] for t in self.plan[:4]], [0, 1, 1, 0])
        with contextlib.redirect_stdout(io.StringIO()):
            spec18.report(self.root)
        summary = json.loads((self.root / "summary.json").read_text())
        self.assertTrue(summary["cost"]["core_kib"]["within_budget"])
        self.assertFalse(summary["matched"]["cpu_pct"]["above_noise"])
        self.assertEqual(summary["cost"]["pss_file_kib"]["left"], 1600)
        self.assertEqual(summary["cost"]["cpu_pct"]["right"], 1)

    def test_wrong_shim_cannot_qualify(self):
        path = self.root / "manifest.json"
        manifest = json.loads(path.read_text())
        manifest["binaries"]["B"]["shim"] = "A-shim"
        spec18.save(path, manifest)
        with self.assertRaisesRegex(ValueError, "shim mismatch"):
            spec18.report(self.root)

    def test_missing_round(self):
        (self.root / "002/spec18.json").unlink()
        with self.assertRaises(ValueError):
            spec18.report(self.root)

    def test_upgrade_requires_the_old_policy_and_seed_evidence(self):
        restart, upgrade = spec18.schedule(["upgrade"], 1)
        self.assertEqual(restart["flags"], upgrade["flags"])
        self.assertEqual(upgrade["flags"], [])
        self.assertEqual(restart["bits"], upgrade["bits"])
        self.assertFalse(any(upgrade["bits"].values()))
        self.assertTrue(all(spec18.selection("Bdefault")["bits"].values()))
        item = dict(self.plan[0], **upgrade, seed={"binary": "old", "shim": "old-shim"})
        record = json.loads((self.root / "000/spec18.json").read_text())
        record.update(config=item, observed=item["bits"])
        with self.assertRaisesRegex(ValueError, "upgrade evidence"):
            spec18.validate(item, record)
        record["seed"] = item["seed"]
        spec18.validate(item, record)

    def test_diagnostics_require_candidate_counters(self):
        item = self.plan[7]
        self.assertEqual(item["build"], "B")
        record = json.loads((self.root / "007/spec18.json").read_text())
        item["diagnostic"] = record["config"]["diagnostic"] = True
        record["observers"] = {"registry": {"opens": 1, "closes": 1},
                               "scheduler": {"unavailable": "no tracefs"}}
        record["counters"] = [{}, {}]
        with self.assertRaisesRegex(ValueError, "missing diagnostic"):
            spec18.validate(item, record)
        counters = dict.fromkeys(("registry_scans", "registration_handshakes", "aggregation_lists",
                                  "watch_ticks", "filesystem_notifications", "filesystem_overflows",
                                  "filesystem_fallback_polls", "filesystem_fallback_milliseconds",
                                  "filesystem_recoveries"), 1)
        record["counters"] = [counters, counters.copy()]
        spec18.validate(item, record)
        record["counters"][1]["registry_scans"] = 0
        with self.assertRaisesRegex(ValueError, "counter reset"):
            spec18.validate(item, record)

    def test_observers_reject_loss_and_ignore_child_opens(self):
        data = diag.EVENT.pack(1, diag.OPEN, 0, 0) + diag.EVENT.pack(1, diag.CLOSE_NOWRITE, 0, 0)
        child = diag.EVENT.pack(1, diag.OPEN, 0, 4) + b"foo\x00"
        self.assertEqual(diag.directory_events(data + child), (1, 1))
        with self.assertRaises(RuntimeError):
            diag.directory_events(data + diag.EVENT.pack(-1, 0x4000, 0, 0))
        histogram = "Totals:\n    Hits: 34\n    Entries: 3\n    Dropped: 0\n"
        self.assertEqual(diag.histogram_counts(histogram), 34)
        with self.assertRaises(RuntimeError):
            diag.histogram_counts(histogram.replace("Dropped: 0", "Dropped: 1"))
        with self.assertRaises(ValueError):
            diag.histogram_counts("error")

    def test_invalid_samples(self):
        path = self.root / "000/spec18.json"
        for case in ("missing", "duplicate", "reset", "oom", "mismatch", "lost", "restart"):
            with self.subTest(case=case):
                record = json.loads(path.read_text())
                samples = record["samples"]
                if case == "missing":
                    samples.pop()
                if case == "duplicate":
                    samples[1] = samples[0]
                if case == "reset":
                    samples[-1]["cpu_us"] = 0
                if case == "oom":
                    samples[-1]["oom_kill"] = 1
                if case == "mismatch":
                    record["observed"]["dra"] = False
                if case == "lost":
                    record["watch_s"].clear()
                if case == "restart":
                    samples[-1]["pid"] += 1
                with self.assertRaises(ValueError):
                    spec18.validate(self.plan[0], record)


if __name__ == "__main__":
    unittest.main()
