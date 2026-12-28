#!/usr/bin/env python3
"""Three matched five-minute windows on a disposable Linux management fixture."""
import argparse
import http.client
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import platform
import statistics
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from builds import verify
from cost import frame, stat, summary, window
from lifecycle import PROPOSAL, coordinator, digest, enroll, manager, require

CONCURRENCY = (1, 5, 20)
SECONDS = 300
TRIALS = 3


def journal_bytes(root):
    return sum(p.stat().st_size for name in ("journal", "enrollment") for p in root.glob(name + ".db*"))


def admitted(t, path, body, expected):
    # The normal listener has 16 slots. Only its explicit pre-admission
    # refusal can be retried, with the identical request key. Record every
    # refusal and include the delay in the measured end-to-end latency.
    payload = json.dumps(body) if body else None
    for rejected in range(6):
        conn = http.client.HTTPSConnection("127.0.0.1", t.port, timeout=6, context=t.contexts["ana"])
        try:
            conn.request("POST" if body else "GET", "/v1alpha1/" + path, payload,
                         {"content-type": "application/json"})
            response = conn.getresponse()
            require(response.getheader("cache-control") == "no-store", "missing cache control")
            value = json.loads(response.read(65536))
            if response.status == expected:
                return value, rejected
            require(response.status == 429 and value["reason"] == "busy", "unexpected admission failure")
        finally:
            conn.close()
        time.sleep(0.02 * 2 ** rejected)
    raise RuntimeError("request could not be admitted within the bounded retry budget")


def wave(t, count, observe):
    # One keyed pending proposal per task. Exercise the actual mTLS APIs,
    # including cancellation through the reserved recovery slots.
    barrier = threading.Barrier(count + 1, timeout=10)

    def request(index):
        proposal = dict(PROPOSAL, requestKey=f"concurrent-{count}-{index}")
        barrier.wait()
        before = time.monotonic()
        pending, proposals = admitted(t, "operations", proposal, 202)
        require(pending["status"] == "pending", "proposal bypassed review")
        key = pending["operationId"]
        status, reads = admitted(t, "operations/" + key, None, 200)
        require(status["digest"] == pending["digest"] and status["status"] == "pending", "proposal changed")
        return key, status["revision"], {"seconds": time.monotonic() - before,
                                         "busyProposals": proposals, "busyReads": reads}

    with ThreadPoolExecutor(max_workers=count) as pool:
        tasks = [pool.submit(request, i) for i in range(count)]
        observe()
        barrier.wait()
        while not all(f.done() for f in tasks):
            observe()
            time.sleep(0.01)
        observe()
        rows = [task.result() for task in tasks]
    require(len({key for key, _, _ in rows}) == count, "duplicate operation")
    # Drain separately. Do not overwhelm the four reserved recovery slots.
    for key, revision, _ in rows:
        t.request("ana", "runs/" + key + "/cancel", {"revision": revision})
        status = t.request("ana", "operations/" + key)
        require(status["status"] == "cancelled" and not status["receipts"] and
                not any(status["balances"].values()), "unexpected claim or hold")
    require(t.request("ana", "requests")["items"] == [], "pending requests after drain")
    return [metrics for _, _, metrics in rows]


def load(t, pids, count):
    rows = []
    start = time.monotonic()
    timings = wave(t, count, lambda: rows.append(frame(start, pids)))
    return {"tasks": count, "proposalAndRead": timings, "measurements": rows,
            "summary": summary(rows, os.sysconf("SC_CLK_TCK"))}


