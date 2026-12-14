#!/usr/bin/env python3
"""Summarize retained Kubernetes e2e JUnit and evaluate the qualification gate."""

import argparse
from collections import Counter, defaultdict
from dataclasses import dataclass
import json
from pathlib import Path
import re
import xml.etree.ElementTree as ET

import nonconformance

DATA = Path(__file__).with_name("conformance-data")
PHASES = ("parallel", "serial")
CONFORMANCE = "[Conformance]"
SERIAL = "[Serial]"
LIST_HEADER = "The following spec names can be used with 'ginkgo run --focus/skip':"
LIST_ENTRY = re.compile(r"    .+?:\d+: (.+)")


def inventory(version):
    names = json.loads((DATA / f"{version}.json").read_text())
    if not names or len(names) != len(set(names)) or any(CONFORMANCE not in n for n in names):
        raise ValueError(f"{version}: invalid pinned conformance inventory")
    return names


def check_inventory(version, path, *, non_conformance=False):
    """Remove the list's source-location prefix and compare complete names."""
    lines = path.read_text().splitlines()
    if not lines or lines[0] != LIST_HEADER:
        raise ValueError("missing --list-tests header")
    listed = Counter()
    others = []
    for line in lines[1:]:
        if not line:
            continue
        match = LIST_ENTRY.fullmatch(line)
        if not match:
            raise ValueError(f"malformed --list-tests line: {line!r}")
        name = match[1]
        if CONFORMANCE in name:
            listed[name] += 1
        else:
            others.append(name)
    if non_conformance:
        nonconformance.check_inventory(others)
    check_names(inventory(version), listed, "--list-tests")
    return others


def check_names(expected, actual, context):
    expected, actual = Counter(expected), Counter(actual)
    if expected != actual:
        missing = sorted((expected - actual).elements())
        extra = sorted((actual - expected).elements())
        raise ValueError(f"{context}: missing {len(missing)}, unexpected/duplicate {len(extra)}"
                         + "".join(f"\n  missing: {name}" for name in missing)
                         + "".join(f"\n  unexpected/duplicate: {name}" for name in extra))


def check_split(version, selection, suite=None):
    names = nonconformance.suite(version, suite)["specs"] if suite else inventory(version)
    expected = {
        "parallel": [name for name in names if SERIAL not in name],
        "serial": [name for name in names if SERIAL in name],
    }
    if set(selection) != set(expected):
        raise ValueError("a full run requires both parallel and serial selections")
    for phase in PHASES:
        check_names(expected[phase], selection[phase], f"{phase} selection")


@dataclass
class Case:
    name: str
    status: str
    message: str
    is_spec: bool

    @property
    def filtered(self):
        return self.status == "skipped" and self.message == "skipped"


def read_case(tc, validate):
    raw_name = tc.get("name")
    if not raw_name:
        raise ValueError("testcase without a name")
    # Kubernetes' simplified Ginkgo JUnit adds the leaf-node type. Preserve all
    # remaining text, including whitespace, tags and any version constraints.
    is_spec = raw_name.startswith("[It] ")
    name = raw_name[5:] if is_spec else raw_name
    outcomes = [child for child in tc if child.tag in ("failure", "error", "skipped")]
    if len(outcomes) > 1:
        raise ValueError(f"multiple outcomes for {raw_name}")
    message = ""
    status = "passed"
    state = tc.get("status")
    if outcomes:
        outcome = outcomes[0]
        message = (outcome.get("message") or outcome.text or "").strip()
        status = "skipped" if outcome.tag == "skipped" else "failed"
    states = {
        "passed": {"passed"},
        "skipped": {"skipped", "pending"},
        "failed": {"aborted", "failed", "interrupted", "panicked", "timedout"},
    }
    if validate and state not in states[status]:
        raise ValueError(f"invalid JUnit outcome {state!r} for {raw_name}")
    return Case(name, status, message, is_spec)


