"""Replay the optional extended native Spec 16 trials. Refuse partial trials."""

import argparse
import gzip
import itertools
import json
import re
import runpy
from pathlib import Path
from statistics import mean, median

report = runpy.run_path(str(Path(__file__).with_name("spec16-report.py")))
require = report["require"]


def paced(record, bursts):
    rows = record["rows"]
    phases = report["churn"]["summarize"](rows, True, bursts)
    active = [phase for phase in phases if phase["writers"]]
    idle = phases[-1]["nodes"]
    duration = min(rows[-1]["nodes"][n][-1]["time"] - rows[0]["nodes"][n][0]["time"] for n in idle)
    require(bursts < 120 or duration >= 7200, "incomplete soak")
    result = {}
    for node, cost in idle.items():
        require("code_mib" in cost, "missing executable maps")
        result[node] = {k: cost[k] for k in ("role", "core_mib", "anonymous_mib", "code_mib", "cpu_pct")}
        result[node]["sampled_major_faults"] = sum(phase["nodes"][node]["major_faults"] for phase in phases)
        result[node]["peak_mib"] = max(phase["nodes"][node]["peak_mib"] for phase in phases)
        if bursts >= 12:
            # File-backed pages can leave the working set before the final
            # idle window. Report all equal rests as well as the endpoints.
            idle_windows = [phase["nodes"][node] for phase in phases if phase["seconds"] == 20 and not phase["writers"]]
            result[node]["rest_windows"] = len(idle_windows)
            result[node]["rests_over_30_mib"] = sum(window["core_mib"] > 30 for window in idle_windows)
            for key in ("core_mib", "code_mib", "anonymous_mib"):
                result[node]["rest_median_" + key] = median(window[key] for window in idle_windows)
                early = median(window[key] for window in idle_windows[5:8])
                late = median(window[key] for window in idle_windows[-3:])
                result[node]["growth_" + key] = late - early
    return {
        "writes": sum(row["traffic"]["writes"] for row in rows if row["writers"]),
        "elapsed_s": duration,
        "cluster_cpu_us_per_write": mean(stage["cluster_cpu_us_per_write"] for stage in active),
        "median_burst_p99_ms": median(stage["p99_ms"] for stage in active),
        "max_peer_ms": max(stage["peer_ms"] for stage in active),
        "final_idle": result,
    }


def resources(rows, ticks, monitors=None):
    return report["samples"](
        [
            {
                "time": row["monotonic_ns"] / 1e9,
                "processes": row["processes"] if "processes" in row else [row["server"], *row["monitors"]],
            }
            for row in rows
        ],
        ticks,
        monitors,
    )


def tenants(record):
    stages = record["events"]
    require(
        set(stages[0]["conditions"]) == {"MemoryPressure", "PIDPressure", "DiskPressure"}
        and all(stage["conditions"].keys() == stages[0]["conditions"].keys() for stage in stages)
        and set(stages[0]["conditions"].values()) == set(stages[-1]["conditions"].values()) == {"False"}
        and any(
            set(stage["conditions"].values()) == {"True"}
            and stage["time"] <= record["evicted_s"] <= stages[-1]["time"] - 60
            for stage in stages
        ),
        "missing pressure cycle",
    )
    samples = record["samples"]
    require(len(samples[0]["processes"]) == 3 and len(samples[-1]["processes"]) == 2, "expected one eviction")
    checks = record["checks"]
    require(
        len(checks) >= 110
        and all(0 < b - a < 2 for a, b in itertools.pairwise(checks))
        and checks[0] <= stages[0]["time"]
        and 0 <= stages[-1]["time"] - checks[-1] < 2,
        "steady HTTP probe gap",
    )
    require(
        set(record["volumes"]) == {"steady", "burst"}
        and len(set(record["volumes"].values())) == 2
        and record["cross_namespace_denials"] == 6
        and record["blocked_peer_directions"] == 2,
        "missing tenant isolation",
    )
    return dict(
        http_checks=len(checks),
        max_gap_s=max(b - a for a, b in itertools.pairwise(checks)),
        evicted_s=record["evicted_s"],
        recovered_s=stages[-1]["time"],
        **resources(samples, record["ticks"]),
    )


