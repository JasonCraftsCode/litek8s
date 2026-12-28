"""Recompute the native ARM64 tables. Only count litek8s processes."""
import argparse
from collections import Counter
import gzip
import json
import math
from pathlib import Path
from statistics import median

ROOT = Path(__file__).parent
ROLES = ("worker", "follower", "single", "leader", "shim")


def check(condition, context):
    if not condition:
        raise ValueError(context)


def pss(procs):
    return sum(p["pss_kib"] for p in procs) / 1024


def ticks(proc):
    return proc["cpu_ticks"]


def rate(first, last, hz):
    duration = (last["monotonic_ns"] - first["monotonic_ns"]) / 1e9
    starts, ends = first["processes"], last["processes"]
    check([(p["pid"], p["start_ticks"]) for p in starts] == [(p["pid"], p["start_ticks"]) for p in ends],
          "changed process identity")
    delta = sum(map(ticks, ends)) - sum(map(ticks, starts))
    check(duration > 0 and delta >= 0, "nonmonotonic clock or CPU")
    return 100 * delta / (hz * duration)


def six_node(trial):
    check(trial["exercise"]["deployment_replicas"] == 6 and
          list(trial["exercise"]["http_requests"].values()) == [120] * 6, "incomplete six-node traffic")
    result = {}
    for phase, seconds in [("idle", 15), ("peak", 24)]:
        guests = trial[phase]
        check(len(guests) == 6, phase)
        check(Counter(run[0]["role"] for run in guests) == {"leader": 1, "follower": 2, "worker": 3}, "roles")
        pct = 0
        for rows in guests:
            check([r["tick"] for r in rows] == list(range(seconds + 1)), "incomplete node series")
            endpoints = [dict(r, processes=[r["process"], r["shim"]]) for r in (rows[0], rows[-1])]
            pct += rate(*endpoints, rows[0]["clock_ticks_per_second"])
        totals = []
        for rows in zip(*guests):
            times = [row["utc_ns"] for row in rows]
            check(max(times) - min(times) < 250_000_000, "six-guest sample clocks diverged")
            totals.append(sum(pss([r["process"], r["shim"]]) for r in rows))
        result[phase] = dict(median_mib=median(totals), max_mib=max(totals), cpu_pct=pct)
    return result


def cluster(trials):
    check(len(trials) == 3, "expected three six-node runs")
    runs = [six_node(data) for data in trials]
    result = {}
    for phase in ("idle", "peak"):
        metrics = result[phase] = {}
        for key in ("median_mib", "max_mib", "cpu_pct"):
            values = [r[phase][key] for r in runs]
            metrics[key] = {"median": median(values), "min": min(values), "max": max(values)}
    return result


def rollout(run):
    check(run["fleet"]["counts"] == {"Accept": 100, "Refuse": 100}, "fleet preview results")
    for ns, period, phase in (("canary", 30, "Failed"), ("stable", 45, "Healthy")):
        state = run["status"][ns]
        obs = state["observation"]
        check(state["phase"] == phase and obs["samples"] == 2 and obs["missingSamples"] == 0
              and obs["application"]["intervalSeconds"] == period, "rollout verdict")
    result = {}
    for phase, seconds in (("idle", 15), ("observing", 49), ("completed", 15)):
        rows = run[phase]
        check(len(rows) == seconds + 1 and all(len(r["processes"]) == 3 for r in rows), phase)
        result[phase] = dict(median_mib=median(pss(r["processes"]) for r in rows),
                             cpu_pct=rate(rows[0], rows[-1], run["clock_ticks_per_second"]))
    return result


def integrations(data):
    digest = data["sha256"]
    gate, services, move = (data[key] for key in ("gateway", "services", "move"))
    check(gate["binaries"]["litek8s"] == "sha256:" + digest and services["litek8s"] == move["binary"] == digest,
          "integration binaries differ")
    rows = gate["samples"]
    check(max(len(r["monitors"]) for r in rows) == 1, "unexpected monitor count")
    cpus = {}
    for row in rows:
        for proc in [row["server"], *row["monitors"]]:
            cpus[proc["pid"], proc["start_ticks"]] = ticks(proc)
    check(len(cpus) == 2, "changed monitor or server")
    gateway = dict(max_mib=max(pss([r["server"], *r["monitors"]]) for r in rows),
                   observed_cpu_s=sum(cpus.values()) / gate["ticks_per_second"])
    events = move["events"]
    check([s["destination"] for s in events] == ["pgo1", "pgo3", "pgo1", "standalone"]
          and len({s["uid"] for s in events[:3]}) == 3
          and all(s["oldCredentialStatus"] == 403 and s["warning"] == "ReducedCapacity" for s in events[1:]),
          "incomplete transfer")
    server = services["server"]
    return dict(gateway=gateway,
                auth=dict(before_mib=pss([server["before"]]), after_mib=pss([server["after"]]),
                          cpu_s=(ticks(server["after"]) - ticks(server["before"])) / server["clock_ticks_per_second"]),
                move=dict(max_worker_mib=max(pss([s["worker"]]) for s in events[:3]),
                          max_server_mib=max(pss([p]) for s in events for p in s["after"].values()),
                          server_cpu_s=sum(ticks(events[-1]["after"][site]) - ticks(events[0]["before"][site])
                                           for site in ("pgo1", "pgo3")) / move["clockTicks"]))


