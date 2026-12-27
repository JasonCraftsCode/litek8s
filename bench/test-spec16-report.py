"""Regression tests for cross-architecture fixtures and lifecycle evidence."""

import gzip
import hashlib
import io
import json
import runpy
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
REPORT = runpy.run_path(str(HERE / "spec16-report.py"))
FIXTURE = runpy.run_path(str(HERE / "spec16-fixture.py"))
RESULTS = HERE / "results/2026-12-26-spec16-arm64"
AMD_RESULTS = HERE / "results/2026-12-26-spec16-amd64"


class NativeFixture(unittest.TestCase):
    def test_replay_fedora_and_match_the_source_snapshot(self):
        actual = REPORT["collect"](AMD_RESULTS, REPORT["AMD64"])
        self.assertEqual(actual, json.loads((AMD_RESULTS / "summary.json").read_bytes()))
        receipts = [json.loads((d / "qualification/receipt.json").read_bytes()) for d in (RESULTS, AMD_RESULTS)]
        self.assertEqual(receipts[0]["source_revision"], receipts[1]["source_revision"])
        arm_record = (RESULTS / "qualification/provenance.txt").read_text().splitlines()
        self.assertIn(receipts[1]["source_input_digest"] + "  qualified source inputs", arm_record)

    def test_both_binaries_must_match_the_guest(self):
        def elf(machine):
            return b"\x7fELF\x02\x01" + bytes(12) + machine.to_bytes(2, "little")

        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "litek8s").write_bytes(elf(62))
            (root / "litek8s-shim").write_bytes(elf(183))
            for arch in ("arm64", "amd64"):
                with self.assertRaisesRegex(ValueError, arch):
                    FIXTURE["check_pair"](root, arch)
            (root / "litek8s-shim").write_bytes(elf(62))
            FIXTURE["check_pair"](root, "amd64")

    def test_wrong_manifest_cannot_populate_cache(self):
        output = io.BytesIO()
        with self.assertRaisesRegex(ValueError, "digest mismatch"):
            FIXTURE["image_cache"](output, lambda kind, digest: b"{}")
        self.assertEqual(output.getvalue(), b"")

    def test_pins_and_receipt_must_match_the_requested_architecture(self):
        image = FIXTURE["busybox_image"]
        self.assertEqual(image("aarch64"), image("arm64"))
        self.assertNotEqual(image("aarch64"), image("x86_64"))
        with self.assertRaisesRegex(ValueError, "unsupported"):
            image("unknown")
        with self.assertRaisesRegex(ValueError, "x86_64"):
            REPORT["collect"](RESULTS, REPORT["AMD64"])


class RegistryRanges(unittest.TestCase):
    LIMIT = 4 * 1024 * 1024

    def publish(self, size, fault=None):
        with patch.object(sys, "path", [str(HERE.parent / "examples/platform/tools"), *sys.path]):
            publish = runpy.run_path(str(HERE / "node/platform-services.py"))["publish"]
        data = b"x" * size
        digest = hashlib.sha256(data).hexdigest()
        manifest = b"fixture manifest"
        pin = "sha256:" + hashlib.sha256(manifest).hexdigest()
        ranges = []

        def request(target, method, path, expected, body=None, headers=None):
            if method == "PUT":
                return b"", {"Docker-Content-Digest": pin}
            if path.endswith(pin):
                return manifest, {}
            self.assertTrue(path.endswith(digest))
            if headers is None:
                self.assertLessEqual(size, self.LIMIT)
                self.assertEqual(expected, (200,))
                return data, {}
            self.assertEqual(expected, (206,))
            start, end = map(int, headers["Range"].removeprefix("bytes=").split("-"))
            self.assertLessEqual(end - start + 1, self.LIMIT)
            ranges.append((start, end))
            part = data[start : end + 1]
            if start and fault == "truncated":
                part = part[:-1]
            if start and fault == "corrupt":
                part = b"!" + part[1:]
            if start and fault == "offset":
                start -= 1
            return part, {"Content-Range": f"bytes {start}-{end}/{size}"}

        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            blobs = root / "blobs/sha256"
            blobs.mkdir(parents=True)
            (blobs / digest).write_bytes(data)
            (blobs / pin[7:]).write_bytes(manifest)
            with patch.dict(publish.__globals__, request=request, upload=lambda *_: None):
                publish(root, None, pin)
        return ranges

    def test_bounded_complete_reads(self):
        limit = self.LIMIT
        for size in (100, limit, limit + 1, 2 * limit, 2 * limit + 1):
            with self.subTest(size=size):
                expected = [(i, min(i + limit, size) - 1) for i in range(0, size, limit)]
                self.assertEqual(self.publish(size), [] if size <= limit else expected)

    def test_reject_bad_second_range(self):
        for fault, error in (("truncated", "incomplete"), ("offset", "wrong blob"), ("corrupt", "changed")):
            with self.subTest(fault=fault), self.assertRaisesRegex(RuntimeError, error):
                self.publish(self.LIMIT + 7300, fault)


