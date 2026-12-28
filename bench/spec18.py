"""Run matched experimental A/A and A/B trials, or validate and summarize offline."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
from statistics import median
import subprocess

HERE = Path(__file__).resolve().parent
FEATURES = ("csi", "dra", "devicePlugins")
FLAGS = ("csi", "dra", "device-plugins")
SETS = {"noise": ("A7", "A7"), "matched": ("A7", "B7"),
        "cost": ("B0", "Bdefault"), "defaults": ("Adefault", "Bdefault"),
        "equivalence": ("B7", "Bdefault"), "upgrade": ("Alegacy", "Blegacy")}
SETS.update({f"mask-{n}": (f"A{n}", f"B{n}") for n in range(8)})


def require(condition, message):
    if not condition:
        raise ValueError(message)


def selection(label):
    build = label[0]
    default = label.endswith("default")
    legacy = label.endswith("legacy")
    if default or legacy:
        mask = 7 if build == "B" and default else 0
    else:
        mask = int(label[1])
    bits = {name: bool(mask & (1 << n)) for n, name in enumerate(FEATURES)}
    flags = [] if default or legacy else [
        f"--{'enable' if value else 'disable'}-{flag}"
        for value, flag in zip(bits.values(), FLAGS) if value or build == "B"
    ]
    return dict(build=build, bits=bits, flags=flags)


def schedule(sets, pairs):
    for scenario in sets:
        count = (3 if scenario == "noise" else 5) if pairs is None else pairs
        for pair in range(count):
            for side in ([1, 0] if pair % 2 else [0, 1]):
                yield dict(scenario=scenario, pair=pair, side=side,
                           **selection(SETS[scenario][side]))


def save(path, record):
    path.write_text(json.dumps(record, indent=2, allow_nan=False) + "\n")


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def run(args):
    require(platform.system() == "Linux" and platform.machine() == "x86_64" and
            os.access("/dev/kvm", os.R_OK | os.W_OK), "requires Fedora amd64/KVM")
    require(args.seconds > 0 and args.settle >= 0 and (args.pairs is None or args.pairs > 0),
            "invalid timing or pair count")
    env = os.environ.copy()
    for k in list(env):
        if k.startswith("BENCH_") or k in {"KEEP_VMS", "KUBE_PROBE_URL", "LITEK8S_SHIM"}:
            del env[k]
    root = args.out.resolve()
    base_image = args.image.resolve()
    require(re.fullmatch("[0-9a-f]{64}", args.sha256) and digest(base_image) == args.sha256,
            "image digest mismatch")
    labels = args.scenario or ["noise", "matched", "cost", "defaults", "equivalence"]
    require(len(set(labels)) == len(labels), "duplicated scenario")
    binaries = {"A": args.base.resolve(), "B": args.candidate.resolve()}
    hashes = {name: {"binary": digest(path), "shim": digest(path.with_name("litek8s-shim"))}
              for name, path in binaries.items()}
    require(hashes["A"]["binary"] != hashes["B"]["binary"], "identical A and B payloads")
    offsets = list(range(30, args.seconds, 30)) + [args.seconds]
    plan = [dict(n=n, **item, **hashes[item["build"]], settle=args.settle, seconds=args.seconds,
                 offsets=offsets, pods=args.pods, watches=args.watches, diagnostic=args.diagnostic)
            for n, item in enumerate(schedule(labels, args.pairs))]
    for item in plan:
        if item["scenario"] == "upgrade":
            item["seed"] = hashes["A"]
    root.mkdir(parents=True, exist_ok=False)
    save(root / "manifest.json", dict(plan=plan, image=args.sha256, binaries=hashes,
                                     host=platform.uname()._asdict(),
                                     revisions=[args.a_revision, args.b_revision],
                                     recipe=args.recipe, scheduler_tracing=(
                                         "see diagnostics.json" if args.diagnostic else "disabled for primary runs")))
    env.update(BENCH_IMAGE_SHA256=args.sha256, BENCH_DISK="8G", BENCH_DATA_DISK="8G",
               VM_MEM="512", VM_CPUS="1", LITEK8S_ARCH="amd64", PORT_KUBECRUN=str(args.port),
               IDLE_SECS=str(args.seconds), SETTLE_SECS=str(args.settle))
    for item in plan:
        trial = root / f"{item['n']:03d}"
        trial.mkdir()
        work = trial / "vm"
        (work / "images").mkdir(parents=True)
        (work / "images/ubuntu-24.04-server-cloudimg-amd64.img").symlink_to(base_image)
        save(trial / "input.json", item)
        env.update(BENCH_WORK=str(work), OUT=str(trial), LITEK8S_BIN=str(binaries[item["build"]]),
                   BENCH_SPEC18_INPUT=str(trial / "input.json"), KUBE_ARGS=" ".join(item["flags"]),
                   BENCH_SPEC18_SEED=str(binaries["A"]) if "seed" in item else "")
        print(trial, item["scenario"], item["build"], flush=True)
        with (trial / "run.log").open("w") as log:
            try:
                subprocess.run([HERE / "run.sh", "kube-crun"], env=env, check=True, cwd=HERE.parent,
                               stdout=log, stderr=subprocess.STDOUT)
            except BaseException:
                subprocess.run([HERE / "vm.sh", "down", "kubecrun"], env=env, stdout=log, stderr=log)
                raise
        validate(item, json.loads((trial / "spec18.json").read_text()))
    report(root)


def percentile(values, q):
    return sorted(values)[math.ceil(len(values)*q) - 1]


def validate(item, record):
    require(record["config"] == item and record["observed"] == item["bits"], "trial mismatch")
    if item["scenario"] == "upgrade":
        require(item.get("seed") and record.get("seed") == item["seed"], "missing upgrade evidence")
    else:
        require(not item.get("seed") and not record.get("seed"), "unexpected seeded guest")
    require(record["arch"] == "x86_64" and "@sha256:" in record["image"], "unmatched guest or workload")
    require(len(record["watch_s"]) == item["watches"] and len(record["api_s"]) == 100,
            "incomplete latency sequence")
    for group in ("watch_s", "api_s"):
        require(all(math.isfinite(v) and v >= 0 for v in record[group]), "invalid latency")
    if item.get("diagnostic"):
        observers = record["observers"]
        registry, scheduler = observers["registry"], observers["scheduler"]
        if item["bits"]["csi"] or "unavailable" not in registry:
            require(registry.get("opens", -1) >= 0 and registry.get("closes", -1) >= 0,
                    "missing registry observation")
        if "unavailable" not in scheduler:
            require(scheduler["wakeups"] >= 0 and scheduler["threads"] > 0 and
                    abs(scheduler["elapsed_s"] - item["seconds"]) < 1, "invalid scheduler observation")
        before, after = record["counters"]
        require(before.keys() == after.keys(), "counter inventory changed")
        if item["build"] == "B":
            required = {"registry_scans", "registration_handshakes", "aggregation_lists",
                        "watch_ticks", "filesystem_notifications", "filesystem_overflows",
                        "filesystem_fallback_polls", "filesystem_fallback_milliseconds",
                        "filesystem_recoveries"}
            require(required <= before.keys(), "missing diagnostic counter")
        require(all(0 <= before[k] <= after[k] for k in before), "diagnostic counter reset")
    samples = record["samples"]
    offsets = [0] + item["offsets"]
    require(offsets[-1] == item["seconds"] and item["seconds"] > 0, "missing end of window")
    require(len(samples) == len(offsets) and len(samples) >= 2, "missing or duplicate samples")
    start, end = samples[0], samples[-1]
    for offset, sample in zip(offsets, samples):
        require(sample["pid"] == start["pid"] and sample["core_kib"] > 0, "process changed")
        require(sample["oom"] == sample["oom_kill"] == 0, "OOM during trial")
        require(abs(sample["time"] - start["time"] - offset) < 1, "incorrect sample time")
    for left, right in zip(samples, samples[1:]):
        require(right["time"] > left["time"] and right["cpu_us"] >= left["cpu_us"] and
                right["monitor_cpu_us"] >= left["monitor_cpu_us"], "reset or duplicate sample")
    elapsed = end["time"] - start["time"]
    result = dict(cpu_pct=(end["cpu_us"] - start["cpu_us"]) / (elapsed * 10000),
                  monitor_cpu_pct=(end["monitor_cpu_us"] - start["monitor_cpu_us"]) / (elapsed * 10000),
                  core_kib=median(s["core_kib"] for s in samples),
                  peak_kib=max(s["core_kib"] for s in samples),
                  available_kib=min(s["available_kib"] for s in samples),
                  api_p99_ms=1000 * percentile(record["api_s"], .99),
                  ready_s=record["ready_s"])
    for key in ("all_kib", "cgroup_bytes", "watches", "tasks", "fds"):
        result[key] = median(s[key] for s in samples)
    for key in ("Pss_Anon", "Pss_File"):
        result[key.lower() + "_kib"] = median(s["core_pss_kib"][key] for s in samples)
    if item["watches"]:
        result["delivery_ms"] = 1000 * max(record["watch_s"])
    require(all(math.isfinite(v) and v >= 0 for v in result.values()), "invalid metric")
    return result


def report(root):
    manifest = json.loads((root / "manifest.json").read_text())
    plan = manifest["plan"]
    require(plan and len(list(root.glob("*/spec18.json"))) == len(plan), "missing or extra trials")
    groups = {}
    guest = None
    diagnostics = []
    common = ("seconds", "settle", "offsets", "watches", "pods", "diagnostic")
    for n, item in enumerate(plan):
        require(all(item.get(k) == plan[0].get(k) for k in common), "mixed workload or timing")
        hashes = manifest["binaries"]
        require(all(item[k] == hashes[item["build"]][k] for k in ("binary", "shim")),
                "binary or shim mismatch")
        if item["scenario"] == "upgrade":
            require(item.get("seed") == hashes["A"], "invalid upgrade baseline")
        require(item["n"] == n and item["side"] == (n + item["pair"]) % 2, "unexpected run order")
        label = SETS[item["scenario"]][item["side"]]
        require(all(item[k] == v for k, v in selection(label).items()), "invalid selection")
        record = json.loads((root / f"{n:03d}" / "spec18.json").read_text())
        identity = tuple(record[k] for k in ("image", "kernel", "arch", "crun"))
        require(guest in (None, identity), "guest mismatch")
        guest = identity
        pair = groups.setdefault(item["scenario"], {}).setdefault(item["pair"], {})
        require(item["side"] not in pair, "duplicate trial")
        pair[item["side"]] = validate(item, record)
        if item.get("diagnostic"):
            before, after = record["counters"]
            diagnostics.append(dict(n=n, scenario=item["scenario"], build=item["build"],
                                    pair=item["pair"], side=item["side"], **record["observers"],
                                    deltas={k: after[k] - before[k] for k in before}))
    summary = {}
    noise = {}
    for name in sorted(groups, key=lambda s: s != "noise"):
        pairs = groups[name]
        require(sorted(pairs) == list(range(len(pairs))) and all(set(p) == {0, 1} for p in pairs.values()),
                "incomplete pair")
        summary[name] = {}
        for key in pairs[0][0]:
            delta = [p[1][key] - p[0][key] for p in pairs.values()]
            mid = median(delta)
            if name == "noise" and len(delta) >= 3:
                noise[key] = max(map(abs, delta))
            qualified = (len(delta) >= 5 and key in noise and plan[0]["seconds"] >= 300
                         and plan[0]["settle"] >= 60 and name != "noise" and not diagnostics)
            signal = qualified and abs(mid) > noise[key] and sum(d*mid > 0 for d in delta) >= .8*len(delta)
            summary[name][key] = dict(left=median(p[0][key] for p in pairs.values()),
                                      right=median(p[1][key] for p in pairs.values()),
                                      deltas=delta, median=mid, minimum=min(delta), maximum=max(delta),
                                      noise=noise.get(key), above_noise=signal)
            if name == "cost" and key in ("core_kib", "cpu_pct"):
                limit = 1024 if key == "core_kib" else .02
                summary[name][key]["within_budget"] = (mid + noise[key] <= limit
                                                        if qualified and noise[key] <= limit else None)
    if diagnostics:
        save(root / "diagnostics.json", diagnostics)
    save(root / "summary.json", summary)
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(required=True)
    offline = modes.add_parser("report")
    offline.add_argument("out", type=Path)
    offline.set_defaults(main=lambda args: report(args.out))
    live = modes.add_parser("run")
    live.add_argument("out", type=Path)
    for name in ["base", "candidate", "image"]:
        live.add_argument("--" + name, type=Path, required=True)
    for name in ["a-revision", "b-revision", "sha256", "recipe"]:
        live.add_argument("--" + name, required=True)
    live.add_argument("--scenario", action="append", choices=SETS)
    live.add_argument("--diagnostic", action="store_true",
                      help="collect reconciliation counters in a separate, non-qualifying trial")
    live.add_argument("--pairs", type=int)
    live.add_argument("--seconds", type=int, default=300)
    live.add_argument("--settle", type=int, default=60)
    live.add_argument("--pods", type=int, choices=[0, 1, 5, 20], default=0)
    live.add_argument("--watches", type=int, choices=[0, 1, 100], default=0)
    live.add_argument("--port", type=int, default=2296)
    live.set_defaults(main=run)
    args = parser.parse_args()
    args.main(args)
