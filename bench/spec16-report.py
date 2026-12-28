"""Verify native qualification evidence and summarize litek8s process counters."""

import argparse
import gzip
import json
import re
import runpy
from pathlib import Path
from statistics import median

from node.probe import busybox_image
from verify_retail import AMD64, ARM64, verify

churn = runpy.run_path(str(Path(__file__).with_name("spec16-churn.py")))


def require(ok, why):
    if not ok:
        raise ValueError(why)


def samples(rows, ticks, residents=None):
    """Bound CPU by actually observed intervals, including each resident shim."""
    require(len(rows) > 1 and ticks > 0, "missing process samples")
    times = [row["time"] for row in rows]
    require(all(y > x for x, y in zip(times, times[1:])), "unordered samples")
    sizes, costs, core = [], {}, set()
    for row in rows:
        processes = row["processes"]
        require(processes and (residents is None or len(processes) == residents + 1), "missing process")
        require(len({p["pid"] for p in processes}) == len(processes), "duplicate process")
        sizes.append(sum(p["pss_kib"] for p in processes) / 1024)
        core.add((processes[0]["pid"], processes[0]["start_ticks"]))
        for p in processes:
            key = (p["pid"], p["start_ticks"])
            require(p["pss_kib"] > 0 and p["cpu_ticks"] >= 0, "invalid counters")
            a = costs.setdefault(key, [])
            require(not a or a[-1] <= p["cpu_ticks"], "counter reset")
            a.append(p["cpu_ticks"])
    require(len(core) == 1 and (residents is None or len(costs) == 1 + residents), "unexpected restart")
    cpu = sum(v[-1] - v[0] for v in costs.values()) / ticks
    return dict(
        median_mib=median(sizes),
        peak_mib=max(sizes),
        seconds=times[-1] - times[0],
        observed_cpu_s=cpu,
        cpu_pct=100 * cpu / (times[-1] - times[0]),
    )


def endpoints(first, last, ticks):
    require(
        first["pid"] == last["pid"]
        and first["start_ticks"] == last["start_ticks"]
        and last["cpu_ticks"] >= first["cpu_ticks"] >= 0
        and min(first["pss_kib"], last["pss_kib"]) > 0
        and ticks > 0,
        "restarted process",
    )
    return {"cpu_s": (last["cpu_ticks"] - first["cpu_ticks"]) / ticks, "end_mib": last["pss_kib"] / 1024}


def cold_pull(record, binary):
    server, worker = record["server"], record["worker"]
    require(
        server["binary"] == worker["binary"] == binary
        and server["denied_anonymous"]
        and server["node"] == "pgo2"
        and 0 < server["ready_s"] <= server["trial_s"]
        and not server["monitors"]
        and len(worker["monitors"]) == 1
        and worker["monitors"][0]["pss_kib"] > 0
        and re.fullmatch(r"sha256:[0-9a-f]{64}", server["manifest"])
        and server["manifest"] == worker["cached"],
        "invalid cold pull",
    )
    return {
        "server": endpoints(server["before"], server["after"], server["ticks"]),
        "worker": endpoints(worker["before"], worker["after"], worker["ticks"]),
        "worker_before_mib": worker["before"]["pss_kib"] / 1024,
        "monitor_mib": worker["monitors"][0]["pss_kib"] / 1024,
        "ready_s": server["ready_s"],
    }


def movement(move, binary, handoff=False):
    events = move["events"]
    require(
        move["binary"] == binary
        and [e["destination"] for e in events] == ["pgo1", "pgo3", "pgo1", "standalone"]
        and len({e["uid"] for e in events[:3]}) == 3
        and events[1]["blocked"] == "DisruptionBudget"
        and events[1]["evicted"] != events[1]["replaced"]
        and all(e["oldCredentialStatus"] == 403 for e in events[1:])
        and all(e["warning"] == "ReducedCapacity" for e in events[1:])
        and all(e["staleRequestsRejected"] == len(e["commands"]) > 0 for e in events)
        and all(
            [action for phase, action in e["commands"] if phase == "Enrollment"] == ["Apply", "Inspect"]
            for e in events[:3]
        ),
        "incomplete move",
    )
    summary = {
        n: endpoints(events[0]["before"][n], events[-1]["after"][n], move["clockTicks"])
        for n in ("pgo1", "pgo3")
    }
    summary["worker_mib"] = [e["worker"]["pss_kib"] / 1024 for e in events[:3]]
    summary["stale_requests_rejected"] = sum(e["staleRequestsRejected"] for e in events)
    if handoff:
        require(
            all(e.get("signedCommands") == len(e["commands"]) for e in events)
            and all(e.get("formerOwnerRejected") is True for e in events[:3]),
            "incomplete manager handoff",
        )
        summary["signed_commands"] = sum(e["signedCommands"] for e in events)
        summary["former_owner_rejections"] = sum(e.get("formerOwnerRejected", False) for e in events)
    return summary


