"""Regenerate matched resource summaries and the local HTML viewer data."""

import argparse
import csv
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import statistics
from tempfile import TemporaryDirectory

RESULTS = Path(__file__).resolve().parent / "results"
RUNS = RESULTS.parents[1] / ".benchmark-runs"
PUBLISHED_RUNS = (
    "2026-12-04-matched-resource",
    "2026-12-04-verified-release-resource",
    "2026-12-05-public-pgo",
    "2026-12-04-spec14-leader-pgo",
    "2026-12-04-earlier-pgo-retest/pre",
    "2026-12-04-earlier-pgo-retest/spec12",
    "2026-12-04-earlier-pgo-retest/spec13",
)
BUNDLE = RESULTS / PUBLISHED_RUNS[0] / "viewer/data.js"
BUNDLE_ASSIGNMENT = "window.litek8sBenchmarkDatasets"

RELEASES = {
    "public": ("Public v0.2.26", "d4c8481a9f5dd483adb37564b5638974f0b67d79"),
    "pre": ("Pre-Spec 12", "9957e58db63f89eb5461bc0b66014456870ce702"),
    "spec12": ("Spec 12", "5e3332fc440edd86df1f4e0ffa89d8fee2098add"),
    "spec13": ("Spec 13", "1e80735971d5f102289ea84c32c147424a2802bb"),
    "spec14": ("Spec 14", "bf8ac05827df3c000d6aebf3bda29e7758b7438f"),
}

LABELS = {
    "shim": "Cluster resident crun-shim",
    "shims": "Cluster all live shims per node",
    "total": "Cluster main process and all live shims per node",
    "six-shims": "Six-node sum of all live shims",
    "six-total": "Six-node sum of main processes and all live shims",
    "worker": "Cluster worker",
    "follower": "Cluster raft follower",
    "leader": "Cluster raft leader",
    "cgroup": "Cluster cgroup",
    "single-shim": "Single-node resident crun-shim",
    "single-shims": "Single-node all live shims",
    "single-total": "Single-node main process and all live shims",
    "single": "Single-node server",
    "single-cgroup": "Single-node cgroup",
    "size": "Executable size",
}


SCENARIOS = {
    "six": {"shim": "shim", "worker": "process", "follower": "process", "leader": "process", "cgroup": "service"},
    "single": {"single-shim": "shim", "single": "process", "single-cgroup": "service"},
}

EXCLUDED_BINARY_SHA = "c16c99ca81c8a104929f62b05d245c57b50c6a72ae35570f3ff584f00e4b4a96"
PINNED_BINARIES = {
    "public": "c03da0f38c9e3b6c35e39c85f3e278480851568f11d69117beb895c9a586fa8d",
    "spec14": "21f79f2ad53cccbafdc69382114dd0fe20f5a1cdc451c3e1dd7fb5ff74e8f1bf",
}

TIMING = {
    "idle_seconds": ("idle_s", 15, "Idle sampling window in seconds"),
    "settle_seconds": ("settle_s", 15, "Wait after preparing the resident Pods"),
    "recovery_seconds": ("recovery_s", 0, "Sample after deleting load Pods (default 15 for explicit churn)"),
    "churn_cycles": ("churn_cycles", 1, "Number of deployment and traffic cycles"),
    "checkpoint_seconds": ("checkpoint_s", 300, "Idle snapshot interval, with endpoints for recovery trials"),
}


def add_timing_options(parser):
    for name, (_, _, help_text) in TIMING.items():
        parser.add_argument("--" + name.replace("_", "-"), type=int, help=f"{help_text} (BENCH_{name.upper()})")


def trial_timing(**options):
    if unknown := options.keys() - TIMING.keys():
        raise ValueError(f"unknown trial timing options: {sorted(unknown)}")
    values = {name: os.environ.get("BENCH_" + name.upper()) for name in TIMING}
    values.update({name: value for name, value in options.items() if value is not None})
    if values["churn_cycles"] is not None and values["recovery_seconds"] is None:
        values["recovery_seconds"] = 15
    result = {field: default if values[name] is None else int(values[name])
              for name, (field, default, _) in TIMING.items()}
    validate_timing(result)
    return result