def mixed(record):
    require(record["intervals"] == {"recover": 30, "no-traffic": 45}, "missing mixed intervals")
    result = {}
    for name in ("baseline", "candidate"):
        stage = record[name]
        good = name == "baseline"
        require(
            stage["neighbor_calls"] >= 120 and (stage["errors"] == 0 if good else stage["errors"] >= 10),
            "missing concurrent requests",
        )
        for app, interval in record["intervals"].items():
            verdict = stage["verdicts"][app]
            metrics = verdict["observation"]["application"]
            expected = "Healthy" if good else ("RolledBack" if app == "recover" else "RecoveryFailed")
            require(
                verdict["phase"] == expected
                and metrics["intervalSeconds"] == interval
                and metrics["pairs"] >= 1,
                "rollout or interval changed",
            )
            if not good:
                baseline = record["baseline"]["verdicts"][app]["lastHealthyCounts"]
                require(
                    metrics["baseline"] == baseline
                    and baseline["total"] >= 10
                    and baseline["failed"] == 0
                    and "VerifyingRollback" in stage["phases"][app],
                    "missing baseline or rollback",
                )
                if app == "no-traffic":
                    require(
                        verdict["reason"] == "InsufficientTraffic" and metrics["requests"] == 0,
                        "no-traffic recovery accepted",
                    )
        result[name] = dict(
            neighbor_calls=stage["neighbor_calls"], **resources(stage["samples"], record["ticks"])
        )
    return result


def monitors(rows):
    require(
        len(rows) == 82
        and rows[-1]["result"] == "passed"
        and set(rows[-1]["checks"])
        == {
            "rotation",
            "attach",
            "resize",
            "reap",
            "adopt",
            "previous",
            "rollback",
            "exit",
            "oom",
            "death",
            "cleanup",
        }
        and len({r["litek8s"] for r in rows[0]["digests"]}) == 3,
        "incomplete monitor lifecycle",
    )
    result = {}
    owners = None
    for i, stage in enumerate(("base", "base", "upgrade-1", "upgrade-2", "rollback")):
        shape = "multi" if i else "single"
        window = rows[1 + i * 16 : 17 + i * 16]
        points = []
        for row in window:
            require(
                row["stage"] == stage and row["shape"] == shape and row["kind"] == "standalone",
                "wrong monitor stage",
            )
            procs = row["processes"]
            identity = [(p["pid"], p["startTicks"], p["device"], p["inode"]) for p in procs]
            require(all(p["startTicks"] > 0 for p in procs), "invalid process identity")
            if i:
                if owners is None:
                    owners = identity
                require(owners == identity, "lost original monitors")
            points.append(
                {
                    "time": row["time"],
                    "processes": [
                        {
                            "pid": p["pid"],
                            "start_ticks": p["startTicks"],
                            "pss_kib": p["pssKiB"],
                            "cpu_ticks": p["cpuTicks"],
                        }
                        for p in procs
                    ],
                }
            )
        result[shape + "_" + stage] = report["samples"](points, rows[0]["ticks"], 2 if i else 0)
    return result


def load(group, path):
    with (gzip.open if path.suffix == ".gz" else open)(path, "rt") as stream:
        if group == "monitors":
            return [json.loads(line) for line in stream]
        return json.load(stream)


