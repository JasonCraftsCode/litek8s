"""Validate and summarize only the included litek8s processes in the saved trials."""
import gzip
import json
from pathlib import Path
import re
from statistics import median


def check(truth, message):
    if not truth:
        raise ValueError(message)


def summary(rows, hz, count, seconds=None):
    check(len(rows) >= 2 and hz > 0, "incomplete samples")
    elapsed = (rows[-1]["monotonic_ns"] - rows[0]["monotonic_ns"]) / 1e9
    if seconds:
        check(len(rows) == seconds + 1 and abs(elapsed - seconds) < .5, "incomplete sampling window")
    check(all(b["monotonic_ns"] > a["monotonic_ns"] for a, b in zip(rows, rows[1:])), "clock reversal")
    processes = [row["processes"] for row in rows]
    check(all(len(p) == count for p in processes), "wrong process count")
    ticks = 0
    for series in zip(*processes):
        check(len({(p["pid"], p["start_ticks"]) for p in series}) == 1, "process replacement")
        check(all(b["cpu_ticks"] >= a["cpu_ticks"] for a, b in zip(series, series[1:])), "counter reset")
        ticks += series[-1]["cpu_ticks"] - series[0]["cpu_ticks"]
    totals = [sum(p["pss_kib"] for p in row) for row in processes]
    result = {"seconds": round(elapsed, 3), "cpu_ticks": ticks, "cpu_percent": round(100 * ticks / hz / elapsed, 4),
              "server_median_kib": median(row[0]["pss_kib"] for row in processes),
              "monitors_median_kib": median(sum(p["pss_kib"] for p in row[1:]) for row in processes),
              "median_kib": median(totals), "mean_kib": round(sum(totals) / len(totals), 2), "max_kib": max(totals)}
    for key in ("pss_anon_kib", "pss_file_kib"):
        if all(key in p for row in processes for p in row):
            result[key] = median(sum(p[key] for p in row) for row in processes)
    return result


def resource(data):
    check(sum(data["exercise"]["http_requests"].values()) == 120, "incomplete workload")
    return {phase: summary(data[phase], data["clock_ticks_per_second"], count, seconds)
            for phase, count, seconds in [("empty", 1, 15), ("idle", 2, 15), ("peak", 2, 24)]}


def health(data, fleet):
    hz = data["clock_ticks_per_second"]
    results = {key: summary(data[key], hz, 3, seconds)
               for key, seconds in [("idle", 15), ("observing", 49), ("completed", 15)]}
    for name, interval, phase in [("canary", 30, "Failed"), ("stable", 45, "Healthy")]:
        state = data["status"][name]
        obs = state["observation"]
        app = obs["application"]
        delta = app["lastSampleMs"] - obs["startedAtMs"]
        check(state["phase"] == phase and app["intervalSeconds"] == interval and obs["samples"] == 2
              and obs["missingSamples"] == 0 and app["pairs"] == 1 and app["requests"] >= 10
              and interval * 1000 <= delta < interval * 1000 + 3000 and "previous" not in app,
              "missing or invalid verdict")
        results[name] = {"phase": phase, "ms": delta, "failures": app["failed"], "requests": app["requests"]}
    if fleet:
        check(data["fleet"]["counts"] == {"Accept": 100, "Refuse": 100}, "missing fleet decisions")
        results["fleet"] = summary(data["fleet"]["samples"], hz, 3)
    return results


def job(data, restricted):
    rows = data["samples"]
    check(data["restricted"] == restricted and any(row["monitors"] for row in rows), "missing monitor")
    check(any(c["denied"] for c in data["clients"]), "missing negative test")
    server = summary([{"monotonic_ns": r["monotonic_ns"], "processes": [r["server"]]} for r in rows],
                     data["clock_ticks_per_second"], 1)
    return {"server": server, "client_cpu_seconds": round(sum(c["cpu_seconds"] for c in data["clients"]), 5),
            "observed_max_kib": max(row["server"]["pss_kib"] + sum(p["pss_kib"] for p in row["monitors"])
                                    for row in rows),
            "monitor_ticks_observed": max(sum(m["cpu_ticks"] for m in r["monitors"]) for r in rows)}


def recovery(drills):
    check(sorted((row["storage"], row["members"]) for row in drills) == [("raft", 3), ("wal", 1)]
          and all(row["recovered"] == row["acknowledged"] == 7 and row["application_http"] == 200
                  and row["volume_verified"] and row["litek8s_cpu_seconds"] > 0 for row in drills),
          "incomplete drill")
    return {row["storage"]: {key: round(row[key], 4) for key in ("restore_seconds", "litek8s_cpu_seconds")}
            for row in drills}