def validate_timing(attempt):
    cycles = attempt.get("churn_cycles", 1)
    recovery = attempt.get("recovery_s", 0)
    if (attempt.get("idle_s", 15) < 1 or attempt.get("settle_s", 15) < 0 or attempt.get("checkpoint_s", 300) < 1
            or attempt.get("peak_s", 24) < 1 or recovery < 0 or cycles < 1 or (cycles > 1 and not recovery)):
        raise ValueError("invalid trial timing: positive idle, checkpoints and cycles required, "
                         "with a recovery window for repeated deployments")


def phase_windows(attempt):
    validate_timing(attempt)
    yield "idle", attempt.get("idle_s", 15)
    for cycle in range(1, attempt.get("churn_cycles", 1) + 1):
        suffix = f"-{cycle}" if cycle > 1 else ""
        yield "peak" + suffix, attempt.get("peak_s", 24)
        if attempt.get("recovery_s"):
            yield "recovery" + suffix, attempt["recovery_s"]


def exercise_file(phase):
    return phase.replace("peak", "exercise", 1) + ".json"


def has_checkpoints(attempt, phase):
    interval = attempt.get("checkpoint_s")
    return interval and (phase.startswith("recovery") or (
        phase == "idle" and (attempt.get("recovery_s") or attempt["idle_s"] >= interval)))


SERVER_METRICS = ("litek8s_store_history_bytes", "litek8s_agent_streams",
                  "litek8s_tsdb_series", "litek8s_tsdb_index_bytes")


def check_samples(rows, attempt, node, phase, seconds):
    if len(rows) != seconds + 1 or any(
            row["tick"] != tick or row["node"] != node or row["phase"] != phase
            for tick, row in enumerate(rows)):
        raise ValueError(f"missing or mislabeled {phase} samples on {node}")
    if any(abs(b["monotonic_ns"] - a["monotonic_ns"] - 1_000_000_000) > 200_000_000
           for a, b in zip(rows, rows[1:])):
        raise ValueError(f"{node} missed a one-second sampling interval during {phase}")
    if has_checkpoints(attempt, phase):
        for row in rows:
            if row["tick"] % attempt["checkpoint_s"] == 0 or row["tick"] == seconds:
                if not row.get("checkpoint") or (row["role"] != "worker" and
                                                 not set(SERVER_METRICS) <= row.get("metrics", {}).keys()):
                    raise ValueError(f"missing {phase} checkpoint on {node} at {row['tick']}s")


def read(path):
    return json.loads(path.read_text())


def describe(observations):
    if not observations:
        return {"status": "unrecorded", "n": 0, **dict.fromkeys(["min", "max", "median", "mean"])}
    return dict(status="recorded", n=len(observations), min=min(observations), max=max(observations),
                median=statistics.median(observations), mean=statistics.mean(observations))


def shim_sum(row, field):
    total = row.get("shims_" + field)
    shims = row.get("shims")
    if shims is not None and all(field in shim for shim in shims):
        measured = sum(shim[field] for shim in shims)
        if total is not None and total != measured:
            raise ValueError(f"inconsistent all-shim {field} at tick {row['tick']}")
        return measured
    return total


def tick_metrics(row, topology):
    """Sum PSS at a single instant. Independent maxima can occur at different ticks."""
    prefix = "single-" if topology == "single" else ""
    role = row["role"]
    main = row["process"]
    resident = row.get("shim") or {}
    values = {}
    for metric, field in (("memory", "pss_kib"), ("pss_anon", "pss_anon_kib"), ("pss_file", "pss_file_kib")):
        if field in main:
            values[role, metric] = main[field] / 1024
        if field in resident:
            values[prefix + "shim", metric] = resident[field] / 1024
        total = shim_sum(row, field)
        if total is not None:
            values[prefix + "shims", metric] = total / 1024
            if field in main:
                values[prefix + "total", metric] = (main[field] + total) / 1024
    if "shims" in row:
        values[prefix + "shims", "count"] = len(row["shims"])
    for metric in ("threads", "fds"):
        if metric in main:
            values[role, metric] = main[metric]
    for metric in SERVER_METRICS:
        if metric in row.get("metrics", {}):
            values[role, metric] = row["metrics"][metric]
    return values


