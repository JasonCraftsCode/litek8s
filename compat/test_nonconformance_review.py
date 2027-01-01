"""The review must not turn filtered CI entries or exclusions into passes."""

import csv
import hashlib
from pathlib import Path
import re
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from unittest.mock import patch
import xml.etree.ElementTree as ET

import nonconformance_review as review


class RegressionReview(unittest.TestCase):
    def test_revisit_cli_separates_reopened_work_and_confirmations(self):
        def export(*args):
            output = StringIO()
            with patch("sys.argv", ["review", "--revisit", *args, "--csv"]), redirect_stdout(output):
                review.main()
            return {row["id"]: row["review_state"] for row in csv.DictReader(StringIO(output.getvalue()))}

        active = export()
        confirmed = export("confirmed")
        self.assertEqual(set(confirmed.values()), {"confirmed"})
        self.assertEqual(len(confirmed), 985)
        self.assertTrue({"224", "225", "312", "313", "314", "327", "334", "336", "337", "340", "426", "433", "470"} <= confirmed.keys())
        self.assertTrue({"429", "559", "1176", "1178", "1179", "1180", "1181"} <= confirmed.keys())
        self.assertIn("1011", active)
        self.assertTrue({"938", "990", "991", "1004", "1005", "1045", "1052", "1053"} <= confirmed.keys())
        self.assertTrue({"992", "994"}.isdisjoint(confirmed))
        self.assertTrue({"549", "910", "911", "912", "932"} <= confirmed.keys())
        restarts = {start + i for start in (1331, 1997, 2050, 2089, 2126, 2163, 2200, 2237, 2313, 2360, 2423)
                    for i in range(4)}
        targets = {924, 925, 926, *range(1135, 1176), 1306, *restarts} - {1137}
        self.assertEqual(len(targets), 88)
        self.assertTrue(active.keys().isdisjoint(map(str, targets)))
        rows = review.review()
        queue = review.revisit(review.read("revisit"), rows)
        reopened = [r for r in queue if r["action"] == "Implement and verify SELinux"]
        self.assertEqual({r["id"] for r in reopened}, targets)
        live = review.read("selinux")
        evidence = {int(r["id"]): r for r in live}
        self.assertEqual(len(live), len(evidence))
        controls = review.read("selinux-controls")
        gauges = {*range(1150, 1159), 1168, 1169}
        self.assertEqual({int(r["id"]) for r in controls if r["verification"] == "native-gauge"}, gauges)
        self.assertEqual({int(r["id"]) for r in controls if r["verification"] == "repeat"}, set(range(2050, 2054)))
        self.assertEqual({int(r["id"]) for r in controls if r["verification"] == "initial-observation"}, {1154})
        empty_dirs = {924, 925, 926}
        self.assertEqual({int(r["id"]) for r in controls if r["verification"] == "conditional"}, empty_dirs)
        for i in empty_dirs:
            self.assertEqual(rows[i]["pass_config"], "E-SEL-status")
            self.assertEqual(evidence[i]["runtime"], "containerd")
        self.assertEqual({r["prior_scope"] for r in reopened if r["id"] in empty_dirs}, {"fixture"})
        self.assertEqual(len(controls), 19)
        for control in controls:
            self.assertNotEqual(control["junit_sha256"], evidence[int(control["id"])]["junit_sha256"])
        for i in gauges:
            self.assertEqual(rows[i]["pass_config"], "E-SEL-metrics")
        self.assertEqual({r["prior_scope"] for r in reopened if r["id"] in gauges}, {"component"})
        self.assertEqual({i for i, r in evidence.items() if r["verification"] == "control"}, {1137})
        self.assertEqual({i for i, r in evidence.items() if r["verification"] == "credited"}, targets)
        self.assertEqual(len(live), 89)
        for result in live + controls:
            self.assertRegex(result["junit_sha256"], r"^[0-9a-f]{64}$")
        for r in reopened:
            self.assertEqual(r["review_state"], "credited")
            self.assertEqual(r["pass_revision"], evidence[r["id"]]["revision"])
        self.assertEqual(rows[1137]["pass_revision"], "23086f62")
        self.assertNotIn("1137", confirmed)
        self.assertTrue({"1250", "1251", "1252", "1253", "1254", "1362", "1875", "1886", "2308"} <= confirmed.keys())
        iscsi = [r for r in queue if r["area"] == "iSCSI"]
        original = {*range(1934, 1961), 1965, 1967, *range(1970, 1997), 2001, 2006, 2008, 2011, 2012}
        self.assertEqual(len(iscsi), 61)
        self.assertEqual({r["id"] for r in iscsi}, original)
        self.assertEqual(sum(r["priority"] == "P0" for r in iscsi), 39)
        self.assertEqual({r["ci_unspecified"] for r in iscsi}, {159})
        self.assertEqual({r["review_state"] for r in iscsi}, {"credited"})
        self.assertEqual({int(r["id"]) for r in review.read("catalog")
                          if (review.catalog.selection_fixture(r) or "").startswith("native-iscsi")}, original)
        local = [r for r in queue if r["area"] == "Local volumes"]
        raw = {2013, 2014, 2015, 2020, 2022, 2025, 2026, 2027, 2595, 2596, 2600, 2601}
        blank = {*range(2028, 2050), 2054, 2059, 2061, *range(2609, 2616)}
        self.assertEqual(len(local), 45)
        self.assertEqual({r["id"] for r in local}, raw | blank | {2585})
        self.assertEqual(sum(r["priority"] == "P0" for r in local), 34)
        self.assertEqual({r["id"] for r in local if r["assessed"] == "failed"}, set(range(2609, 2616)))
        credited = {r["id"] for r in local if r["review_state"] == "credited"}
        self.assertEqual({r["id"] for r in local if r["review_state"] == "active"},
                         (raw | blank | {2585}) - credited)
        fixtures = {int(r["id"]): review.catalog.selection_fixture(r)
                    for r in review.read("catalog") if int(r["id"]) in raw | blank | {2585}}
        self.assertEqual({i for i, f in fixtures.items() if f == "local-raw-restart"}, {2013, 2014, 2015})
        self.assertEqual({i for i, f in fixtures.items() if f == "local-raw"}, raw - {2013, 2014, 2015})
        self.assertEqual({i for i, f in fixtures.items() if f == "local-blank-restart"}, {2044, 2045, 2054})
        self.assertEqual(fixtures[2033], "local-blank-disruption")
        self.assertEqual({i for i, f in fixtures.items() if f == "local-blank"}, blank - {2033, 2044, 2045, 2054})
        self.assertIsNone(fixtures[2585])
        nfs = [r for r in queue if r["area"] == "NFS"]
        self.assertEqual(len(nfs), 104)
        self.assertEqual(sum(r["priority"] == "P0" for r in nfs), 49)
        self.assertEqual({str(r["id"]) for r in nfs if r["review_state"] == "active"}, set(active) - {"1011"} - set(map(str, original)) - {str(r["id"]) for r in local})
        self.assertEqual({r["id"] for r in nfs if r["assessed"] == "failed"}, {1073, 1074, 1533})
        self.assertTrue({"2328", "2391", "2577"}.isdisjoint(confirmed))
        self.assertEqual({i for i in range(2609, 2616) if str(i) in active},
                         set(range(2609, 2616)) - credited)
        self.assertEqual(set(active.values()), {"active"})
        self.assertTrue(confirmed.keys().isdisjoint(active))
        self.assertEqual(active | confirmed, export("all"))
        self.assertEqual(set(active) | set(confirmed),
                         {str(row["id"]) for row in review.review() if row["state"] in review.EXCLUSIONS})
        with redirect_stderr(StringIO()) as errors, self.assertRaises(SystemExit) as exit_status:
            export("confirm")
        self.assertNotEqual(exit_status.exception.code, 0)
        self.assertIn("no matching cases", errors.getvalue())

        # A future change to the supported legacy sources can reopen
        # their decisions without changing the underlying catalog.
        read = review.read
        groups = read("revisit")
        legacy = next(g for g in groups if g["queue"] == "confirm" and g["prior_scope"] == "legacy")
        legacy["action"] = "Verify exclusion"
        with patch.object(review, "read", side_effect=lambda name: groups if name == "revisit" else read(name)):
            self.assertEqual(export("confirm"), {i: "confirm" for i in legacy["ids"].split(",")})

    def test_revisit_queue_preserves_original_scope_and_live_evidence(self):
        rows = review.review()
        queue = review.revisit(review.read("revisit"), rows)
        self.assertEqual(len(queue), 1397)
        self.assertEqual(len({r["id"] for r in queue}), len(queue))
        self.assertEqual(sum(r["phase"] == "P0 failures" for r in queue), 31)
        self.assertEqual(sum(r["prior_scope"] == "capability" for r in queue), 340)
        self.assertEqual(sum(r["phase"] == "Confirm exclusions" for r in queue), 178)
        self.assertEqual([r["id"] for r in queue[:15]],
                         [303, 308, 448, 1123, 1124, 1212, 1213, 1011, *range(2609, 2616)])
        self.assertEqual(sum(r["queue"] == "active" for r in queue), 1219)
        self.assertEqual(sum(r["queue"] == "confirm" for r in queue), 178)
        self.assertEqual([r["id"] for r in queue if r["queue"] == "active" and r["prior_scope"] == "pattern"],
                         [1176, 1178, 1180, 1181, 1179])
        self.assertIn(327, {r["id"] for r in queue if r["phase"] == "Local fixtures"})
        for row in queue:
            self.assertEqual({k: row[k] for k in rows[row["id"]]}, rows[row["id"]])
            if row["review_state"] == "confirmed":
                self.assertEqual(row["state"], row["prior_scope"])
                self.assertFalse(row["pass_revision"])
                self.assertTrue(row["evidence"] and row["reason"] and row["reopen"])

    def test_native_iscsi_inventory_and_live_credit(self):
        catalog = review.read("catalog")
        original = {r["id"]: r for r in review.revisit(review.read("revisit"), review.review())
                    if r["area"] == "iSCSI"}
        cases = review.read("iscsi")
        attempts = review.read("iscsi-attempts")
        self.assertEqual(len(cases), len(original))
        self.assertEqual({int(c["id"]) for c in cases}, original.keys())
        self.assertEqual({c["outcome"] for c in cases}, {"passed"})
        self.assertEqual(sum(c["priority"] == "P0" and c["outcome"] == "passed" for c in cases), 39)
        kvm = [a for a in attempts if a["revision"] == "bb144290" and a["outcome"] == "repeat"]
        self.assertCountEqual([int(a["id"]) for a in kvm], original.keys())
        self.assertEqual({a["platform"] for a in kvm}, {"linux-amd64"})
        self.assertEqual({a["seed"] for a in kvm}, {"137003"})
        self.assertEqual(len({a["build_sha256"] for a in kvm}), 1)
        self.assertEqual(len({a["junit_sha256"] for a in kvm}), 14)
        self.assertEqual(len({(a["batch"], a["junit_sha256"]) for a in kvm}), 14)
        self.assertEqual({a["platform"] for a in attempts if a["outcome"] == "passed"}, {"linux-arm64"})
        for a in attempts:
            i = int(a["id"])
            self.assertIn(i, original)
            self.assertEqual(a["phase"], catalog[i]["phase"])
            self.assertEqual(a["runtime"], "containerd" if i in (1939, 1978) else "crun")
            self.assertIn(a["outcome"], {"passed", "failed", "unverified", "repeat"})
            for key in ("build_sha256", "junit_sha256"):
                self.assertRegex(a[key], r"^[0-9a-f]{64}$")
            if a["outcome"] in ("passed", "repeat"):
                self.assertEqual((a["driver"], a["checker"]), ("0", "0"))
                self.assertGreater(float(a["seconds"]), 0)
                if review.catalog.selection_fixture(catalog[i]).endswith("-restart"):
                    self.assertEqual(a["provider"], "local")
        for c in cases:
            i = int(c["id"])
            records = [a for a in attempts if a["id"] == c["id"]]
            self.assertEqual(len(records), int(c["attempts"]))
            self.assertEqual(c["priority"], original[i]["priority"])
            self.assertEqual(c["fixture"], "E-" + review.catalog.selection_fixture(catalog[i]))
            self.assertEqual(c["pass_revision"], original[i]["pass_revision"])
            self.assertTrue(records)
            if i in (1939, 2008):
                self.assertEqual(records[0]["outcome"], "unverified")
            self.assertEqual(original[i]["pass_config"], c["fixture"])
            self.assertEqual([a["revision"] for a in records if a["outcome"] == "passed"], [c["pass_revision"]])
            if i in (1955, 1957):
                self.assertEqual(records[0]["outcome"], "failed")

    def test_iscsi_green_junit_without_driver_or_automatic_cleanup_stays_unverified(self):
        attempts = review.read("iscsi-attempts")
        excluded = [a for a in attempts if a["batch"] in ("kvm-inline", "kvm-static", "kvm-inline-path")]
        pilots = {1955, 1957, 1994, 1996}
        manual_logout = {*range(1934, 1939), *range(1940, 1950), 1952, 1953, 1954, 1956}
        self.assertCountEqual([int(a["id"]) for a in excluded], pilots | manual_logout)
        self.assertEqual(len({a["junit_sha256"] for a in excluded}), 3)
        for a in excluded:
            self.assertEqual(a["outcome"], "unverified")
            self.assertEqual(a["driver"], "" if int(a["id"]) in pilots else "0")
            self.assertEqual(a["checker"], "0")
            self.assertGreater(float(a["seconds"]), 0)
        credited = {a["junit_sha256"] for a in attempts if a["outcome"] in ("passed", "repeat")}
        self.assertTrue(credited.isdisjoint(a["junit_sha256"] for a in excluded))

    def test_native_iscsi_plan_matches_first_pass_fixtures(self):
        specs = Path(__file__).resolve().parents[1] / "docs" / "specs"
        with (specs / "13a-iscsi-plan-v1.37.3.csv").open(newline="") as source:
            plan = list(csv.DictReader(source))
        with (specs / "13a-iscsi-fixtures-v1.37.3.csv").open(newline="") as source:
            fixtures = list(csv.DictReader(source))
        self.assertCountEqual([f["config"] for f in fixtures], [r["config"] for r in plan])
        credited = [r for r in review.review() if r["pass_config"].startswith("E-native-iscsi-")]
        self.assertEqual(len(credited), 61)
        self.assertEqual(review.filter_plan(plan, credited, "candidate"), plan)
        self.assertCountEqual([(int(i), r["config"]) for r in plan for i in r["ids"].split(",")],
                              [(r["id"], r["pass_config"]) for r in credited])
        self.assertEqual([f["config"] for f in fixtures if f["base"] == "E-CRI"],
                         ["E-native-iscsi-disruption"])

    def test_local_media_credit_requires_a_clean_live_attempt(self):
        rows = review.review()
        local = {r["id"]: r for r in review.revisit(review.read("revisit"), rows)
                 if r["area"] == "Local volumes"}
        cases = review.read("local-media")
        self.assertEqual(len(cases), 45)
        self.assertFalse(any(c["outcome"] == "failed" for c in cases))
        self.assertEqual({int(c["id"]) for c in cases if c["outcome"] == "unrun"}, {2585})
        self.assertEqual(sum(c["outcome"] == "passed" for c in cases), 44)
        self.assertEqual(sum(c["outcome"] == "passed" and c["priority"] == "P0" for c in cases), 34)
        self.assertEqual({int(c["id"]) for c in cases}, set(local))
        catalog = review.read("catalog")
        attempts = review.read("local-media-attempts")
        for a in attempts:
            i = int(a["id"])
            self.assertIn(i, local)
            self.assertIn(a["outcome"], {"passed", "failed", "repeat", "skipped", "interrupted", "unverified"})
            self.assertEqual(a["phase"], catalog[i]["phase"])
            self.assertRegex(a["build_sha256"], r"^[0-9a-f]{64}$")
            if a["outcome"] == "interrupted":
                self.assertFalse(a["driver"] or a["checker"] or a["junit_sha256"])
            else:
                self.assertRegex(a["junit_sha256"], r"^[0-9a-f]{64}$")
            if a["outcome"] in ("passed", "repeat"):
                self.assertEqual((a["driver"], a["checker"]), ("0", "0"))
                self.assertGreater(float(a["seconds"]), 0)
        for c in cases:
            i = int(c["id"])
            records = [a for a in attempts if a["id"] == c["id"]]
            outcomes = [a["outcome"] for a in records]
            self.assertEqual(int(c["attempts"]), len(records))
            expected = next((state for state in ("passed", "failed", "unverified", "interrupted", "skipped")
                             if state in outcomes), "unrun")
            self.assertEqual(c["outcome"], expected)
            self.assertEqual(c["priority"], local[i]["priority"])
            self.assertEqual(c["pass_revision"], local[i]["pass_revision"])
            self.assertEqual(c["fixture"], "E-" + (review.catalog.selection_fixture(catalog[i]) or "local-growth"))
            self.assertEqual([a["revision"] for a in records if a["outcome"] == "passed"],
                             [c["pass_revision"]] if expected == "passed" else [])
            self.assertEqual(local[i]["review_state"], "credited" if expected == "passed" else "active")
            if expected == "passed":
                self.assertEqual(local[i]["pass_config"], c["fixture"])
        self.assertEqual([a["outcome"] for a in attempts if a["id"] == "2027"][:2],
                         ["failed", "passed"])

        self.assertEqual([(a["revision"], a["outcome"]) for a in attempts if a["id"] == "2033"],
                         [("eb0a37fa", "failed"), ("479279bc", "failed"), ("607425c0", "passed")])
        replay = [a for a in attempts if a["revision"] == "479279bc"]
        self.assertEqual(len(replay), 56)
        self.assertEqual(len({a["junit_sha256"] for a in replay}), 15)
        new = {2013, 2014, 2044, 2045}
        self.assertEqual({int(a["id"]) for a in replay if a["outcome"] == "passed"}, new)
        self.assertEqual({int(a["id"]) for a in replay if a["outcome"] == "repeat"},
                         set(local) - new - {2033, 2585})
        self.assertEqual({int(a["id"]) for a in replay if a["outcome"] == "failed"}, {2033})
        # The wrapper exited 127 after three green JUnit reports. Only the
        # clean reruns count, and those cases already had earlier passes.
        rejected = [a for a in replay if a["outcome"] == "unverified"]
        self.assertEqual({int(a["id"]) for a in rejected},
                         {2015, *range(2029, 2033), *range(2609, 2616)})
        self.assertTrue(all((a["driver"], a["checker"]) == ("127", "0") for a in rejected))

    def test_local_media_replay_plan_covers_only_credited_cases(self):
        specs = Path(__file__).resolve().parents[1] / "docs" / "specs"
        with (specs / "13a-local-media-plan-v1.37.3.csv").open(newline="") as source:
            plan = list(csv.DictReader(source))
        with (specs / "13a-local-media-fixtures-v1.37.3.csv").open(newline="") as source:
            fixtures = list(csv.DictReader(source))
        self.assertEqual({r["config"] for r in fixtures}, {r["config"] for r in plan})
        credited = [r for r in review.review() if r["pass_config"] in {f["config"] for f in fixtures}]
        self.assertEqual(len(credited), 44)
        self.assertEqual(review.filter_plan(plan, credited, "candidate"), plan)

    def test_native_nfs_replays_preserve_scope_and_distinct_attempts(self):
        rows = review.review()
        original = {r["id"] for r in review.revisit(review.read("revisit"), rows) if r["area"] == "NFS"}
        cases = review.read("nfs")
        self.assertEqual({int(c["id"]) for c in cases}, original)
        self.assertEqual(len(cases), 104)
        attempts = review.read("nfs-attempts")
        catalog = review.read("catalog")
        self.assertEqual({int(a["id"]) for a in attempts} - original, {2328, 2391, 2577})
        for a in attempts:
            self.assertIn(a["outcome"], {"passed", "failed", "repeat", "skipped", "incomplete", "unverified"})
            self.assertIn(a["platform"], {"linux-amd64", "linux-arm64"})
            self.assertRegex(a["junit_sha256"], r"^[0-9a-f]{64}$")
            self.assertRegex(a["build_sha256"], r"^[0-9a-f]{64}$")
            self.assertEqual(a["phase"], catalog[int(a["id"])]["phase"])
            if a["outcome"] in ("passed", "repeat"):
                self.assertEqual((a["checker"], a["driver"]), ("0", "0"))
                self.assertGreater(float(a["seconds"]), 0)
            if a["outcome"] == "incomplete":
                self.assertFalse(a["driver"] and a["checker"])
            if int(a["id"]) not in original:
                self.assertEqual(a["outcome"], "repeat")
        for c in cases:
            i = int(c["id"])
            records = [a for a in attempts if a["id"] == c["id"]]
            passes = [a for a in records if a["outcome"] == "passed"]
            self.assertEqual(len(records), int(c["attempts"]))
            outcomes = {a["outcome"] for a in records}
            expected = ("passed" if passes else "failed" if "failed" in outcomes
                        else "unverified" if outcomes & {"unverified", "incomplete"}
                        else "skipped" if records else "unrun")
            self.assertEqual(c["outcome"], expected)
            self.assertEqual(c["priority"], rows[i]["priority"])
            self.assertEqual(c["pass_revision"], rows[i]["pass_revision"])
            self.assertEqual([a["revision"] for a in passes], [c["pass_revision"]] if c["pass_revision"] else [])
            self.assertEqual(rows[i]["state"], "candidate" if passes else "capability")
            if passes:
                self.assertEqual(c["fixture"], rows[i]["pass_config"])

    def test_nfs_block_credit_requires_a_verified_rejection(self):
        attempts = review.read("nfs-attempts")
        for i in ("2387", "2450"):
            pair = [a for a in attempts if a["id"] == i]
            self.assertEqual([(a["platform"], a["outcome"]) for a in pair[:2]],
                             [("linux-arm64", "unverified"), ("linux-amd64", "passed")])
            self.assertTrue(all(a["driver"] == a["checker"] == "0" for a in pair[:2]))

    def test_windows_guard_includes_the_hybrid_linux_client(self):
        queue = review.revisit(review.read("revisit"), review.review())
        windows = {r["id"]: r for r in queue if r["area"] == "Native Windows"}
        self.assertEqual(set(windows), {1075, 1076, 1082, *range(2705, 2743)})
        self.assertIn("Linux Pod", windows[2707]["reason"])
        self.assertIn("hybrid_network.go", windows[2707]["evidence"])
        for r in windows.values():
            self.assertEqual(r["review_state"], "confirmed")
            self.assertIn("Windows", r["reopen"])

    def test_provider_exclusions_require_provider_hardware_or_migration(self):
        queue = review.revisit(review.read("revisit"), review.review())
        providers = [r for r in queue if r["phase"] == "Providers"]
        for r in providers:
            with self.subTest(case=r["id"]):
                self.assertEqual(r["review_state"], "confirmed")
                if r["area"] == "Local OpenStack and Cinder":
                    if r["id"] in (1530, 1531, 1532):
                        self.assertIn("DynamicProvisioner Default", r["spec"])
                    else:
                        if r["id"] == 1534:
                            self.assertEqual(r["assessed"], "unverified")
                        else:
                            self.assertIn("[Driver: cinder] [Provider:openstack]", r["spec"])
                            self.assertIn("kubernetes.io/cinder", r["reason"])
                    continue
                if r["area"] == "GCE local SSD":
                    self.assertIn("gce-localssd-scsi-fs", r["spec"])
                    self.assertIn("google-local-ssds-scsi-fs", r["reason"])
                    continue
                tags = re.findall(r"\[Provider:([^\]]+)\]", r["spec"])
                self.assertTrue(tags)
                allowed = set.intersection(*(set(tag.split(",")) for tag in tags))
                self.assertTrue(allowed)
                self.assertLessEqual(allowed, {"gce", "aws", "azure", "vsphere"})

    def test_revisit_retains_later_passes_and_rejects_invalid_assignments(self):
        rows = [dict(id=0, state="candidate", pass_revision="12345678"),
                dict(id=1, state="fixture", pass_revision=""),
                dict(id=2, state="open", pass_revision=""),
                dict(id=3, state="candidate", pass_revision="")]
        group = dict(queue="active", phase="Local fixtures", action="Pilot local fixture", area="CSI",
                     prior_scope="fixture", ids="0,1")
        joined = review.revisit([group], rows)
        self.assertEqual([(r["id"], r["review_state"]) for r in joined], [(0, "credited"), (1, "active")])
        # A review can confirm a reopened exclusion while keeping the
        # original queue and phase. It cannot overrule a verified pass.
        resolved = dict(group, action="Confirmed exclusion", ids="1")
        joined = review.revisit([dict(group, ids="0"), resolved], rows)
        self.assertEqual([(r["queue"], r["review_state"]) for r in joined],
                         [("active", "credited"), ("active", "confirmed")])
        for changes in (dict(ids="0"), dict(ids="1,1"), dict(ids="1,2"), dict(ids="1,3"),
                        dict(ids="1,4"), dict(prior_scope="component"), dict(area=""),
                        dict(queue="confirm"), dict(queue="other"), dict(action="Verify exclusion"),
                        dict(action="Confirmed exclusion"),
                        dict(action="Confirmed exclusion", queue="confirm")):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                review.revisit([dict(group, **changes)], rows)

    def test_catalog_evidence_stays_separate_from_later_passes(self):
        rows = review.review()
        original = review.read("catalog")
        for i in (2068, 500, 1534):
            with self.subTest(case=i):
                self.assertEqual(rows[i]["catalog_revision"], original[i]["revision"])
                self.assertEqual(rows[i]["catalog_note"], original[i]["note"])
                self.assertEqual(rows[i]["catalog_x86_64"], original[i]["x86_64"])
        self.assertEqual(rows[2068]["assessed"], "unverified")
        self.assertIn("generic subPath rejection", rows[2068]["catalog_note"])
        self.assertEqual(rows[500]["assessed"], "interrupted")
        self.assertEqual(rows[500]["pass_revision"], "cedd528a")
        self.assertEqual(rows[1534]["catalog_x86_64"], "passed")
        self.assertEqual(rows[1534]["assessed"], "unverified")

    def test_local_affinity_transition_requires_ingress_local_choices(self):
        rows = review.review()
        self.assertIn("Local traffic policy", rows[339]["spec"])
        self.assertIn("multiple Ready backends on the ingress node", rows[339]["requirement"])
        self.assertIn("Cluster traffic policy", rows[338]["spec"])
        self.assertNotIn("on the ingress node", rows[338]["requirement"])

    def test_direct_port_forward_fixture_limits_the_read_assertion(self):
        rows = review.review()
        direct = [row for row in rows if row["spec"].endswith("should support forwarding over websockets")]
        self.assertEqual([row["id"] for row in direct], [227, 231])
        for row in direct:
            self.assertIn("v4.channel.k8s.io", row["requirement"])
            self.assertIn("port_forward_websocket_drains_all_chunks_before_close", row["requirement"])

    def test_plan_separates_retests_from_open_cases_within_a_fixture(self):
        rows = [dict(id=i, state=state, profile="dra")
                for i, state in enumerate(("candidate", "open", "capability", "candidate"))]
        group = dict(step="E10", selection="catalog", config="E-DRA", catalog_profile="dra",
                     gate="verify", count="3", ids="2,1,0")
        other = dict(group, step="E58", config="E-DRA-CRI", count="1", ids="3")
        plan = [group, other]
        self.assertEqual(review.filter_plan(plan, rows, "open"), [dict(group, ids="1", count="1")])
        self.assertEqual(review.filter_plan(plan, rows, "candidate"),
                         [dict(group, ids="0", count="1"), other])
        self.assertEqual(group["ids"], "2,1,0")

    def test_plan_checks_entire_inventory_before_filtering(self):
        rows = [dict(id=0, state="open", profile="bundled"), dict(id=1, state="fixture", profile="bundled")]
        group = dict(step="B01", selection="catalog", config="B", catalog_profile="bundled",
                     gate="verify", count="2", ids="0,1")
        for changes in (dict(count="1"), dict(count="1", ids="0"), dict(ids="0,2"),
                        dict(ids="0,0"), dict(config=""), dict(gate="hold"), dict(catalog_profile="dra")):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                review.filter_plan([dict(group, **changes)], rows, "open")
        with self.assertRaises(ValueError):
            review.filter_plan([dict(group, ids="0", count="1"), dict(group, ids="1", count="1")], rows, "open")

    def test_pinned_partition(self):
        rows = review.review()
        self.assertEqual(len(rows), 2744)
        self.assertEqual(sum(r["baseline"] == "open" for r in rows), 1777)
        self.assertEqual(sum(r["baseline"] == "campaign" for r in rows), 106)
        # Local provisioning can iterate over zero provider-specific inputs.
        self.assertEqual(rows[1534]["assessed"], "unverified")
        self.assertEqual(rows[1534]["state"], "fixture")
        self.assertEqual(rows[9]["state"], "disabled")
        self.assertEqual(rows[175]["state"], "removed")
        self.assertEqual(rows[1908]["state"], "pattern")
        self.assertEqual(rows[1551]["state"], "legacy")
        self.assertEqual(rows[1551]["ci_passed"], 24)
        self.assertEqual(rows[467]["state"], "component")
        self.assertGreater(rows[467]["ci_passed"], 0)
        self.assertEqual(rows[401]["ci_reason_skip"], 0)
        self.assertEqual(sum(r["ci_unspecified"] for r in rows), 367009)

    def test_conflicting_or_incomplete_exclusions(self):
        row = dict(ids="1,2", state="pattern", reason="guard", source="test/e2e/test.go:2",
                   reopen="guard removed")
        self.assertEqual(set(review.decisions([row], 3)), {1, 2})
        for change in (dict(ids="2,2"), dict(ids="3"), dict(state="candidate"),
                       dict(reason=""), dict(source=""), dict(reopen="")):
            with self.subTest(change=change), self.assertRaises(ValueError):
                review.decisions([{**row, **change}], 3)
        with self.assertRaises(ValueError):
            review.decisions([row, row], 3)

    def test_storage_guards_do_not_exclude_whole_drivers(self):
        rows = review.review()
        for i in (2252, 2644):
            self.assertEqual(rows[i]["state"], "fixture")
            self.assertEqual(rows[i]["ci_reason_skip"], 22)
        for i in (1961, 2007, 2330, 2378, 2445):
            self.assertEqual(rows[i]["state"], "pattern")
        for i in (1965, 2008, 2329, 2395, 2387, 2450):
            self.assertEqual(rows[i]["state"], "candidate")
            self.assertEqual(rows[i]["assessed"], "incompatible")
            self.assertIn("drivers/in_tree.go", rows[i]["evidence"])
        self.assertEqual(rows[1965]["ci_unspecified"], 159)
        self.assertEqual(rows[2329]["ci_passed"], 44)
        # Dynamic rejection precedes binding. The static negative tests above
        # need a bound Block PV before they can test mount failure.
        for i in (2328, 2391):
            self.assertEqual(rows[i]["ci_passed"], 23)
            self.assertIn(rows[i]["state"], ("open", "candidate"))

    def test_native_publication_and_stale_binds_have_specific_guards(self):
        rows = review.review()
        for i in (2564, 2566, 2574, 2575, 2578, 2580, 2584):
            self.assertEqual(rows[i]["state"], "candidate")
            self.assertIn("NFS", rows[i]["reason"])
        for i in (1875, 2072, 2296):
            self.assertEqual(rows[i]["state"], "fixture")
            self.assertIn("crictl", rows[i]["reason"])
        self.assertEqual(rows[1306]["state"], "candidate")
        self.assertEqual(rows[1306]["assessed"], "failed")
        self.assertEqual(rows[1306]["ci_passed"], 22)
        self.assertIn("SELinux", rows[1306]["reason"])
        self.assertIn("crictl", rows[1306]["reason"])
        # PV availability needs no client mount. Ordinary subpath reads and
        # liveness restarts need neither crictl nor an induced stale bind.
        for i in (2577, 2075, 2081, 2306):
            self.assertIn(rows[i]["state"], ("open", "candidate"))

    def test_snapshot_metrics_require_clean_mock_reclaim(self):
        rows = review.review()
        for i in (1221, 1222):
            self.assertEqual(rows[i]["state"], "candidate")
            self.assertEqual(rows[i]["pass_revision"], "f1813c21")
            self.assertEqual(rows[i]["pass_config"], "E-mock-snapshot")
            self.assertEqual(rows[i]["assessed"], "skipped")
            self.assertIn("stock v1.37.3", rows[i]["reason"])
            self.assertIn("Released PVs", rows[i]["reason"])
            self.assertIn("before driver teardown", rows[i]["reopen"])
            self.assertIn("csimock/base.go", rows[i]["evidence"])

    def test_conntrack_probe_skip_preserves_upstream_passes(self):
        case = review.review()[327]
        self.assertEqual(case["state"], "fixture")
        self.assertEqual(case["assessed"], "skipped")
        self.assertEqual(case["ci_passed"], 44)
        self.assertFalse(case["pass_revision"])
        self.assertIn("CONFIG_NF_CONNTRACK_PROCFS", case["reason"])
        self.assertIn("distroless-iptables:v0.9.10", case["reason"])
        self.assertIn("3600 seconds", case["reopen"])

    def test_public_ipv6_requires_a_route_beyond_the_dual_stack_cluster(self):
        case = review.review()[426]
        self.assertEqual(case["state"], "fixture")
        self.assertEqual(case["assessed"], "failed")
        self.assertIn("2001:4860:4860::8888", case["reason"])
        self.assertIn("public IPv6", case["reopen"])
        self.assertEqual(case["ci_unspecified"], 159)

    def test_component_and_locality_requirements_keep_original_results(self):
        rows = review.review()
        for i in (224, 296, 312, 313, 314, 340, 551):
            self.assertEqual(rows[i]["state"], "component")
        for i in (225, 550, 552):
            self.assertEqual(rows[i]["state"], "fixture")
        for i in (431, 432, 910, 1072, 1073, 1074, 470):
            self.assertEqual(rows[i]["state"], "capability")
        self.assertEqual(rows[296]["assessed"], "skipped")
        self.assertEqual(rows[1072]["assessed"], "failed")
        self.assertIn("runningpods", rows[1072]["reason"])
        for i in range(471, 477):
            self.assertEqual(rows[i]["assessed"], "failed")
            self.assertEqual(rows[i]["pass_config"], "E-proxy-zones")
            self.assertEqual(rows[i]["pass_revision"], "9154b67d")
        for i in range(470, 477):
            self.assertEqual(rows[i]["ci_reason_skip"], 44)
            self.assertEqual(rows[i]["ci_passed"], 0)

    def test_control_plane_boundaries_preserve_failures_and_ci_evidence(self):
        rows = review.review()
        for i, state, passes in ((79, "capability", 24), (86, "component", 44),
                                 (190, "fixture", 0), (223, "fixture", 0),
                                 (243, "legacy", 44), (298, "capability", 44)):
            self.assertEqual(rows[i]["state"], state)
            self.assertEqual(rows[i]["assessed"], "failed")
            self.assertEqual(rows[i]["ci_passed"], passes)
        self.assertIn("ScaledToZero", rows[223]["reason"])
        self.assertNotIn("ScaledToZero", rows[190]["reason"])
        for i in (208, 292, 295, 297):
            self.assertIn(rows[i]["state"], ("open", "candidate"))

    def test_udp_port_boundaries_do_not_hide_cluster_ip_coverage(self):
        rows = review.review()
        for i in (334, 336, 337):
            self.assertEqual(rows[i]["state"], "capability")
            self.assertEqual(rows[i]["assessed"], "failed")
            self.assertIn("UDP", rows[i]["reason"])
        for i in (408, 412, 415, 416, 417, 421, 438):
            self.assertEqual(rows[i]["state"], "candidate")
            self.assertEqual(rows[i]["assessed"], "failed")
            self.assertEqual(rows[i]["pass_config"], "E-proxy-137")
            self.assertIn("UDP", rows[i]["reason"])
        for i in (305, 306, 307, 410, 413):
            self.assertEqual(rows[i]["pass_config"], "")
            self.assertEqual(rows[i]["state"], "candidate")

    def test_reopened_service_passes_require_the_verified_external_proxy(self):
        rows = review.review()
        cases = [rows[i] for i in (303, 308, 448)]
        for row in cases:
            self.assertEqual(row["assessed"], "failed")
            self.assertEqual(row["state"], "candidate")
            self.assertEqual(row["pass_revision"], "cedd528a")
            self.assertEqual(row["pass_config"], "E-proxy-137")
            self.assertEqual(row["profile"], "bundled")
        for row in cases[:2]:
            self.assertIn("UDP", row["reason"])
        group = dict(step="E65", selection="catalog", config="E-proxy-137", catalog_profile="bundled",
                     gate="verify", count="3", ids="303,308,448")
        self.assertEqual(review.filter_plan([group], cases, "candidate"), [group])
        for config in ("B", "E-proxy"):
            with self.subTest(config=config), self.assertRaises(ValueError):
                review.filter_plan([dict(group, config=config)], cases, "candidate")

    def test_replays_cannot_lose_the_fixture_or_replace_the_original_scope(self):
        read = review.read
        first, *others = read("replays")
        for change in (None, dict(config=""), dict(state="fixture"), dict(ids="305")):
            with self.subTest(change=change), self.assertRaises(ValueError):
                records = others if change is None else [dict(first, **change), *others]
                with patch.object(review, "read", lambda name: records if name == "replays" else read(name)):
                    review.review()

    def test_peer_nodeport_policy_is_specific_to_pod_clients(self):
        row = review.review()[448]
        self.assertEqual(row["assessed"], "failed")
        self.assertEqual(row["state"], "candidate")
        self.assertIn("TCP NodePort", row["reason"])
        self.assertIn("External peer traffic was refused", row["reason"])
        self.assertIn("S11", row["reopen"])

    def test_fixture_limits_preserve_the_original_failure_and_controls(self):
        rows = review.review()
        for i, detail in ((433, "ServiceCIDR"), (1533, "NFS")):
            self.assertEqual(rows[i]["state"], "candidate" if i == 1533 else "capability")
            self.assertIn(detail, rows[i]["reason"])
            self.assertEqual(rows[i]["assessed"], "failed")
        self.assertEqual(rows[439]["assessed"], "failed")
        self.assertEqual(rows[439]["pass_config"], "E-proxy-137")
        self.assertIn("unassigned externalIP", rows[439]["reason"])
        for i in (1176, 1178, 1179, 1180, 1181):
            self.assertEqual(rows[i]["state"], "pattern")
            self.assertIn("versionless", rows[i]["reason"])
            self.assertEqual(rows[i]["ci_passed"], 23 if i in (1176, 1181) else 44)
        self.assertEqual(rows[1179]["assessed"], "blocked")
        self.assertIn("404", rows[1180]["reason"])
        for i in (1112, 1137):
            self.assertEqual(rows[i]["state"], "candidate")
            self.assertIn("embedded NodePublish", rows[i]["reason"])
            self.assertEqual(rows[i]["assessed"], "blocked")
        self.assertEqual(rows[831]["assessed"], "failed")
        self.assertEqual(rows[831]["state"], "candidate")
        self.assertEqual(rows[831]["pass_config"], "B-scale")
        self.assertEqual(rows[831]["pass_revision"], "23086f62")
        self.assertIn("1000", rows[831]["reason"])
        for i in (1177, 2328, 2391):
            self.assertEqual(rows[i]["state"], "candidate")

    def test_proxy_restart_requires_real_ssh_targets(self):
        row = review.review()[99]
        self.assertEqual(row["state"], "candidate")
        self.assertEqual(row["pass_config"], "E-proxy-restart")
        self.assertEqual(row["pass_revision"], "f1813c21")
        self.assertEqual(row["assessed"], "skipped")
        self.assertEqual(row["ci_passed"], 22)
        self.assertIn("InternalIP", row["reason"])
        self.assertIn("framework/node/resource.go:286", row["evidence"])
        self.assertIn("PID", row["reopen"])

    def test_node_prerequisites_preserve_outcomes_and_negative_controls(self):
        rows = review.review()
        for i in (429, 549, 553, 559, 911, 912, 932, 1078, 1083):
            self.assertEqual(rows[i]["state"], "component")
        self.assertEqual(rows[559]["ci_passed"], 44)
        self.assertEqual(rows[559]["assessed"], "failed")
        for i in (924, 925, 926, 1136, 1150, 1331):
            self.assertEqual(rows[i]["state"], "candidate")
        self.assertEqual(rows[1331]["assessed"], "skipped")
        self.assertEqual(rows[1136]["assessed"], "failed")
        self.assertEqual(rows[1137]["pass_config"], "E-mock-hook")
        self.assertEqual(rows[1137]["pass_revision"], "23086f62")
        self.assertIn("No SELinux enforcement claim", rows[1137]["reopen"])
        self.assertIn("unlabeled Pod", rows[1137]["reason"])

    def test_optional_ownership_is_separate_from_ordinary_projection(self):
        rows = review.review()
        for i in (172, 179, 189, 1521, 1529, 2662, 2678):
            self.assertIn("[FeatureGate:AtomicWriteVolumeUserFields]", rows[i]["spec"])
            self.assertEqual(rows[i]["state"], "opt_in")
        self.assertEqual(rows[169]["state"], "candidate")
        self.assertEqual(rows[179]["assessed"], "failed")

    def test_pod_budget_changes_are_separate_from_container_resize(self):
        rows = review.review()
        queue = review.revisit(review.read("revisit"), rows)
        budgets = [r for r in queue if r["area"] == "Pod resizing"]
        guaranteed = {i + j for i in range(580, 631, 10) for j in range(6)}
        burstable = {i + j for i in range(642, 685, 14) for j in range(7)}
        self.assertEqual(len(budgets), 69)
        self.assertEqual({r["id"] for r in budgets}, guaranteed | burstable | set(range(694, 699)))
        for r in budgets:
            self.assertEqual(r["prior_scope"], "capability")
            self.assertEqual(r["review_state"], "credited")
            self.assertEqual(r["state"], "candidate")
            self.assertEqual(r["pass_revision"], "7b2abb3b")
            self.assertEqual(r["pass_config"], "B")
            self.assertIn("InPlacePodLevelResourcesVerticalScaling", r["spec"])
            self.assertEqual(r["ci_passed"], 23)
            self.assertEqual(r["assessed"], "failed")
        for i in (576, 606, 649, 677, 702, 717):
            self.assertIn(rows[i]["state"], ("open", "candidate"))

    def test_dra_capability_gaps_preserve_independent_controls(self):
        rows = review.review()
        for i in (938, 943, 947, 951, 954, 990, 991, 1004, 1005, 1045, 1052):
            self.assertEqual(rows[i]["state"], "capability")
            self.assertEqual(rows[i]["ci_passed"], 10)
            self.assertEqual(rows[i]["assessed"], "failed")
        for i in (992, 994):
            self.assertEqual(rows[i]["assessed"], "failed")
            self.assertEqual(rows[i]["ci_passed"], 10)
            self.assertEqual(rows[i]["state"], "candidate")
            self.assertEqual(rows[i]["pass_revision"], "f1813c21")
            self.assertEqual(rows[i]["pass_config"], "E-DRA-CRI")
        # Plugin precedence and invalid names can be tested without translating
        # extended requests. The simple v1beta1 case needs no alternatives.
        for i in (941, 944, 1051):
            self.assertIn(rows[i]["state"], ("open", "candidate"))

    def test_dra_node_protocols_are_independent_of_the_claim_api(self):
        rows = review.review()
        for i, stable, beta in ((1047, True, True), (1048, True, False), (1049, False, True)):
            requirement = rows[i]["requirement"]
            self.assertEqual("v1.DRAPlugin" in requirement, stable)
            self.assertEqual("v1beta1.DRAPlugin" in requirement, beta)
            self.assertIn("four external claims", requirement)
        self.assertIn("resource.k8s.io/v1beta1", rows[1051]["requirement"])
        self.assertIn("external claim", rows[1020]["requirement"])

    def test_force_delete_preserves_failure_and_independent_cleanup_controls(self):
        rows = review.review()
        row = rows[1011]
        self.assertEqual((row["state"], row["assessed"], row["ci_passed"]), ("capability", "failed", 10))
        self.assertIn("NodeUnprepareResources", row["reason"])
        self.assertIn("reservation", row["reason"])
        self.assertIn("both UIDs", row["reopen"])
        for i in (1012, 1017, 1040):
            self.assertIn(rows[i]["state"], ("open", "candidate"))

    def test_optional_node_operations_keep_the_unset_control(self):
        rows = review.review()
        for i in (999, 1000, 1002, 1003):
            self.assertEqual(rows[i]["state"], "opt_in")
        self.assertIn("SkipNodeOperations is not set", rows[1001]["spec"])
        self.assertIn(rows[1001]["state"], ("open", "candidate"))

    def test_block_expansion_is_distinct_from_device_publication(self):
        rows = review.review()
        for i in (1250, 1362, 2585):
            self.assertEqual(rows[i]["state"], "capability")
            self.assertGreater(rows[i]["ci_passed"], 0)
        self.assertEqual(rows[1362]["assessed"], "failed")
        for i in (1361, 1367, 1372, 2064, 2065):
            self.assertIn(rows[i]["state"], ("open", "candidate"))
        for i in (2025, 2026):
            self.assertEqual(rows[i]["state"], "candidate")
            self.assertEqual(rows[i]["pass_config"], "E-local-raw")
            self.assertIn("Bound", rows[i]["reason"])
            self.assertIn("spec.volumeName", rows[i]["reason"])
            self.assertIn("framework/pv/pv.go", rows[i]["evidence"])

    def test_disruption_requires_the_observed_host_layout(self):
        rows = review.review()
        for i in (1253, 1254, 1886, 1887, 2083, 2308):
            self.assertEqual(rows[i]["state"], "fixture")
            self.assertIn("UID", rows[i]["reason"])
            self.assertEqual(rows[i]["ci_passed"], 22)
        self.assertEqual(rows[1253]["assessed"], "skipped")
        # Ordinary restart reads and CSI filesystem binds use different paths.
        for i in (1255, 1317, 1318, 1335, 2093, 2317):
            self.assertIn(rows[i]["state"], ("open", "candidate"))

    def test_feature_labels_leave_default_controls_runnable(self):
        rows = review.review()
        optional = [r for r in review.revisit(review.read("revisit"), rows) if r["prior_scope"] == "opt_in"]
        self.assertEqual(len(optional), 89)
        for r in optional:
            self.assertEqual(r["review_state"], "confirmed")
            gates = re.findall(r"\[FeatureGate:([^\]]+)\]", r["spec"])
            self.assertTrue(any(gate in r["reason"] for gate in gates), r["id"])
        for i in (165, 703, 715, 806, 850, 936, 1084, 1109, 1111, 1538):
            self.assertEqual(rows[i]["state"], "opt_in")
            self.assertEqual(rows[i]["ci_unspecified"], 159)
        # Plaintext against a TLS server and volume health disabled both
        # test defaults despite sharing their suite's off-by-default label.
        for i in (854, 1112):
            self.assertIn("[Feature:OffByDefault]", rows[i]["spec"])
            self.assertNotEqual(rows[i]["state"], "opt_in")
        self.assertIn(rows[854]["state"], ("open", "candidate"))
        self.assertEqual(rows[1112]["state"], "candidate")
        self.assertEqual(rows[1112]["pass_revision"], "ef51d475")
        self.assertEqual(rows[1112]["pass_config"], "E-mock-hook")
        self.assertIn("NodeGetVolumeStats without NodeGetVolumeHealth", rows[1112]["reopen"])

    def test_embedded_publish_barrier_is_specific_to_consumers(self):
        rows = review.review()
        for i in (1123, 1124, 1212, 1213):
            self.assertEqual(rows[i]["state"], "candidate")
            self.assertEqual(rows[i]["assessed"], "failed")
            self.assertEqual(rows[i]["pass_revision"], "cedd528a")
            self.assertEqual(rows[i]["pass_config"], "E-mock-hook")
            self.assertIn("mock/service/node.go", rows[i]["evidence"])
            self.assertGreater(rows[i]["ci_passed"], 0)
        for i in (1234, 1235, 1236):
            self.assertEqual(rows[i]["state"], "candidate")
            self.assertEqual(rows[i]["pass_config"], "E-mock-hook")
            self.assertEqual(rows[i]["pass_revision"], "cedd528a")
            self.assertIn("ResourceExhausted", rows[i]["reason"])
            self.assertEqual(rows[i]["ci_passed"], 44)
        self.assertEqual(rows[1185]["state"], "candidate")
        self.assertEqual(rows[1185]["assessed"], "failed")
        self.assertEqual(rows[1185]["pass_config"], "E-mock-hook")
        self.assertEqual(rows[1185]["pass_revision"], "cedd528a")
        self.assertIn("no external resizer", rows[1185]["reopen"])
        self.assertIn("EXPAND_VOLUME", rows[1185]["reason"])
        self.assertEqual(rows[1184]["pass_config"], "E-mock-hook")
        self.assertEqual(rows[1184]["pass_revision"], "cedd528a")
        self.assertEqual(rows[1184]["assessed"], "blocked")
        self.assertIn("no NodeExpandVolume", rows[1184]["reopen"])
        for i, attach in ((1183, "on"), (1182, "off")):
            self.assertEqual(rows[i]["state"], "candidate")
            self.assertEqual(rows[i]["assessed"], "blocked")
            self.assertEqual(rows[i]["pass_config"], "E-mock-hook")
            self.assertEqual(rows[i]["pass_revision"], "cedd528a")
            self.assertIn(f"attach={attach}", rows[i]["reopen"])
            self.assertIn("NodeExpandVolume", rows[i]["reopen"])
        self.assertEqual(rows[1186]["pass_revision"], "cedd528a")
        self.assertEqual(rows[1186]["pass_config"], "E-mock-hook")
        self.assertEqual(rows[1186]["assessed"], "blocked")
        self.assertIn("staging path", rows[1186]["reopen"])
        for i, expected in ((1192, "NodeResizeInfeasible"), (1193, "no rollback")):
            self.assertEqual(rows[i]["state"], "candidate")
            self.assertEqual(rows[i]["pass_revision"], "cedd528a")
            self.assertEqual(rows[i]["pass_config"], "E-mock-hook")
            self.assertEqual(rows[i]["assessed"], "blocked")
            self.assertIn(expected, rows[i]["reopen"])
        for i in (1191, 1194, 1195):
            self.assertEqual(rows[i]["state"], "candidate")
            self.assertEqual(rows[i]["pass_revision"], "b9ab2673")
            self.assertEqual(rows[i]["pass_config"], "E-mock-hook")
            self.assertEqual(rows[i]["assessed"], "failed" if i == 1191 else "blocked")
            self.assertIn("5Gi" if i == 1191 else "4Gi", rows[i]["reopen"])
        self.assertIn("14 node retries", rows[1191]["reason"])
        for i in (1215, 1216):
            self.assertEqual(rows[i]["state"], "candidate")
            self.assertEqual(rows[i]["pass_revision"], "e8f95aca")
            self.assertEqual(rows[i]["pass_config"], "E-mock-hook")
            self.assertEqual(rows[i]["assessed"], "blocked")
            self.assertIn("restaging", rows[i]["reopen"])
            self.assertIn("mock/service/node.go", rows[i]["evidence"])
            self.assertGreater(rows[i]["ci_passed"], 0)
        # A permanent stage error never requires a mount. Snapshot control
        # tests use the same hook driver without publishing to a workload.
        self.assertEqual(rows[1211]["state"], "candidate")
        for i in (1223, 1224):
            self.assertIn(rows[i]["state"], ("open", "candidate"))

    def test_archive_requires_live_evidence_even_when_digest_matches(self):
        cases = [dict(spec="example", junit_suffix="")]
        history = [dict(passed=1, failed=0, reason_skip=0, unspecified=0)]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root / "job/1/junit_01.xml"
            path.parent.mkdir(parents=True)
            for flags in (["false"], ["true"], [], ["true", "false"]):
                with self.subTest(flags=flags):
                    suite = ET.Element("testsuite")
                    props = ET.SubElement(suite, "properties")
                    for flag in flags:
                        ET.SubElement(props, "property", name="DryRun", value=flag)
                    ET.SubElement(suite, "testcase", name="[It] example", status="passed")
                    data = ET.tostring(suite)
                    path.write_bytes(data)
                    reports = [dict(source="job/1/artifacts/junit_01.xml",
                                    sha256=hashlib.sha256(data).hexdigest())]
                    if flags == ["false"]:
                        review.verify_archive(root, cases, reports, history)
                    else:
                        with self.assertRaisesRegex(ValueError, "DryRun"):
                            review.verify_archive(root, cases, reports, history)

    def test_junit_evidence(self):
        for xml, expected in [
                ('<testcase status="passed"/>', "passed"),
                ('<testcase><skipped/></testcase>', "unspecified"),
                ('<testcase><skipped message="skipped"/></testcase>', "unspecified"),
                ('<testcase><skipped message="skipped - missing driver"/></testcase>', "reason_skip"),
                ('<testcase><error/></testcase>', "failed"),
                ('<testcase status="interrupted"/>', "failed")]:
            self.assertEqual(review.outcome(ET.fromstring(xml)), expected)
        with self.assertRaises(ValueError):
            review.outcome(ET.fromstring("<testcase/>"))