def roles(rows, digest, shim):
    output = {}
    for role in ROLES:
        group = [r for r in rows if r["topology"] == role]
        check(len(group) == 3 and all(r["binary_sha256"] == digest for r in group), role)
        if role == "shim":
            check(all(r["shims"][key]["count"] == count and r["shims"][key]["shim_sha256"] == shim
                      for r in group for key, count in (("one", 1), ("eight", 8))), "shim identity")
            output[role] = {k: median(r["shims"][k]["Pss"] for r in group) for k in ("one", "eight")}
            continue
        values = {phase + "_mib": median(r[phase + "_pss_kib"]["Pss"] for r in group) / 1024
                  for phase in ("idle", "peak", "settled")}
        values.update(idle_cpu_pct=median(r["idle_cpu_core_pct"] for r in group),
                      rollout_ms=median(r["rollout_ms"] for r in group),
                      errors=sum(r["service_errors"] for r in group), requests=sum(r["service_requests"] for r in group))
        if role != "worker":
            probes = [r["list_pods"] for r in group]
            check(all(p["samples"] == 200 and p["batch_requests"] == 3000 and p["batch_cpu_usec"] > 0 for p in probes),
                  "missing LIST measurements")
            samples = [p["batch_cpu_usec"] / p["batch_requests"] for p in probes]
            values.update(cpu_us=median(samples), min_cpu_us=min(samples), max_cpu_us=max(samples),
                          p99_ms=median(p["p99_ms"] for p in probes))
        if role == "leader":
            values.update(failover_ms=median(r["leader_failover_ms"] for r in group),
                          recovery_errors=sum(r["failover_service_errors"] for r in group),
                          recovery_requests=sum(r["failover_service_requests"] for r in group))
        output[role] = values
    return output


def summarize(series):
    check(set(series) == {"base", "head", "reuse", "size"} and
          len({v["sha256"] for v in series.values()}) == 4 and
          len({v["shim"] for v in series.values()}) == 1, "unexpected matrix")
    results = {}
    for name, data in series.items():
        result = dict(bytes=data["bytes"], rollout=rollout(data["app"]),
                      roles=roles(data["cases"], data["sha256"], data["shim"]))
        if name in ("base", "head"):
            result.update(integrations(data))
        if name != "reuse":
            result["six"] = cluster(data["six"])
        results[name] = result
    return results


def corrected(series):
    check(set(series) == {"base", "head"}, "expected both lease builds")
    result = {}
    for name, directory in (("base", "qualification"), ("head", "final")):
        record = json.loads((ROOT / directory / "receipt.json").read_text())
        data = series[name]
        check(data["sha256"] == record["binary_sha256"], name)
        result[name] = dict(roles=roles(data["cases"], data["sha256"], data["shim"]))
    check(series["base"]["shim"] == series["head"]["shim"], "changed monitor")
    result["head"].update(rollout=rollout(series["head"]["app"]), six=six_node(series["head"]["six"]))
    return result


def follower(rows):
    check([r["stage"] for r in rows] == ["head", "base", "base", "head"], "follower build order")
    results = []
    for row in rows:
        directory = "final" if row["stage"] == "head" else "qualification"
        record = json.loads((ROOT / directory / "receipt.json").read_text())
        check(row["binary_sha256"] == record["binary_sha256"] and row["topology"] == "follower" and
              row["nodes"] == ["pgo1", "pgo2", "pgo3"], row["tag"])
        data = row["list_pods"]
        values = data["paced_ms"]
        check(len(values) == data["samples"] == 1500 and all(math.isfinite(x) and x > 0 for x in values),
              "incomplete LIST samples")
        check(data["p50_ms"] == median(values) and data["p99_ms"] == sorted(values)[1484],
              "incorrect latency summary")
        check(data["batch_requests"] == 6000 and data["batch_cpu_usec"] > 0 and data["batch_ms"] > 0,
              "incomplete CPU batch")
        check(row["service_requests"] > 0 and row["service_errors"] == 0, "service errors")
        results.append(dict(stage=row["stage"], p50_ms=data["p50_ms"], p99_ms=data["p99_ms"],
                            cpu_us=data["batch_cpu_usec"] / data["batch_requests"],
                            requests=row["service_requests"]))
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("experiment", choices=["compiler", "corrected", "follower"], nargs="?", default="compiler")
    name, summarize_run = {
        "compiler": ("samples", summarize),
        "corrected": ("final/samples", corrected),
        "follower": ("final/follower", follower),
    }[parser.parse_args().experiment]
    with gzip.open(ROOT / (name + ".json.gz"), "rt") as stream:
        print(json.dumps(summarize_run(json.load(stream)), indent=2, sort_keys=True))