def telemetry(rows, topology, phase, synchronized=None):
    """Optional fields require a full window. Checkpoints retain the exact endpoint values."""
    series = {}
    for row in rows:
        for (scenario, metric), value in tick_metrics(row, topology).items():
            if row.get("checkpoint"):
                yield scenario, metric, f"{phase}@{row['tick']}s", value
            if metric == "memory" and scenario in SCENARIOS[topology]:
                continue  # already paired with CPU below
            if metric not in SERVER_METRICS:
                series.setdefault((scenario, metric), []).append(value)
    reduce = max if phase.startswith("peak") else statistics.median
    for (scenario, metric), values in series.items():
        if len(values) == len(rows):
            yield scenario, metric, phase, reduce(values)
            if synchronized is not None and scenario in ("shims", "total"):
                synchronized.setdefault((scenario, metric), []).append(values)


def cluster_totals(synchronized, phase, seconds, checkpoints):
    """Require a complete six-node series before summing simultaneous samples."""
    for (scenario, metric), series in synchronized.items():
        if len(series) != 6 or any(len(node) != seconds + 1 for node in series):
            continue
        totals = [sum(tick) for tick in zip(*series)]
        reduce = max if phase.startswith("peak") else statistics.median
        yield "six-" + scenario, metric, phase, reduce(totals)
        for tick in sorted(checkpoints):
            yield "six-" + scenario, metric, f"{phase}@{tick}s", totals[tick]


def accounting(scenario, metric):
    service = scenario.endswith("cgroup")
    if metric == "cpu":
        return "% of one core", "cgroup v2 usage_usec" if service else "process CPU ticks"
    if metric == "memory":
        if scenario.endswith("-available"):
            return "MiB", "guest MemAvailable (load minimum)"
        return "MiB", "cgroup v2 memory.current" if service else "process PSS"
    if metric in SERVER_METRICS:
        return ("bytes" if metric.endswith("_bytes") else "count"), "API server gauge"
    return {
        "pss_anon": ("MiB", "anonymous PSS"),
        "pss_file": ("MiB", "file-backed PSS"),
        "threads": ("count", "main process threads"),
        "fds": ("count", "main process open file descriptors"),
        "count": ("count", "live shims"),
        "readiness": ("seconds", "elapsed to all load replicas Ready"),
    }[metric]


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
    if not phase.startswith("peak"):
        return statistics.median(values), 100 * (counters[-1] - counters[0]) / (stamps[-1] - stamps[0])
    return max(values), max(100 * (b - a) / (tb - ta)
                            for a, b, ta, tb in zip(counters, counters[1:], stamps, stamps[1:]))


def check_approval(path, build):
    sha = build["binary_sha256"]
    if (not build.get("approved") or not re.fullmatch(r"[0-9a-f]{64}", sha) or sha == EXCLUDED_BINARY_SHA
            or sha != PINNED_BINARIES.get(path.name, sha)
            or (path / "expected.sha256").read_text().split() != [sha, "litek8s"]):
        raise ValueError(f"no matching executable approval in {path}")
    if path.name != "public":
        libraries = read(path / build["diagnostics"]["lib"])
        product = read(path / build["diagnostics"]["bin"])
        if (build["diagnostic_replay_sha256"] != sha or not re.fullmatch(r"[0-9a-f]{64}", build["profile_sha256"])
                or not libraries["probes"]["server"] or not product["product_accepted_nonzero"]):
            raise ValueError(f"PGO evidence does not qualify the candidate in {path}")


def check_trial(path, attempt, sha, shim_sha=None):
    if attempt.get("expected_binary_sha256") != sha or attempt.get("teardown") != "completed":
        raise ValueError(f"missing executable approval or teardown in {path}")
    if shim_sha is not None and (not re.fullmatch(r"[0-9a-f]{64}", shim_sha)
                                 or attempt.get("shim_sha256") != shim_sha):
        raise ValueError(f"trial shim differs from approved SHA in {path}")
    evidence = {}
    for node in attempt["nodes"]:
        shim_receipt = path / f"{node}-shim.sha256"
        if shim_sha is not None:
            if not shim_receipt.is_file():
                raise ValueError(f"missing guest shim receipt in {path} ({node})")
            if shim_receipt.read_text().strip() != shim_sha:
                raise ValueError(f"guest shim differs from approved SHA in {path} ({node})")
        for stage in ["installed", "before-sampling", "after-sampling"]:
            receipt = read(path / f"{node}-{stage}-identity.json")
            if (receipt["node"] != node or receipt["installed_sha256"] != sha
                    or (stage != "installed" and receipt["running_sha256"] != sha)):
                raise ValueError(f"guest executable differs from approved SHA in {path} ({node}, {stage})")
            if stage == "before-sampling":
                evidence[node] = receipt["pid"]
            if stage == "after-sampling" and evidence[node] != receipt["pid"]:
                raise ValueError(f"verified server or agent restarted in {path} ({node})")
    return evidence


