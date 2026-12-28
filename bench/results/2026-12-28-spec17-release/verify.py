#!/usr/bin/env python3
"""Recompute the Spec 17 release measurements offline using the site's sampler."""
import json
import sys
import tarfile
from collections import Counter
from hashlib import sha256
from math import isclose
from pathlib import Path
from statistics import median

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parents[2] / "extensions/actors/tests/site"))
import builds
import cost


def require(ok, message):
    if not ok:
        raise ValueError(message)


def read(path):
    return json.loads(path.read_bytes())


def check_builds(records, machine, manifest):
    require(records.keys() == cost.ROLES["trusted-http-adapter"], "incomplete site")
    for role, actual in records.items():
        if role == "gateway":
            expected = dict(program="agentgateway", release="1.8.1", sha256=builds.GATEWAY[machine])
        else:
            program = "site-verifier" if role == "verifier" else builds.ACTOR
            expected = dict(manifest[program], program=program)
            require(expected["profile"] == "release" and expected["optLevel"] in builds.OPT_LEVELS
                    and expected["debugAssertions"] is False, f"invalid build for {role}")
        require(actual == dict(expected, startTicks=actual["startTicks"]), f"wrong executable for {role}")


def compare(a, b):
    if isinstance(a, list):
        return len(a) == len(b) and all(compare(x, y) for x, y in zip(a, b))
    if isinstance(a, dict):
        return a.keys() == b.keys() and all(compare(a[k], b[k]) for k in a)
    return isclose(a, b, abs_tol=1e-10) if isinstance(a, float) else a == b


def window(data, duration, records, hz):
    rows = data["measurements"]
    require(len(rows) == duration + 1 and all(i <= r["elapsed"] < i + 1 for i, r in enumerate(rows)),
            "incomplete one-second series")
    require(records == data["builds"] and records.keys() == data["pids"].keys()
            and len(set(data["pids"].values())) == len(records), "unexpected set of processes")
    require({k: v["startTicks"] for k, v in records.items()} ==
            {k: v["startTicks"] for k, v in rows[0]["roles"].items()}, "process changed")
    values = cost.summary(rows, hz)
    require(compare(values, data["summary"]), "raw samples disagree with summary")
    if records:
        values["coordinatorRunnerMedianPssKiB"] = median(
            sum(r["roles"][k]["pssKiB"] for k in ("coordinator", "runner")) for r in rows)
    return values


