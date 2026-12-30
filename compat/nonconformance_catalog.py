#!/usr/bin/env python3
"""Search the stock inventory or check a retained Kubernetes e2e report offline."""

import argparse
from collections import Counter
import csv
import json
from pathlib import Path
import re
import sys
import xml.etree.ElementTree as ET

import conformance_summary as reports
from conformance_runner import RELEASES
import nonconformance as nc
import nonconformance_setup as setup

CATALOG = Path(__file__).with_name(f"nonconformance-catalog-{nc.VERSION}.csv")
PROFILES = ("bundled", "containerd", "csi", "csi-mock", "dra", "capacity",
            "zones", "dual-stack", "infrastructure", "unsupported", "windows", "upstream")
OUTCOMES = ("passed", "failed", "mixed", "skipped", "interrupted", "blocked",
            "unverified", "unrun", "incompatible")
PRIORITIES = ("P0", "P1", "P2")


def junit_name(row):
    # --list-tests omits some generated kubelet version labels in v1.37.3.
    # Record only the exact suffix observed in the matching Ginkgo dry run.
    return row["spec"] + (" " + row["junit_suffix"] if row["junit_suffix"] else "")


def validate(rows):
    names = [row["spec"] for row in rows]
    suites = nc.suites()
    nc.check_inventory(names)
    if names != sorted(set(names)) or len({junit_name(r) for r in rows}) != len(rows):
        raise ValueError("expected sorted, unique inventory and JUnit names")
    for i, row in enumerate(rows):
        state = row["x86_64"]
        if (row["id"] != str(i) or row["profile"] not in PROFILES
                or row["priority"] not in PRIORITIES or state not in OUTCOMES
                or not row["requirement"].strip() or not row["source"].startswith("test/e2e/")
                or row["phase"] != ("serial" if "[Serial]" in row["spec"] else "parallel")):
            raise ValueError(f"invalid inventory row {i}")
        selected = [key for key, group in suites.items() if row["spec"] in group["specs"]]
        if selected != row["suites"].split():
            raise ValueError(f"recurring suite mismatch at {i}")
        if row["junit_suffix"]:
            version = re.search(r"\[KubeletMinVersion:(\d+\.\d+)\]", row["spec"])
            if not version or row["junit_suffix"] != f"[kubelet: [>={version[1]}]]":
                raise ValueError(f"invalid JUnit suffix at {i}")
        if (row["arm64"] not in {"passed", "failed", "skipped"}
                or row["arm64_hpa"] not in {"builtin", "disabled"}
                or row["arm64_retry"] not in {"", "passed", "failed", "skipped", "unrun"}):
            raise ValueError(f"invalid historical outcome at {i}")
        if state in {"incompatible", "unrun"}:
            if row["batch"] or row["revision"]:
                raise ValueError(f"unexpected live evidence at {i}")
        elif not row["batch"] or not re.fullmatch("[0-9a-f]{8,40}", row["revision"]):
            raise ValueError(f"missing evidence at {i}")
        if state in {"blocked", "unverified", "skipped", "interrupted", "mixed", "unrun"} and not row["note"].strip():
            raise ValueError(f"missing outcome explanation at {i}")


def selection_fixture(row):
    # Historical profiles stay immutable. Only the reviewed native cases
    # can use a registered export. Keep protocols and disruptions separate.
    i = int(row["id"])
    if i == 1533:
        return "external-provisioner-rbac"
    if i in (1073, 1074):
        return "nfs-outage"
    if i in (2564, 2565, 2566):
        return "nfs-static-restart"
    if 2574 <= i <= 2584 and i != 2577:
        return "nfs-static"
    if 2329 <= i <= 2453:
        offset = 63 if i >= 2391 else 0
        protocol = "nfs4" if offset else "nfs3"
        case = i - offset
        if case in (2343, 2354, 2355, 2364):
            return f"{protocol}-cri-recovery" if case == 2343 else f"{protocol}-worker-restart"
        if case in (2329, 2332, *range(2338, 2360), *range(2367, 2372), 2374, 2375, 2376,
                    2379, 2380, 2381, *range(2383, 2391)):
            return f"{protocol}-native"
    # Preserve historical profiles. Only reviewed controls can run without
    # the unsupported source, and their fixture prerequisites can differ.
    if row["profile"] == "infrastructure":
        control = setup.annotate(row)
        if control["setup"] == "fixture" and control["extensions"] in {
            "Local SELinux PV worker restart",
            "Local PV worker restart", "Default CSI worker restart",
        }:
            return control["extensions"]
        return None
    if row["profile"] == "unsupported":
        control = setup.annotate(row)
        if control["setup"] == "fixture" and control["extensions"] == "External NFS provisioner, dedicated export and SELinux worker":
            return "nfs3-selinux" if int(row["id"]) < 2400 else "nfs4-selinux"
        if control["setup"] == "fixture" and control["extensions"] == "Registered iSCSI LUN":
            return "iscsi-selinux"
        if control["setup"] == "fixture" and control["extensions"] == "Registered local ext4 device":
            return "local-ext4-selinux"
        if control["setup"] == "fixture" and control["extensions"] == "Disposable loop device":
            return "local-loop-control"
        if control["setup"] == "fixture" and control["extensions"] == "NFS server Pod":
            return "nfs-server-only"
        if control["setup"] == "bundled":
            return "default-control"
        if control["setup"] == "extension" and control["extensions"] == "External NFS provisioner":
            return "nfs-provisioner"
        return None
    if row["profile"] in {"windows", "upstream"} or row["x86_64"] == "incompatible":
        return None
    return row["profile"]


