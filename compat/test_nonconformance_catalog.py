"""Offline coverage and false-positive checks for the entire pinned inventory."""

import contextlib
import csv
import io
import json
import re
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import nonconformance_catalog as catalog
import test_conformance as fixtures


class DeploymentTests(unittest.TestCase):
    def query(self, *args):
        out = io.StringIO()
        with patch("sys.argv", ["catalog", "--csv", *args]), contextlib.redirect_stdout(out):
            catalog.main()
        return {int(r["id"]): r for r in csv.DictReader(io.StringIO(out.getvalue()))}

    def test_cbor_fixture_uses_the_image_manifest_despite_the_test_title(self):
        row = self.query("--ids", "12")[12]
        self.assertIn("1.17 sample-apiserver", row["spec"])
        self.assertIn("sample-apiserver:1.29.2", row["requirement"])
        self.assertEqual(row["phase"], "serial")

    def test_dynamic_nfs_rejection_needs_only_the_external_provisioner(self):
        rows = self.query("--ids", "2328,2387,2391,2450")
        focus = io.StringIO()
        with patch("sys.argv", ["catalog", "--focus", "--ids", "2328,2391"]), contextlib.redirect_stdout(focus):
            catalog.main()
        self.assertEqual({i for i, r in rows.items() if re.search(focus.getvalue().strip(), r["spec"])},
                         {2328, 2391})
        for i in (2328, 2391):
            self.assertEqual(rows[i]["setup"], "extension")
            self.assertEqual(rows[i]["assessed_outcome"], "incompatible")
            self.assertIn("ProvisioningFailed", rows[i]["setup_note"])
        for ids in ("2328,1536", "2328,2387", "2450,2391"):
            with self.subTest(ids=ids), patch("sys.argv", ["catalog", "--focus", "--ids", ids]), \
                    contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                catalog.main()

    def test_csi_unlabeled_control_checks_mount_flags_only(self):
        rows = self.query("--ids", "1135,1136,1137,1138,1150")
        self.assertIn("without SELinux context", rows[1137]["spec"])
        self.assertIn("ReadWriteOncePod", rows[1137]["setup_note"])
        self.assertIn("mount flags", rows[1137]["setup_note"])
        self.assertIn("node-visible publication", rows[1137]["setup_note"])
        self.assertEqual(rows[1137]["assessed_outcome"], "blocked")
        for i in (1135, 1136, 1138, 1150):
            self.assertIn("Requires SELinux-enabled nodes", rows[i]["setup_note"])

    def test_csi_disabled_resizer_control_keeps_storage_class_expansion(self):
        rows = self.query("--ids", "1182,1183,1184,1185,1186")
        control = rows[1185]
        self.assertIn("resizingOnDriver=off, resizingOnSC=on", control["spec"])
        self.assertIn("external provisioner", control["extensions"])
        self.assertNotIn("external resizer", control["extensions"])
        self.assertIn("allowVolumeExpansion", control["setup_note"])
        self.assertIn("Resizing", control["setup_note"])
        for i in (1182, 1183, 1184, 1186):
            self.assertIn("external resizer", rows[i]["extensions"])

    def test_hostpath_resize_distinguishes_raw_devices_and_class_rejection(self):
        rows = self.query("--ids", "1247,1250,1251,1252,1275,1287,1288,1289,1320,1362,1367,1372")
        self.assertEqual(rows[1247]["setup"], "excluded")
        for i in (1250, 1251, 1252, 1362):
            self.assertEqual(rows[i]["setup"], "feature", i)
            self.assertIn("device size", rows[i]["setup_note"])
        for i in (1275, 1320):
            self.assertEqual(rows[i]["setup"], "extension", i)
            self.assertIn("allowVolumeExpansion=false", rows[i]["setup_note"])
            self.assertIn("Forbidden", rows[i]["setup_note"])
        for i in (1287, 1288, 1289, 1367, 1372):
            self.assertEqual(rows[i]["setup"], "extension", i)
        for i in (1250, 1251, 1252, 1287, 1288, 1289, 1362, 1367, 1372):
            self.assertIn("external resizer", rows[i]["extensions"])
        for i in (1362, 1367, 1372):
            self.assertIn("Pod-owned PVC", rows[i]["setup_note"])

    def test_blank_local_filesystems_require_device_preparation(self):
        rows = self.query("--ids", "2608,2609,2610,2611,2612,2613,2614,2615,2616")
        for i in range(2609, 2616):
            row = rows[i]
            self.assertIn("blockfswithoutformat", row["spec"])
            self.assertEqual(row["profile"], "bundled")
            self.assertEqual(row["assessed_outcome"], "failed")
            self.assertEqual(row["setup"], "feature")
            self.assertIn("blank", row["setup_note"])
            self.assertIn("disposable loop device", row["setup_note"])
        for i in (2608, 2616):
            self.assertEqual(rows[i]["setup"], "bundled")

    def test_hostpath_csi_restart_setup_distinguishes_device_cleanup_from_readback(self):
        rows = self.query("--ids", "1253,1254,1255,1299,1317,1318,1331,1332,1333,1334,1335")
        self.assertEqual(rows[1299]["setup"], "extension")
        for i, row in rows.items():
            if i == 1299:
                continue
            self.assertEqual(row["assessed_outcome"], "skipped")
            self.assertEqual(row["setup"], "fixture")
            self.assertIn("CSI hostpath", row["extensions"])
            self.assertIn("kubelet.service", row["setup_note"])
            self.assertIn("heartbeat", row["setup_note"])
            if i in (1253, 1254):
                self.assertIn("volumeDevices", row["setup_note"])
                self.assertIn("Pod UID", row["setup_note"])
            elif i in (1255, 1335):
                self.assertIn("read back", row["setup_note"])
                self.assertNotIn("volumeDevices", row["setup_note"])
            elif i in (1317, 1318):
                self.assertIn("subPath", row["setup_note"])
            else:
                self.assertIn("ReadWriteOncePod", row["setup_note"])
                self.assertIn("SELinux", row["setup_note"])

    def test_volume_user_overrides_require_an_opt_in_on_server_and_worker(self):
        rows = self.query()
        ids = {172, 179, 189, 1521, 1522, 1528, 1529, 2662, 2663, 2667, 2668, 2672, 2673, 2677, 2678}
        self.assertEqual({i for i, row in rows.items() if "AtomicWriteVolumeUserFields" in row["spec"]}, ids)
        for i in ids:
            self.assertEqual(rows[i]["setup"], "feature", i)
            self.assertIn("AtomicWriteVolumeUserFields", rows[i]["extensions"])
            self.assertIn("defaultUser", rows[i]["setup_note"])
            self.assertEqual(rows[i]["bundled_pass"], "unproven")
        self.assertEqual(rows[178]["setup"], "bundled")

    def test_pod_gc_requires_an_isolated_cluster_with_the_exact_threshold(self):
        row = self.query("--ids", "831")[831]
        self.assertEqual(row["setup"], "bundled")
        self.assertIn("--terminated-pod-gc-threshold=100 ", row["setup_note"])
        self.assertIn("no other terminated Pods", row["setup_note"])
        self.assertEqual(row["assessed_outcome"], "failed")

    def test_component_checks_require_the_upstream_process_or_pod(self):
        rows = self.query("--ids", "429,467,559")
        for i, observed in ((429, "KUBE-IPTABLES-HINT"), (467, "kube-apiserver"), (559, "pidof kubelet")):
            self.assertEqual(rows[i]["setup"], "fixture")
            self.assertIn(observed, rows[i]["setup_note"])
            self.assertEqual(rows[i]["assessed_outcome"], "skipped" if i == 467 else "failed")
            self.assertEqual(rows[i]["bundled_pass"], "unproven")

    def test_restart_readback_and_csi_cleanup_require_different_workers(self):
        groups = ("2093,2130,2167,2204,2241,2317", "1552,1553,1554")
        rows = self.query("--ids", ",".join(groups) + ",2092,2564")
        for ids in groups:
            focus = io.StringIO()
            with patch("sys.argv", ["catalog", "--focus", "--ids", ids]), contextlib.redirect_stdout(focus):
                catalog.main()
            selected = set(map(int, ids.split(",")))
            self.assertEqual({i for i, r in rows.items() if re.search(focus.getvalue().strip(), r["spec"])}, selected)
            for i in selected:
                self.assertEqual(rows[i]["setup"], "fixture")
                self.assertEqual(rows[i]["assessed_outcome"], "incompatible")
                self.assertIn("heartbeat", rows[i]["setup_note"])
        for ids in ("2093,1552", "2093,2092", "1554,2564", "2564,2364", "2093,2064"):
            with self.subTest(ids=ids), patch("sys.argv", ["catalog", "--focus", "--ids", ids]), \
                    contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                catalog.main()

    def test_selinux_device_restarts_need_a_dedicated_registered_device(self):
        rows = self.query("--ids", "2050,2051,2052,2053,2064")
        focus = io.StringIO()
        with patch("sys.argv", ["catalog", "--focus", "--ids", "2050,2051,2052,2053"]), contextlib.redirect_stdout(focus):
            catalog.main()
        self.assertEqual({i for i, r in rows.items() if re.search(focus.getvalue().strip(), r["spec"])},
                         set(range(2050, 2054)))
        for i in range(2050, 2054):
            self.assertIn("filesystem UUID", rows[i]["setup_note"])
        with patch("sys.argv", ["catalog", "--focus", "--ids", "2050,2064"]), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            catalog.main()

    def test_native_nfs_is_limited_to_the_reopened_inventory(self):
        rows = self.query()
        with catalog.CATALOG.with_name("nonconformance-revisit-v1.37.3.csv").open() as source:
            original = {int(i) for r in csv.DictReader(source) if r["area"] == "NFS" for i in r["ids"].split(",")}
        fixtures = {"nfs-outage", "external-provisioner-rbac", "nfs-static", "nfs-static-restart"}
        fixtures.update(f"nfs{v}-{mode}" for v in (3, 4) for mode in ("native", "worker-restart", "cri-recovery"))
        self.assertEqual({i for i, row in rows.items() if catalog.selection_fixture(row) in fixtures}, original)
        self.assertEqual({i for i in original if rows[i]["setup"] == "fixture"}, original - {1533})
        self.assertEqual(rows[1533]["setup"], "extension")
        self.assertIn("vers=3", rows[2359]["setup_note"])
        self.assertIn("vers=4.0", rows[2422]["setup_note"])
        self.assertIn("heartbeat", rows[2427]["setup_note"])
        for i in (2343, 2406):
            self.assertIn("crictl", rows[i]["setup_note"])
            self.assertIn("--node-dir=/var/lib/kubelet", rows[i]["setup_note"])
            self.assertIn("restored bind", rows[i]["setup_note"])
        for i in (1073, 1074):
            self.assertIn("early cleanup fails", rows[i]["setup_note"])
        for i in (2387, 2450):
            self.assertIn("FailedMount", rows[i]["setup_note"])
        for ids in ("2359,2422", "2359,2364", "2343,2359", "2343,2406", "2329,1533", "2364,2427", "2330"):
            with self.subTest(ids=ids), patch("sys.argv", ["catalog", "--focus", "--ids", ids]), \
                    contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                catalog.main()

    def test_registered_nfs_export_runs_each_protocol_separately(self):
        for first in (2360, 2423):
            ids = ",".join(str(first + i) for i in range(4))
            with patch("sys.argv", ["catalog", "--focus", "--ids", ids]), contextlib.redirect_stdout(io.StringIO()):
                catalog.main()
        for ids in ("2360,2423", "2360,2328", "2423,2577", "2360,2050"):
            with self.subTest(ids=ids), patch("sys.argv", ["catalog", "--focus", "--ids", ids]), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                catalog.main()

    def test_registered_iscsi_restarts_exclude_other_storage(self):
        with patch("sys.argv", ["catalog", "--focus", "--ids", "1997,1998,1999,2000"]), contextlib.redirect_stdout(io.StringIO()):
            catalog.main()
        for ids in ("1955,1957", "1996", "1972", "1958,1959,1960"):
            with patch("sys.argv", ["catalog", "--focus", "--ids", ids]), contextlib.redirect_stdout(io.StringIO()):
                catalog.main()
        for ids in ("1996,1997", "1996,1972", "1972,1960", "1961", "1997,2050", "1997,2360"):
            with self.subTest(ids=ids), patch("sys.argv", ["catalog", "--focus", "--ids", ids]), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                catalog.main()

    def test_local_loop_controls_require_a_bound_filesystem_claim(self):
        rows = self.query("--ids", "2025,2026,2064,2065")
        focus = io.StringIO()
        with patch("sys.argv", ["catalog", "--focus", "--ids", "2064,2065"]), contextlib.redirect_stdout(focus):
            catalog.main()
        self.assertEqual({i for i, r in rows.items() if re.search(focus.getvalue().strip(), r["spec"])},
                         {2064, 2065})
        for i in (2064, 2065):
            self.assertEqual(rows[i]["assessed_outcome"], "incompatible")
            self.assertEqual(rows[i]["setup"], "fixture")
        raw = io.StringIO()
        with patch("sys.argv", ["catalog", "--focus", "--ids", "2025,2026"]), contextlib.redirect_stdout(raw):
            catalog.main()
        self.assertEqual({i for i, r in rows.items() if re.search(raw.getvalue().strip(), r["spec"])},
                         {2025, 2026})
        for i in (2025, 2026):
            self.assertEqual(rows[i]["assessed_outcome"], "incompatible")
            self.assertEqual(rows[i]["extensions"], "Registered local Block device")
        for ids in ("2025,2064", "2026,2065", "2027,2615", "2027,2015", "2064,1536", "2065,2328"):
            with self.subTest(ids=ids), patch("sys.argv", ["catalog", "--focus", "--ids", ids]), \
                    contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                catalog.main()

    def test_unclaimed_nfs_timestamp_needs_no_client_mount(self):
        rows = self.query("--ids", "2576,2577,2578")
        focus = io.StringIO()
        with patch("sys.argv", ["catalog", "--focus", "--ids", "2577"]), contextlib.redirect_stdout(focus):
            catalog.main()
        self.assertEqual([i for i, r in rows.items() if re.search(focus.getvalue().strip(), r["spec"])], [2577])
        self.assertEqual(rows[2577]["setup"], "fixture")
        self.assertEqual(rows[2577]["assessed_outcome"], "incompatible")
        for ids in ("2576,2577", "2577,2578", "2577,2328", "2577,2064"):
            with self.subTest(ids=ids), patch("sys.argv", ["catalog", "--focus", "--ids", ids]), \
                    contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                catalog.main()

    def test_full_inventory_and_bundled_evidence(self):
        rows = self.query()
        self.assertEqual(set(rows), set(range(2744)))
        self.assertEqual({r["setup"] for r in rows.values()}, set(catalog.setup.SETUPS))
        for i, row in rows.items():
            self.assertTrue(row["setup_note"], i)
            if row["setup"] == "extension":
                self.assertTrue(row["extensions"], i)
            native = row["profile"] in ("bundled", "zones") or i in (732, 733)
            driver_free = i in (59, 934, 935) or 955 <= i <= 988 or 999 <= i <= 1001 or 1120 <= i <= 1122
            if driver_free:
                self.assertEqual((row["setup"], row["extensions"]), ("bundled", ""), i)
            expected = (native or driver_free) and row["x86_64"] == "passed"
            self.assertEqual(row["bundled_pass"], "yes" if expected else "unproven", i)
            if expected:
                self.assertEqual((row["setup"], row["extensions"]), ("bundled", ""), i)
        self.assertEqual(set(self.query("--bundled-pass")),
                         {i for i, r in rows.items() if r["bundled_pass"] == "yes"})

    def test_pinned_requirements_fail_closed(self):
        rows = self.query()
        self.assertEqual(catalog.setup.HOSTPATH_EXCLUSIONS,
                         {i for i, r in rows.items() if r["requirement"].startswith("Upstream csi-hostpath skips")})
        with patch.object(catalog.nc, "INVENTORY_SHA256", "another version"):
            with self.assertRaisesRegex(ValueError, "review deployment requirements"):
                catalog.setup.annotate(rows[0])

    def test_setup_and_outcome_are_independent(self):
        rows = self.query("--ids", "59,198,732,980,1039,1087,1121,1299,1534,1543,1773,2085,2709")
        self.assertEqual(rows[198]["setup"], "fixture")
        self.assertEqual(rows[198]["bundled_pass"], "unproven")
        for i in (732, 980, 1087, 1543):
            self.assertEqual(rows[i]["bundled_pass"], "yes")
        self.assertIn("containerd", rows[1543]["prior_other"])
        for i in (59, 1121):
            self.assertEqual(rows[i]["setup"], "bundled")
            self.assertEqual(rows[i]["bundled_pass"], "unproven")
        self.assertEqual(rows[1121]["suites"], "csi-absent")
        self.assertIn("DRA test driver", rows[1039]["extensions"])
        self.assertIn("CSI hostpath", rows[1299]["extensions"])
        self.assertEqual(rows[1534]["x86_64"], "passed")
        self.assertEqual(rows[1534]["assessed_outcome"], "unverified")
        self.assertEqual(rows[1773]["setup"], "excluded")
        self.assertEqual(rows[2085]["bundled_pass"], "unproven")
        self.assertEqual(rows[2709]["setup"], "windows")

    def test_filter_intersection_and_explicit_report_selection(self):
        rows = self.query("--extension", "cSi HOSTPATH", "--setup", "extension",
                          "--status", "passed", "--ids", "1299,1300,980")
        self.assertEqual(list(rows), [1299])
        for args in (["--ids", "1299", "--focus", "--bundled-pass"],
                     ["--check-inventory", "report", "--setup", "bundled"],
                     ["--ids", "980", "--check-live", "report", "--extension", "DRA"],
                     ["--extension", "  "], ["--setup", "windows", "--bundled-pass"]):
            with self.subTest(args=args), patch("sys.argv", ["catalog", *args]), \
                    contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as stop:
                catalog.main()
            self.assertEqual(stop.exception.code, 2)