def check_exercise(path, workload, replicas, seconds):
    counts = workload["http_requests"]
    elapsed = (workload["ready_utc_ns"] - workload["utc_ns"]) / 1e9
    if (workload["deployment_replicas"] != replicas or len(counts) != replicas
            or set(counts.values()) != {seconds * 5} or not 0 < elapsed < seconds):
        raise ValueError(f"incomplete workload in {path}")
    return elapsed


def resident_ids(snapshot):
    return {pod["metadata"]["name"]: pod["metadata"]["uid"] for pod in snapshot["pods"]
            if pod["metadata"].get("labels", {}).get("app") == "resident"}


def check_workload(path, attempt, workload, image):
    nodes = set(attempt["nodes"])
    elapsed = check_exercise(path, workload, len(nodes), attempt["peak_s"])

    def ready(obj):
        return any(item["type"] == "Ready" and item["status"] == "True"
                   for item in obj.get("status", {}).get("conditions", []))

    raft = None
    for phase in ["prepare", *(name + "-end" for name, _ in phase_windows(attempt))]:
        observed = read(path / f"{phase}.json")
        node_names = {obj["metadata"]["name"] for obj in observed["nodes"] if ready(obj)}
        expected_count = len(nodes) * (2 if phase.startswith("peak") else 1)
        if node_names != nodes or len(observed["pods"]) != expected_count:
            raise ValueError(f"unexpected Ready nodes or Pod count at {phase} in {path}")
        if attempt.get("recovery_s"):
            if phase == "prepare":
                residents = resident_ids(observed)
            if len(residents) != len(nodes) or resident_ids(observed) != residents:
                raise ValueError(f"resident Pods changed at {phase} in {path}")
        if not all(ready(pod) and len(pod["status"]["containerStatuses"]) == 1 and all(
            container["imageID"].endswith(image.split("@", 1)[1]) and container["restartCount"] == 0
            for container in pod["status"]["containerStatuses"]
        ) for pod in observed["pods"]):
            raise ValueError(f"unexpected Pod readiness, image or restarts at {phase} in {path}")
        if any(event.get("reason") == "Pulling" for event in observed["events"]):
            raise ValueError(f"unexpected workload image pull in {path}")
        if len(nodes) == 6:
            members = observed["raft"]
            roles = {member["name"]: member["leader"] for member in members}
            current = (observed["raft_term"], roles)
            if (len(roles) != 3 or sum(roles.values()) != 1 or not isinstance(current[0], int)
                    or (raft is not None and raft != current)):
                raise ValueError(f"unstable voting Raft cluster in {path}")
            raft = current
    return elapsed


