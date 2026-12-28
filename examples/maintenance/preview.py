"""Offline report preview. No live data, network, credentials, or delivery client."""
import argparse
import calendar
import datetime as dt
import difflib
import hashlib
import json
import os
from pathlib import Path
import tempfile
import time


def fixtures(year, month):
    first = dt.date(year, month, 1)
    last = first.replace(day=calendar.monthrange(year, month)[1])
    return [(first - dt.timedelta(days=1), 90), (first, 10), (last, 15), (last + dt.timedelta(days=1), 80)]


def report(year, month, *, repaired, totals):
    first = dt.date(year, month, 1)
    last = first.replace(day=calendar.monthrange(year, month)[1])
    stop = last + dt.timedelta(days=int(repaired))
    rows = []
    running = 0
    for day, amount in fixtures(year, month):
        if first <= day < stop:
            running += amount
            row = {"date": day.isoformat(), "amount": amount}
            if totals:
                row["runningTotal"] = running
            rows.append(row)
    return rows


def verify_candidate():
    for year, month, end in [(2024, 2, 29), (2025, 2, 28), (2025, 4, 30), (2025, 12, 31)]:
        rows = report(year, month, repaired=True, totals=True)
        if ([row["date"] for row in rows] != [dt.date(year, month, d).isoformat() for d in (1, end)]
                or rows[-1]["runningTotal"] != 25 or len(report(year, month, repaired=False, totals=False)) != 1):
            raise RuntimeError("boundary regression was not reproduced and repaired")


def preview(issue, now, lifetime=900):
    if set(issue) != {"case", "month"} or not isinstance(issue["case"], str) or not issue["case"].isalnum():
        raise ValueError("expected a synthetic case identifier and month")
    if not 1 <= lifetime <= 3600:
        raise ValueError("preview lifetime must be between 1 and 3600 seconds")
    first = dt.date.fromisoformat(issue["month"] + "-01")
    verify_candidate()
    outputs = {name: report(first.year, first.month, repaired=fix, totals=layout)
               for name, fix, layout in [("current", False, False), ("layoutOnly", False, True),
                                         ("candidate", True, False), ("both", True, True)]}
    if len(outputs["current"]) != 1 or len(outputs["candidate"]) != 2:
        raise ValueError("the supplied month does not reproduce this fixture")
    original = "stop = last\n"
    repaired = "stop = last + dt.timedelta(days=1)\n"
    patch = "".join(difflib.unified_diff([original], [repaired], "current/report.py", "candidate/report.py"))
    defect, layout = issue["case"] + "-date", issue["case"] + "-layout"
    return {"format": 1, "sourceSha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
            "expiresAt": now + lifetime, "issue": issue, "outputs": outputs,
            "cases": [
                {"id": defect, "related": layout, "status": "needsDeveloperReview",
                 "proposedChange": patch, "reproducer": "python3 -m unittest test_preview.MonthEnd",
                 "next": "Review the inclusive month end and run protected tests before release."},
                {"id": layout, "related": defect, "status": "needsOwnerPermission",
                 "setting": {"runningTotal": {"before": False, "after": True}},
                 "scope": "report layout only"}],
            "actions": [{"action": "simulateMail", "to": "preview@example.invalid",
                         "subject": "Monthly report " + issue["month"], "delivered": False}],
            "productionChanges": []}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("issue", type=Path)
    parser.add_argument("--seconds", type=int, default=900)
    args = parser.parse_args()
    result = preview(json.loads(args.issue.read_text()), int(time.time()), args.seconds)
    # The reader never supplies paths or executable content to the fixture.
    # Keep preview output private, ephemeral and separate from the source.
    with tempfile.TemporaryDirectory(prefix="report-preview-") as directory:
        path = Path(directory) / "preview.json"
        with open(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as output:
            json.dump(result, output, indent=2)
        print(path, flush=True)
        time.sleep(max(0, result["expiresAt"] - time.time()))


if __name__ == "__main__":
    main()