def trial(binary, builds):
    with tempfile.TemporaryDirectory(prefix="actors-cost-") as directory:
        root = Path(directory)
        t = manager(binary, root)
        t.check(True)
        require(not list(root.glob("*.db*")), "preflight created a journal")
        with coordinator(t) as (info, pid, startup):
            require(info["profile"] == "management" and not info["dispatch"], "wrong profile")
            enroll(t)
            before = journal_bytes(root)
            pids = {"coordinator": pid}
            stamp = stat(Path("/proc"), pid)[0]
            idle = window(pids, SECONDS, builds=builds)
            workloads = [load(t, pids, count) for count in CONCURRENCY]
            drained = window(pids, SECONDS, builds=builds)
            after = journal_bytes(root)
            require(stat(Path("/proc"), pid)[0] == stamp, "coordinator replaced between windows")
        require(not Path(f"/proc/{pid}").exists() or stat(Path("/proc"), pid)[0] != stamp,
                "coordinator survived removal")
    require(not root.exists(), "fixture retained")
    # No role exists to sample after removal. Publish actual host counters
    # only, never zeros that could look like measured per-process values.
    removed = window({}, SECONDS, builds={})
    return {"startupToAuthenticatedReadSeconds": startup, "journalAndEnrollmentBytes": [before, after],
            "idle": idle, "workloads": workloads, "drained": drained,
            "removed": {"host": removed["summary"]["host"], "measurements": removed["measurements"]}}


def compare(trials):
    require(len(trials) == TRIALS, "missing trial")
    hosts = {(t[group]["machine"], t[group]["kernel"]) for t in trials for group in ("idle", "drained")}
    require(len(hosts) == 1, "unmatched kernel or architecture")
    for item in trials:
        require(tuple(v["tasks"] for v in item["workloads"]) == CONCURRENCY, "incomplete load matrix")
        for wave in item["workloads"]:
            require(len(wave["proposalAndRead"]) == wave["tasks"], "missing task result")
        for group in ("idle", "drained", "removed"):
            rows = item[group]["measurements"]
            require(len(rows) == SECONDS + 1 and rows[-1]["elapsed"] >= SECONDS, "incomplete sample window")
    medians = {}
    for group in ("idle", "drained"):
        medians[group] = {
            key: statistics.median(t[group]["summary"][key] for t in trials)
            for key in ("medianPssKiB", "peakPssKiB", "corePercentWithReapedChildren")}
    medians["busyResponsesPerTrial"] = statistics.median(sum(
        m["busyProposals"] + m["busyReads"] for v in t["workloads"] for m in v["proposalAndRead"]
    ) for t in trials)
    medians["startupSeconds"] = statistics.median(t["startupToAuthenticatedReadSeconds"] for t in trials)
    medians["journalGrowthBytes"] = statistics.median(
        t["journalAndEnrollmentBytes"][1] - t["journalAndEnrollmentBytes"][0] for t in trials)
    medians["removedHostUsedKiB"] = statistics.median(t["removed"]["host"]["medianUsedKiB"] for t in trials)
    medians["removedHostBusyPercent"] = statistics.median(t["removed"]["host"]["busyPercent"] for t in trials)
    return medians


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--builds", type=Path, required=True, help="verified release manifest from builds.py")
    parser.add_argument("--output", required=True, type=Path, help="new result directory")
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("requires an isolated Linux fixture with /proc and smaps_rollup")
    binary = args.binary.resolve(strict=True)
    builds = json.loads(args.builds.read_bytes())
    release = verify("coordinator", binary, builds)
    pin = release["sha256"]
    args.output.mkdir(mode=0o700)
    trials = []
    for i in range(1, TRIALS + 1):
        require(digest(binary) == pin, "actor binary changed between trials")
        result = trial(binary, builds)
        require(digest(binary) == pin, "actor binary changed during trial")
        trials.append(result)
        (args.output / f"trial-{i}.json").write_text(json.dumps(result) + "\n")
    report = {"profile": "management", "platform": platform.machine(), "kernel": platform.release(),
              "build": release, "trials": TRIALS, "secondsPerWindow": SECONDS, "sha256": pin, "binaryBytes": binary.stat().st_size,
              "concurrency": CONCURRENCY, "medians": compare(trials),
              "unsupported": ["cold OS caches", "container image size", "cluster and Job costs",
                              "protected HTTP dispatch", "full gateway site", "plugin comparison"]}
    (args.output / "summary.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report))


if __name__ == "__main__":
    main()
