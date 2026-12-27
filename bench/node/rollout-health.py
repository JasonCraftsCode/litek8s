"""Run only inside a fresh, disposable resource-trial guest with preloaded BusyBox."""
import json
import os
from pathlib import Path
import runpy
import time

HERE = Path(__file__).resolve().parent
work = runpy.run_path(str(HERE / "resource-workload.py"))
sample = runpy.run_path(str(HERE / "resource-sample.py"))
request, obj = work["request"], work["obj"]
GROUP = "rollouts.litek8s.dev/v1alpha1"
CASES = {"canary": (30, "Failed"), "stable": (45, "Healthy")}
LABEL = "rollouts.litek8s.dev/"
SHIMS = Path("/sys/fs/cgroup/litek8s/shims/cgroup.procs")


def deploy(ns, bad):
    request("/api/v1/namespaces", "POST", obj("Namespace", ns, {}))
    pod = work["pod_spec"]("Never")
    web = pod["containers"][0]
    web["ports"][0]["name"] = "metrics"
    # Both versions stay Ready. Only the failed-request counter distinguishes them.
    web["command"] = ["sh", "-ec", """
        mkdir /www
        n=0
        while true; do
            printf 'failed_total %d\nrequests_total %d\n' "$((n * %d))" "$((n * 10))" >/www/new
            mv /www/new /www/metrics
            n=$((n + 1))
            sleep 1
        done &
        exec httpd -f -p 8080 -h /www
    """.replace("n * %d", "n * 2" if bad else "n * 0")]
    selector = {"app": "web"}
    template = {"metadata": {"labels": selector, "annotations": {LABEL + "metrics": "true"}}, "spec": pod}
    deployment = obj("Deployment", "web", {"replicas": 1, "selector": {"matchLabels": selector},
                                           "template": template}, version="apps/v1")
    deployment["metadata"]["annotations"] = {LABEL + "policy": "health"}
    request(f"/apis/apps/v1/namespaces/{ns}/deployments", "POST", deployment)


def policy(ns, interval):
    metrics = {"totalMetric": "requests_total", "minimumRequests": 10}
    if interval != 30:
        metrics["intervalSeconds"] = interval
    observation = {"windowSeconds": interval, "metric": "failed_total", "threshold": 0.05,
                   "comparison": "AtMost", "applicationMetrics": metrics}
    request(path(ns), "POST", obj("RolloutPolicy", "health",
                                  {"deploymentName": "web", "observation": observation}, version=GROUP))


def path(ns):
    return f"/apis/{GROUP}/namespaces/{ns}/rolloutpolicies"


def statuses():
    return {ns: request(path(ns) + "/health").get("status", {}) for ns in CASES}


def processes():
    pid = int(sample["property_of"]("litek8s-apiserver", "MainPID"))
    shims = sorted(map(int, SHIMS.read_text().split()))
    if pid <= 1 or len(shims) != len(CASES):
        raise RuntimeError(f"expected one server and two monitors, found {pid=} {shims=}")
    for shim in shims:
        if Path("/proc", str(shim), "cmdline").read_bytes().split(b"\0")[1:2] != [b"crun-shim"]:
            raise RuntimeError("unexpected process in monitor cgroup")
    return [pid, *shims]


def counters(pids):
    return {"monotonic_ns": time.monotonic_ns(), "processes": [sample["process"](pid) for pid in pids]}


def measure(pids, seconds):
    start = time.monotonic()
    rows = []
    for tick in range(seconds + 1):
        time.sleep(max(0, start + tick - time.monotonic()))
        rows.append(counters(pids))
    if processes() != pids or any(len({row["processes"][i]["start_ticks"] for row in rows}) != 1
                                  for i in range(len(pids))):
        raise RuntimeError("a measured process restarted")
    return rows


def preview_burst(pids):
    """A separate fleet phase, after the application collectors have finished."""
    cluster = request("/api/v1/namespaces/kube-system")["metadata"]["uid"]
    path = "/apis/fleet.litek8s.dev/v1alpha1/nodeassessments"
    initial = request("/api/v1/nodes")["items"]
    rows = [counters(pids)]
    counts = {"Accept": 0, "Refuse": 0}
    for generation in range(1, 101):
        for expected, cluster_id in [("Accept", cluster), ("Refuse", "stale")]:
            body = {"clusterId": cluster_id, "machineId": "spare", "nodeName": "spare",
                    "operationId": "enroll", "generation": generation, "role": "worker", "action": "Join"}
            reply = request(path, "POST", body)
            if (reply["decision"] != expected or reply["preview"] is not True
                    or reply["request"]["generation"] != generation or reply["clusterId"] != cluster):
                raise RuntimeError("unexpected fleet decision")
            counts[expected] += 1
        if generation % 5 == 0:
            rows.append(counters(pids))
    def identities(nodes):
        return {node["metadata"]["uid"] for node in nodes}
    if processes() != pids or identities(initial) != identities(request("/api/v1/nodes")["items"]):
        raise RuntimeError("changed membership during preflight")
    return {"counts": counts, "samples": rows}


def main():
    if request("/api/v1/pods")["items"]:
        raise RuntimeError("expected an empty test cluster")
    work["wait_for"](lambda: sum(map(work["ready"], request("/api/v1/nodes")["items"])) == 1, 60)
    for ns, (_, expected) in CASES.items():
        deploy(ns, expected == "Failed")
    work["wait_for"](lambda: all(request(f"/apis/apps/v1/namespaces/{ns}/deployments/web")
                                .get("status", {}).get("availableReplicas") == 1 for ns in CASES), 60)
    pids = processes()
    evidence = {"clock_ticks_per_second": os.sysconf("SC_CLK_TCK"), "idle": measure(pids, 15)}
    for ns, (interval, _) in CASES.items():
        policy(ns, interval)
    evidence["observing"] = measure(pids, 49)
    status = statuses()
    for ns, (interval, verdict) in CASES.items():
        state = status[ns]
        obs = state.get("observation", {})
        report = obs.get("application", {})
        if (state.get("phase") != verdict or obs.get("samples") != 2 or obs.get("missingSamples") != 0
                or report.get("intervalSeconds") != interval or report.get("pairs") != 1
                or report.get("requests", 0) < 10 or "previous" in report
                or not interval * 1000 <= report["lastSampleMs"] - obs["startedAtMs"] < interval * 1000 + 3000):
            raise RuntimeError(f"unexpected result in {ns}: {state}")
    evidence["status"] = status
    evidence["completed"] = measure(pids, 15)
    if statuses() != status:
        raise RuntimeError("a completed rollout continued to update status")
    if os.environ.get("BENCH_FLEET_PREVIEW") == "1":
        evidence["fleet"] = preview_burst(pids)
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