class CatalogTests(unittest.TestCase):
    def test_checked_in_inventory(self):
        with catalog.CATALOG.open(newline="") as source:
            rows = list(csv.DictReader(source))
        catalog.validate(rows)
        self.assertEqual(len(rows), 2744)
        self.assertEqual(sum(row["phase"] == "serial" for row in rows), 364)
        self.assertEqual(sum(bool(row["junit_suffix"]) for row in rows), 28)
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            catalog.validate(rows[1:])

    def test_recurring_checks_have_results_for_the_requested_fixture(self):
        groups = catalog.nc.suites()
        with catalog.CATALOG.open(newline="") as source:
            for row in csv.DictReader(source):
                evidence = {row["profile"]: row["x86_64"]}
                for item in row["prior_other"].split():
                    profile, _, verdict = item.split(":")
                    self.assertNotIn(profile, evidence)
                    evidence[profile] = verdict
                for key in row["suites"].split():
                    with self.subTest(suite=key, case=row["id"]):
                        profile = groups[key]["profile"]
                        # These negative controls were recorded before CSI became
                        # a default. Keep the csi-mock failures on their original fixture.
                        if key == "csi-absent" and profile not in evidence:
                            self.assertEqual(profile, "bundled")
                            self.assertIn(row["id"], {"1120", "1121", "1122"})
                            self.assertEqual(evidence.get("csi-mock"), "failed")
                        else:
                            self.assertIn(evidence.get(profile), {"passed", "failed", "mixed"})

    def test_emptydir_default_mode_control_uses_bundled_linux(self):
        with catalog.CATALOG.open(newline="") as source:
            rows = [catalog.setup.annotate(row) for row in csv.DictReader(source)
                    if row["profile"] == "unsupported"]
        self.assertEqual([r["id"] for r in rows if r["setup"] == "bundled"], ["1536"])
        control = next(r for r in rows if r["id"] == "1536")
        self.assertEqual((control["x86_64"], control["bundled_pass"]), ("incompatible", "unproven"))
        focus = io.StringIO()
        with patch("sys.argv", ["catalog", "--focus", "--ids", "1536"]), contextlib.redirect_stdout(focus):
            catalog.main()
        self.assertEqual([r["id"] for r in rows if re.search(focus.getvalue().strip(), r["spec"])], ["1536"])

    def test_focus_is_explicit_and_requires_one_compatible_fixture(self):
        for ids in ("", "181,181", "2744", "181,1299", "316", "1537", "1538", "1536,1538"):
            err = io.StringIO()
            with self.subTest(ids=ids), patch("sys.argv", ["catalog", "--focus", "--ids", ids]), \
                    contextlib.redirect_stderr(err):
                with self.assertRaises(SystemExit) as stop:
                    catalog.main()
                self.assertEqual(stop.exception.code, 2)
                self.assertIn("error:", err.getvalue())

    def test_prior_results_match_the_same_fixture_and_revision(self):
        ledger = catalog.CATALOG.with_name(f"nonconformance-results-{catalog.nc.VERSION}.csv")
        with ledger.open(newline="") as source:
            by_name = {(r["spec"], r["profile"]): r for r in csv.DictReader(source)}
        with catalog.CATALOG.open(newline="") as source:
            for row in csv.DictReader(source):
                if row["batch"] != "prior":
                    continue
                previous = by_name[row["spec"], row["profile"]][row["revision"]]
                outcomes = {v.split(":")[-1] for v in previous.split()} & {"passed", "failed"}
                expected = {"passed", "failed"} if row["x86_64"] == "mixed" else {row["x86_64"]}
                self.assertEqual(outcomes, expected, row["id"])

    def test_no_blanket_success_or_unexplained_skip(self):
        row = dict(id="0", priority="P0", profile="bundled", spec="[sig-test] fixture",
                   phase="parallel", source="test/e2e/example.go:1", requirement="A fixture",
                   arm64="passed", arm64_hpa="builtin", arm64_retry="",
                   junit_suffix="", suites="", x86_64="passed", revision="123abcde", batch="test", note="")
        with patch.object(catalog.nc, "check_inventory"):
            catalog.validate([row])
            for edit in (dict(id="5"), dict(phase="serial"), dict(requirement=""),
                         dict(junit_suffix=" [new]"), dict(profile=""), dict(priority=""),
                         dict(suites="wrong"), dict(x86_64="pending"), dict(x86_64="skipped"), dict(batch=""),
                         dict(x86_64="incompatible"), dict(revision="")):
                with self.subTest(edit=edit), self.assertRaises(ValueError):
                    catalog.validate([{**row, **edit}])