def check_report(root, rows, *, live):
    run = json.loads((root / "run.json").read_text())
    expected_mode = "diagnostic" if live else "list-only"
    if run["suite_version"] != nc.VERSION or run["mode"] != expected_mode:
        raise ValueError("wrong suite version or report mode")
    pins = RELEASES[nc.VERSION].get(run["client_platform"])
    if not pins or run["checksums"] != pins:
        raise ValueError("unexpected client checksums")
    list_path = root / "list-tests.txt"
    reports.check_inventory(nc.VERSION, list_path, non_conformance=True)
    if not live:
        lines = [line.strip() for line in list_path.read_text().splitlines()[1:]
                 if line.strip() and "[Conformance]" not in line]
        locations = [f"k8s.io/kubernetes/{r['source']}: {r['spec']}" for r in rows]
        reports.check_names(locations, lines, "source locations")
    selection = json.loads((root / "selection.json").read_text())
    if set(selection) != set(reports.PHASES):
        raise ValueError("expected both phases")
    for phase in reports.PHASES:
        expected = [junit_name(row) for row in rows if row["phase"] == phase]
        reports.check_names(expected, selection[phase], phase)
        cases, problems = reports.read_junit(root / "preflight" / phase / "junit_01.xml",
                                             dry_run=True, seed=run["seed"], workers=1)
        if problems:
            raise ValueError(f"{phase} preflight failed")
        selected = [c.name for c in cases if c.is_spec and c.status == "passed"]
        reports.check_names(expected, selected, f"{phase} preflight")
    cases, problems, failed = reports.summarize(root, run, selection)
    if failed or problems or any(case.status != "passed" for _, case in cases):
        counts = Counter(case.status for _, case in cases)
        raise ValueError(f"report failed, {len(problems)} problems, outcomes {dict(counts)}")
    if live and len(cases) != len(rows):
        raise ValueError("incomplete live report")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=PROFILES)
    parser.add_argument("--bundled-pass", action="store_true", help="require a recorded pass without cluster extensions")
    parser.add_argument("--setup", choices=setup.SETUPS, help="filter by deployment requirement")
    parser.add_argument("--extension", type=str.strip, help="match part of the extension name, case-insensitive")
    parser.add_argument("--priority", choices=PRIORITIES)
    parser.add_argument("--status", choices=OUTCOMES)
    parser.add_argument("--sig", help="SIG without the sig- prefix, e.g. storage")
    parser.add_argument("--ids", help="comma-separated zero-based IDs from the pinned catalog")
    output = parser.add_mutually_exclusive_group()
    output.add_argument("--csv", action="store_true", help="write matching rows to stdout")
    output.add_argument("--focus", action="store_true", help="emit the exact Ginkgo focus for explicit IDs on one fixture")
    output.add_argument("--check-inventory", type=Path, metavar="REPORT",
                        help="verify the complete --list-only non-conformance report")
    output.add_argument("--check-live", type=Path, metavar="REPORT",
                        help="require a successful live e2e report for exactly --ids")
    args = parser.parse_args()
    with CATALOG.open(newline="") as f:
        rows = list(csv.DictReader(f))
    validate(rows)
    if args.extension == "":
        parser.error("extension name must not be empty")
    filters = (args.profile, args.priority, args.status, args.sig, args.setup, args.extension)
    filtered = args.bundled_pass or any(v is not None for v in filters)
    if args.check_inventory:
        if filtered or args.ids is not None:
            parser.error("--check-inventory needs the full inventory")
        check_report(args.check_inventory, rows, live=False)
        print(f"Verified {len(rows)} names and both Ginkgo phases. No live tests.")
        return
    if args.ids is not None:
        ids = args.ids.split(",")
        if len(set(ids)) != len(ids) or set(ids) - {r["id"] for r in rows}:
            parser.error("unknown or duplicate ID")
        rows = [r for r in rows if r["id"] in ids]
    if args.check_live or args.focus:
        if not args.ids or filtered:
            parser.error("use explicit --ids without other filters")
        fixtures = {selection_fixture(r) for r in rows}
        if len(fixtures) != 1:
            parser.error("select one fixture per run")
        if None in fixtures:
            parser.error("incompatible selection, see the catalog prerequisites")
        if args.focus:
            # Ginkgo focuses the listed spec before it adds JUnit version labels.
            print(" (" + "|".join(re.escape(r["spec"]) for r in rows) + ")$")
        else:
            check_report(args.check_live, rows, live=True)
            print(f"Verified {len(rows)} live passes.")
        return
    rows = [setup.annotate(r) for r in rows]
    if args.bundled_pass:
        rows = [r for r in rows if r["bundled_pass"] == "yes"]
    if args.extension:
        rows = [r for r in rows if args.extension.casefold() in r["extensions"].casefold()]
    for key, value in (("setup", args.setup), ("profile", args.profile),
                       ("priority", args.priority), ("x86_64", args.status)):
        if value:
            rows = [r for r in rows if r[key] == value]
    if args.sig:
        rows = [r for r in rows if r["spec"].startswith(f"[sig-{args.sig}] ")]
    if not rows:
        parser.error("no matching cases")
    if args.csv:
        writer = csv.DictWriter(sys.stdout, fieldnames=rows[0].keys(), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
        return
    for profile in PROFILES:
        counts = Counter(r["x86_64"] for r in rows if r["profile"] == profile)
        if counts:
            print(profile, sum(counts.values()), *(f"{k}={counts[k]}" for k in OUTCOMES if counts[k]))
    print("total", len(rows))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, ET.ParseError) as error:
        raise SystemExit(str(error))