def pgo_comparison(data):
    profiles = data["profiles"]
    inputs = profiles["inputs"]
    hashes, shims = set(), set()
    result = {}
    for name in ("reuse", "trained", "blend"):
        profile = inputs["release"] if name == "reuse" else profiles[name]
        if name != "reuse":
            count = sum(inputs[k]["counts"] * weight for k, weight in profile["weights"].items())
            check(count == profile["counts"] > 0, "incorrect weighted profile")
        checksums, rounds = set(), []
        for pair in data[name]["trials"]:
            for key, trial in pair.items():
                attempt = trial["attempt"]
                check(attempt["status"] == attempt["teardown"] == "completed" and not attempt["training"]
                      and attempt["rollout_health"] == (key == "observe")
                      and attempt["binary_sha256"] == attempt["expected_binary_sha256"],
                      "invalid profile evaluation")
                checksums.add(attempt["binary_sha256"])
                shims.add(trial["shim"])
            phases = resource(pair["idle"])
            phases.update({"rollout_" + k: v for k, v in health(pair["observe"]["result"], False).items()
                           if "median_kib" in v})
            rounds.append(phases)
        check(len(rounds) == 2 and len(checksums) == 1, "missing trial or mixed builds")
        hashes.update(checksums)
        pressure = data[name]["pressure"]
        check(len(pressure["samples"]) >= 90, "short pressure trial")
        result[name] = {"binary_sha256": next(iter(checksums)), "bytes": data[name]["bytes"],
                        "profile_sha256": profile["sha256"], "phases": {},
                        "hash_mismatch_warnings": data[name]["hash_mismatch_warnings"],
                        "pressure": summary(pressure["samples"], pressure["clock_ticks_per_second"], 1)}
        for phase in rounds[0]:
            values = [r[phase] for r in rounds]
            result[name]["phases"][phase] = {
                "median_kib_by_trial": [v["median_kib"] for v in values],
                "median_mib": round(median(v["median_kib"] for v in values) / 1024, 3),
                "cpu_ticks": [v["cpu_ticks"] for v in values],
                "cpu_percent": [v["cpu_percent"] for v in values],
            }
    check(len(shims) == 1 and len(hashes) == 3 and profiles["instrumented"] not in hashes,
          "expected three distinct non-training servers and one monitor")
    for name in ("reuse", "blend"):
        for key in ("signed", "restricted"):
            attempt = data[name][key]
            check(attempt["pair"] == {"bin/litek8s": "sha256:" + result[name]["binary_sha256"],
                                      "bin/litek8s-shim": "sha256:" + next(iter(shims))}, "unexpected Job binary")
            result[name][key] = job(attempt, key == "restricted")
    return result


def guest_samples(samples):
    check(len(samples) >= 8 and all(a["monotonic_ns"] < b["monotonic_ns"] for a, b in zip(samples, samples[1:])),
          "missing or unordered guest samples")
    processes = {}
    totals = []
    for row in samples:
        check(row["clock_ticks_per_second"] == 100, "unexpected clock")
        totals.append(sum(p["pss_kib"] for p in row["processes"]))
        unique = set()
        for p in row["processes"]:
            check(p["role"] in ("kube", "litek8s-shim") and p["pid"] not in unique and p["pss_kib"] > 0,
                  "invalid guest process")
            unique.add(p["pid"])
            ticks = processes.setdefault((p["role"], p["pid"], p["start_ticks"]), [])
            check(not ticks or p["cpu_ticks"] >= ticks[-1], "invalid CPU counter")
            ticks.append(p["cpu_ticks"])
    return {"samples": len(samples), "observed_max_kib": max(totals),
            "cpu_seconds_observed": sum(t[-1] - t[0] for t in processes.values()) / 100}


def reboot(run, builds):
    check(run["server"] == builds["blend"]["binary_sha256"] and run["probes"] > 0
          and run["outcome"] == "worker reboot passed with a blocked drain, healthy replacements and idempotent resume",
          "worker reboot not confirmed")
    initial, completed = run["drained"], run["completed"]
    check(initial["phase"] == "AwaitingReboot" and completed["phase"] == "Complete"
          and initial["reboot"] and not initial["wasCordoned"] and initial["node"] == "lk2"
          and initial["sequence"] == 2 and initial["generation"] < completed["generation"]
          and dict(initial, phase="Complete", generation=completed["generation"]) == completed,
          "maintenance record did not advance correctly")
    check("no spare placement" in run["placement"] and "429 Too Many Requests" in run["budget"]
          and "disruption budget" in run["budget"] and "cannot begin this operation" in run["competing"]
          and "cannot begin this operation" in run["stale"], "missing maintenance refusal")
    check(any(sum(p["role"] == "litek8s-shim" for p in row["processes"]) == 2
              for row in run["samples"]["lk3"]), "missing replacement monitors")
    result = {name: guest_samples(run["samples"][name]) for name in ("lk1", "lk2", "lk3", "rejoined")}
    return {"probes_during_reboot": run["probes"], "observations": result}