def read_junit(path, *, dry_run=None, seed=None, workers=None):
    root = ET.parse(path).getroot()
    suites = root.findall("testsuite") if root.tag == "testsuites" else [root]
    if len(suites) != 1 or suites[0].tag != "testsuite":
        raise ValueError("expected one Ginkgo testsuite")
    suite = suites[0]
    elements = suite.findall("testcase")
    cases = [read_case(tc, validate=True) for tc in elements]
    if not cases or suite.get("tests") != str(len(cases)):
        raise ValueError("testcase count does not match the Ginkgo testsuite header")
    if root.tag == "testsuites" and root.get("tests") != str(len(cases)):
        raise ValueError("testcase count does not match the Ginkgo testsuites header")
    states = Counter(tc.get("status") for tc in elements)
    counts = {
        "skipped": states["skipped"],
        "disabled": states["pending"],
        "errors": states["panicked"] + states["interrupted"] + states["aborted"],
        "failures": states["failed"] + states["timedout"],
    }
    for key, count in counts.items():
        if suite.get(key) != str(count):
            raise ValueError(f"{key} count does not match the Ginkgo testsuite header")
    if root.tag == "testsuites":
        counts["disabled"] += counts.pop("skipped")
        for key, count in counts.items():
            if root.get(key) != str(count):
                raise ValueError(f"{key} count does not match the Ginkgo testsuites header")
    props = {p.get("name"): p.get("value") for p in suite.findall("properties/property")}
    expected = {}
    if dry_run is not None:
        expected["DryRun"] = str(dry_run).lower()
    if seed is not None:
        expected["RandomSeed"] = str(seed)
    if workers is not None:
        expected["ParallelTotal"] = str(workers)
    for key, value in expected.items():
        if props.get(key) != value:
            raise ValueError(f"JUnit reports {key}={props.get(key)!r}, expected {value!r}")
    problems = []
    if props.get("SuiteSucceeded") != "true":
        reason = props.get("SpecialSuiteFailureReason") or "SuiteSucceeded is missing or false"
        problems.append(reason)
    problems.extend(f"{c.name}: {c.message.splitlines()[0] if c.message else ''}"
                    for c in cases if not c.is_spec and c.status == "failed")
    return cases, problems


def summarize(root, run, selection):
    """Evaluate actual reports against each phase's preflight selection."""
    problems = list(run.get("problems", []))
    rows = []
    if not any(selection.values()) and not problems:
        problems.append("no specs selected")
    suite = run.get("non_conformance")
    strict = run["mode"] == "qualification" or bool(suite)
    if strict:
        try:
            check_split(run["suite_version"], selection, suite)
        except (OSError, ValueError) as err:
            problems.append(str(err))

    if run["mode"] != "list-only":
        for phase in PHASES:
            expected = Counter(selection.get(phase, []))
            if not expected:
                continue
            status = run["exit_codes"].get(phase)
            if status != 0:
                problems.append(f"{phase} process " + ("did not report an exit code" if status is None
                                                       else f"exited {status}"))
            try:
                cases, errors = read_junit(root / phase / "junit_01.xml",
                                           dry_run=False, seed=run["seed"],
                                           workers=run["parallel_workers"] if phase == "parallel" else 1)
                problems.extend(f"{phase} JUnit: {err}" for err in errors)
            except (OSError, ValueError, ET.ParseError) as err:
                problems.append(f"{phase} JUnit: {err}")
                cases = []
            found = defaultdict(list)
            for case in cases:
                if case.is_spec:
                    found[case.name].append(case)
            for name, entries in found.items():
                count = expected[name]
                if not count:
                    for case in entries:
                        if not case.filtered:
                            problems.append(f"{phase}: unexpected {case.status} result for {name}")
                elif len(entries) > count:
                    problems.append(f"{phase}: duplicate results for {name}")
            for name, count in expected.items():
                entries = found[name]
                rows.extend((phase, case) for case in entries[:count])
                rows.extend((phase, Case(name, "missing", "", True))
                            for _ in range(count - len(entries)))

    counts = Counter(case.status for _, case in rows)
    failed = bool(problems or counts["failed"] or counts["missing"]
                  or (strict and counts["skipped"]))
    return rows, problems, failed


