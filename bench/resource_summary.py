"""Regenerate matched resource summaries and the local HTML viewer data."""

import argparse
import csv
import json
from pathlib import Path
import statistics

RELEASES = {
    "public": ("Public v0.2.26", "d4c8481a9f5dd483adb37564b5638974f0b67d79"),
    "pre": ("Pre-Spec 12", "9957e58db63f89eb5461bc0b66014456870ce702"),
    "spec12": ("Spec 12", "5e3332fc440edd86df1f4e0ffa89d8fee2098add"),
    "spec13": ("Spec 13", "1e80735971d5f102289ea84c32c147424a2802bb"),
    "spec14": ("Spec 14", "bf8ac05827df3c000d6aebf3bda29e7758b7438f"),
}

LABELS = {
    "shim": "Cluster crun-shim",
    "worker": "Cluster worker",
    "follower": "Cluster raft follower",
    "leader": "Cluster raft leader",
    "cgroup": "Cluster cgroup",
    "single-shim": "Single-node crun-shim",
    "single": "Single-node server",
    "single-cgroup": "Single-node cgroup",
    "size": "Executable size",
}


SCENARIOS = {
    "six": {"shim": "shim", "worker": "process", "follower": "process", "leader": "process", "cgroup": "service"},
    "single": {"single-shim": "shim", "single": "process", "single-cgroup": "service"},
}


def read(path):
    return json.loads(path.read_text())


def describe(observations):
    if not observations:
        return {"status": "unrecorded", "n": 0, **dict.fromkeys(["min", "max", "median", "mean"])}
    return dict(status="recorded", n=len(observations), min=min(observations), max=max(observations),
                median=statistics.median(observations), mean=statistics.mean(observations))


def observation(rows, process, phase):
    if not rows or any(not row.get(process) for row in rows):
        return None, None
    if process == "service":
        values = [row[process]["memory_bytes"] / 1024**2 for row in rows]
        counters = [row[process]["cpu_usec"] * 1000 for row in rows]
    else:
        values = [row[process]["pss_kib"] / 1024 for row in rows]
        counters = [row[process]["cpu_ticks"] * 1e9 / row["clock_ticks_per_second"] for row in rows]
    stamps = [row["monotonic_ns"] for row in rows]
    if len(rows) < 2 or any(b <= a for a, b in zip(stamps, stamps[1:])):
        raise ValueError("invalid sampling timestamps")
    if any(b < a for a, b in zip(counters, counters[1:])):
        raise ValueError("CPU counter decreased within a phase")
    if phase == "idle":
        return statistics.median(values), 100 * (counters[-1] - counters[0]) / (stamps[-1] - stamps[0])
    return max(values), max(100 * (b - a) / (tb - ta)
                            for a, b, ta, tb in zip(counters, counters[1:], stamps, stamps[1:]))


def generate(root):
    records = {}
    completed = {}
    failures = []
    for metadata in sorted((root / "raw/trials").glob("*/*/round-*/*/attempt.json")):
        attempt = read(metadata)
        topology, key, rd, tag, _ = metadata.relative_to(root / "raw/trials").parts
        if attempt["status"] != "completed":
            failures.append(str(metadata.parent.relative_to(root)))
            continue
        identity = (topology, key, rd)
        if identity in completed:
            raise ValueError(f"two completed attempts for {identity}")
        build = read(root / "raw/build" / key / "provenance.json")
        if attempt["binary_sha256"] != build["binary_sha256"]:
            raise ValueError(f"trial binary differs from verified retail build in {metadata}")
        completed[identity] = tag
        for node in attempt["nodes"]:
            for phase in ["idle", "peak"]:
                raw_path = metadata.parent / f"{node}-{phase}.jsonl"
                samples = [json.loads(line) for line in raw_path.read_text().splitlines()]
                roles = {row["role"] for row in samples}
                if len(roles) != 1:
                    raise ValueError(f"ambiguous role in {raw_path}")
                role = roles.pop()
                for scenario, process in SCENARIOS[topology].items():
                    if scenario in ["worker", "follower", "leader"] and role != scenario:
                        continue
                    values = observation(samples, process, phase)
                    for measure, value in zip(["memory", "cpu"], values):
                        records.setdefault((key, topology, scenario, measure, phase), []).append({
                            "round": int(rd.split("-")[1]), "attempt": tag, "node": node,
                            "role": role, "value": value, "raw": str(raw_path.relative_to(root)),
                        })

    builds = []
    output_rows = []
    for key, (label, revision) in RELEASES.items():
        provenance = root / "raw/build" / key / "provenance.json"
        build = read(provenance) if provenance.is_file() else {}
        if build and build["revision"] != revision:
            raise ValueError(f"unexpected revision in {provenance}")
        counts = {topology: sum(t == topology and k == key for t, k, _ in completed)
                  for topology in SCENARIOS}
        builds.append({"key": key, "label": label, "revision": revision, "completed": counts, **build})
        for topology, scenarios in SCENARIOS.items():
            for scenario, process in scenarios.items():
                for measure in ["memory", "cpu"]:
                    accounting = ("cgroup v2 memory.current" if process == "service" else "process PSS") if measure == "memory"                         else ("cgroup v2 usage_usec" if process == "service" else "process CPU ticks")
                    unit = "MiB" if measure == "memory" else "% of one core"
                    for phase in ["idle", "peak"]:
                        values = records.get((key, topology, scenario, measure, phase), [])
                        output_rows.append(dict(build=label, fixture=topology, scenario=scenario, metric=measure,
                                                phase=phase, unit=unit, accounting=accounting,
                                                **describe([r["value"] for r in values if r["value"] is not None]),
                                                observations=values))
        for phase, field in [("stripped", "stripped_bytes"), ("unstripped", "unstripped_bytes")]:
            size = build.get(field)
            output_rows.append(dict(build=label, fixture="binary", scenario="size", metric="size",
                                    phase=phase, unit="MiB", accounting="file size",
                                    **describe([] if size is None else [size / 1024**2]), bytes=size, observations=[]))
    return {"labels": LABELS, "releases": builds, "defaultRelease": "Spec 14", "planned_trials": 50,
            "completed_trials": len(completed), "failed_attempts": failures, "summary": output_rows}


def write_files(root, summary):
    serialized = json.dumps(summary, indent=2, allow_nan=False) + "\n"
    (root / "summary.json").write_text(serialized)
    fields = ["build", "fixture", "scenario", "metric", "phase", "unit", "accounting", "status",
              "min", "max", "median", "mean", "n", "bytes"]
    with (root / "summary.csv").open("w", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=fields, extrasaction="ignore")
        writer.writeheader()
        writer.writerows(summary["summary"])
    viewer = root / "viewer"
    viewer.mkdir(exist_ok=True)
    pending = viewer / "data.js.tmp"
    pending.write_text("window.litek8sBenchmarks = " + serialized.rstrip() + ";\n")
    pending.replace(viewer / "data.js")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    args = parser.parse_args()
    write_files(args.results, generate(args.results))
