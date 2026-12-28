"""Exercise three disposable voters with the small-host capacity fixture."""

import argparse
import gzip
import json
import os
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from statistics import median

from capacity import METRICS, Cluster, percentile, sha256

NODES = ["pgo1", "pgo2", "pgo3"]
STEPS = [(0, 15), (1, 30), (2, 30), (4, 30), (4, 120), (0, 30)]
PER_WRITER = 40


def check(ok, message):
    if not ok:
        raise ValueError(message)


def schedule(paced, bursts):
    if not paced:
        check(bursts is None, "burst count requires paced mode")
        return STEPS
    count = 3 if bursts is None else bursts
    check(1 <= count <= 1440, "expected 1 to 1440 bursts")
    return [(0, 15)] + [(4, 30), (0, 20)] * (count - 1) + [(4, 30), (0, 90)]


def check_pacing(row):
    if row["writers"]:
        counts = row["traffic"]["writer_counts"]
        check(counts == [row["seconds"] * PER_WRITER] * row["writers"], f"missed paced writes: {counts}")


def summarize(rows, paced=False, bursts=None):
    steps = schedule(paced, bursts)
    check([(r["writers"], r["seconds"]) for r in rows] == steps, "incomplete churn trial")
    result = []
    previous = {}
    initial = rows[0]["nodes"][NODES[0]][0]
    process_cpu = "start_ticks" in initial
    faults = ("minor_faults", "major_faults")
    attribution = {"exe_code_kib", *faults}
    executable = "exe_code_kib" in initial
    for row in rows:
        seconds, writers = row["seconds"], row["writers"]
        check(
            sorted(row["roles"].values()) == ["follower", "follower", "leader"]
            and row["roles"] == rows[0]["roles"]
            and set(row["nodes"]) == set(NODES),
            "changed voters",
        )
        out = dict(writers=writers, seconds=seconds, nodes={})
        if process_cpu:
            out["cpu_source"] = "server-process-and-monitor-cgroup"
        for node in NODES:
            group = row["nodes"][node]
            first = rows[0]["nodes"][node][0]
            prior = previous.get(node)
            for point in group:
                check(("start_ticks" in point) == process_cpu, "mixed CPU sources")
                check(attribution.intersection(point) == (attribution if executable else set()),
                      "mixed executable samples")
                if executable:
                    check(process_cpu and 0 < point["exe_code_kib"] <= point["core_kib"],
                          "invalid executable PSS")
                    check(all(point[k] >= (prior[k] if prior else 0) for k in faults), "fault counter reset")
                    prior = point
                if process_cpu:
                    check(
                        point["start_ticks"] == first["start_ticks"] > 0
                        and point["hz"] == first["hz"] > 0
                        and point["cpu_us"] == point["cpu_ticks"] * 1_000_000 // point["hz"],
                        "changed process identity or CPU accounting",
                    )
            check(
                len(group) == seconds + 3
                and all(
                    s["pid"] == rows[0]["nodes"][node][0]["pid"]
                    and s["processes"] >= 1
                    and (writers or s["processes"] == 1)
                    and 0 < s["core_kib"] <= s["all_kib"]
                    and s["core_kib"] == s["core_pss_kib"]["Pss"]
                    and s["cgroup_bytes"] > 0
                    and s["available_kib"] > 0
                    for s in group
                ),
                "missing or restarted voter",
            )
            check(all(0.6 < b["time"] - a["time"] < 1.4 for a, b in zip(group, group[1:])), "sample timing")
            check(
                all(
                    b[k] >= a[k] >= 0 for a, b in zip(group, group[1:]) for k in ("cpu_us", "monitor_cpu_us")
                ),
                "CPU counter reset",
            )
            start, end = group[0], group[-1]
            if node in previous:
                last = previous[node]
                check(start["time"] > last["time"], "overlapping phases")
                check(
                    all(start[k] >= last[k] for k in ("cpu_us", "monitor_cpu_us")),
                    "CPU counter reset between phases",
                )
            previous[node] = end
            duration = end["time"] - start["time"]
            cpu = [end[k] - start[k] for k in ("cpu_us", "monitor_cpu_us")]
            out["nodes"][node] = dict(
                role=row["roles"][node],
                cpu_pct=sum(cpu) / duration / 10000,
                cpu_us=sum(cpu),
                monitor_cpu_pct=cpu[1] / duration / 10000,
                monitor_mib=median(s["all_kib"] - s["core_kib"] for s in group) / 1024,
                service_cgroup_mib=median(s["cgroup_bytes"] for s in group) / 2**20,
                anonymous_mib=median(s["core_pss_kib"]["Pss_Anon"] for s in group) / 1024,
                file_mib=median(s["core_pss_kib"]["Pss_File"] for s in group) / 1024,
                core_mib=median(s["core_kib"] for s in group) / 1024,
                included_mib=median(s["all_kib"] for s in group) / 1024,
                peak_mib=max(s["all_kib"] for s in group) / 1024,
                floor_mib=min(s["available_kib"] for s in group) / 1024,
            )
            if executable:
                out["nodes"][node].update(
                    code_mib=median(s["exe_code_kib"] for s in group) / 1024,
                    **{key: end[key] - start[key] for key in faults},
                )
        if writers:
            t = row["traffic"]
            if paced:
                check_pacing(row)
            check(
                len(t["writer_counts"]) == writers
                and min(t["writer_counts"]) >= 32
                and sum(t["writer_counts"]) == t["writes"]
                and not t["failures"]
                and len(t["latencies_ms"]) >= 100
                and 0 < t["peer_ready_ms"] < seconds * 1000,
                "progress failure",
            )
            check(all(m in t["before"] and m in t["after"] for m in METRICS), "missing controller metrics")
            out.update(
                writes_per_s=t["writes"] / seconds,
                cluster_cpu_us_per_write=sum(node["cpu_us"] for node in out["nodes"].values()) / t["writes"],
                peer_ms=t["peer_ready_ms"],
                p99_ms=percentile(t["latencies_ms"], 0.99),
                history_mib=t["after"][METRICS[1]] / 2**20,
                relists=t["after"][METRICS[2]] - t["before"][METRICS[2]],
            )
        result.append(out)
    return result


