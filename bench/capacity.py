#!/usr/bin/env python3
"""Run matched release trials in disposable Linux guests, or rebuild the report."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import shlex
import shutil
import statistics
import subprocess
import tempfile
import time

HERE = Path(__file__).resolve().parent
LANES = ("previous", "disabled", "enabled")
POWERS = (1, 2, 4)
SECONDS = 20
RETENTION = 30
PODS = (1, 2, 4, 5, 20)
METRICS = ("litek8s_store_object_bytes", "litek8s_store_history_bytes",
           "litek8s_controller_relists_total", "litek8s_controller_queue_age_seconds_count",
           "litek8s_controller_reconcile_seconds_count")


def save(path, data):
    path.write_text(json.dumps(data, indent=2, allow_nan=False) + "\n")


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def monitor(binary):
    sibling = binary.with_name("litek8s-shim")
    if not sibling.exists() and not sibling.is_symlink():
        return None  # Older releases embed the monitor.
    if not sibling.is_file() or not os.access(sibling, os.X_OK):
        raise ValueError(f"invalid standalone monitor {sibling}")
    return sha256(sibling)


def check_pairs(previous, candidate):
    if (previous.resolve() != candidate.resolve()
            and previous.parent.resolve() == candidate.parent.resolve() and monitor(previous)):
        raise ValueError("stage each binary with its matching standalone monitor in a separate directory")


def host_memory():
    if platform.system() == "Linux":
        return next(l for l in Path("/proc/meminfo").read_text().splitlines() if l.startswith("MemAvailable:"))
    return subprocess.check_output(["vm_stat"], text=True)


def scenarios():
    for kind in ("cold", "warm"):
        for pods in PODS:
            yield f"{kind}-{pods}", 0, 0, pods, 0
    yield "churn", 0, 0, 1, 0
    for axis in ("namespaces", "series", "logs", "combined"):
        for n in POWERS:
            yield (f"{axis}-{n}", 8*n if axis in ("namespaces", "combined") else 0,
                   8*n if axis in ("series", "combined") else 0, n if axis == "combined" else int(axis == "logs"),
                   512*n if axis in ("logs", "combined") else 0)


class Cluster:
    def __init__(self, output, scratch, nodes, binary, digest, flags, seed):
        self.output, self.nodes, self.binary, self.digest = output, nodes, binary, digest
        self.shim = monitor(binary)
        self.flags, self.seed = flags, seed
        self.env = dict(os.environ, BENCH_WORK=str(scratch), BENCH_DISK="8G", BENCH_DATA_DISK="8G",
                        BENCH_DISK_CACHE="none", BENCH_VM_ARCH="amd64" if platform.machine() == "x86_64" else "arm64")

    def vm(self, *args, **kwargs):
        return subprocess.run([HERE / "vm.sh", *args], check=True, env=self.env, text=True,
                              stdout=subprocess.PIPE, **kwargs).stdout.strip()

    def ssh(self, node, command, **kwargs):
        return self.vm("ssh", node, command, **kwargs)

    def guest(self, action, *args, node=None):
        command = shlex.join(["sudo", "python3", "/tmp/capacity.py", action, *map(str, args)])
        return json.loads(self.ssh(node or self.nodes[0], command, timeout=360))

    def provision(self, i):
        node = self.nodes[i]
        lan = [f"192.168.77.{11+i}"] if len(self.nodes) > 1 else []
        self.vm("up", node, str(22550+i), "512", "1", *lan)
        self.vm("scp", node, self.binary, "/tmp/litek8s")
        if self.shim:
            self.vm("scp", node, self.binary.with_name("litek8s-shim"), "/tmp/litek8s-shim")
            self.ssh(node, f"echo '{self.shim}  /tmp/litek8s-shim' | sha256sum -c && "
                           "sudo install /tmp/litek8s-shim /usr/local/bin/litek8s-shim")
        for name in ("capacity.py", "probe.py"):
            self.vm("scp", node, HERE / "node" / name, f"/tmp/{name}")
        profile = self.ssh(node, f"""set -eu
            test "$(nproc)" = 1
            echo 127.0.1.1 {node} | sudo tee -a /etc/hosts >/dev/null
            test "$(wc -l </proc/swaps)" = 1
            test -f /sys/fs/cgroup/cgroup.controllers
            printf '%s  /tmp/litek8s\\n' {self.digest} | sha256sum -c
            sudo install /tmp/litek8s /usr/local/bin/litek8s
            sudo mkdir -p /var/lib/litek8s/home
            version=$(sudo LITEK8S_HOME=/var/lib/litek8s/home litek8s --version)
            case "$version" in *' DEV '*) exit 1 ;; esac
            sudo apt-get update -qq >&2
            sudo DEBIAN_FRONTEND=noninteractive apt-get install -qq -y crun iptables >&2
            if systemctl is-active --quiet systemd-resolved; then
                sudo install -d /etc/systemd/resolved.conf.d
                printf '[Resolve]\\nDNSStubListener=no\\n' | sudo tee /etc/systemd/resolved.conf.d/bench.conf >/dev/null
                sudo ln -sfn /run/systemd/resolve/resolv.conf /etc/resolv.conf
                sudo systemctl restart systemd-resolved
            fi
            uname -smr
            dpkg-query -W crun iptables
            lsblk -dbo NAME,SIZE,SERIAL""")
        (self.output / f"{node}-profile.txt").write_text(profile)
        return profile

    def start(self, i):
        node = self.nodes[i]
        single = len(self.nodes) == 1
        ip = "127.0.0.1" if single else f"192.168.77.{11+i}"
        args = ["apiserver", "--data-dir=/var/lib/litek8s/api", "--kubeconfig=/root/litek8s.kubeconfig",
                "--listen=0.0.0.0:6443", f"--obs-log-retention={RETENTION}s", *self.flags]
        if not single:
            if i == 0:
                args.append("--cluster-init")
            elif i < 3:
                args.append("--server=https://192.168.77.11:6443")
            else:
                args = ["agent", "--join=https://192.168.77.11:6443"]
        if i:
            file = "join-token" if i < 3 else "agent-token"
            token = self.ssh(self.nodes[0], f"sudo cat /var/lib/litek8s/api/{file}")
            if not re.fullmatch(r"K10[0-9a-f]{64}::(?:(?:server|node):)?[A-Za-z0-9+/_=-]+", token):
                raise ValueError("unexpected token format")
            self.ssh(node, "sudo install -m600 /dev/null /run/join.env && sudo tee /run/join.env >/dev/null",
                     input=f"LITEK8S_TOKEN={token}\n")
        args.extend(["--runtime=crun", "--node-dir=/var/lib/litek8s/node", f"--node-name={node}", f"--node-ip={ip}"])
        unit = f"""[Service]