def generate(root, verified=False, releases=None, comparison_baseline=None, report_topologies=None, rounds=5):
    releases = RELEASES if releases is None else releases
    scenarios_by_topology = {topology: scenarios for topology, scenarios in SCENARIOS.items()
                             if report_topologies is None or topology in report_topologies}
    records = {}
    completed = {}
    failures = []
    image = read(root / "raw/fixture.json")["workload_image"] if verified else None
    for metadata in sorted((root / "raw/trials").glob("*/*/round-*/*/attempt.json")):
        attempt = read(metadata)
        topology, key, rd, tag, _ = metadata.relative_to(root / "raw/trials").parts
        if topology not in scenarios_by_topology or key not in releases:
            continue
        if attempt["status"] != "completed":
            failures.append(str(metadata.parent.relative_to(root)))
            continue
        identity = (topology, key, rd)
        if identity in completed:
            raise ValueError(f"two completed attempts for {identity}")
        build = read(root / "raw/build" / key / "provenance.json")
        if attempt["binary_sha256"] != build["binary_sha256"]:
            raise ValueError(f"trial binary differs from verified retail build in {metadata}")
        if verified:
            check_approval(root / "raw/build" / key, build)
            pids = check_trial(metadata.parent, attempt, build["binary_sha256"], build.get("shim_sha256"))
        completed[identity] = tag
        for phase, seconds in phase_windows(attempt):
            synchronized = {} if topology == "six" and len(set(attempt["nodes"])) == 6 else None
            sources = []
            checkpoints = None
            for node in attempt["nodes"]:
                raw_path = metadata.parent / f"{node}-{phase}.jsonl"
                raw_bytes = raw_path.read_bytes()
                samples = [json.loads(line) for line in raw_bytes.splitlines()]
                roles = {row["role"] for row in samples}
                if len(roles) != 1:
                    raise ValueError(f"ambiguous role in {raw_path}")
                role = roles.pop()
                sample_identity = {"round": int(rd.split("-")[1]), "attempt": tag, "node": node,
                                   "role": role, "raw": str(raw_path.relative_to(root))}
                if verified:
                    check_samples(samples, attempt, node, phase, seconds)
                    if any(row["process"]["pid"] != pids[node] for row in samples):
                        raise ValueError(f"sampling window does not match trial evidence in {raw_path}")
                    sample_identity.update(binary_sha256=build["binary_sha256"],
                                           raw_sha256=hashlib.sha256(raw_bytes).hexdigest(),
                                           trial=str(metadata.relative_to(root)))
                    available = [row["mem_available_kib"] / 1024 for row in samples]
                    value = min(available) if phase.startswith("peak") else statistics.median(available)
                    records.setdefault((key, topology, f"{topology}-available", "memory", phase), []).append({
                        **sample_identity, "value": value,
                    })
                for scenario, process in SCENARIOS[topology].items():
                    if scenario in ["worker", "follower", "leader"] and role != scenario:
                        continue
                    values = observation(samples, process, phase)
                    for measure, value in zip(["memory", "cpu"], values):
                        records.setdefault((key, topology, scenario, measure, phase), []).append({
                            **sample_identity, "value": value,
                        })
                if synchronized is not None:
                    sources.append(sample_identity)
                    current = {row["tick"] for row in samples if row.get("checkpoint")}
                    checkpoints = current if checkpoints is None else checkpoints & current
                    if any(row.get("tick") != tick for tick, row in enumerate(samples)):
                        synchronized = None
                for scenario, metric, window, value in telemetry(samples, topology, phase, synchronized):
                    records.setdefault((key, topology, scenario, metric, window), []).append({
                        **sample_identity, "value": value,
                    })
            if synchronized and len(sources) == 6:
                trial = str(metadata.relative_to(root))
                cluster = dict(round=int(rd.split("-")[1]), attempt=tag, node="cluster", role="cluster",
                               raw=trial, trial=trial, sources=sources)
                if verified:
                    cluster.update(binary_sha256=build["binary_sha256"],
                                   raw_sha256=hashlib.sha256(metadata.read_bytes()).hexdigest())
                for scenario, metric, window, value in cluster_totals(synchronized, phase, seconds, checkpoints):
                    records.setdefault((key, topology, scenario, metric, window), []).append({
                        **cluster, "value": value,
                    })
        if verified:
            for phase, seconds in phase_windows(attempt):
                if not phase.startswith("peak"):
                    continue
                workload_path = metadata.parent / exercise_file(phase)
                workload_bytes = workload_path.read_bytes()
                workload = json.loads(workload_bytes)
                if phase == "peak":
                    elapsed = check_workload(metadata.parent, attempt, workload, image)
                else:
                    elapsed = check_exercise(workload_path, workload, len(attempt["nodes"]), seconds)
                records.setdefault((key, topology, f"{topology}-readiness", "readiness", phase), []).append({
                    "round": int(rd.split("-")[1]), "attempt": tag, "node": attempt["nodes"][0],
                    "role": "cluster" if topology == "six" else "single",
                    "raw": str(workload_path.relative_to(root)), "trial": str(metadata.relative_to(root)),
                    "raw_sha256": hashlib.sha256(workload_bytes).hexdigest(), "binary_sha256": build["binary_sha256"],
                    "value": elapsed,
                })

    # Preserve historical columns, then include new counters and phase windows
    # across every build. Missing evidence is unrecorded, never zero.
    columns = {}
    for topology, scenarios in scenarios_by_topology.items():
        columns[topology] = dict.fromkeys((scenario, measure, phase) for scenario in scenarios
                                          for measure in ("memory", "cpu") for phase in ("idle", "peak"))
        if verified:
            for phase in ("idle", "peak"):
                columns[topology][f"{topology}-available", "memory", phase] = None
            columns[topology][f"{topology}-readiness", "readiness", "peak"] = None
    for _, topology, scenario, measure, phase in records:
        if topology in columns:
            columns[topology][scenario, measure, phase] = None

    builds = []
    output_rows = []
    for key, (label, revision) in releases.items():
        provenance = root / "raw/build" / key / "provenance.json"
        build = read(provenance) if provenance.is_file() else {}
        if build and build["revision"] != revision:
            raise ValueError(f"unexpected revision in {provenance}")
        counts = {topology: sum(t == topology and k == key for t, k, _ in completed)
                  for topology in scenarios_by_topology}
        builds.append({"key": key, "label": label, "revision": revision, "completed": counts, **build})
        for topology, fields in columns.items():
            for scenario, measure, phase in fields:
                unit, source = accounting(scenario, measure)
                values = records.get((key, topology, scenario, measure, phase), [])
                output_rows.append(dict(build=label, fixture=topology, scenario=scenario, metric=measure,
                                        phase=phase, unit=unit, accounting=source,
                                        **describe([r["value"] for r in values if r["value"] is not None]),
                                        observations=values))
        for phase, field in [("stripped", "stripped_bytes"), ("unstripped", "unstripped_bytes")]:
            size = build.get(field)
            output_rows.append(dict(build=label, fixture="binary", scenario="size", metric="size",
                                    phase=phase, unit="MiB", accounting="file size",
                                    **describe([] if size is None else [size / 1024**2]), bytes=size, observations=[]))
    labels = LABELS
    if verified:
        labels = {**LABELS, "single-available": "Single-node MemAvailable", "six-available": "Cluster node MemAvailable",
                  "single-readiness": "Single-node deployment readiness", "six-readiness": "Cluster deployment readiness"}
        baseline_name = releases[comparison_baseline or "public"][0]
        baseline = {(row["fixture"], row["scenario"], row["metric"], row["phase"]): row["median"]
                    for row in output_rows if row["build"] == baseline_name}
        delta_field = "delta_baseline" if comparison_baseline else "delta_public"
        for row in output_rows:
            reference = baseline[row["fixture"], row["scenario"], row["metric"], row["phase"]]
            row[delta_field] = None if reference is None or row["median"] is None else row["median"] - reference
    default = comparison_baseline or ("public" if verified else "spec14")
    return {"labels": labels, "releases": builds, "defaultRelease": releases[default][0],
            "planned_trials": rounds * len(releases) * len(scenarios_by_topology), "verified": verified,
            **({"comparisonBaseline": releases[comparison_baseline][0]} if comparison_baseline else {}),
            "completed_trials": len(completed), "failed_attempts": failures, "summary": output_rows}


