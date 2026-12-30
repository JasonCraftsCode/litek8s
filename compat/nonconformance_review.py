"""Join the pinned case inventory, historical CI sample and regression decisions."""

import argparse
from collections import Counter
import csv
import hashlib
from pathlib import Path
import re
import sys
import xml.etree.ElementTree as ET

import nonconformance_catalog as catalog
import nonconformance_setup as setup


OUTCOMES = ("passed", "failed", "reason_skip", "unspecified")
EXCLUSIONS = ("disabled", "removed", "pattern", "fixture", "component", "legacy", "opt_in", "capability")
STATES = ("open", "candidate", *EXCLUSIONS)


def read(name):
    path = Path(__file__).with_name(f"nonconformance-{name}-v1.37.3.csv")
    with path.open(newline="") as source:
        return list(csv.DictReader(source))


def decisions(groups, size):
    result = {}
    for group in groups:
        if (group["state"] not in EXCLUSIONS or not group["reason"].strip()
                or not group["reopen"].strip() or not group["source"].strip()
                or not all(re.fullmatch(r"[\w./-]+\.go:\d+", ref)
                           for ref in group["source"].split())):
            raise ValueError(f"invalid scope decision for {group['ids']}")
        for item in group["ids"].split(","):
            i = int(item)
            if i in result or not 0 <= i < size:
                raise ValueError(f"duplicate or unknown scope ID {i}")
            result[i] = group
    return result


def outcome(test):
    skipped = test.find("skipped")
    if skipped is not None:
        reason = skipped.get("message", "").removeprefix("skipped - ").strip()
        return "unspecified" if reason in ("", "skipped") else "reason_skip"
    if test.find("failure") is not None or test.find("error") is not None:
        return "failed"
    if test.get("status") in ("failed", "panicked", "timedout", "aborted", "interrupted"):
        return "failed"
    if test.get("status") != "passed":
        raise ValueError(f"unknown JUnit status for {test.get('name')}")
    return "passed"


def verify_archive(directory, cases, reports, history):
    """Recompute counts from cached <job>/<build>/junit_01.xml reports."""
    names = {catalog.junit_name(case): i for i, case in enumerate(cases)}
    counts = [Counter() for _ in cases]
    for report in reports:
        job, build, _, filename = report["source"].split("/")[-4:]
        path = directory / job / build / filename
        data = path.read_bytes()
        if hashlib.sha256(data).hexdigest() != report["sha256"]:
            raise ValueError(f"report digest mismatch for {path}")
        root = ET.fromstring(data)
        suites = root.findall("testsuite") if root.tag == "testsuites" else [root]
        if len(suites) != 1 or suites[0].tag != "testsuite":
            raise ValueError(f"expected one Ginkgo testsuite in {path}")
        # Ginkgo marks selected tests as passed even during inventory preflight.
        flags = suites[0].findall("properties/property[@name='DryRun']")
        if len(flags) != 1 or flags[0].get("value") != "false":
            raise ValueError(f"expected a single DryRun=false in {path}")
        seen = set()
        for test in suites[0].findall("testcase"):
            i = names.get(test.get("name", "").removeprefix("[It] "))
            if i is None:
                continue
            if i in seen:
                raise ValueError(f"duplicate case {i} in {path}")
            seen.add(i)
            counts[i][outcome(test)] += 1
    for i, row in enumerate(history):
        if any(counts[i][key] != int(row[key]) for key in OUTCOMES):
            raise ValueError(f"upstream history mismatch for {i}")


def review(archive=None):
    cases = read("catalog")
    catalog.validate(cases)
    history = read("history")
    reports = read("reports")
    for key in ("sha256", "source"):
        if len({r[key] for r in reports}) != len(reports) or not reports:
            raise ValueError(f"empty or duplicate report {key}")
    groups = decisions(read("scope"), len(cases))
    replays = decisions(read("replays"), len(cases))
    if len(cases) != len(history):
        raise ValueError("incomplete case history")
    if archive is not None:
        verify_archive(archive, cases, reports, history)
    rows = []
    for i, (case, record) in enumerate(zip(cases, history)):
        case = setup.annotate(case)
        counts = [int(record[key]) for key in OUTCOMES]
        if record["id"] != str(i) or min(counts) < 0 or sum(counts) > len(reports):
            raise ValueError(f"invalid CI history for {i}")
        baseline = record["baseline"]
        if (baseline not in ("historical", "campaign", "open")
                or (baseline == "historical") != (case["assessed_outcome"] == "passed")):
            raise ValueError(f"invalid baseline for {i}")
        group = groups.get(i, {})
        state = group.get("state", "open")
        if state == "opt_in" and "[Feature:OffByDefault]" not in case["spec"]:
            raise ValueError(f"missing off-by-default label for {i}")
        revision = record["pass_revision"]
        if revision and (baseline != "open" or not re.fullmatch("[0-9a-f]{8,40}", revision)):
            raise ValueError(f"invalid pass revision for {i}")
        if baseline != "open" or revision:
            if group:
                raise ValueError(f"conflicting pass evidence for {i}")
            state = "candidate"
        # A different fixture can pass while the original limitation still applies.
        replay = replays.get(i)
        if replay:
            if not revision or not replay["config"].strip():
                raise ValueError(f"missing pass evidence or replay configuration for {i}")
            group = replay
        rows.append(dict(id=i, state=state, priority=case["priority"], profile=case["profile"],
                         assessed=case["assessed_outcome"], baseline=baseline,
                         pass_revision=revision, pass_config=group.get("config", ""),
                         **{f"ci_{k}": int(record[k]) for k in OUTCOMES},
                         reason=group.get("reason", ""), evidence=group.get("source", ""),
                         reopen=group.get("reopen", ""), requirement=case["requirement"],
                         source=case["source"], spec=case["spec"],
                         catalog_x86_64=case["x86_64"], catalog_revision=case["revision"],
                         catalog_note=case["note"]))
    credited = {row["id"]: row["prior_scope"] for row in revisit(read("revisit"), rows)
                if row["review_state"] == "credited"}
    if credited != {i: replay["state"] for i, replay in replays.items()}:
        raise ValueError("replay records must match the original scope of all credited reviews")
    return rows