def site_trial(archive, number):
    def data(key):
        return archive.extractfile(f"{number}/{key}").read()

    def obj(name):
        return json.loads(data(name + ".json"))

    def elapsed(prefix):
        return round(float(data(prefix + "ready")) - float(data(prefix + "start")), 3)

    fixture = obj("fixture")
    pins = obj("builds")
    machine = fixture["machine"]
    files = fixture["binaries"]
    inventory = {Path(path).name: digest for digest, path in
                 (line.split() for line in data("verified.sha256").decode().splitlines())}
    require(inventory == {name: record["sha256"] for name, record in files.items()}, "binary inventory changed")
    expected = read(ROOT / "linux-arm64/environment.json")["binaries"]
    require(inventory == {k: v["sha256"] for k, v in expected.items()}, "fixture build mismatch")
    for name in (builds.ACTOR, "site-verifier"):
        require(files[name]["sha256"] == pins[name]["sha256"], "installed binary differs")
    require(machine == "aarch64" and fixture["agentgateway"]["build_profile"] == "release"
            and files["agentgateway-linux-arm64"]["sha256"] == builds.GATEWAY[machine], "gateway mismatch")
    require(fixture["cpus"] == 1 and fixture["swapKiB"] == 0 and fixture["memTotalKiB"] <= 512 * 1024,
            "unexpected guest")
    for snapshot in (obj("before"), fixture):
        require(snapshot["nodeReady"] == ["True"] and len(snapshot["pods"]) == 6
                and all(p["ready"] and not p["restartCount"] for p in snapshot["pods"])
                and snapshot["binaries"] == files, "failed site readiness")
    require(data("outcome").strip() == b"PASSED" and data("settlement").splitlines() ==
            [b"verified 1 receipt, 3 units, cleaned/succeeded and no outstanding assignments or Jobs"] * 2,
            "incomplete settlement or removal")
    out = {"serverSeconds": elapsed("server."), "installSeconds": elapsed(""),
           "imageBytes": {k: v["compressedBytes"] for k, v in fixture["images"].items()}}
    idle, drained = obj("idle")["builds"], obj("drained")["builds"]
    for records in (idle, drained):
        check_builds(records, machine, pins)
    require({k for k in idle if idle[k] != drained[k]} == {"coordinator"}, "unexpected restart")
    for phase in ("baseline", "idle", "drained", "removed"):
        series = obj(phase)
        installed = phase in ("idle", "drained")
        records = {"idle": idle, "drained": drained}.get(phase, {})
        hz = series["frequency"]
        require(series["machine"] == machine and series["kernel"] == fixture["kernel"] and hz == 100,
                "changed sampler")
        values = window(series, 300 if installed else 15, records, hz)
        extra = [r["extra"] for r in series["measurements"]]
        require(all(len(e["monitors"]) == (6 if installed else 2) for e in extra), "missing runtime monitor")
        values["serverMedianPssKiB"] = median(e["server"]["pssKiB"] for e in extra)
        values["monitorsMedianPssKiB"] = median(sum(v["pssKiB"] for v in e["monitors"].values()) for e in extra)
        values["journalBytes"] = series["journalBytes"]
        if installed:
            values["containerPeakBytes"] = {
                k: max(e["cgroupBytes"][k]["peak"] for e in extra)
                for k in ("coordinator", "runner", "connector", "inventory")}
        out[phase] = values
    out["waves"] = {}
    for n in (1, 5, 20):
        wave = obj(f"wave-{n}")
        timings = wave["proposalAndRead"]
        require(wave["tasks"] == n == len(timings) and wave["builds"] == drained, "incomplete wave")
        rows = wave["measurements"]
        out["waves"][str(n)] = dict(maxSeconds=max(t["seconds"] for t in timings),
                               retries=sum(t["busyProposals"] + t["busyReads"] for t in timings),
                               peakPssKiB=cost.summary(rows, hz)["peakPssKiB"])
    job = obj("worker")
    worker = dict(pins[builds.ACTOR], program="worker")
    require(job["actors"] == drained and list(job["workerBuilds"].values()) == [worker], "worker mismatch")
    rows = job["measurements"]
    out["workerPeakPssKiB"] = max(r["worker"]["pssKiB"] for r in rows if "worker" in r)
    out["workerCgroupPeakBytes"] = max(r["workerCgroup"]["peak"] for r in rows if "workerCgroup" in r)
    out["siteWithWorkerPeakPssKiB"] = max(
        sum(role["pssKiB"] for role in r["roles"].values()) + r.get("worker", {}).get("pssKiB", 0) for r in rows)
    out["workPeakHostUsedKiB"] = max(r["host"]["usedKiB"] for r in rows)
    return out


def arm_drivers(folder):
    manifest = read(folder / "builds.json")
    for program in ("connector", "accounting-bench"):
        profile = manifest[program]["profile"]
        require(profile["opt_level"] == "3" and profile["debug_assertions"] is False, "unoptimized load driver")
    gateway = manifest["agentgateway"]
    require(gateway["build_profile"] == "release" and gateway["sha256"] == builds.GATEWAY[manifest["machine"]],
            "unverified load listener")
    smoke, denials = read(folder / "listeners.json"), read(folder / "denials.json")
    require(smoke["debugAssertions"] is False and smoke["siteQualified"] is False
            and denials["claims"] == denials["providerEffects"] == 0, "unexpected comparison result")
    diagnostic = read(folder / "direct-rust-diagnostic.json")
    require(diagnostic["ingress"] == "direct-rust-test" and diagnostic["seconds"] >= 300
            and diagnostic["claims"] == diagnostic["requests"] == 3000
            and diagnostic["failures"] == diagnostic["lateByOneInterval"] == 0, "invalid diagnostic")