def isolation(data, builds):
    result = {}
    for mode, build, expected in [("wal", "reuse", "Restored standalone"), ("raft", "blend", "Scoped credentials")]:
        run = data[mode]
        check(run["server"] == builds[build]["binary_sha256"] and any(s.startswith(expected) for s in run["outcome"])
              and sum(s.startswith("Paired identities") for s in run["outcome"]) == (2 if mode == "wal" else 1),
              "missing authorization or recovery verdict")
        result[mode] = {}
        for node in ("lk1", "lk2", "lk3"):
            samples = run["samples"][node]
            check(len(samples) >= 15, "short isolation run")
            result[mode][node] = guest_samples(samples)
    return result


def main(data):
    for trial in [data["control"], data["candidate"], data["application"], data["volume"]]:
        attempt = trial["attempt"]
        check(attempt["status"] == attempt["teardown"] == "completed", "incomplete trial")
        check(attempt["binary_sha256"] == attempt["expected_binary_sha256"]
              and re.fullmatch("[a-f0-9]{64}", trial["shim"]), "wrong executable")
    binary = data["candidate"]["attempt"]["binary_sha256"]
    control = data["control"]["attempt"]["binary_sha256"]
    shim = data["candidate"]["shim"]
    check(all(data[name]["shim"] == shim for name in ("control", "application", "volume")), "changed shim")
    check(control != binary and all(data[name]["attempt"]["binary_sha256"] == binary
                                    for name in ("application", "volume")), "unexpected version")
    volume = data["volume"]["result"]
    check(volume["upgrade"] and volume["before"]["binary"] == control
          and volume["adopted"]["binary"] == volume["restored"]["binary"] == binary
          and volume["recovered"] == volume["acknowledged"] == 1, "invalid recovery")
    before, adopted, restored = (volume[name] for name in ("before", "adopted", "restored"))
    check(all(before[key] == adopted[key] != restored[key] for key in ("pod", "container"))
          and all(before["monitor"][key] == adopted["monitor"][key] for key in ("pid", "start_ticks"))
          and before["server"]["pid"] != adopted["server"]["pid"], "upgrade did not preserve the workload")
    for name in ("signed", "restricted"):
        check(data[name]["pair"] == {"bin/litek8s": "sha256:" + binary, "bin/litek8s-shim": "sha256:" + shim},
              "wrong agent binary pair")
    check(len(data["arm64"]["all_runs"]) == 10, "missing recovery repetitions")
    for attempt in data["arm64"]["all_runs"]:
        recovery(attempt)
    ha = {}
    for arch in ["arm64", "amd64"]:
        rows = [re.fullmatch(r"planned handoff: 0 lost acknowledged writes, (\d+) failed requests, "
                             r"longest write gap ([\d.]+)s", line) for line in data[arch]["handoff"]]
        check(len(rows) == 4 and all(rows), "incomplete handoff or lost acknowledged writes")
        ha[arch] = {"drills": recovery(data[arch]["recovery"]), "handoffs": len(rows),
                    "lost_acknowledged": 0, "failed_requests": [int(row[1]) for row in rows],
                    "max_write_gap_seconds": max(float(row[2]) for row in rows)}
    windows = {}
    for phase in ("before", "after"):
        trials = data["arm64"]["partition"][phase]
        cuts = [cut for trial in trials for cut in trial["windows"]]
        check(len(cuts) >= 2 and all(cut["healed_ms"] - cut["start_ms"] >= 4000 for cut in cuts),
              "missing partition windows")
        windows[phase] = [cut["warnings"] for cut in cuts]
    ha["arm64"]["read_quorum_errors_per_partition"] = windows
    fedora = data["amd64"]["latest"]
    check(fedora["shutdown_regression_passed"] and fedora["retry_regression_passed"]
          and fedora["ha_attempts"][-1] == {"passed": 10, "failed": 0, "panics": 0, "linearizable": True}
          and " 0 lost acknowledged writes," in fedora["handoff"], "incomplete final Fedora validation")
    ha["amd64"]["latest"] = {key: fedora[key] for key in
                             ("ha_attempts", "handoff", "read_quorum_errors_per_partition")}
    ha["amd64"]["latest"]["drills_before_retry_fix"] = recovery(fedora["recovery_before_retry"])
    check(data["arm64"]["fleet_cli"] == ["Accept -> Warn Hold", "Accept -> Accept RequestDrain", "Refuse Hold"],
          "unexpected fleet CLI decisions")
    builds = pgo_comparison(data["pgo"])
    return {"control": resource(data["control"]), "candidate": resource(data["candidate"]),
            "arm64": health(data["application"]["result"], True), "amd64": health(data["amd64"]["rollout"], False),
            "signed": job(data["signed"], False), "restricted": job(data["restricted"], True),
            "restore_to_http_seconds": volume["restore_to_http_seconds"], "ha": ha,
            "arm64_profile_experiment": builds, "isolation": isolation(data["isolation"], builds),
            "worker_reboot": reboot(data["worker_reboot"], builds)}


if __name__ == "__main__":
    with gzip.open(Path(__file__).with_name("samples.json.gz"), "rt") as stream:
        print(json.dumps(main(json.load(stream)), indent=2))
