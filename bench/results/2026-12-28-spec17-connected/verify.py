#!/usr/bin/env python3
"""Check the saved public evidence. No site, private review, VM or network is needed."""

import argparse
import json
import sys
from pathlib import Path
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[2] / "extensions/actors/src/environment/kvm"))
import review_timeline as timeline
from stage import require, sha


def check(name, pins, openssl):
    def pinned(key):
        return timeline.read_pinned(HERE / pins[key], pins[key + "Sha256"], 131072)

    site = pinned("site")
    report = pinned("timeline")
    require(report["coverage"] == "D1-D4-synthetic" and report["siteQualified"] is False
            and report["publicationAuthorized"] is False and report["siteSha256"] == pins["siteSha256"]
            and report["reviewSha256"] == site["exportSha256"], "inconsistent review or site")
    events = report["timeline"]
    require(events[1]["run"] == site["run"] and events[1]["adapter"] == site["profile"]
            and site["observed"][-1] == ["cleaned", "succeeded", len(site["usage"])]
            and events[-5]["reference"] == site["test"]["reference"]
            and events[-6]["patchDigest"] == site["test"]["patchDigest"], "inconsistent attempt")
    for turn, usage in zip(events[2:-6], site["usage"], strict=True):
        require(all(turn[k] == usage[k] for k in (
            "requestDigest", "responseDigest", "inputTokens", "outputTokens", "totalTokens", "chargedMicros")),
            "inconsistent model usage")
    patch = events[-6]
    candidate = {"base": patch["inspectedBase"], "head": patch["inspectedHead"],
                 "original_sha256": patch["originalSha256"], "proposed_sha256": patch["proposedSha256"],
                 "patch": {"path": "src/lib.rs", "before": "= 2;", "after": "= 3;"}, "offset": 20}
    expected_base = None if name == "initial" else candidate["base"]
    require(events[0]["approvedBase"] == expected_base, "different approved base")
    if name.endswith("document"):
        require(site["reads"] == ["src/lib.rs", "Cargo.toml", "docs/reference.txt"]
                and len(site["usage"]) == 6 and events[0]["snapshotDigest"] != site["repository"]["snapshotDigest"],
                "missing reference or changed catalog")
    args = SimpleNamespace(openssl=openssl, paired=HERE / pins["paired"], approved=pins["approved"],
                           review_sha256=report["reviewSha256"], source_key=pins["sourceKey"],
                           supervisor_key=pins["supervisorKey"])
    require(sha(args.paired.read_bytes()) == pins["pairedSha256"], "different paired record")
    require(timeline.paired(args, candidate) == events[-3:], "different build or simulated actions")
    print(f"{name} verified {candidate['head']} on boot {events[-3]['boot']}")
    return events[-3]["boot"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--openssl", type=Path, required=True)
    args = parser.parse_args()
    records = json.loads((HERE / "pins.json").read_text())
    require(set(records) == {"initial", "pinned", "document", "pi-document"}, "incomplete evidence")
    boots = set()
    for name, pins in records.items():
        boot = check(name, pins, args.openssl.resolve(strict=True))
        require(boot not in boots, "shared KVM boot")
        boots.add(boot)