def fedora_drivers(folder):
    manifest = read(folder.parent / "builds/builds-proof.json")
    for name in ("agentgateway", "direct-rust-test", "accounting"):
        accounting = name == "accounting"
        driver = "accounting-bench" if accounting else "connector"
        artifacts = manifest["accountingArtifacts" if accounting else "loadArtifacts"]
        artifact, = [a for a in artifacts if a["target"] == driver]
        require(artifact["actorsOptimizedReleaseCfg"] and artifact["profile"]["opt_level"] == "3"
                and artifact["profile"]["debug_assertions"] is False, "unoptimized x86_64 test")
        for i in range(1, 4):
            proof = read(folder / f"{name}-{i}-proof.json")
            require(proof["program"] == driver and proof["profile"] == "release" and proof["optimization"] == "3"
                    and proof["exit"] == 0 and proof["machine"] == "x86_64" and proof["debugAssertions"] is False
                    and proof["sha256"] == artifact["sha256"] and proof["end"] - proof["start"] >= 300,
                    f"unverified {name} trial {i}")


def load_trials(folder):
    out = {}
    for name, ingress in (("agentgateway", "agentgateway-1.8.1"), ("direct-rust-test", "direct-rust-test")):
        trials = [read(folder / f"{name}-{i}.json") for i in range(1, 4)]
        for t in trials:
            require(t["ingress"] == ingress and t["requests"] == t["claims"] == 3000 and t["failures"] == 0
                    and t["seconds"] >= 300 and t["settledUnits"] == 9000 and t["settledMicros"] == 126000,
                    "incomplete protected workload")
        out[name] = dict(
            p95Us=[t["gatewayToSettlementUs"]["p95"] for t in trials],
            p99Us=[t["gatewayToSettlementUs"]["p99"] for t in trials],
            controlP95Us=[t["directInventoryUs"]["p95"] for t in trials],
            combinedCpuUsPerPair=[t["combinedCpuUsPerPair"] for t in trials],
            listenerCpuUsPerWrite=[1e6 * t["ingressCpuSeconds"] / t["requests"] for t in trials],
            rate=[t["rate"] for t in trials],
            lateByOneInterval=[t["lateByOneInterval"] for t in trials])
    trials = [read(folder / f"accounting-{i}.json") for i in range(1, 4)]
    for t in trials:
        require(t["release"] is True and t["verifiedSettlements"] == t["tenants"] == 3000
                and t["windowSeconds"] >= 300 and t["revocation"]["claims"] == t["revocation"]["effects"] == 0
                and t["revocation"]["attempts"] == 10 and t["revocation"]["committedBeforeRestart"] is True
                and all(t[k]["failures"] == 0 and t[k]["successes"] == 3000
                        for k in ("claimIncludingCommit", "claimThroughSettlement", "directInventory")),
                "incomplete accounting workload")
    out["claimIncludingCommit"] = {k: [t["claimIncludingCommit"][k] for t in trials]
                                   for k in ("p95Us", "p99Us", "cpuUsPerSuccess")}
    return out


def arm64():
    folder = ROOT / "linux-arm64"
    with tarfile.open(folder / "site.tar.xz", "r:xz") as archive:
        trials = [site_trial(archive, i) for i in range(1, 4)]
    arm_drivers(folder / "load")
    result = {"load": load_trials(folder / "load"), "trials": trials}
    for phase in ("idle", "drained"):
        series = [trial[phase] for trial in trials]
        keys = ("coordinatorRunnerMedianPssKiB", "fourRoleMedianPssKiB", "extensionMedianPssKiB",
                "medianPssKiB", "extensionCorePercentWithReapedChildren", "corePercentWithReapedChildren")
        medians = {key: median(t[key] for t in series) for key in keys}
        medians["medianByRoleKiB"] = {k: median(t["medianByRoleKiB"][k] for t in series)
                                     for k in series[0]["medianByRoleKiB"]}
        result[f"{phase}Medians"] = medians
    return result


