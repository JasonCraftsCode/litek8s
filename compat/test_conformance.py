"""Offline runner fixtures. Run with python3 -m unittest discover -s compat -p test_conformance.py."""

from contextlib import redirect_stdout
import csv
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

import conformance_runner as runner
import conformance_summary as reporter
import nonconformance

PARALLEL = "[sig-network] Services should serve traffic [Conformance]"
SERIAL = "[sig-node] Nodes [Serial] should restart one pod [Conformance]"
FOCUSED = '[sig-node] DRA diagnostic [kubelet: [>=1.34]]'
SELECTION = {"parallel": [PARALLEL], "serial": [SERIAL]}
RUN = {
    "mode": "qualification",
    "target": "fixture",
    "suite_version": "v1.37.3",
    "seed": 123,
    "parallel_workers": 2,
    "exit_codes": {"parallel": 0, "serial": 0},
}


class ReportTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        pins = patch.object(reporter, "inventory", return_value=[PARALLEL, SERIAL])
        pins.start()
        self.addCleanup(pins.stop)
        self.write_junit("parallel", (PARALLEL, "passed"), (SERIAL, "skipped"))
        self.write_junit("serial", (PARALLEL, "skipped"), (SERIAL, "passed"))

    def write_junit(self, phase, *results, suite_succeeded=True, dry_run=False):
        skipped = sum(state == "skipped" for _, state in results)
        failed = sum(state == "failed" for _, state in results)
        path = self.root / phase / "junit_01.xml"
        path.parent.mkdir(exist_ok=True)
        xml = ET.Element("testsuites", tests=str(len(results)), failures=str(failed),
                         errors="0", disabled=str(skipped))
        suite = ET.SubElement(xml, "testsuite", tests=str(len(results)), failures=str(failed),
                              errors="0", skipped=str(skipped), disabled="0")
        props = ET.SubElement(suite, "properties")
        for name, value in {
            "SuiteSucceeded": str(suite_succeeded).lower(),
            "SpecialSuiteFailureReason": "" if suite_succeeded else "BeforeSuite failed",
            "DryRun": str(dry_run).lower(),
            "ParallelTotal": "2" if phase == "parallel" else "1",
            "RandomSeed": "123",
        }.items():
            ET.SubElement(props, "property", name=name, value=value)
        for name, state in results:
            tc = ET.SubElement(suite, "testcase", name=f"[It] {name}", status=state)
            if state == "skipped":
                ET.SubElement(tc, "skipped", message="skipped")
            if state == "failed":
                ET.SubElement(tc, "failure").text = "service did not answer"
        ET.ElementTree(xml).write(path)
        return path

    def report(self, run=RUN, selection=SELECTION):
        rows, problems, failed = reporter.summarize(self.root, run, selection)
        stdout = io.StringIO()
        with redirect_stdout(stdout):
            reporter.print_summary(run, selection, rows, problems, failed)
        return failed, stdout.getvalue()

    def test_successful_split_counts_each_selected_spec_once_and_keeps_raw_reports(self):
        before = {p: p.read_bytes() for p in self.root.rglob("*.xml")}
        failed, result = self.report()
        self.assertFalse(failed)
        self.assertIn("2/2 passed", result)
        self.assertIn("Qualification passed", result)
        self.assertEqual(before, {p: p.read_bytes() for p in self.root.rglob("*.xml")})

    def test_early_abort_without_report_fails_and_lists_missing_case(self):
        (self.root / "parallel" / "junit_01.xml").unlink()
        failed, result = self.report({**RUN, "exit_codes": {"parallel": 7, "serial": 0}})
        self.assertTrue(failed)
        self.assertIn("parallel process exited 7", result)
        self.assertIn("parallel JUnit", result)
        self.assertIn(f"(parallel) {PARALLEL}", result)
        self.assertIn("1 missing", result)

    def test_nonzero_exit_fails_even_if_junit_lists_all_passes(self):
        failed, result = self.report({**RUN, "exit_codes": {"parallel": 0, "serial": 1}})
        self.assertTrue(failed)
        self.assertIn("2/2 passed", result)
        self.assertIn("serial process exited 1", result)

    def test_suite_abort_report_fails_even_with_zero_exit(self):
        self.write_junit("parallel", (PARALLEL, "skipped"), suite_succeeded=False)
        failed, result = self.report()
        self.assertTrue(failed)
        self.assertIn("BeforeSuite failed", result)

    def test_runtime_skip_fails_even_when_other_phase_also_lists_skip(self):
        self.write_junit("serial", (SERIAL, "skipped"))
        failed, result = self.report()
        self.assertTrue(failed)
        self.assertIn("1 skipped", result)
        self.assertIn(f"(serial) {SERIAL}", result)

    def test_named_non_conformance_suite_fails_on_skip_or_missing_selection(self):
        run = {**RUN, "mode": "diagnostic", "non_conformance": "dra"}
        selection = {"parallel": [FOCUSED], "serial": []}
        with patch.object(nonconformance, "suite", return_value={"specs": [FOCUSED]}):
            self.write_junit("parallel", (FOCUSED, "passed"))
            self.assertFalse(self.report(run, selection)[0])
            self.write_junit("parallel", (FOCUSED, "skipped"))
            self.assertTrue(self.report(run, selection)[0])
            self.assertTrue(self.report(run, {"parallel": [], "serial": []})[0])

    def test_incomplete_report_fails_even_with_successful_exit_and_consistent_counts(self):
        self.write_junit("parallel", (SERIAL, "skipped"))
        failed, result = self.report()
        self.assertTrue(failed)
        self.assertIn("1 missing", result)
        self.assertIn(f"(parallel) {PARALLEL}", result)

    def test_malformed_xml_and_wrong_counts_fail(self):
        path = self.root / "parallel" / "junit_01.xml"
        for contents in (b"<testsuites>", path.read_bytes().replace(b'tests="2"', b'tests="3"')):
            with self.subTest(contents=contents[:40]):
                path.write_bytes(contents)
                failed, result = self.report()
                self.assertTrue(failed)
                self.assertIn("parallel JUnit", result)

    def test_dry_run_report_cannot_qualify(self):
        self.write_junit("parallel", (PARALLEL, "passed"), dry_run=True)
        failed, result = self.report()
        self.assertTrue(failed)
        self.assertIn("JUnit reports DryRun='true'", result)

    def test_non_selected_pass_and_duplicate_results_fail(self):
        self.write_junit("parallel", (PARALLEL, "passed"), (PARALLEL, "passed"), (SERIAL, "passed"))
        failed, result = self.report()
        self.assertTrue(failed)
        self.assertIn(f"duplicate results for {PARALLEL}", result)
        self.assertIn(f"unexpected passed result for {SERIAL}", result)

    def test_focused_non_conformance_failures_are_visible(self):
        self.write_junit("parallel", (FOCUSED, "failed"), (SERIAL, "skipped"), suite_succeeded=False)
        failed, result = self.report(
            {**RUN, "mode": "diagnostic", "exit_codes": {"parallel": 1}}, {"parallel": [FOCUSED]}
        )
        self.assertTrue(failed)
        self.assertIn(f"(parallel) {FOCUSED}", result)
        self.assertIn("service did not answer", result)

    def test_list_tests_matches_complete_names_and_rejects_duplicates(self):
        path = self.root / "list-tests.txt"
        prefix = reporter.LIST_HEADER + "\n"
        first = f"    k8s.io/kubernetes/test/test.go:42: {PARALLEL}\n"
        second = f"    k8s.io/kubernetes/test/test.go:50: {SERIAL}\n"
        path.write_text(prefix + first + second)
        reporter.check_inventory("v1.37.3", path)
        for changed in (first + first + second, first.replace("[Conformance]", "[Conformance] extra") + second):
            with self.subTest(changed=changed):
                path.write_text(prefix + changed)
                with self.assertRaisesRegex(ValueError, "unexpected/duplicate 1"):
                    reporter.check_inventory("v1.37.3", path)

    def test_runner_collects_serial_after_parallel_failure(self):
        out = self.root / "run"
        args = ["runner", "--version", "v1.37.3", "--qualify", "--revision", "abc123", "--build-flags", "release",
                "--runtime", "crun", "--network-profile", "bundled", "--nodes", "2",
                "--seed", "123", "--out", str(out)]

        def capture_phase(command, log):
            phase = log.parent.name
            log.parent.mkdir()
            log.write_text(f"{phase} log\n")
            raw = (self.root / phase / "junit_01.xml").read_bytes()
            log.with_name("junit_01.xml").write_bytes(raw)
            return 4 if phase == "parallel" else 0

        with patch("sys.argv", args), patch.object(runner, "tools", return_value=self.root), \
                patch.object(runner, "preflight", return_value=SELECTION), \
                patch.object(runner, "cluster_metadata", return_value=(2, "linux-amd64")), \
                patch.object(runner, "capture", side_effect=capture_phase), redirect_stdout(io.StringIO()):
            self.assertEqual(1, runner.main())
        report = (out / "summary.md").read_text()
        self.assertIn("parallel process exited 4", report)
        self.assertIn("2/2 passed", report)
        self.assertIn("Node count: 2", report)
        self.assertEqual("serial log\n", (out / "serial" / "e2e.log").read_text())
        self.assertEqual({"parallel": 4, "serial": 0}, json.loads((out / "run.json").read_text())["exit_codes"])