class Arm64Evidence(unittest.TestCase):
    def test_replay_every_group(self):
        actual = REPORT["collect"](RESULTS)
        self.assertEqual(actual, json.loads((RESULTS / "summary.json").read_bytes()))

    def test_handoff_needs_signed_commands_and_former_owner_rejection(self):
        for field, bad in (("signedCommands", 0), ("formerOwnerRejected", False)):
            move = json.loads((RESULTS / "handoff.json").read_bytes())
            move["events"][1][field] = bad
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "incomplete manager handoff"):
                REPORT["movement"](move, move["binary"], handoff=True)

    def test_extended_report_requires_all_twelve_bursts_and_both_binaries(self):
        candidate = json.loads(gzip.decompress((RESULTS / "candidate.json.gz").read_bytes()))
        record = json.loads(gzip.decompress((RESULTS / "paced-extended.json.gz").read_bytes()))
        for key in ("binary", "shim"):
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "different release"):
                REPORT["extended"]({**record, key: "0" * 64}, candidate)
        record["rows"].pop()
        with self.assertRaisesRegex(ValueError, "incomplete churn"):
            REPORT["extended"](record, candidate)

    def test_cold_pull_checks_denial_and_worker_cache(self):
        for section, field, bad in (
            ("server", "denied_anonymous", False),
            ("worker", "cached", "sha256:" + "0" * 64),
        ):
            record = json.loads((RESULTS / "pull.json").read_bytes())
            record[section][field] = bad
            with self.assertRaisesRegex(ValueError, "invalid cold pull"):
                REPORT["cold_pull"](record, record["server"]["binary"])

    def test_rolling_counters_must_be_monotonic(self):
        rows = json.loads(gzip.decompress((RESULTS / "control.json.gz").read_bytes()))["rows"]
        samples = rows[1]["nodes"]["pgo1"]
        samples[2]["monitor_cpu_us"] = samples[-1]["monitor_cpu_us"] + 1
        with self.assertRaisesRegex(ValueError, "counter reset"):
            REPORT["churn"]["summarize"](rows)

    def test_paced_load_needs_every_write(self):
        rows = json.loads(gzip.decompress((RESULTS / "paced-control.json.gz").read_bytes()))["rows"]
        traffic = rows[1]["traffic"]
        traffic["writer_counts"][0] -= 1
        traffic["writes"] -= 1
        with self.assertRaisesRegex(ValueError, "missed paced writes"):
            REPORT["churn"]["summarize"](rows, paced=True)

    def test_paced_replay_requires_the_requested_burst_count(self):
        rows = json.loads(gzip.decompress((RESULTS / "paced-control.json.gz").read_bytes()))["rows"]
        summarize = REPORT["churn"]["summarize"]
        self.assertEqual(summarize(rows, True, 3), summarize(rows, True))
        self.assertEqual(len(summarize(rows[:2] + rows[-1:], True, 1)), 3)
        with self.assertRaisesRegex(ValueError, "incomplete churn"):
            summarize(rows, True, 12)
        with self.assertRaisesRegex(ValueError, "requires paced"):
            summarize(rows, False, 1)
        with self.assertRaisesRegex(ValueError, "expected 1"):
            summarize(rows, True, 0)

    def test_counter_reset_during_cleanup_invalidates_trial(self):
        rows = json.loads(gzip.decompress((RESULTS / "paced-control.json.gz").read_bytes()))["rows"]
        for sample in rows[2]["nodes"]["pgo1"]:
            sample["monitor_cpu_us"] = 0
        with self.assertRaisesRegex(ValueError, "counter reset between phases"):
            REPORT["churn"]["summarize"](rows, True)

    def test_process_accounting_rejects_restarts_and_mixed_sources(self):
        rows = json.loads(gzip.decompress((RESULTS / "paced-control.json.gz").read_bytes()))["rows"]
        for row in rows:
            for group in row["nodes"].values():
                for sample in group:
                    ticks = sample["cpu_us"] // 10000
                    sample.update(start_ticks=22, hz=100, cpu_ticks=ticks, cpu_us=ticks * 10000)
        summarize = REPORT["churn"]["summarize"]
        self.assertEqual(summarize(rows, True)[0]["cpu_source"], "server-process-and-monitor-cgroup")
        end = rows[-1]["nodes"]["pgo2"][-1]
        end["cpu_us"] += 1
        with self.assertRaisesRegex(ValueError, "CPU accounting"):
            summarize(rows, True)
        end["cpu_us"] -= 1
        end["start_ticks"] += 1
        with self.assertRaisesRegex(ValueError, "process identity"):
            summarize(rows, True)
        del end["start_ticks"]
        with self.assertRaisesRegex(ValueError, "mixed CPU sources"):
            summarize(rows, True)

    def test_only_executable_segments_of_running_file_count(self):
        with patch.object(sys, "path", [str(HERE / "node"), *sys.path]):
            parse = runpy.run_path(str(HERE / "node/capacity.py"))["executable_pss"]
        lines = """100-200 r--p 0 08:0a 12 /litek8s
Pss: 500 kB
200-300 r-xp 0 08:0a 12 /litek8s (deleted)
Pss: 420 kB
300-400 r-xp 0 08:0a 13 /litek8s
Pss: 900 kB
400-500 r-xp 0 08:01 12 /litek8s
Pss: 120 kB
500-600 r-xp 0 08:0a 12 /litek8s (deleted)
Pss: 80 kB""".splitlines()
        self.assertEqual(parse(lines, (8, 10), 12), 500)
        for invalid in [lines[:-1], lines[:2]]:
            with self.assertRaisesRegex(ValueError, "missing executable"):
                parse(invalid, (8, 10), 12)

    def test_executable_attribution_is_optional_but_complete(self):
        rows = json.loads(gzip.decompress((RESULTS / "paced-control.json.gz").read_bytes()))["rows"]
        summarize = REPORT["churn"]["summarize"]
        self.assertNotIn("code_mib", summarize(rows, True)[0]["nodes"]["pgo1"])
        for row in rows:
            for group in row["nodes"].values():
                for sample in group:
                    ticks = sample["cpu_us"] // 10000
                    sample.update(start_ticks=22, hz=100, cpu_ticks=ticks, cpu_us=ticks * 10000,
                                  exe_code_kib=1024, minor_faults=ticks, major_faults=2)
        first = summarize(rows, True)[0]["nodes"]["pgo1"]
        self.assertEqual((first["code_mib"], first["major_faults"]), (1, 0))
        point = rows[1]["nodes"]["pgo1"][0]
        point["major_faults"] = 1
        with self.assertRaisesRegex(ValueError, "fault counter reset"):
            summarize(rows, True)
        point.pop("major_faults")
        with self.assertRaisesRegex(ValueError, "mixed executable"):
            summarize(rows, True)

    def test_resident_replacement_and_accounting(self):
        def point(t, pid):
            return dict(
                time=t,
                processes=[
                    dict(pid=1, start_ticks=5, pss_kib=1024, cpu_ticks=t * 5),
                    dict(pid=pid, start_ticks=6, pss_kib=512, cpu_ticks=t * 2),
                ],
            )

        sample = REPORT["samples"]
        result = sample([point(0, 2), point(1, 2)], 100, 1)
        self.assertEqual(result["peak_mib"], 1.5)
        self.assertAlmostEqual(result["cpu_pct"], 7)
        with self.assertRaisesRegex(ValueError, "restart"):
            sample([point(0, 2), point(1, 3)], 100, 1)
        with self.assertRaisesRegex(ValueError, "duplicate process"):
            sample([point(0, 1), point(1, 1)], 100, 1)