def exercise(binary, output, paced=False, bursts=None):
    steps = schedule(paced, bursts)
    work = Path(os.environ["BENCH_WORK"])
    check(
        work.is_absolute()
        and not output.exists()
        and not any(k.startswith("BENCH_HOST_") for k in os.environ)
        and all(
            (work / "vms" / n / "qemu.pid").exists() and not (work / "vms" / n / "target").exists()
            for n in NODES
        ),
        "requires disposable local guests and a new evidence file",
    )
    group = Cluster(output.parent, work, NODES, binary, sha256(binary), [], 16)
    check(group.shim, "missing standalone monitor")
    for n in NODES:
        group.ssh(
            n,
            f"""set -eu
            cd /home/bench/core-pgo
            test "$(nproc)" = 1
            test "$(wc -l </proc/swaps)" = 1
            test "$(systemctl show litek8s -p MainPID --value)" = "$(cat /run/capacity.pid)"
            echo '{group.digest}  /usr/local/bin/litek8s' | sha256sum -c
            echo '{group.shim}  /usr/local/bin/litek8s-shim' | sha256sum -c
            sudo test /proc/$(cat /run/capacity.pid)/exe -ef /usr/local/bin/litek8s""",
        )
        for name in ("capacity.py", "probe.py"):
            group.vm("scp", n, Path(__file__).parent / "node" / name, "/tmp/" + name)
    rows = []
    sampler = "sample-process" if bursts and bursts > 3 else "sample"
    for i, (writers, seconds) in enumerate(steps):
        roles = group.guest("roles", *NODES)
        leader = next(k for k, v in roles.items() if v == "leader")
        if writers:
            group.guest("setup", 0, 0, node=leader)
            group.guest("load", 3, i, 0, 0, node=leader)
        time.sleep(4)
        row = dict(writers=writers, seconds=seconds, roles=roles)
        with ThreadPoolExecutor(max_workers=3) as pool:
            samples = {n: pool.submit(group.guest, sampler, seconds + 2, node=n) for n in NODES}
            time.sleep(1)
            if writers:
                row["traffic"] = group.guest(
                    "traffic", seconds, 1, i, writers, PER_WRITER if paced else 0, node=leader
                )
            row["nodes"] = {n: f.result() for n, f in samples.items()}
        check(group.guest("roles", *NODES) == roles, "leadership changed")
        rows.append(row)
        if writers:
            group.guest("cleanup", 0, node=leader)
        if sampler == "sample-process":
            # Keep completed phases for diagnosis only. Only the full run is evidence.
            with (work / "progress.jsonl").open("a") as progress:
                print(json.dumps(row), file=progress)
        # A failed phase invalidates the entire comparison. End a long
        # run here and keep the diagnostic stream separate from evidence.
        if paced:
            check_pacing(row)
        print(f"Completed {i + 1}/{len(steps)}", flush=True)
    with gzip.open(output, "xt") as file:
        json.dump(dict(binary=group.digest, shim=group.shim, rows=rows), file)
    return summarize(rows, paced, bursts)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("evidence", type=Path)
    parser.add_argument("--disposable-vms", type=Path, metavar="BINARY")
    parser.add_argument(
        "--paced", action="store_true", help="repeat fixed-rate writes and observe idle recovery"
    )
    parser.add_argument("--bursts", type=int, help="expected number of paced write bursts (default 3)")
    args = parser.parse_args()
    if args.disposable_vms:
        results = exercise(args.disposable_vms, args.evidence, args.paced, args.bursts)
    else:
        with gzip.open(args.evidence, "rt") as file:
            results = summarize(json.load(file)["rows"], args.paced, args.bursts)
    print(json.dumps(results, indent=2))
