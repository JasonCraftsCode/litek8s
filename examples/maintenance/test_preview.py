import json
from pathlib import Path
import subprocess
import sys
import unittest

from preview import preview, report

HERE = Path(__file__).resolve().parent


class MonthEnd(unittest.TestCase):
    def test_leap_day_fix_is_independent_of_layout(self):
        p = preview({"case": "BOOK42", "month": "2024-02"}, 1000)
        self.assertEqual([r["date"] for r in p["outputs"]["candidate"]], ["2024-02-01", "2024-02-29"])
        self.assertEqual(p["outputs"]["layoutOnly"], [{"date": "2024-02-01", "amount": 10, "runningTotal": 10}])
        self.assertEqual(p["outputs"]["both"][-1]["runningTotal"], 25)
        self.assertFalse(p["actions"][0]["delivered"])
        self.assertFalse(p["productionChanges"])
        self.assertEqual(p["cases"][0]["related"], p["cases"][1]["id"])

    def test_month_boundaries(self):
        for month, day in [(2, 28), (4, 30), (12, 31)]:
            rows = report(2025, month, repaired=True, totals=False)
            self.assertEqual(rows[-1]["date"], f"2025-{month:02d}-{day}")
            self.assertEqual(sum(r["amount"] for r in rows), 25)

    def test_private_output_expires(self):
        with subprocess.Popen([sys.executable, HERE / "preview.py", HERE / "issue.json", "--seconds", "2"],
                              stdout=subprocess.PIPE, text=True) as p:
            path = Path(p.stdout.readline().strip())
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(json.loads(path.read_text())["format"], 1)
            self.assertEqual(p.wait(timeout=5), 0)
            self.assertFalse(path.parent.exists())

    def test_rejects_extra_inputs(self):
        with self.assertRaises(ValueError):
            preview({"case": "BOOK42", "month": "2024-02", "recipients": ["real"]}, 1000)


if __name__ == "__main__":
    unittest.main()