class ProfileTests(unittest.TestCase):
    def setUp(self):
        self.settings = {
            "storageReady": True, "storageBackend": "wal", "scheduler": "builtin",
            "networkProfile": "builtin/builtin", "serviceDataplane": "builtin",
            "hpaController": "builtin", "enableCsi": True, "enableDra": True,
        }
        self.node = {"status": {
            "nodeInfo": {"operatingSystem": "linux", "containerRuntimeVersion": "crun://1.14"},
            "conditions": [{"type": "Ready", "status": "True"}],
        }}
        self.node["metadata"] = {"annotations": {"litek8s.dev/plugin-capabilities": json.dumps({
            "csi": True, "dra": True, "devicePlugins": True})}}
        self.slices = []
        self.nodes = [self.node] * 3
        self.sc = {"metadata": {"annotations": {"storageclass.kubernetes.io/is-default-class": "true"}},
                   "provisioner": "litek8s.dev/local-path"}
        self.registrations = []

    def get(self, resource, *args):
        return {"--raw": self.settings, "storageclass": {"items": [self.sc]},
                "resourceslices.resource.k8s.io": {"items": self.slices},
                "csinode": {"items": self.registrations}}[resource]

    def test_bundled_requires_ready_linux_nodes_and_builtin_networking(self):
        nonconformance.check_fixture("bundled", self.nodes, self.get)
        with self.assertRaisesRegex(ValueError, "three Linux nodes"):
            nonconformance.check_fixture("bundled", self.nodes[:1], self.get)
        self.settings["networkProfile"] = "runtime/none"
        with self.assertRaisesRegex(ValueError, "networkProfile"):
            nonconformance.check_fixture("bundled", self.nodes, self.get)
        with self.assertRaisesRegex(ValueError, "containerd"):
            nonconformance.check_fixture("containerd", self.nodes, self.get)
        self.node["status"]["nodeInfo"]["containerRuntimeVersion"] = "containerd://2"
        nonconformance.check_fixture("containerd", self.nodes, self.get)
        self.node["status"]["conditions"][0]["status"] = "False"
        with self.assertRaisesRegex(ValueError, "Ready"):
            nonconformance.check_fixture("containerd", self.nodes, self.get)

    def test_plugins_must_be_provisioned(self):
        self.settings["enableDra"] = False
        for profile in ["dra", "csi"]:
            with self.assertRaisesRegex(ValueError, "enable"):
                nonconformance.check_fixture(profile, self.nodes, self.get)
        self.settings["enableDra"] = True
        nonconformance.check_fixture("dra", self.nodes, self.get)
        self.slices.append({"spec": {"driver": "unrelated"}})
        with self.assertRaisesRegex(ValueError, "DRA inventory"):
            nonconformance.check_fixture("dra", self.nodes, self.get)
        self.slices.clear()
        with self.assertRaisesRegex(ValueError, "default provisioner"):
            nonconformance.check_fixture("csi", self.nodes, self.get)
        self.sc["provisioner"] = "hostpath.csi.k8s.io"
        with self.assertRaisesRegex(ValueError, "CSINode"):
            nonconformance.check_fixture("csi", self.nodes, self.get)
        self.registrations.append({"spec": {"drivers": [{"name": self.sc["provisioner"]}]}})
        nonconformance.check_fixture("csi", self.nodes, self.get)

    def test_absent_driver_requires_empty_inventory_and_capable_nodes(self):
        self.assertEqual(len(nonconformance.suite("v1.37.3", "csi-absent")["specs"]), 3)
        self.registrations.append({"spec": {"drivers": [{"name": "unexpected"}]}})
        with self.assertRaisesRegex(ValueError, "CSINode"):
            nonconformance.check_fixture("bundled", self.nodes, self.get)
        self.registrations.clear()
        self.node["metadata"]["annotations"].clear()
        with self.assertRaisesRegex(ValueError, "capabilities"):
            nonconformance.check_fixture("bundled", self.nodes, self.get)

    def test_unexpected_device_resource_fails_the_empty_inventory(self):
        self.node["status"]["allocatable"] = {"example.com/resource": "2"}
        with self.assertRaisesRegex(ValueError, "extended resource"):
            nonconformance.check_fixture("bundled", self.nodes, self.get)

    def test_spec18_baseline_checks_binary_node_uids_and_csi_reports(self):
        ids = {f"lk{n}": f"node-{n}" for n in range(1, 4)}
        nodes = [{"status": self.node["status"], "metadata": {
            "name": name, "uid": uid, "annotations": {"resource.litek8s.dev/dra-node": "true"},
        }} for name, uid in ids.items()]
        with tempfile.TemporaryDirectory() as tmp, patch.dict("os.environ", {"BENCH_WORK": tmp}, clear=True):
            root = Path(tmp)
            binary = root / "litek8s"
            binary.write_bytes(b"test")
            (root / "spec12-profile").write_text("bundled\n")
            (root / "spec12-cluster.uid").write_text("cluster\n")
            args = ("bundled", nodes, lambda *_: {"metadata": {"uid": "cluster"}},
                    root / "spec12.kubeconfig", binary, root)
            with patch.object(nonconformance.subprocess, "check_output", return_value="stale"):
                with self.assertRaisesRegex(ValueError, "binary"):
                    nonconformance.baseline_nodes(*args)
            with patch.object(nonconformance.subprocess, "check_output", return_value=runner.sha256(binary)) as ssh:
                self.assertEqual(nonconformance.baseline_nodes(*args), ids)
                self.assertEqual(ssh.call_count, 3)
            (root / "spec12-cluster.uid").write_text("other\n")
            with self.assertRaisesRegex(ValueError, "cluster identity"):
                nonconformance.baseline_nodes(*args)
        with self.assertRaisesRegex(ValueError, "CSINode"):
            nonconformance.check_fixture("bundled", nodes, self.get, ids)
        self.registrations = [{"metadata": {"name": name, "ownerReferences": [{"kind": "Node", "uid": uid}]},
                               "spec": {"drivers": []}} for name, uid in ids.items()]
        nonconformance.check_fixture("bundled", nodes, self.get, ids)
        with self.assertRaisesRegex(ValueError, "capabilities"):
            nonconformance.check_fixture("bundled", nodes, self.get)
        nodes[0]["metadata"]["uid"] = "replaced"
        with self.assertRaisesRegex(ValueError, "baseline node identity"):
            nonconformance.check_fixture("bundled", nodes, self.get, ids)

    def test_requires_explicit_cluster_and_immutable_selection(self):
        base = ["runner", "--non-conformance", "bundled-regressions"]
        for options in ([], ["--list-only", "--focus", "anything"], ["--list-only", "--skip", "one"],
                        ["--list-only", "--qualify"], ["--list-only", "--no-serial"],
                        ["--list-only", "--version", "v1.33.13"]):
            with self.subTest(options=options), patch("sys.argv", base + options), \
                    patch.dict("os.environ", {}, clear=True), patch("sys.stderr", io.StringIO()):
                with self.assertRaises(SystemExit):
                    runner.arguments()
        with patch("sys.argv", base + ["--list-only"]):
            self.assertEqual(1, runner.arguments().nodes)

    def test_inventory_preserves_unselected_names_and_cross_profile_coverage(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "inventory.csv"
            names = [FOCUSED, "[sig-storage] something else [Serial]"]
            with patch.object(nonconformance, "suites", return_value={
                "bundled": {"priority": "P0", "specs": [FOCUSED]},
                "plugin": {"priority": "P1", "specs": [FOCUSED]},
            }):
                nonconformance.write_inventory(path, names)
            with path.open() as out:
                rows = list(csv.DictReader(out))
            self.assertEqual([r["spec"] for r in rows], names)
            self.assertEqual((rows[0]["P0"], rows[0]["P1"]), ("bundled", "plugin"))
            self.assertEqual((rows[1]["phase"], rows[1]["P1"]), ("serial", ""))

    def test_case_export_preserves_process_failure_and_skips(self):
        run = {**RUN, "non_conformance": "csi", "revision": "abc123"}
        cases = [("parallel", reporter.Case(name, state, "", True)) for name, state in
                 zip(nonconformance.suites()["csi"]["specs"], ("passed", "skipped", "missing"))]
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "cases.csv"
            nonconformance.write_results(path, run, cases, True)
            with path.open() as out:
                rows = list(csv.DictReader(out))
            self.assertEqual([r["status"] for r in rows], ["passed", "skipped", "missing"])
            self.assertEqual({r["suite_verdict"] for r in rows}, {"failed"})

    def test_manifest_detects_name_and_phase_drift(self):
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            nonconformance.check_inventory([FOCUSED])
        for key, suite in nonconformance.suites().items():
            selection = {"parallel": [], "serial": []}
            for name in suite["specs"]:
                selection["serial" if "[Serial]" in name else "parallel"].append(name)
            reporter.check_split(nonconformance.VERSION, selection, key)
            phase = "parallel" if selection["parallel"] else "serial"
            selection[phase].pop()
            with self.assertRaisesRegex(ValueError, "missing 1"):
                reporter.check_split(nonconformance.VERSION, selection, key)


class RunnerTests(unittest.TestCase):
    def test_local_provider_is_explicit_and_consistent_across_phases(self):
        for options, provider in [([], "skeleton"), (["--provider=local"], "local")]:
            with patch("sys.argv", ["runner", "--focus", "kubelet restart", *options]), \
                    patch.dict("os.environ", {"KUBECONFIG": "fixture"}):
                args = runner.arguments()
            for phase in runner.PHASES:
                for dry_run in (True, False):
                    command = runner.phase_command(Path("bin"), args, phase, Path("report"),
                                                   kubeconfig="fixture", dry_run=dry_run)
                    flags = command[command.index("--") + 1:]
                    self.assertEqual([f for f in flags if f.startswith("--provider=")], [f"--provider={provider}"])

    def test_local_provider_requires_focused_diagnostic_and_explicit_live_fixture(self):
        for options in ([], ["--qualify"], ["--focus", runner.DEFAULT_FOCUS], ["--focus", "restart"],
                        ["--non-conformance", next(iter(nonconformance.suites())), "--list-only"]):
            with patch("sys.argv", ["runner", "--provider=local", *options]), \
                    patch.dict("os.environ", {}, clear=True), patch("sys.stderr", new_callable=io.StringIO) as err:
                with self.assertRaises(SystemExit):
                    runner.arguments()
                self.assertIn("--provider=local requires", err.getvalue())

    def test_node_distro_reaches_e2e_only_when_requested(self):
        for options in ([], ["--node-os-distro=ubuntu"]):
            with patch("sys.argv", ["runner", "--focus", "AppArmor", *options]):
                args = runner.arguments()
            for dry_run in (True, False):
                command = runner.phase_command(Path("bin"), args, "parallel", Path("report"),
                                               kubeconfig="config", dry_run=dry_run)
                flags = command[command.index("--") + 1:]
                self.assertEqual([flag for flag in flags if flag.startswith("--node-os-distro")], options)

    def test_corrupt_cache_cannot_be_used(self):
        with tempfile.TemporaryDirectory() as work:
            artifact = Path(work) / "archive"
            artifact.write_bytes(b"verified artifact")
            expected = runner.sha256(artifact)
            runner.download("https://unused.invalid", artifact, expected)
            artifact.write_bytes(b"tampered archive")
            with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
                runner.download("https://unused.invalid", artifact, expected)

    def test_qualify_rejects_a_focused_run_before_download(self):
        with patch("sys.argv", ["runner", "--qualify", "--focus", "a case"]), redirect_stdout(io.StringIO()):
            with patch("sys.stderr", new_callable=io.StringIO) as stderr:
                with self.assertRaises(SystemExit) as exit_code:
                    runner.arguments()
                self.assertEqual(2, exit_code.exception.code)
                self.assertIn("requires the full suite", stderr.getvalue())

    def test_default_and_legacy_version_override(self):
        with patch("sys.argv", ["runner"]):
            with patch.dict("os.environ", {}, clear=True):
                self.assertEqual("v1.37.3", runner.arguments().version)
            with patch.dict("os.environ", {"CONFORMANCE_VERSION": "v1.33.13"}):
                self.assertEqual("v1.33.13", runner.arguments().version)
                with patch("sys.argv", ["runner", "--version", "v1.37.3"]):
                    self.assertEqual("v1.37.3", runner.arguments().version)


if __name__ == "__main__":
    unittest.main()
