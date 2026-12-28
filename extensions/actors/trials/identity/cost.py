"""Optional, serial cost sample for the disposable identity trial."""

import json
import math
import platform
import sys
import time
from pathlib import Path

COUNT = 20
IDLE_SECONDS = 2


def sample(name):
    # Executed in a separate cgroup, with the target UID and GID, no
    # capabilities, no network and a read-only root. Read accounting only.
    root = Path("/proc/1")
    if (root / "comm").read_text().strip() != name:
        raise RuntimeError("unexpected identity service")
    pss = []
    for proc in Path("/proc").glob("[0-9]*"):
        if (proc / "comm").read_text().strip() != name:
            continue
        lines = (proc / "smaps_rollup").read_text().splitlines()
        [value] = [int(row.split()[1]) for row in lines if row.startswith("Pss:")]
        pss.append(value)
    group = root / "root/sys/fs/cgroup"
    cpu = dict(line.split() for line in (group / "cpu.stat").read_text().splitlines())
    if not pss:
        raise RuntimeError("missing service processes")
    return {
        "processes": len(pss),
        "pssKiB": sum(pss),
        "peakContainerBytes": int((group / "memory.peak").read_text()),
        "cpuUs": int(cpu["usage_usec"]),
        "clockUs": time.monotonic_ns() // 1000,
    }


def observe(lab, image, role):
    target = lab.ids[role]
    name, user = ("rauthy", "10001:10001") if role == "idp" else ("postgres", "70:70")
    return json.loads(
        lab.docker(
            "run",
            "--rm",
            "-i",
            "--pull=never",
            "--network=none",
            "--pid=container:" + target,
            "--user",
            user,
            "--read-only",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            image,
            "python",
            "-I",
            "-",
            name,
            data=Path(__file__).read_bytes(),
        )
    )


def delta(before, after):
    out = {}
    for role, initial in before.items():
        cpu = after[role]["cpuUs"] - initial["cpuUs"]
        elapsed = after[role]["clockUs"] - initial["clockUs"]
        if cpu < 0 or elapsed <= 0:
            raise RuntimeError("invalid cgroup accounting interval")
        out[role] = {
            "cpuUs": cpu,
            "elapsedUs": elapsed,
            "percentOfOneCore": round(100 * cpu / elapsed, 3),
        }
    return out


def memory(samples):
    return {
        role: {k: v for k, v in values.items() if k not in ["clockUs", "cpuUs"]}
        for role, values in samples.items()
    }


def measure(lab, image, config):
    roles = [role for role in ("idp", "pg") if role in lab.ids]

    def snapshot():
        return {role: observe(lab, image, role) for role in roles}

    before = snapshot()
    time.sleep(IDLE_SECONDS)
    idle = snapshot()
    result = {"idle": memory(idle), "idleCpu": delta(before, idle)}
    for method in ("clientCredentials", "passwordPkce", "passkeyPkce"):
        initial = snapshot()
        data = json.dumps({**config, "measure": method, "count": COUNT}).encode()
        times = json.loads(
            lab.docker(
                "exec", "-i", lab.ids["probe"], "python", "/tmp/probe.py", data=data
            )
        )
        if (
            not isinstance(times, list)
            or len(times) != COUNT
            or not all(type(n) is int and n > 0 for n in times)
        ):
            raise RuntimeError("missing latency measurements")
        cpu = delta(initial, snapshot())
        for metric in cpu.values():
            metric["cpuUsPerSuccess"] = round(metric["cpuUs"] / COUNT, 1)
        result[method] = {
            "successes": COUNT,
            "failures": 0,
            "latencyUs": times,
            "p95Us": sorted(times)[math.ceil(COUNT * 0.95) - 1],
            "cpu": cpu,
        }
        print(method, COUNT, "verified credentials", flush=True)
    time.sleep(IDLE_SECONDS)
    result["postLoad"] = memory(snapshot())
    return result


def metadata(lab, images):
    info = (
        lab.docker(
            "info",
            "--format",
            "{{.ServerVersion}} {{.Architecture}} {{.NCPU}} {{.MemTotal}} {{.CgroupVersion}} {{.KernelVersion}}",
        )
        .decode()
        .strip()
    )
    version, arch, cpus, memory_limit, cgroup, kernel = info.split()
    if cgroup != "2":
        raise RuntimeError("cost measurement requires cgroup v2")
    return {
        "actorHost": {
            "os": platform.system(),
            "arch": platform.machine(),
            "release": platform.release(),
        },
        "docker": {
            "version": version,
            "arch": arch,
            "kernel": kernel,
            "cpus": int(cpus),
            "memoryBytes": int(memory_limit),
            "cgroup": int(cgroup),
        },
        "images": images,
        "workload": {
            "serialSessionsPerMethod": COUNT,
            "idleSeconds": IDLE_SECONDS,
            "percentile": "nearest rank",
            "coldStart": "docker start through observed readiness",
            "refresh": "unsupported in the enrolled profile",
            "externalFineGrainedDecisions": "unsupported in the enrolled profile",
        },
    }


if __name__ == "__main__":
    print(json.dumps(sample(sys.argv[1])))
