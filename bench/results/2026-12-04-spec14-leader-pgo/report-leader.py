"""Render the six-node leader comparison from the verified trial summaries."""

from html import escape
from pathlib import Path
from statistics import median
import sys

HERE = Path(__file__).resolve().parent
OLD = HERE.parent / "2026-12-04-verified-release-resource"
PUBLIC = "Public v0.2.26"
QUALIFIED = "Spec 14 qualified PGO"
REFRESH = "Spec 14 refreshed PGO"

sys.path.insert(0, str(HERE.parents[1]))

from resource_summary import read_summary


def leader_rows(root):
    summary = read_summary(root)
    return {(r["build"], r["phase"]): r for r in summary["summary"]
            if r["scenario"] == "leader" and r["accounting"] == "process PSS"}


def render():
    reference, observed = leader_rows(OLD), leader_rows(HERE)
    rows = {**observed, **{(PUBLIC, phase): reference[PUBLIC, phase] for phase in ("idle", "peak")}}
    if any(r["n"] != 5 for r in rows.values()):
        raise ValueError("leader chart requires five trials per build")
    maximum = max(r["max"] for r in rows.values())
    panels = []
    for phase in ("idle", "peak"):
        bars = []
        for color, build in enumerate((PUBLIC, QUALIFIED, REFRESH), 1):
            r = rows[build, phase]
            bars.append(
                f'<div class="row"><span>{escape(build)}</span>'
                f'<div class="track"><div class="bar c{color}" style="width:{100*r["median"]/maximum:.3f}%"></div></div>'
                f'<strong>{r["median"]:.2f}</strong></div>'
            )
        panels.append(f'<section><h3>{phase.capitalize()} PSS</h3>{"".join(bars)}</section>')
    chart = """<!doctype html>
<html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Six-node Raft leader PSS</title>
<style>
:root { color-scheme: light dark; font: 14px var(--font-sans, system-ui); }
body { margin: 0; color: var(--foreground, CanvasText); }
h2 { font-size: 17px; margin: 0 0 4px; }
h3 { font-size: 14px; margin: 0 0 5px; }
p { font-size: 12px; color: var(--muted-foreground, CanvasText); margin: 0 0 13px; }
section { margin: 0 0 14px; }
.row { display: grid; grid-template-columns: minmax(105px, 34%) 1fr 3.2em; align-items: center; gap: 8px; padding-block: 3px; }
.track { height: 13px; background: var(--secondary, color-mix(in srgb, CanvasText 12%, transparent)); border-radius: 2px; }
.bar { height: 13px; border-radius: 2px; }
.c1 { background: var(--chart-3, #63758c); }
.c2 { background: var(--chart-1, #317ca5); }
.c3 { background: var(--chart-2, #1e826e); }
strong { font-variant-numeric: tabular-nums; text-align: right; }
</style>
<main><h2>Six-node Raft leader memory</h2>
<p>Median MiB over five trials per build. Public is the previously verified reference.</p>
"""
    (HERE / "raft-leader.html").write_text(chart + "".join(panels) + "</main>\n")

    measurements = {(build, phase): {p["round"]: p["value"] for p in observed[build, phase]["observations"]}
                    for build in (QUALIFIED, REFRESH) for phase in ("idle", "peak")}
    differences = {phase: [measurements[REFRESH, phase][n] - measurements[QUALIFIED, phase][n]
                           for n in range(1, 6)] for phase in ("idle", "peak")}
    lines = ["# Paired Raft leader PSS", "", "Values are MiB. Δ is refreshed minus qualified within each pair.", "",
             "| Round | Qualified idle | Refreshed idle | Idle Δ | Qualified peak | Refreshed peak | Peak Δ |",
             "|---|---:|---:|---:|---:|---:|---:|"]
    for n in range(1, 6):
        cells = [str(n)]
        for phase in ("idle", "peak"):
            cells.extend(f"{measurements[build, phase][n]:.2f}" for build in (QUALIFIED, REFRESH))
            cells.append(f"{differences[phase][n-1]:+.2f}")
        lines.append("| " + " | ".join(cells) + " |")
    lines.extend(["", f"Median paired Δ is **{median(differences['idle']):+.2f} MiB idle** and "
                  f"**{median(differences['peak']):+.2f} MiB peak**.",
                  "", "[All role results](measurements.md) · [Leader chart](raft-leader.html)"])
    (HERE / "raft-leader.md").write_text("\n".join(lines) + "\n")


if __name__ == "__main__":
    render()