Environment=LITEK8S_HOME=/var/lib/litek8s/home
EnvironmentFile=-/run/join.env
ExecStart=/usr/local/bin/litek8s {' '.join(args)}
Delegate=yes
KillMode=process
"""
        self.ssh(node, "sudo tee /etc/systemd/system/litek8s.service >/dev/null && sudo systemctl daemon-reload", input=unit)
        self.restart(i, "start")

    def restart(self, i, action="restart"):
        node = self.nodes[i]
        self.ssh(node, f"""set -eu
            sudo systemctl {action} litek8s
            pid=$(systemctl show litek8s -p MainPID --value)
            test "$pid" -gt 1
            echo "$pid" | sudo tee /run/capacity.pid >/dev/null
            echo "{self.digest}  /proc/$pid/exe" | sudo sha256sum -c""")
        if i < 3:
            self.ssh(node, """for i in $(seq 1 120); do
                if sudo python3 /tmp/probe.py kube-health https://127.0.0.1:6443 >/dev/null 2>&1; then exit 0; fi
                sleep 1
            done; exit 1""")

    def measure(self, name, readiness):
        quiet = name in ("idle", "released") or name.startswith("namespaces-")
        seconds = 60 if name == "idle" else SECONDS
        time.sleep(10)
        row = {"ready_ms": readiness, "roles": self.guest("roles", *self.nodes), "host_start": host_memory()}
        with ThreadPoolExecutor(max_workers=len(self.nodes)+1) as pool:
            samples = {node: pool.submit(self.guest, "sample", seconds+2, node=node) for node in self.nodes}
            if not quiet:
                time.sleep(1)
                leader = next(n for n, role in row["roles"].items() if role in ("leader", "single"))
                row["traffic"] = self.guest("traffic", seconds, int(name == "churn"), self.seed, node=leader)
            row["nodes"] = {node: result.result() for node, result in samples.items()}
        row["host_end"] = host_memory()
        if row["roles"] != self.guest("roles", *self.nodes):
            raise RuntimeError(f"node roles changed during {name}")
        save(self.output / f"{name}.json", row)

    def run(self):
        self.output.mkdir()
        self.vm("key")
        if len(self.nodes) > 1:
            self.vm("lanhub-start")
        with ThreadPoolExecutor(max_workers=len(self.nodes)) as pool:
            profiles = list(pool.map(self.provision, range(len(self.nodes))))
        start = time.monotonic()
        for i in range(len(self.nodes)):
            self.start(i)
        roles = self.guest("roles", *self.nodes)
        save(self.output / "trial.json", {"roles": roles, "profiles": profiles, "flags": self.flags,
             "sha256": self.digest, "shim_sha256": self.shim, "startup_ms": (time.monotonic()-start)*1000})
        self.measure("idle", [])
        for generation, (name, namespaces, series, pods, logs) in enumerate(scenarios()):
            if name == "warm-1":
                start = time.monotonic()
                for i in reversed(range(len(self.nodes))):
                    self.restart(i)
                self.guest("roles", *self.nodes)
                save(self.output / "restart.json", {"ms": (time.monotonic()-start)*1000})
            replace = name.startswith(("cold-", "warm-")) and pods != 1
            if not replace:
                self.guest("setup", namespaces, series)
            ready = self.guest("load", pods, generation, logs, int(replace)) if pods else []
            self.measure(name, ready)
            if not name.startswith(("cold-", "warm-")) or pods == PODS[-1]:
                self.guest("cleanup", namespaces)
        # The agent sweeps expired logs every ten minutes.
        time.sleep(RETENTION + 620)
        self.measure("released", [])

    def dispose(self):
        try:
            with ThreadPoolExecutor(max_workers=len(self.nodes)) as pool:
                list(pool.map(lambda node: self.vm("down", node), self.nodes))
        finally:
            self.vm("lanhub-stop")


def matrix(settings):
    for workers in settings["workers"]:
        topology = "single" if workers == 0 else f"ha-{workers}"
        nodes = [f"cap{i}" for i in range(1 if not workers else 3+workers)]
        for pair in range(3):
            for lane in LANES[pair:] + LANES[:pair]:
                yield topology, nodes, pair, lane, f"{topology}-{pair}-{lane}"


def run(args):
    check_pairs(args.previous, args.candidate)
    image = os.environ.get("BENCH_IMAGE_SHA256", "")
    if not re.fullmatch("[0-9a-f]{64}", image):
        raise ValueError("set BENCH_IMAGE_SHA256 to the pinned Ubuntu guest digest")
    if os.environ.get("BENCH_VM_FUNCTIONAL_TCG") == "1" or any(k.startswith("BENCH_HOST_") for k in os.environ):
        raise ValueError("capacity measurements require disposable local hardware-accelerated VMs")
    if (platform.system(), platform.machine()) == ("Darwin", "arm64"):
        qemu = "qemu-system-aarch64"
    elif (platform.system(), platform.machine()) == ("Linux", "x86_64") and os.access("/dev/kvm", os.R_OK | os.W_OK):
        qemu = "qemu-system-x86_64"
    else:
        raise ValueError("requires Apple silicon HVF or Linux amd64 KVM")
    if not shutil.which(qemu) or not shutil.which("qemu-img"):
        raise ValueError(f"requires {qemu} and qemu-img")
    if re.search(r"[\s,]", str(args.output.resolve())):
        raise ValueError("vm.sh requires an output path without spaces or commas")
    if not all(math.isfinite(v) and v > 0 for v in (args.ready_ms, args.api_ms, args.floor_mib)):
        raise ValueError("limits must be finite positive numbers")
    if any(flag.partition("=")[0] in {"--token", "--authorization-mode", "--listen", "--allow-http",
                                       "--prometheus-listen", "--no-observability"} for flag in args.feature):
        raise ValueError("the fixture requires RBAC, TLS, built-in observability and a private listener")
    if not all(re.fullmatch(r"--[a-z][a-z0-9-]*(=[a-zA-Z0-9._:/+-]+)?", flag) for flag in args.feature):
        raise ValueError("supply a server flag in --feature=--flag[=value] form")
    hardware = (subprocess.check_output(["lscpu"], text=True) if platform.system() == "Linux"
                else subprocess.check_output(["sysctl", "machdep.cpu.brand_string", "hw.memsize"], text=True))
    settings = {"hardware": hardware, "qemu": subprocess.check_output([qemu, "--version"], text=True),
                "workers": [0, 1, 2, 4], "profile": "release", "seed": args.seed, "feature": args.feature,
                "image": image, "host": platform.uname()._asdict(), "ready_ms": args.ready_ms,
                "api_ms": args.api_ms, "floor_mib": args.floor_mib,
                "previous": sha256(args.previous), "candidate": sha256(args.candidate),
                "previous_shim": monitor(args.previous), "candidate_shim": monitor(args.candidate)}
    args.output.mkdir()
    save(args.output / "run.json", settings)
    cache = args.output.resolve() / "images"
    cache.mkdir()
    for _, nodes, _, lane, name in matrix(settings):
        binary = args.previous if lane == "previous" else args.candidate
        digest = settings["previous" if lane == "previous" else "candidate"]
        with tempfile.TemporaryDirectory(dir=args.output.resolve()) as scratch:
            (Path(scratch) / "images").symlink_to(cache)
            trial = Cluster(args.output/name, scratch, nodes, binary, digest,
                            args.feature if lane == "enabled" else [], args.seed)
            print(name, flush=True)
            try:
                trial.run()
            finally:
                trial.dispose()


def percentile(values, rank):
    if not values or any(not math.isfinite(v) or v < 0 for v in values):
        raise ValueError("missing or invalid latency samples")
    return sorted(values)[math.ceil(rank*len(values))-1]


def summarize(row, name, count, candidate):
    samples = row["nodes"]
    seconds = 62 if name == "idle" else SECONDS+2
    if len(row["ready_ms"]) != count or set(row["roles"]) != set(samples) or not samples:
        raise ValueError(f"missing readiness or node measurements in {name}")
    cpu_us, peak_cpu, mesh, core, total, processes = 0, 0, 0, 0, 0, 0
    has_monitor = {"monitor_cpu_us" in s for group in samples.values() for s in group}
    if len(has_monitor) > 1:
        raise ValueError("incomplete monitor CPU counters")
    for group in samples.values():
        if (len(group) != seconds+1 or len({s["pid"] for s in group}) != 1
                or any(abs(b["time"]-a["time"]-1) > .25 for a, b in zip(group, group[1:]))
                or any(not (0 < s["core_kib"] <= s["all_kib"] and s["cgroup_bytes"] > 0) for s in group)):
            raise ValueError(f"incomplete sampling window in {name}")
        if any(b[key] < a[key] for a, b in zip(group, group[1:])
               for key in ("cpu_us", "monitor_cpu_us") if key in a):
            raise ValueError("CPU counter reset")
        core_cpu = group[-1]["cpu_us"]-group[0]["cpu_us"]
        monitor_cpu = group[-1].get("monitor_cpu_us", 0)-group[0].get("monitor_cpu_us", 0)
        cpu = core_cpu + monitor_cpu
        cpu_us += cpu
        peak_cpu = max(peak_cpu, cpu / seconds / 10000)
        mesh += group[-1]["mesh_tx_bytes"]-group[0]["mesh_tx_bytes"]
        core = max(core, statistics.median(s["core_kib"] for s in group)/1024)
        total += statistics.median(s["all_kib"] for s in group)/1024
        processes += statistics.median(s["processes"] for s in group)
    out = {"core_mib": core, "all_mib": total, "cpu_pct": cpu_us/seconds/10000, "peak_cpu_pct": peak_cpu,
           "mesh_tx_Bps": mesh/seconds, "processes": processes,
           "cgroup_mib": max(s["cgroup_bytes"] for g in samples.values() for s in g)/2**20,
           "available_mib": min(s["available_kib"] for g in samples.values() for s in g)/1024,
           "ready_ms": percentile(row["ready_ms"], .95) if count else 0}
    if name == "released" and any(g[-1]["archive_bytes"] for g in samples.values()):
        raise ValueError("logs survived retention plus sweep interval")
    if name not in ("idle", "released") and not name.startswith("namespaces-"):
        traffic = row["traffic"]
        n = len(traffic["latencies_ms"])
        if n < 100 or (name == "churn" and traffic["writes"] < 32):
            raise ValueError(f"insufficient requests in {name}")
        out.update(api_ms=percentile(traffic["latencies_ms"], .99), failures=len(traffic["failures"]),
                   cpu_us_per_request=cpu_us/(n+traffic["writes"]), reads_per_s=n/SECONDS)
        if name == "churn" and candidate:
            before, after = traffic["before"], traffic["after"]
            if not all(k in before and k in after for k in METRICS):
                raise ValueError("missing candidate controller or store counters")
            out.update(object_bytes=after[METRICS[0]], history_bytes=after[METRICS[1]],
                       relists=after[METRICS[2]]-before[METRICS[2]])
            for key in METRICS[3:]:
                delta = after[key]-before[key]
                if delta <= 0:
                    raise ValueError(f"no churn observed in {key}")
                elapsed = key[:-5]+"sum"
                out[elapsed.removeprefix("litek8s_controller_").replace("seconds_sum", "ms")] = (
                    1000*(after[elapsed]-before[elapsed])/delta)
    return out


def scaling(values):
    rates = [(b-a)/(y-x) for x, y, a, b in zip(POWERS, POWERS[1:], values, values[1:])]
    return {"marginal": rates, "superlinear": all(b > 2.1*a for a, b in zip(values, values[1:]))}


def report(directory):
    def read(file):
        return json.loads(file.read_text())

    settings = read(directory/"run.json")
    if (settings["workers"] != [0, 1, 2, 4] or settings["profile"] != "release" or not settings["feature"]
            or not all(re.fullmatch("[a-f0-9]{64}", settings[k]) for k in ("previous", "candidate", "image"))
            or not settings["hardware"] or not all(math.isfinite(settings[k]) and settings[k] > 0
                                                    for k in ("ready_ms", "api_ms", "floor_mib"))):
        raise ValueError("missing release topologies")
    groups, profiles, warnings = {}, {}, []
    for topology, nodes, _, lane, folder in matrix(settings):
        root = directory/folder
        info = read(root/"trial.json")
        if info.get("shim_sha256") != settings.get("previous_shim" if lane == "previous" else "candidate_shim"):
            raise ValueError(f"unmatched monitor in {folder}")
        if (len(info["profiles"]) != len(nodes) or not all(info["profiles"]) or set(info["roles"]) != set(nodes) or info["sha256"] != settings["previous" if lane == "previous" else "candidate"]
                or info["flags"] != (settings["feature"] if lane == "enabled" else [])
                or profiles.setdefault(topology, info["profiles"]) != info["profiles"]):
            raise ValueError(f"unmatched trial in {folder}")
        rows = {}
        for phase, _, _, pods, _ in [("idle", 0, 0, 0, 0), *scenarios(), ("released", 0, 0, 0, 0)]:
            raw = read(root/f"{phase}.json")
            if info.get("shim_sha256") and any("monitor_cpu_us" not in s for g in raw["nodes"].values() for s in g):
                raise ValueError(f"missing standalone monitor counters in {folder}/{phase}")
            expected = ["single"] if len(nodes) == 1 else ["follower", "follower", "leader"]+["worker"]*(len(nodes)-3)
            if set(raw["nodes"]) != set(nodes) or sorted(raw["roles"].values()) != expected:
                raise ValueError(f"missing nodes in {folder}/{phase}")
            rows[phase] = summarize(raw, phase, pods, lane != "previous")
            if (phase == "released" or phase.startswith("namespaces-")) and rows[phase]["processes"] != rows["idle"]["processes"]:
                raise ValueError(f"{folder}/{phase} changed the idle process count")
        rows["idle"].update(startup_ms=info["startup_ms"], restart_ms=read(root/"restart.json")["ms"])
        groups.setdefault((topology, lane), []).append(rows)

    def med(topology, lane, phase, key):
        return statistics.median(r[phase][key] for r in groups[topology, lane])

    def passes(row):
        return (row["available_mib"] >= settings["floor_mib"] and row["ready_ms"] <= settings["ready_ms"]
                and row["api_ms"] <= settings["api_ms"] and row["failures"] == 0)

    lines = ["# Capacity", "", f"Previous `{settings['previous']}`, candidate `{settings['candidate']}`.",
             f"Enabled {' '.join(settings['feature'])}. Readiness p95 ≤ {settings['ready_ms']} ms, API p99 ≤ "
             f"{settings['api_ms']} ms, MemAvailable ≥ {settings['floor_mib']} MiB and no failures.", "",
             "| Topology | Lane | Idle core MiB (max node) | Idle all MiB (cluster) | CPU % (max node) | Largest passing Pods | First miss |",
             "|---|---|---:|---:|---:|---:|---:|"]
    detail = {}
    for (topology, lane), trials in groups.items():
        def fits(pods):
            return all(passes(r[f"{kind}-{pods}"]) for r in trials for kind in ("cold", "warm"))
        best = max((p for p in PODS if fits(p)), default=0)
        first = next((p for p in PODS if not fits(p)), "—")
        data = {phase: {key: med(topology, lane, phase, key) for key in row} for phase, row in trials[0].items()}
        idle = data["idle"]
        lines.append(f"| {topology} | {lane} | {idle['core_mib']:.2f} | {idle['all_mib']:.2f} | "
                     f"{idle['peak_cpu_pct']:.3f} | {best} | {first} |")
        if any(r["churn"]["failures"] for r in trials):
            warnings.append(f"{topology}/{lane} API errors under churn")
        if not best or idle["core_mib"] > 30 or idle["peak_cpu_pct"] >= 1 or idle["available_mib"] < settings["floor_mib"]:
            warnings.append(f"{topology}/{lane} misses an idle or capacity limit")
        if lane != "previous":
            baseline = groups[topology, "previous" if lane == "disabled" else "disabled"]
            for phase, row in data.items():
                for key in ("core_mib", "all_mib", "cpu_pct"):
                    prior = [r[phase][key] for r in baseline]
                    deltas = [r[phase][key]-v for r, v in zip(trials, prior)]
                    row[key+"_paired_delta"] = statistics.median(deltas)
                    if lane == "disabled" and min(deltas) > max(prior)-min(prior):
                        warnings.append(f"{topology}/{phase} disabled {key} increased beyond baseline range")
        growth = {}
        for axis in ("warm", "namespaces", "series", "logs", "combined", "workers"):
            if axis == "workers" and topology != "ha-1":
                continue
            for key in ("all_mib", "cpu_pct"):
                values = [med(f"ha-{n}", lane, "idle", key) if axis == "workers" else data[f"{axis}-{n}"][key]
                          for n in POWERS]
                result = scaling(values)
                growth[f"{axis}_{key}"] = result
                if result["superlinear"]:
                    warnings.append(f"{topology}/{lane}/{axis} sustained superlinear {key}")
        detail[f"{topology}/{lane}"] = {"median": data, "growth": growth, "trials": trials}
    save(directory/"summary.json", detail)
    lines.extend(["", "Inspect summary.json for trial costs, matched deltas and marginal costs per step.", ""])
    lines += [f"- {w}" for w in warnings]
    summary = "\n".join(lines)
    (directory/"report.md").write_text(summary+"\n")
    print(summary)
    return bool(warnings)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("report").add_argument("output", type=Path)
    trial = commands.add_parser("run")
    trial.add_argument("output", type=Path)
    trial.add_argument("previous", type=Path)
    trial.add_argument("candidate", type=Path)
    trial.add_argument("--feature", required=True, action="append")
    trial.add_argument("--seed", type=int, default=16)
    for key in ("ready-ms", "api-ms", "floor-mib"):
        trial.add_argument("--"+key, type=float, required=True)
    args = parser.parse_args()
    try:
        if args.action == "run":
            run(args)
        return int(report(args.output))
    except (ValueError, OSError, KeyError, TypeError, RuntimeError, subprocess.SubprocessError) as exc:
        parser.exit(1, f"capacity: {exc}\n")


if __name__ == "__main__":
    raise SystemExit(main())