def viewer_assignment(summary):
    baseline = summary.get("comparisonBaseline")
    if baseline:
        key = next(build["key"] for build in summary["releases"] if build["label"] == baseline)
        return f"(window.litek8sBenchmarkRetests ??= {{}})[{json.dumps(key)}]"
    return "window.litek8sBenchmarks"


def read_viewer_data(path):
    # Parse the JSON payload without executing the browser assignment.
    assignment, _, payload = path.read_text().rstrip().partition(" = ")
    if not payload.endswith(";"):
        raise ValueError(f"invalid benchmark dataset in {path}")
    return assignment, json.loads(payload.removesuffix(";"))


def published_name(root):
    root = root.resolve()
    if root.is_relative_to(RESULTS):
        name = root.relative_to(RESULTS).as_posix()
        if name in PUBLISHED_RUNS:
            return name
    return None


def read_summary(root):
    name = published_name(root)
    path = (RUNS / name if name else root) / "viewer/data.js"
    if name and not path.is_file():
        assignment, datasets = read_viewer_data(BUNDLE)
        if assignment != BUNDLE_ASSIGNMENT:
            raise ValueError(f"invalid benchmark bundle assignment in {BUNDLE}")
        return datasets[name]
    assignment, summary = read_viewer_data(path)
    if assignment != viewer_assignment(summary):
        raise ValueError(f"invalid benchmark dataset assignment in {path}")
    return summary


def write_viewer_data(path, contents):
    path.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=path.parent) as scratch:
        pending = Path(scratch) / path.name
        pending.write_text(contents)
        pending.replace(path)