def fedora_builds(folder):
    proof = read(folder / "builds-proof.json")
    pins = read(folder / "builds.json")
    live = read(folder / "verified.json")
    require(proof["project"]["inputs"] == builds.digest(folder / "manifest.sha256")
            and proof["project"]["actor"] == "0abdafee602187344a9c127e8ed54c764b5a95d2"
            and proof["coreProfile"] == "release" and proof["mixed"] is False, "wrong Fedora source or profile")
    for key in ("coreArtifacts", "shimArtifacts", "cargoArtifacts"):
        for exe in proof[key]:
            name, p = exe["target"], exe["profile"]
            require(p["opt_level"] in builds.OPT_LEVELS and p["debug_assertions"] is False
                    and exe["sha256"] == live[name]["sha256"], f"unverified {name}")
            if key == "cargoArtifacts":
                require(exe["actorsOptimizedReleaseCfg"] and exe["sha256"] == pins[name]["sha256"],
                        f"invalid optimization record for {name}")
    require(live["agentgateway-linux-amd64"]["sha256"] == builds.GATEWAY["x86_64"]
            and read(folder / "agentgateway-release.json")["build_profile"] == "release", "gateway mismatch")
    return pins


def fedora_trial(path, report, pins, cpus):
    name = path.name.split(".")[0]
    with tarfile.open(path, "r:xz") as archive:
        files = {m.name.removeprefix(name + "/"): archive.extractfile(m).read() for m in archive if m.isfile()}
    for line in files["checksums.txt"].decode().splitlines():
        digest, key = line.split("  ", 1)
        require(sha256(files[key]).hexdigest() == digest, f"damaged {key}")
    prefix = f"results/{name}/results/"
    raw = {k.removeprefix(prefix): data for k, data in files.items() if k.startswith(prefix)}
    timeline = [json.loads(line) for line in raw["timeline.jsonl"].splitlines()]
    require(timeline[0]["cpus"] == cpus and timeline[-1]["step"] == "removed", "missing removal")
    for phase in ("idle", "post"):
        data = json.loads(raw[phase + ".json"])
        require(data["machine"] == "x86_64" and data["profile"] == "trusted-http-adapter", "invalid site")
        check_builds(data["builds"], data["machine"], pins)
        values = window(data, 300, data["builds"], timeline[0]["hz"])
        groups = report[phase]["roles"]
        totals = {"coordinator_runner": "coordinatorRunnerMedianPssKiB", "four": "fourRoleMedianPssKiB",
                  "extension": "extensionMedianPssKiB", "site": "medianPssKiB"}
        for k, key in totals.items():
            require(groups[k]["medianKiB"] == values[key], f"{name} {phase} {k} median")
        for k, pss in values["medianByRoleKiB"].items():
            cpu = values["corePercentByRole"][k] + values["reapedChildCorePercentByRole"][k]
            require(groups[k]["medianKiB"] == pss and groups[k]["peakKiB"] == values["peakByRoleKiB"][k]
                    and compare(cpu, groups[k]["cpuOneCoreWithReapedPct"]), f"{name} {phase} {k} sample")
    if cpus == 1:
        for n in (1, 5, 20):
            wave = json.loads(raw[f"wave{n}.json"])
            require(wave["tasks"] == len(wave["proposalAndRead"]) == wave["verifiedCancelled"] == n
                    and wave["verifiedEmpty"], "uncancelled proposals")
        job = json.loads(raw["job.json"])
        done = job["after"]
        require(job["approval"] and list(job["exitCodes"].values()) == [0] and done["active"] == 0
                and done["status"] == {"cleaned/succeeded": 1} and done["receipts"] == 1
                and done["reservations"] == [["West", 3, 3]] and done["operations"]["cancelled"] == 26
                and report["verifiedRemoval"] and not report["scheduling"], "incomplete reservation")
        checks = json.loads(raw["signed.json"])
        require(any(c["check"] == "destroyed" and c["signature"] == "ES256 verified" for c in checks),
                "missing record of signed destruction")
        return Counter(done["status"])
    outcomes = {t["attempt"]: "cleaned/" + t["outcome"] for t in json.loads(raw["transitions.json"])
                if t["phase"] == "cleaned"}
    require(len(outcomes) == 26, f"{name} incomplete cleanup")
    for wave, n in (("lookup", 1), ("wave5", 5), ("wave20", 20)):
        clients = json.loads(raw[wave + "-client.json"])
        require(len(clients) == n and all(c["selfReviewRefused"] for c in clients), "incomplete wave")
        require(Counter(outcomes[c["attempt"]] for c in clients) == report[wave]["outcomes"], "outcome mismatch")
    return Counter(outcomes.values())