def extended(record, candidate):
    """Keep the process-counter trial separate from the paired cgroup trials."""
    require(
        all(record[k] == candidate[k] for k in ("binary", "shim")),
        "extended run used a different release pair",
    )
    rows = record["rows"]
    phases = churn["summarize"](rows, paced=True, bursts=12)
    require("cpu_source" in phases[0], "expected process CPU accounting")
    return {
        "cpu_source": phases[0]["cpu_source"],
        "writes": sum(r["traffic"]["writes"] for r in rows if r["writers"]),
        "cpu_us_per_write": [p["cluster_cpu_us_per_write"] for p in phases if p["writers"]],
        "peak_mib": {n: max(p["nodes"][n]["peak_mib"] for p in phases) for n in churn["NODES"]},
        "relists": sum(p["relists"] for p in phases if p["writers"]),
        "idle": [
            {
                n: {k: node[k] for k in ("role", "anonymous_mib", "file_mib", "core_mib", "cpu_pct")}
                for n, node in p["nodes"].items()
            }
            for p in phases if not p["writers"]
        ],
    }


def upgrade(switch, old, new):
    rows = switch["observations"]
    require([r["binary"] for r in rows] == [old, new, old, new], "unexpected upgrade order")

    def ids(row):
        return [(p["pid"], p["start_ticks"]) for p in row["processes"][1:]]

    for idx, row in enumerate(rows):
        require(
            len(row["pods"]) == 4
            and len({p[0] for p in row["pods"]}) == len({p[1] for p in row["pods"]}) == 4
            and row["pods"] == rows[0]["pods"]
            and (not idx or row["switch_to_http_s"] > 0)
            and len(ids(row)) == 4
            and ids(row) == ids(rows[0])
            and all(ids(tick) == ids(row) for tick in row["idle"])
            and len(row["idle"]) == 21,
            "interrupted upgrade",
        )
    return [
        dict(samples(row["idle"], switch["ticks"], 4), switch_to_http_s=row.get("switch_to_http_s"))
        for row in rows
    ]