def bundle_results():
    RUNS.mkdir(exist_ok=True)
    with (RUNS / "bundle.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        datasets = []
        for name in PUBLISHED_RUNS:
            summary = read_summary(RESULTS / name)
            # Keep each statistic and its observations on one line in the generated bundle.
            metadata = json.dumps({key: value for key, value in summary.items() if key != "summary"}, allow_nan=False)
            rows = ",\n".join(f"      {json.dumps(row, allow_nan=False)}" for row in summary["summary"])
            datasets.append(f'  {json.dumps(name)}: {metadata[:-1]},\n    "summary": [\n{rows}\n    ]\n  }}')
        contents = ",\n".join(datasets)
        write_viewer_data(BUNDLE, f"{BUNDLE_ASSIGNMENT} = {{\n{contents}\n}};\n")


def summary_link(root):
    return os.path.relpath(BUNDLE, root) if published_name(root) else "viewer/data.js"


def write_files(root, summary):
    delta_field = "delta_baseline" if summary.get("comparisonBaseline") else "delta_public"
    fields = ["build", "fixture", "scenario", "metric", "phase", "unit", "accounting", "status",
              "min", "max", "median", "mean", "n", "bytes", delta_field]
    with (root / "summary.csv").open("w", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=fields, extrasaction="ignore")
        writer.writeheader()
        writer.writerows(summary["summary"])
    name = published_name(root)
    viewer = (RUNS / name if name else root) / "viewer"
    serialized = json.dumps(summary, indent=2, allow_nan=False)
    write_viewer_data(viewer / "data.js", f"{viewer_assignment(summary)} = {serialized};\n")
    if summary["verified"]:
        write_release_report(root, summary)


def write_release_report(root, summary):
    baseline = summary.get("comparisonBaseline", "shipped Public v0.2.26")
    delta_field = "delta_baseline" if "comparisonBaseline" in summary else "delta_public"
    lines = [
        "# Verified release trial results",
        "",
        f"{summary['completed_trials']} of {summary['planned_trials']} planned trials completed. "
        f"{len(summary['failed_attempts'])} failed attempts retained.",
        "",
        "PSS is reported in MiB. Cells show median [min, max] and observation count. "
        f"Δ is the signed difference from {baseline}.",
        "",
        "| Build | Single / six trials | Executable MiB | Role | Idle PSS | Peak PSS | Idle Δ | Peak Δ |",
        "|---|---:|---:|---|---:|---:|---:|---:|",
    ]
    pss = {(item["build"], item["scenario"], item["phase"]): item for item in summary["summary"]
           if item["accounting"] == "process PSS"}

    def cell(point):
        if not point["n"]:
            return "—"
        return f"{point['median']:.2f} [{point['min']:.2f}, {point['max']:.2f}] · {point['n']}"

    def delta(point):
        value = point[delta_field]
        return "—" if value is None else f"{value:+.2f}"

    for build in summary["releases"]:
        name = build["label"]
        if build.get("approved"):
            name = f"[{name}](raw/build/{build['key']}/provenance.json)"
        counts = build["completed"]
        size = f"{build['stripped_bytes'] / 1024**2:.2f}" if build.get("approved") else "—"
        for scenario in ["single", "single-shim", "single-shims", "single-total",
                         "leader", "follower", "worker", "shim", "shims", "total", "six-shims", "six-total"]:
            if not all((build["label"], scenario, phase) in pss for phase in ("idle", "peak")):
                continue
            idle = pss[build["label"], scenario, "idle"]
            peak = pss[build["label"], scenario, "peak"]
            if scenario != "single" and not (idle["n"] or peak["n"]):
                continue
            role = summary["labels"][scenario]
            lines.append(f"| {name} | {counts.get('single', '—')} / {counts.get('six', '—')} | {size} | {role} | "
                         f"{cell(idle)} | {cell(peak)} | {delta(idle)} | {delta(peak)} |")
    lines.extend(["", f"[Methodology and build evidence](README.md) · [CSV](summary.csv) · [Summary data]({summary_link(root)})"])
    (root / "measurements.md").write_text("\n".join(lines) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path, nargs="?")
    parser.add_argument("--verified", action="store_true")
    parser.add_argument("--bundle", action="store_true", help="Gather the named studies into the shared viewer data.js")
    args = parser.parse_args()
    if args.bundle:
        if args.results or args.verified:
            parser.error("--bundle takes no results directory or --verified flag")
        bundle_results()
    elif args.results:
        write_files(args.results, generate(args.results, verified=args.verified))
    else:
        parser.error("provide a results directory or --bundle")
