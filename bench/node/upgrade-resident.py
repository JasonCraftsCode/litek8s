"""Switch between two staged builds with four running OCI containers in a disposable ARM64 VM."""

import hashlib
import http.client
import json
import os
import runpy
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
volume = runpy.run_path(str(HERE / "volume-recovery.py"))
work, sample = volume["work"], volume["sampler"]
request, obj, wait, pods = (work[k] for k in ("request", "obj", "wait_for", "PODS"))
names = [f"resident-{i}" for i in range(4)]


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def check():
    result = []
    for name in names:
        pod = request(pods + "/" + name)
        (state,) = pod["status"]["containerStatuses"]
        require(work["ready"](pod) and state["restartCount"] == 0, "unexpected container restart")
        client = http.client.HTTPConnection(pod["status"]["podIP"], 8080, timeout=2)
        try:
            client.request("GET", "/index.html")
            reply = client.getresponse()
            require(reply.status == 200 and reply.read(128) == name.encode(), "unexpected response")
        finally:
            client.close()
        result.append([pod["metadata"]["uid"], state["containerID"]])
    pids = sorted(map(int, volume["SHIMS"].read_text().split()))
    require(len(pids) == len(names), "missing monitor")
    for p in pids:
        require(Path(f"/proc/{p}/cmdline").read_bytes().split(b"\0")[1:2] == [b"crun-shim"], "unexpected process")
    pid = int(sample["property_of"](volume["UNIT"], "MainPID"))
    return {
        "binary": hashlib.sha256(Path(f"/proc/{pid}/exe").read_bytes()).hexdigest(),
        "processes": [sample["process"](p) for p in [pid, *pids]],
        "pods": result,
    }


def main():
    require(
        os.getuid() == 0
        and sys.argv[1:] == ["--disposable-vm"]
        and not request("/api/v1/pods")["items"]
        and sample["property_of"](volume["UNIT"], "KillMode") == "process",
        "need fresh disposable VM",
    )
    for name in names:
        spec = work["pod_spec"]("Never")
        web = spec["containers"][0]
        web["command"][2] = web["command"][2].replace("echo ready", "printf " + name)
        request(pods, "POST", obj("Pod", name, spec))
    wait(lambda: sum(work["ready"](p) for p in request(pods)["items"]) == len(names), 45)

    def steady(row):
        time.sleep(5)
        ticks = []
        start = time.monotonic()
        for tick in range(21):
            time.sleep(max(0, start + tick - time.monotonic()))
            values = [sample["process"](p["pid"]) for p in row["processes"]]
            require(
                all(a["start_ticks"] == b["start_ticks"] for a, b in zip(values, row["processes"])),
                "process replaced while idle",
            )
            ticks.append(dict(time=time.monotonic(), processes=values))
        row["idle"] = ticks

    rows = [check()]
    steady(rows[0])
    for pair in ("candidate", "previous", "candidate"):
        directory = HERE / pair
        digest = hashlib.sha256((directory / "litek8s").read_bytes()).hexdigest()
        require(rows[-1]["binary"] != digest, "expected different build")
        started = time.monotonic()
        volume["service"]("stop")
        for name in ("litek8s", "litek8s-shim"):
            subprocess.run(["install", directory / name, "/usr/local/bin/" + name], check=True)
        volume["service"]("start")
        row = check()
        row["switch_to_http_s"] = time.monotonic() - started

        def monitors(r):
            return [(p["pid"], p["start_ticks"]) for p in r["processes"][1:]]

        require(
            row["binary"] == digest and rows[0]["pods"] == row["pods"] and monitors(row) == monitors(rows[0]),
            "resident workload changed",
        )
        rows.append(row)
        steady(row)
    for name in names:
        request(pods + "/" + name, "DELETE", {})
    wait(lambda: not request(pods)["items"] and not volume["SHIMS"].read_text().strip(), 45)
    print(json.dumps({"observations": rows, "ticks": os.sysconf("SC_CLK_TCK")}))


if __name__ == "__main__":
    main()