def fedora_sites(profile, cpus):
    folder = ROOT / "linux-amd64"
    pins = fedora_builds(folder / "builds")
    results = read(folder / profile / "summary.json")
    require(len(results["trials"]) == 3, "incomplete Fedora series")
    totals = Counter()
    for i, trial in enumerate(results["trials"], start=1):
        name = ("small" if cpus == 1 else "trial") + str(i)
        require(trial["trial"] == name, "duplicate or out-of-order trial")
        totals.update(fedora_trial(folder / profile / f"{name}.tar.xz", trial, pins, cpus))
    if cpus == 1:
        require(totals == {"cleaned/succeeded": 3}, "missing reservations")
    else:
        require(sum(totals.values()) == 78 and totals == results["combinedOutcomes"], "incomplete Job trials")
    for phase in ("idle", "post"):
        for k in results["trials"][0][phase]["roles"]:
            for field in ("medianKiB", "peakKiB", "cpuOneCoreWithReapedPct"):
                observed = median(t[phase]["roles"][k][field] for t in results["trials"])
                require(compare(observed, results["medianAcrossRuns"][f"{phase}.roles.{k}.{field}"]),
                        f"wrong {phase} aggregate for {k}")


def fedora_load():
    folder = ROOT / "linux-amd64"
    fedora_drivers(folder / "load")
    original = read(folder / "builds/builds-proof.json")
    matched = read(folder / "small/builds-proof.json")
    for k in ("cargoArtifacts", "coreArtifacts", "shimArtifacts", "accountingArtifacts", "loadArtifacts"):
        require(original[k] == matched[k], "different executables across site sizes")
    expected = read(folder / "small/summary.json")["comparisons"]
    rows = load_trials(folder / "load")
    for path, report in (("agentgateway", "gateway"), ("direct-rust-test", "direct"),
                         ("claimIncludingCommit", "accounting")):
        for percentile in ("p95", "p99"):
            field = "claimIncludingCommit." + percentile + "Us" if report == "accounting" else (
                "gatewayToSettlementUs." + percentile)
            require(median(rows[path][percentile + "Us"]) == expected[report]["medianAcrossRuns"][field],
                    "load percentile mismatch")
    failure = read(folder / "load/direct-rust-failed-proof.json")
    require(failure["exit"] != 0 and failure["profile"] == "release" and failure["debugAssertions"] is False
            and failure["sha256"] == read(folder / "load/direct-rust-test-2-proof.json")["sha256"]
            and "HTTP 202" in (folder / "load/direct-rust-failed.txt").read_text(), "missing failed attempt")


def verify_inventory():
    files = {p.relative_to(ROOT).as_posix(): sha256(p.read_bytes()).hexdigest()
             for p in ROOT.rglob("*") if p.is_file() and p.name != "SHA256SUMS" and "__pycache__" not in p.parts}
    for line in (ROOT / "SHA256SUMS").read_text().splitlines():
        digest, name = line.split("  ", 1)
        require(files.pop(name, None) == digest, f"missing or changed file {name}")
    require(not files, f"unlisted files {list(files)}")


if __name__ == "__main__":
    verify_inventory()
    require(compare(arm64(), read(ROOT / "linux-arm64/summary.json")), "arm64 summary mismatch")
    print("Verified three arm64 installations and nine five-minute load runs")
    fedora_sites("jobs", 4)
    fedora_sites("small", 1)
    fedora_load()
    print("Verified six x86_64 installations, 81 Job outcomes, nine load runs and one incomplete attempt")