def collect(folder, target=ARM64):
    def data(name):
        file = folder / (name + ".json")
        if file.exists():
            return json.loads(file.read_bytes())
        return json.loads(gzip.decompress(file.with_suffix(".json.gz").read_bytes()))

    control, candidate = data("control"), data("candidate")
    old, new = control["binary"], candidate["binary"]
    require(
        old != new
        and candidate["shim"] == control["shim"]
        and all(re.fullmatch("[0-9a-f]{64}", k) for k in (old, new, control["shim"])),
        "unmatched build pair",
    )
    checks = {"previous": old, "candidate": new, "monitor": candidate["shim"]}
    qualification = folder / "qualification"
    verify(new, qualification / "receipt.json", target=target)
    require(
        any(
            line.startswith(candidate["shim"] + "  ") and line.endswith("/litek8s-shim")
            for line in (qualification / "provenance.txt").read_text().splitlines()
        ),
        "wrong qualified monitor",
    )
    for label, entry in (("control", control), ("candidate", candidate)):
        checks[label + "_load"] = churn["summarize"](entry["rows"])
        paced = data("paced-" + label)
        require(paced["binary"] == entry["binary"] and paced["shim"] == entry["shim"], "wrong paced build")
        checks[label + "_paced"] = churn["summarize"](paced["rows"], paced=True)
    if (folder / "paced-extended.json.gz").exists():
        checks["extended"] = extended(data("paced-extended"), candidate)
    checks["upgrade"] = upgrade(data("switch"), old, new)
    traffic = data("traffic")
    require(
        traffic["binary"] == new
        and traffic["baseline"]["errors"] == 0
        and traffic["candidate"]["errors"] >= 10,
        "missing live regression",
    )
    for phase in ("baseline", "candidate"):
        stage = traffic[phase]
        final = stage["verdicts"]
        for ns in ("recover", "no-traffic"):
            verdict = final[ns]
            expected = (
                "Healthy" if phase == "baseline" else ("RolledBack" if ns == "recover" else "RecoveryFailed")
            )
            require(
                verdict["phase"] == expected
                and verdict["lastHealthyCounts"]["total"] >= 10
                and verdict["lastHealthyCounts"]["failed"] == 0,
                "invalid recovery verdict",
            )
            if phase == "candidate":
                require(
                    verdict["observation"]["application"]["baseline"]
                    == traffic["baseline"]["verdicts"][ns]["lastHealthyCounts"]
                    and "VerifyingRollback" in stage["phases"][ns],
                    "wrong comparison window",
                )
        checks["traffic_" + phase] = samples(
            [dict(time=r["monotonic_ns"] / 1e9, processes=r["processes"]) for r in stage["samples"]],
            traffic["ticks"],
        )
    require(
        final["no-traffic"]["reason"] == "InsufficientTraffic"
        and final["no-traffic"]["observation"]["application"]["requests"] == 0
        and final["recover"]["observation"]["application"]["requests"] >= 10,
        "unproven recovery",
    )
    pressure = (folder / "pressure.txt").read_text().splitlines()
    require(
        pressure[0].split()[0] == new and pressure[-1].endswith("stabilized recovery passed"),
        "incomplete pressure run",
    )
    (clock,) = [int(line.split()[1]) for line in pressure if line.startswith("pressure_clock ")]
    points = [line.split()[1:] for line in pressure if line.startswith("pressure_sample ")]
    checks["pressure"] = samples(
        [
            dict(
                time=float(t),
                processes=[dict(pid=1, start_ticks=int(start), pss_kib=int(pss), cpu_ticks=int(cpu))],
            )
            for t, pss, cpu, start in points
        ],
        clock,
        0,
    )
    require(checks["pressure"]["seconds"] >= 115 and len(points) >= 50, "short pressure hold")
    site = data("site")
    source, dest = site["source"]["point"], site["target"]
    require(
        source["digest"] == dest["digest"]
        and source["writer"]["pod"] != dest["reader"]["pod"]
        and source["writer"]["container"] != dest["reader"]["container"]
        and 0 < dest["restore_to_http_s"] <= site["fence_to_write_s"]
        and dest["rejected_wrong_key"]
        and dest["rejected_missing_policy"]
        and dest["acknowledged"] == dest["recovered"] == 1,
        "incomplete site recovery",
    )
    checks["site"] = {
        "fence_to_write_s": site["fence_to_write_s"],
        "restore_to_http_s": dest["restore_to_http_s"],
    }
    for name, stage in (
        ("writer", source["writer"]),
        ("reader", dest["reader"]),
        ("resumed", dest["resumed"]),
    ):
        require(stage["binary"] == new, "changed site binary")
        checks["site"][name + "_mib"] = (stage["server"]["pss_kib"] + stage["monitor"]["pss_kib"]) / 1024
    gateway = data("gateway")
    require(
        gateway["binaries"] == {"litek8s": "sha256:" + new, "litek8s-shim": "sha256:" + candidate["shim"]}
        and gateway["direct_denied"]
        and gateway["revoked_new_connections"],
        "missing route denial",
    )
    checks["gateway"] = samples(
        [
            dict(time=r["monotonic_ns"] / 1e9, processes=[r["server"], *r["monitors"]])
            for r in gateway["samples"]
        ],
        gateway["ticks_per_second"],
    )
    services = data("services")
    require(
        services["litek8s"] == new
        and services["snapshot_restore"]
        and services["registry_auth"] == "bcrypt"
        and len(set(services["manifests"])) == 2,
        "missing service exercise",
    )
    agent = services["server"]
    checks["services"] = endpoints(agent["before"], agent["after"], agent["clock_ticks_per_second"])
    checks["pull"] = cold_pull(data("pull"), new)
    for name in ("grants", "ingress"):
        record = data(name)
        require(record["binary"] == new, "wrong server for " + name)
        checks[name] = endpoints(record["before"], record["after"], record["ticks"])
        if name == "grants":
            require(record["image"] == busybox_image(target.split("-")[0]), "wrong architecture for image grant")
            require(
                set(record["denied"]) == {"other_namespace", "revoked", "recreated_namespace"},
                "missing denial",
            )
            checks[name]["monitor_mib"] = record["monitor"]["pss_kib"] / 1024
        else:
            require(
                not record["failed"]
                and set(record["http"]) == {"one", "two"}
                and min(record["http"].values()) > 0
                and record["dns"]
                and record["stream"]
                and record["foreign_status"]
                and record["stale_grant_denied"],
                "incomplete private ingress",
            )
    checks["move"] = movement(data("move"), new)
    if any((folder / f"handoff.{ext}").exists() for ext in ("json", "json.gz")):
        checks["handoff"] = movement(data("handoff"), new, handoff=True)
    relay = data("relay")
    first, a, b, last = relay["stages"]
    require(
        relay["binary"] == new
        and first["owners"] == last["owners"] == ["pgo3", "pgo2"]
        and sorted([a["owners"], b["owners"]]) == [["pgo1", "pgo1"], ["pgo4", "pgo4"]]
        and set(relay["traffic"]) == {"pgo2", "pgo3"}
        and all(0 < p["received"] < p["sent"] and p["max_gap_s"] > 0 for p in relay["traffic"].values()),
        "missing path failover",
    )
    checks["mesh"] = {"max_gap_s": max(p["max_gap_s"] for p in relay["traffic"].values())}
    for node in ("pgo1", "pgo2", "pgo3", "pgo4"):
        before, after = first["usage"][node], last["usage"][node]
        require(len(before) == len(after) == 1 + int(node in relay["traffic"]), "missing mesh process")
        costs = [endpoints(x, y, relay["ticks"]) for x, y in zip(before, after)]
        checks["mesh"][node] = {key: sum(v[key] for v in costs) for key in ("cpu_s", "end_mib")}
    return checks


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--target", choices=(ARM64, AMD64), default=ARM64)
    args = parser.parse_args()
    print(json.dumps(collect(args.directory, args.target), indent=2, allow_nan=False))
