"""Measure the two approved Spec 14 builds in alternating single-node and six-node pairs."""

import argparse
from pathlib import Path
import runpy
import sys

HERE = Path(__file__).resolve().parent
BENCH = HERE.parents[1]
REVISION = "bf8ac05827df3c000d6aebf3bda29e7758b7438f"
RELEASES = {
    "spec14": ("Spec 14 qualified PGO", REVISION),
    "spec14-refresh": ("Spec 14 refreshed PGO", REVISION),
}

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scratch", type=lambda path: Path(path).resolve())
    args = parser.parse_args()
    sys.path.insert(0, str(BENCH))
    from resource_summary import bundle_results

    runner = runpy.run_path(str(BENCH / "resource-rounds.py"))["run_matrix"]
    runner(HERE, args.scratch / "bin", args.scratch / "trials", verified=True,
           topologies=["single", "six"], releases=RELEASES, comparison_baseline="spec14")
    bundle_results()