def summarize(group, record, bursts=None):
    if group == "monitors":
        return monitors(record)
    if group == "switch":
        old, new = [item["binary"] for item in record["observations"][:2]]
        require(old != new, "unchanged release")
        return report["upgrade"](record, old, new)
    if group == "paced":
        require(bursts is not None, "supply the expected burst count")
        return paced(record, bursts)
    if group == "tenants":
        return tenants(record)
    if group == "mixed":
        return mixed(record)
    if group == "restricted":
        require(record["authenticated_calls"] == 4 and 0 < record["closed_s"] <= 2, "failed revocation")
        return dict(closed_s=record["closed_s"], **resources(record["samples"], record["ticks"], 1))
    if group in ("hub", "relay"):
        stages = record["stages"]
        fixed = group == "hub"
        expected = (
            ["direct", "hub", "standby", "withdrawn", "restored", "direct-again"]
            if fixed
            else ["direct", "relay", "standby", "direct-again"]
        )
        require([s["phase"] for s in stages] == expected, "missing routing checks")
        require(
            stages[0]["owners"] == stages[-1]["owners"] == ["pgo3", "pgo2"]
            and {s["owners"][0] for s in stages[1:3]} == {"pgo1", "pgo4"}
            and all(a == b for a, b in (s["owners"] for s in stages[1:-1])),
            "asymmetric routing",
        )
        if fixed:
            require(
                stages[3]["owners"] == [None, None] and stages[4]["owners"] == stages[1]["owners"],
                "missing withdrawal or recovery",
            )
            for stage in stages[1:-1]:
                require(stage["peers"] == {k: ["pgo1", "pgo4"] for k in ("pgo2", "pgo3")}, "unexpected peer")
        traffic = record["traffic"]
        require(
            set(traffic) == {"pgo2", "pgo3"}
            and all(30 <= p["received"] < p["sent"] for p in traffic.values()),
            "incomplete traffic",
        )
        costs = {}
        for n in ("pgo1", "pgo2", "pgo3", "pgo4"):
            observed = [stage["usage"][n] for stage in stages]
            require(all(len(ps) == 1 + int(n in traffic) for ps in observed), "missing routing process")
            times = [ps[0]["sample_ns"] for ps in observed]
            require(all(b > a for a, b in itertools.pairwise(times)), "invalid routing window")
            duration = (times[-1] - times[0]) / 1e9
            values = [
                report["endpoints"](old, new, record["ticks"])
                for a, b in itertools.pairwise(observed)
                for old, new in zip(a, b)
            ]
            cpu = sum(v["cpu_s"] for v in values)
            costs[n] = {
                "seconds": duration,
                "cpu_s": cpu,
                "cpu_pct": 100 * cpu / duration,
                "median_mib": median(sum(p["pss_kib"] for p in ps) / 1024 for ps in observed),
                "final_mib": sum(p["pss_kib"] for p in observed[-1]) / 1024,
            }
        return {
            "costs": costs,
            "max_gap_s": max(t["max_gap_s"] for t in traffic.values()),
            "convergence_s": {s["phase"]: s["elapsed_s"] for s in stages},
        }
    if group == "site":
        point, target = record["source"]["point"], record["target"]
        require(
            point["pv"] != point["receipt"]["pv"]
            and point["volume"] != point["receipt"]["volume"]
            and point["claim"] != point["receipt"]["claim"]
            and point["digest"] == target["digest"]
            and target["rejected_wrong_key"]
            and target["rejected_missing_policy"]
            and target["rejected_missing_volume"]
            and target["acknowledged"] == target["recovered"] == 1
            and target["last_transaction"] == 2,
            "incomplete recovery",
        )
        phases = [point["writer"], target["reader"], target["resumed"]]
        require(
            len({p["binary"] for p in phases}) == 1 and len({p["container"] for p in phases}) == 3,
            "stale release or workload",
        )
        return {
            "fence_to_write_s": record["fence_to_write_s"],
            "sqlite": target["sql_engine"],
            "pss_mib": [(p["server"]["pss_kib"] + p["monitor"]["pss_kib"]) / 1024 for p in phases],
        }
    if group == "gateway":
        require(
            all(
                record[key]
                for key in (
                    "guarded_route",
                    "direct_denied",
                    "outage_denied",
                    "rotated_upstream_key",
                    "revoked_new_connections",
                    "blocked_established_requests",
                    "revoked_job_sandbox",
                    "provider_stream_closed",
                )
            ),
            "missing guard",
        )
        ticks = record["ticks_per_second"]
        costs = {k: resources(record[k], ticks, 1) for k in ("ordinary", "guarded")}
        require(all(window["seconds"] >= 60 for window in costs.values()), "incomplete gateway comparison")
        costs["requests"] = resources(record["samples"], ticks)
        return costs
    raise ValueError("unknown experiment")


def collect(folder):
    """Cross-check every build identity as well as the individual outcomes."""

    def read(group):
        return load(group, folder / (group + ".json.gz"))

    result = {}
    for label, bursts in (
        ("control", 6),
        ("control-repeat", 6),
        ("layout", 6),
        ("layout-repeat", 6),
        ("soak", 120),
        ("final-profile", 6),
        ("final", 6),
        ("final-soak", 120),
    ):
        record = read(label)
        require(
            all(re.fullmatch(r"[a-f0-9]{64}", record[key]) for key in ("binary", "shim")),
            "missing build hash",
        )
        result[label] = dict(binary=record["binary"], shim=record["shim"], **paced(record, bursts))
    previous, layout, final = (result[k]["binary"] for k in ("control", "layout", "final"))
    shim = result["control"]["shim"]
    require(
        len({previous, layout, result["final-profile"]["binary"], final}) == 4
        and all(stage["shim"] == shim for stage in result.values())
        and previous == result["control-repeat"]["binary"] == result["soak"]["binary"]
        and layout == result["layout-repeat"]["binary"]
        and final == result["final-soak"]["binary"],
        "wrong layout or control build",
    )
    for group in ("tenants", "mixed", "site", "monitors", "switch", "restricted", "gateway", "hub", "relay"):
        record = read(group)
        if group == "monitors":
            pairs = record[0]["digests"]
            require(
                len(pairs) == 3
                and [p["litek8s"] for p in pairs[1:]] == [previous, final]
                and all(p["litek8s-shim"] == shim for p in pairs),
                "wrong monitor builds",
            )
        elif group == "switch":
            require(
                [r["binary"] for r in record["observations"]] == [previous, final, previous, final],
                "wrong upgrade builds",
            )
        elif group == "site":
            require(record["target"]["resumed"]["binary"] == final, "wrong site release")
        elif group == "gateway":
            require(
                record["binaries"] == {"litek8s": "sha256:" + final, "litek8s-shim": "sha256:" + shim},
                "wrong gateway release",
            )
        else:
            require(record["binary"] == final, "wrong " + group + " release")
        result[group] = summarize(group, record)
    return result


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("group")
    cli.add_argument("path", type=Path)
    cli.add_argument("--bursts", type=int)
    args = cli.parse_args()
    result = (
        collect(args.path)
        if args.group == "suite"
        else summarize(args.group, load(args.group, args.path), args.bursts)
    )
    print(json.dumps(result, indent=2))