class CoreEvidence(unittest.TestCase):
    core = runpy.run_path(str(HERE / "spec16-core.py"))
    directory = HERE / "results/2026-12-26-core-arm64"

    def read(self, name):
        return self.core["load"](name, self.directory / (name + ".json.gz"))

    def test_full_core_report_includes_both_soaks(self):
        actual = self.core["collect"](self.directory)
        self.assertEqual(actual, json.loads((self.directory / "summary.json").read_bytes()))
        for report in ("soak", "final-soak"):
            self.assertEqual(actual[report]["writes"], 576000)
            self.assertGreaterEqual(actual[report]["elapsed_s"], 7200)
            for node in actual[report]["final_idle"].values():
                self.assertEqual(node["rest_windows"], 119)
                self.assertGreater(node["rest_median_core_mib"], node["rest_median_code_mib"])
                self.assertLessEqual(node["rests_over_30_mib"], 119)

    def test_staged_cleanup_is_separate_from_the_default_compatibility_score(self):
        evidence = json.loads((self.directory / "compatibility.json").read_bytes())
        final = self.read("final")
        self.assertEqual(evidence["server"], final["binary"])
        self.assertEqual(evidence["monitor"], final["shim"])
        cases = evidence["cases"]
        self.assertEqual(len(cases), 133)
        self.assertEqual(evidence["default_passed"], sum(c["status"] == "pass" for c in cases.values()))
        staged = evidence["staged_cleanup"]
        self.assertTrue(staged["helm_uninstalled"] and staged["namespace_deleted"])
        self.assertEqual(staged["cleared_by_operator"], 2)
        if cases["helm_kps"]["status"] != "pass":
            self.assertEqual(cases["helm_kps"]["chart"], staged["chart"])
            self.assertEqual(len(cases["helm_kps"]["terminating"]), 2)
            self.assertIn("timed out", cases["helm_kps"]["error"])

    def test_short_comparison_cannot_replace_a_soak(self):
        with self.assertRaisesRegex(ValueError, "incomplete churn trial"):
            self.core["paced"](self.read("control"), 120)

    def test_no_partial_or_bypassed_hub_can_pass(self):
        trial = self.read("hub")
        trial["stages"][3]["owners"] = ["pgo3", "pgo2"]
        with self.assertRaisesRegex(ValueError, "routing|withdrawal"):
            self.core["summarize"]("hub", trial)
        trial = self.read("hub")
        trial["stages"][2]["peers"]["pgo2"].append("pgo3")
        with self.assertRaisesRegex(ValueError, "unexpected peer"):
            self.core["summarize"]("hub", trial)

    def test_no_gap_in_pressure_probes_or_shared_claim(self):
        record = self.read("tenants")
        record["checks"][1] += 3
        with self.assertRaisesRegex(ValueError, "probe gap"):
            self.core["tenants"](record)
        record = self.read("tenants")
        record["volumes"]["steady"] = record["volumes"]["burst"]
        with self.assertRaisesRegex(ValueError, "tenant isolation"):
            self.core["tenants"](record)

    def test_no_restart_hidden_by_monitor_pid_reuse(self):
        readings = self.read("monitors")
        readings[33]["processes"][1]["startTicks"] += 1
        with self.assertRaisesRegex(ValueError, "lost original monitors"):
            self.core["monitors"](readings)

    def test_gateway_needs_provider_confirmation_and_matched_idle_cost(self):
        record = self.read("gateway")
        record["provider_stream_closed"] = False
        with self.assertRaisesRegex(ValueError, "missing guard"):
            self.core["summarize"]("gateway", record)
        record["provider_stream_closed"] = True
        record["ordinary"] = record["ordinary"][:5]
        with self.assertRaisesRegex(ValueError, "incomplete gateway comparison"):
            self.core["summarize"]("gateway", record)

    def test_mixed_recovery_cannot_succeed_without_traffic(self):
        trial = self.read("mixed")
        trial["candidate"]["verdicts"]["no-traffic"]["phase"] = "RolledBack"
        with self.assertRaisesRegex(ValueError, "rollout or interval"):
            self.core["mixed"](trial)

    def test_site_must_reject_partial_restore(self):
        trial = self.read("site")
        trial["target"]["rejected_missing_volume"] = False
        with self.assertRaisesRegex(ValueError, "incomplete recovery"):
            self.core["summarize"]("site", trial)


if __name__ == "__main__":
    unittest.main()