def revisit(groups, rows):
    """Join the fixed reconsideration order to current verdicts without changing them."""
    remaining = {str(row["id"]): row for row in rows if row["state"] in EXCLUSIONS or row["pass_revision"]}
    queue = []
    for group in groups:
        prior = group["prior_scope"]
        confirmed = group["action"] == "Confirmed exclusion"
        # A second review can confirm an exclusion in either original
        # queue. The phase still identifies where the review began.
        confirmation_phase = group["phase"] == "Confirm exclusions"
        expected = "confirm" if confirmation_phase else "active"
        verifying = group["action"] == "Verify exclusion"
        if group["queue"] != expected or (not confirmed and verifying != confirmation_phase):
            raise ValueError(f"invalid revisit queue for {group['ids']}")
        if prior not in EXCLUSIONS or not all(group[k].strip() for k in ("phase", "action", "area")):
            raise ValueError(f"invalid revisit group for {group['ids']}")
        for item in group["ids"].split(","):
            row = remaining.pop(item, None)
            if row is None or row["state"] not in (prior, "candidate"):
                raise ValueError(f"duplicate, unknown or mismatched revisit ID {item}")
            if confirmed and row["state"] == "candidate":
                raise ValueError(f"confirmed exclusion conflicts with a pass for {item}")
            state = "confirmed" if confirmed else group["queue"]
            queue.append(dict(row, queue=group["queue"],
                              review_state="credited" if row["state"] == "candidate" else state,
                              phase=group["phase"], action=group["action"],
                              area=group["area"], prior_scope=prior))
    missing = [i for i, row in remaining.items() if row["state"] in EXCLUSIONS]
    if missing:
        raise ValueError(f"missing revisit IDs: {','.join(missing)}")
    return queue


def filter_plan(plan, rows, state):
    """Keep the fixture and instructions for each selected group, in plan order."""
    remaining = {str(row["id"]): row for row in rows}
    steps = set()
    result = []
    for group in plan:
        step = group["step"]
        ids = group["ids"].split(",")
        if not step or step in steps or str(len(ids)) != group["count"]:
            raise ValueError(f"invalid step or count for {step}")
        steps.add(step)
        selected = []
        for item in ids:
            row = remaining.pop(item, None)
            if row is None:
                raise ValueError(f"duplicate or unknown plan ID {item} in {step}")
            if row["state"] == state:
                if (group["gate"] not in ("verify", "prepare") or not group["config"]
                        or (row.get("pass_config") and group["config"] != row["pass_config"])
                        or group["selection"] == "review only" or group["catalog_profile"] != row["profile"]):
                    raise ValueError(f"review fixture for {item} in {step} before selecting it")
                selected.append(item)
        if selected:
            result.append(dict(group, ids=",".join(selected), count=str(len(selected))))
    if remaining:
        raise ValueError(f"plan missing {len(remaining)} catalog IDs")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify-archive", type=Path, help="verify local Kubernetes CI JUnit files")
    parser.add_argument("--state", choices=STATES)
    parser.add_argument("--revisit", nargs="?", const="active", choices=("active", "confirm", "confirmed", "all"),
                        help="show reopened cases (default), pending or confirmed exclusions, or all in review order")
    parser.add_argument("--plan", type=Path, metavar="CSV",
                        help="filter the complete fixture plan by --state open or candidate, preserving setup and gates")
    parser.add_argument("--ids", help="comma-separated catalog IDs")
    parser.add_argument("--csv", action="store_true")
    args = parser.parse_args()
    rows = review(args.verify_archive)
    if args.revisit:
        if args.plan or args.ids is not None:
            parser.error("--revisit cannot be combined with --plan or --ids")
        rows = revisit(read("revisit"), rows)
        if args.revisit != "all":
            # A later pass still belongs to its original review queue.
            key = "queue" if args.state == "candidate" else "review_state"
            rows = [r for r in rows if r[key] == args.revisit]
        if args.state != "candidate":
            rows = [r for r in rows if r["review_state"] != "credited"]
    elif args.plan:
        if args.ids is not None or not args.csv or args.state not in ("open", "candidate"):
            parser.error("--plan requires --csv and --state open or candidate without --ids")
        with args.plan.open(newline="") as source:
            rows = filter_plan(csv.DictReader(source), rows, args.state)
    elif args.ids is not None:
        ids = args.ids.split(",")
        if len(ids) != len(set(ids)) or set(ids) - {str(row["id"]) for row in rows}:
            parser.error("expected unique catalog IDs")
        rows = [rows[int(i)] for i in ids]
    if args.state and not args.plan:
        rows = [r for r in rows if r["state"] == args.state]
    if not rows:
        parser.error("no matching cases")
    if args.csv:
        writer = csv.DictWriter(sys.stdout, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)
    else:
        key = "review_state" if args.revisit else "state"
        for state, count in Counter(r[key] for r in rows).items():
            print(state, count)


if __name__ == "__main__":
    main()
