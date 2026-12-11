"""Measure an earlier release and its PGO reconstruction, then publish its charts."""

import argparse
from pathlib import Path
import runpy
import statistics
import sys

HERE = Path(__file__).resolve().parent
BENCH = HERE.parents[1]
TOPOLOGIES = ["single", "six"]
ROUNDS = 5
sys.path.insert(0, str(BENCH))

import resource_summary


def paired_report(root, report, control, refreshed):
    roles = ("single", "single-shim", "leader", "follower", "worker", "shim")
    results = {(row["build"], row["scenario"], row["phase"]): row for row in report["summary"]
               if row["metric"] == "memory" and row["scenario"] in roles}
    lines = [
        f"# {control.removesuffix(' control')} paired PGO results",
        "",
        "PSS is in MiB. The final column is the median of the within-round differences.",
        "Each trial contributes the median of its nodes for the given role.",
        "",
        "| Role | Phase | Control median | Refreshed median | Median paired Δ |",
        "|---|---|---:|---:|---:|",
    ]
    for role in roles:
        for phase in ("idle", "peak"):
            old = results[control, role, phase]
            fresh = results[refreshed, role, phase]
            pairs = []
            for i in range(1, ROUNDS + 1):
                trial_medians = [
                    statistics.median(obs["value"] for obs in row["observations"] if obs["round"] == i)
                    for row in (old, fresh)
                ]
                pairs.append(trial_medians[1] - trial_medians[0])
            lines.append(f"| {report['labels'][role]} | {phase} | {old['median']:.2f} | "
                         f"{fresh['median']:.2f} | {statistics.median(pairs):+.2f} |")
    lines.extend(["", f"[Measurements](measurements.md) · [Summary data]({resource_summary.summary_link(root)}) · [Raw trials](raw/trials/)", ""])
    (root / "paired.md").write_text("\n".join(lines))


def publish(key):
    readme = HERE / "README.md"
    report = readme.read_text()
    label = resource_summary.RELEASES[key][0]
    entry = (f"- [{label} paired results]({key}/paired.md) · [Measurements]({key}/measurements.md) · "
             f"[Raw trials and build receipts]({key}/raw/)")
    if entry not in report:
        if "## Completed retests" not in report:
            report = report.rstrip() + "\n\n## Completed retests\n\n"
        readme.write_text(report + entry + "\n")
    resource_summary.bundle_results()


def run(key, scratch):
    releases = {}
    label, revision = resource_summary.RELEASES[key]
    releases[key] = f"{label} control", revision
    releases[f"{key}-refresh"] = f"{label} refreshed PGO", revision
    root = HERE / key
    (root / "README.md").write_text(
        f"# {label} ARM64 PGO retest\n\n"
        f"Both builds use source revision `{revision}`. Their profiles and executable identities are in the build receipts.\n\n"
        f"[Methodology](../README.md) · [Control receipt](raw/build/{key}/provenance.json) · "
        f"[Refreshed build receipt](raw/build/{key}-refresh/provenance.json) · "
        "[Measurements](measurements.md) · [Raw trials](raw/trials/)\n"
    )
    run_matrix = runpy.run_path(str(BENCH / "resource-rounds.py"))["run_matrix"]
    run_matrix(root, scratch / "bin", scratch / "trials", verified=True, topologies=TOPOLOGIES,
               rounds=ROUNDS, releases=releases, comparison_baseline=key)
    report = resource_summary.generate(root, verified=True, releases=releases, comparison_baseline=key,
                                       report_topologies=TOPOLOGIES, rounds=ROUNDS)
    if not all(build["approved"] and build["completed"] == dict.fromkeys(TOPOLOGIES, ROUNDS)
               for build in report["releases"]):
        raise ValueError("only a complete verified retest can replace a viewer series")
    resource_summary.write_files(root, report)
    paired_report(root, report, *(build["label"] for build in report["releases"]))
    publish(key)
    print(f"Published {label} to both matched-resource viewer pages.", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", choices=("pre", "spec12", "spec13"))
    parser.add_argument("scratch", type=lambda path: Path(path).resolve())
    args = parser.parse_args()
    run(args.release, args.scratch)
