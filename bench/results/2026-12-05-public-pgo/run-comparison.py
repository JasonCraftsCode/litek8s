"""Benchmark the PGO reconstruction and compare it with the retained shipped Public trials."""

import argparse
from pathlib import Path
import runpy
import sys

HERE = Path(__file__).resolve().parent
BENCH = HERE.parents[1]
REVISION = "d4c8481a9f5dd483adb37564b5638974f0b67d79"
RELEASES = {
    "public": ("Public v0.2.26", REVISION),
    "public-pgo": ("Public PGO v0.2.26", REVISION),
}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scratch", type=lambda value: Path(value).resolve())
    args = parser.parse_args()
    sys.path.insert(0, str(BENCH))
    import resource_summary

    original = HERE.parent / "2026-12-04-verified-release-resource"
    if (HERE / "raw/fixture.json").read_bytes() != (original / "raw/fixture.json").read_bytes():
        raise ValueError("the PGO trials and retained Public baseline must use the same fixture")
    if (HERE / "raw/build/public/provenance.json").resolve() != (original / "raw/build/public/provenance.json").resolve():
        raise ValueError("the Public baseline must link to the source dataset")
    report = resource_summary.generate(HERE, verified=True, releases=RELEASES, comparison_baseline="public")
    if report["releases"][0]["completed"] != {"single": 5, "six": 5}:
        raise ValueError("missing verified shipped Public trials")
    run = runpy.run_path(str(BENCH / "resource-rounds.py"))["run_matrix"]
    run(HERE, args.scratch / "bin", args.scratch / "trials", verified=True,
        builds={"public-pgo"}, releases=RELEASES, comparison_baseline="public")
    resource_summary.bundle_results()