def print_sig_table(cases):
    by_sig = defaultdict(Counter)
    for case in cases:
        match = re.search(r"\[sig-([a-z-]+)\]", case.name)
        by_sig[match[1] if match else "other"][case.status] += 1
    if by_sig:
        print("\n| SIG | passed | failed | skipped | missing |\n|---|---:|---:|---:|---:|")
        for sig, counts in sorted(by_sig.items()):
            print(f"| {sig} | {counts['passed']} | {counts['failed']} | "
                  f"{counts['skipped']} | {counts['missing']} |")


def print_summary(run, selection, rows, problems, failed):
    counts = Counter(case.status for _, case in rows)
    suite = run.get("non_conformance")
    title = f"Non-conformance {suite}" if suite else "Conformance"
    print(f"# {title}: {run['target']}\n")
    if run["mode"] == "list-only":
        print(f"**Inventory preflight {'failed' if failed else 'passed'}**\n")
    else:
        print(f"**{counts['passed']}/{len(rows)} passed** ({counts['failed']} failed, "
              f"{counts['skipped']} skipped, {counts['missing']} missing)\n")
        verdict = "Compatibility" if suite else {"qualification": "Qualification", "diagnostic": "Diagnostic"}[run["mode"]]
        success = "passed" if verdict != "Diagnostic" else "completed"
        print(f"**{verdict} {'failed' if failed else success}**\n")
    for key in ("suite_version", "revision", "build_flags", "client_platform", "runtime",
                "network_profile", "node_count", "node_platforms", "seed", "parallel_workers",
                "serial_workers"):
        value = run.get(key)
        print(f"- {key.replace('_', ' ').capitalize()}: {value if value is not None else 'unrecorded'}")
    for key in ("focus", "skip", "seconds", "node_metadata_warning"):
        value = run.get(key)
        if suite and key == "focus":
            continue
        if value is not None and value != "":
            print(f"- {key.replace('_', ' ').capitalize()}: {value}")
    for phase, names in selection.items():
        print(f"- {phase.capitalize()} selection: {len(names)}")
    if run.get("exit_codes"):
        print("- Exit codes: " + ", ".join(f"{p}={code}" for p, code in run["exit_codes"].items()))
    if problems:
        print("\n## Run errors\n")
        for problem in problems:
            print(f"- {problem}")
    print_sig_table(case for _, case in rows)
    for status in ("failed", "skipped", "missing"):
        if not counts[status]:
            continue
        print(f"\n## {status.capitalize()} ({counts[status]})\n")
        for phase, case in sorted(rows, key=lambda entry: (entry[0], entry[1].name)):
            if case.status == status:
                message = case.message.splitlines()
                suffix = f"  \n  {message[0][:300]}" if message else ""
                print(f"- ({phase}) {case.name}{suffix}")


def historical_summary(root, target):
    # Older result directories contain trimmed reports and no run metadata.
    cases = {}
    for path in sorted(root.rglob("junit*.xml")):
        for element in ET.parse(path).iter("testcase"):
            case = read_case(element, validate=False)
            if CONFORMANCE in case.name and (case.status != "skipped" or case.name not in cases):
                cases[case.name] = case
    counts = Counter(case.status for case in cases.values())
    print(f"# Conformance: {target}\n\n**{counts['passed']}/{counts['passed'] + counts['failed']} passed** "
          f"({counts['skipped']} skipped)\n")
    print_sig_table(cases.values())
    for status in ("failed", "skipped"):
        if counts[status]:
            print(f"\n## {status.capitalize()} ({counts[status]})\n")
            for name, case in sorted(cases.items()):
                if case.status == status:
                    message = case.message.splitlines()
                    suffix = f"  \n  {message[0][:300]}" if message else ""
                    print(f"- {name}{suffix}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    parser.add_argument("target", nargs="?")
    args = parser.parse_args()
    metadata = args.results / "run.json"
    if not metadata.is_file():
        historical_summary(args.results, args.target or args.results.name)
        return 0
    run = json.loads(metadata.read_text())
    selection_file = args.results / "selection.json"
    selection = json.loads(selection_file.read_text()) if selection_file.is_file() else {}
    if args.target:
        run["target"] = args.target
    rows, problems, failed = summarize(args.results, run, selection)
    print_summary(run, selection, rows, problems, failed)
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