class CatalogReportTests(unittest.TestCase):
    write_junit = fixtures.ReportTests.write_junit

    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        (self.root / "preflight").mkdir()
        self.row = dict(source="test/e2e/example.go:1", spec="[sig-node] example [KubeletMinVersion:1.35]", phase="parallel",
                        junit_suffix="[kubelet: [>=1.35]]")
        self.name = catalog.junit_name(self.row)
        (self.root / "list-tests.txt").write_text(f"header\n    k8s.io/kubernetes/{self.row['source']}: {self.row['spec']}\n")
        run = {**fixtures.RUN, "mode": "diagnostic", "parallel_workers": 1,
               "client_platform": "linux-amd64",
               "checksums": catalog.RELEASES[catalog.nc.VERSION]["linux-amd64"]}
        (self.root / "run.json").write_text(json.dumps(run))
        (self.root / "selection.json").write_text(json.dumps({"parallel": [self.name], "serial": []}))
        pins = patch.object(catalog.reports, "check_inventory")
        pins.start()
        self.addCleanup(pins.stop)
        for phase, state in (("parallel", "passed"), ("serial", "skipped")):
            self.write_junit(f"preflight/{phase}", (self.name, state), dry_run=True)

    def test_live_requires_exact_names_and_a_completed_pass(self):
        # Fixture helper records two parallel workers on live reports.
        run_path = self.root / "run.json"
        run = json.loads(run_path.read_text())
        run_path.write_text(json.dumps({**run, "parallel_workers": 2}))
        def check():
            catalog.check_report(self.root, [self.row], live=True)

        with self.assertRaises(ValueError):
            check()
        self.write_junit("parallel", (self.name, "passed"))
        check()
        for cases in ([(self.name, "skipped")], [(self.name, "failed")],
                      [(self.row["spec"], "passed")], [(self.name, "passed")] * 2):
            self.write_junit("parallel", *cases)
            with self.assertRaises(ValueError):
                check()
        with self.assertRaises(ValueError):
            catalog.check_report(self.root, [self.row], live=False)

    def test_mismatched_client_or_nonzero_process_fails_with_green_junit(self):
        path = self.root / "run.json"
        run = {**json.loads(path.read_text()), "parallel_workers": 2}
        self.write_junit("parallel", (self.name, "passed"))
        for change in ({"mode": "unknown"}, {"checksums": {}}, {"exit_codes": {}}, {"exit_codes": {"parallel": 1}}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                path.write_text(json.dumps({**run, **change}))
                catalog.check_report(self.root, [self.row], live=True)

    def test_dry_run_never_counts_as_a_live_pass(self):
        run_path = self.root / "run.json"
        run_path.write_text(json.dumps({**json.loads(run_path.read_text()), "mode": "list-only"}))
        catalog.check_report(self.root, [self.row], live=False)
        with self.assertRaises(ValueError):
            catalog.check_report(self.root, [self.row], live=True)
        with self.assertRaises(ValueError):
            catalog.check_report(self.root, [{**self.row, "junit_suffix": ""}], live=False)
