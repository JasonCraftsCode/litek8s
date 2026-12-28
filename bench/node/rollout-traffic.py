"""Run in a fresh small-host guest with the rollout controller enabled."""

import hashlib
import http.client
import json
import os
import runpy
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
health = runpy.run_path(str(HERE / "rollout-health.py"))
request, obj, work = (health[k] for k in ("request", "obj", "work"))
LABEL = health["LABEL"]
NS = ("recover", "no-traffic")
BINARY = Path("/usr/local/bin/litek8s")
SERVICE = "litek8s-apiserver"
DEP = "/apis/apps/v1/namespaces/{}/deployments"
# One serial HTTP client per Pod. The metrics endpoint does not increment the counters.
SCRIPT = r"""
mkdir -p /www/cgi-bin
printf 'failed_total 0\nrequests_total 0\n' >/www/metrics
cat >/www/cgi-bin/order <<'EOF'
#!/bin/sh
read n </www/count || n=0
n=$((n+1))
echo "$n" >/www/count
failed=$((n / DIVISOR))
printf 'failed_total %d\nrequests_total %d\n' "$failed" "$n" >/www/new
mv /www/new /www/metrics
if [ "$((n % DIVISOR))" = 0 ]; then
    printf 'Status: 500 Internal Server Error\r\n'
fi
printf 'Content-Type: text/plain\r\n\r\norder'
EOF
echo 0 >/www/count
chmod +x /www/cgi-bin/order
exec httpd -f -p 8080 -h /www
"""


def require(ok, why):
    if not ok:
        raise RuntimeError(why)


def deployment(ns, revision, interval):
    labels = {"app": "web"}
    pod = work["pod_spec"]("Never")
    web = pod["containers"][0]
    web["ports"][0]["name"] = "metrics"
    web["command"] = ["sh", "-ec", SCRIPT.replace("DIVISOR", "2" if revision == "bad" else "999999")]
    template = {
        "metadata": {"labels": {**labels, "trial": revision}, "annotations": {LABEL + "metrics": "true"}},
        "spec": pod,
    }
    path = DEP.format(ns)
    if revision == "good":
        request("/api/v1/namespaces", "POST", obj("Namespace", ns, {}))
        dep = obj(
            "Deployment",
            "web",
            {"replicas": 1, "selector": {"matchLabels": labels}, "template": template},
            version="apps/v1",
        )
        dep["metadata"]["annotations"] = {LABEL + "policy": "health"}
        request(path, "POST", dep)
        metrics = {
            "minimumRequests": 10,
            "totalMetric": "requests_total",
            "maxFailureRateIncrease": 0.05,
        }
        if interval != 30:  # Exercise the per-application default by omission.
            metrics["intervalSeconds"] = interval
        obs = {
            "windowSeconds": 2 * interval,
            "metric": "failed_total",
            "threshold": 0.9,
            "comparison": "AtMost",
            "applicationMetrics": metrics,
        }
        request(
            health["path"](ns),
            "POST",
            obj(
                "RolloutPolicy",
                "health",
                {"deploymentName": "web", "mode": "AutomaticRollback", "observation": obs},
                version=health["GROUP"],
            ),
        )
    else:
        dep = request(path + "/web")
        dep["spec"]["template"] = template
        request(path + "/web", "PUT", dep)


def stage(revision, pid, intervals, neighbor):
    for ns in NS:
        deployment(ns, revision, intervals[ns])
    expected = (
        dict.fromkeys(NS, "Healthy") if revision == "good" else dict(zip(NS, ("RolledBack", "RecoveryFailed")))
    )
    statuses, phases, targets, successes, errors = {}, {n: [] for n in NS}, [], 0, 0
    samples = []
    start = time.monotonic()
    next_sample = start
    neighbor_calls = 0
    while time.monotonic() < start + 54 + 4 * max(intervals.values()):
        if time.monotonic() >= next_sample:
            next_sample += 0.5
            pids = [pid]
            if health["SHIMS"].exists():
                pids.extend(map(int, health["SHIMS"].read_text().split()))
            try:
                samples.append(health["counters"](pids))
            except (ProcessLookupError, FileNotFoundError):
                continue
            if neighbor:
                conn = http.client.HTTPConnection(neighbor["status"]["podIP"], 8080, timeout=1)
                try:
                    conn.request("GET", "/")
                    response = conn.getresponse()
                    require(response.status == 200 and response.read(64) == b"ready\n", "neighbor unavailable")
                    neighbor_calls += 1
                finally:
                    conn.close()
            targets = []
            for p in request("/api/v1/pods")["items"]:
                meta = p["metadata"]
                ns = meta["namespace"]
                if ns not in NS or meta.get("deletionTimestamp") or not work["ready"](p):
                    continue
                version = meta["labels"]["trial"]
                if revision == "bad" and ns == "no-traffic" and version == "good":
                    continue
                targets.append((p["status"]["podIP"], version))
            for ns in NS:
                status = request(health["path"](ns) + "/health").get("status", {})
                phase = status.get("phase")
                if phase and (not phases[ns] or phases[ns][-1] != phase):
                    phases[ns].append(phase)
                    print(ns, phase, status.get("reason"), file=sys.stderr)
                statuses[ns] = status
            if all(statuses[n].get("phase") == expected[n] for n in NS):
                break
        for ip, version in targets:
            conn = http.client.HTTPConnection(ip, 8080, timeout=0.5)
            try:
                conn.request("GET", "/cgi-bin/order")
                response = conn.getresponse()
                require(response.status in (200, 500) and response.read(128) == b"order", "bad HTTP response")
                if response.status == 500:
                    require(version == "bad", "good version returned a failure")
                    errors += 1
                else:
                    successes += 1
            except (OSError, http.client.IncompleteRead, http.client.RemoteDisconnected):
                # An old Pod can exit between discovery and this serial request.
                targets = []
            finally:
                conn.close()
        time.sleep(0.1)
    else:
        raise RuntimeError("rollout did not converge: " + str(phases))
    for ns, status in statuses.items():
        counts = status["lastHealthyCounts"]
        require(counts["total"] >= 10 and counts["failed"] == 0, "missing known-good baseline")
        report = status["observation"]["application"]
        require(report["intervalSeconds"] == intervals[ns] and report["pairs"] >= 1, "wrong sampling cadence")
        if revision == "bad":
            require(
                report["baseline"]["failed"] == 0 and report["baseline"]["total"] >= 10, "missing comparison window"
            )
            require(
                request(DEP.format(ns) + "/web")["spec"]["template"]["metadata"]["labels"]["trial"] == "good",
                "expected a restored template",
            )
            if ns == "no-traffic":
                require(status["reason"] == "InsufficientTraffic" and not report["requests"], "unproven recovery")
    require(errors >= 10 if revision == "bad" else errors == 0, "unexpected HTTP error count")
    return dict(
        phases=phases,
        neighbor_calls=neighbor_calls,
        successes=successes,
        errors=errors,
        samples=samples,
        verdicts={
            n: {k: s[k] for k in ("phase", "reason", "lastHealthyCounts", "observation")}
            for n, s in statuses.items()
        },
    )


def main():
    mixed = sys.argv[1:] == ["--disposable-vm", "--mixed"]
    require(
        os.getuid() == 0 and (mixed or sys.argv[1:] == ["--disposable-vm"]) and not request("/api/v1/pods")["items"],
        "need an empty disposable guest",
    )
    pid = int(health["sample"]["property_of"](SERVICE, "MainPID"))
    require(pid > 1 and Path(f"/proc/{pid}/exe").samefile(BINARY), "wrong server")
    neighbor = None
    intervals = dict(zip(NS, (30, 45) if mixed else (4, 4)))
    if mixed:
        request(work["PODS"], "POST", obj("Pod", "neighbor", work["pod_spec"]("Never")))
        def current():
            return request(work["PODS"] + "/neighbor")
        work["wait_for"](lambda: work["ready"](current()), 30)
        neighbor = current()
    result = dict(
        intervals=intervals,
        binary=hashlib.sha256(BINARY.read_bytes()).hexdigest(),
        ticks=os.sysconf("SC_CLK_TCK"),
        baseline=stage("good", pid, intervals, neighbor),
        candidate=stage("bad", pid, intervals, neighbor),
    )
    if mixed:
        after = current()
        require(work["ready"](after) and after["metadata"]["uid"] == neighbor["metadata"]["uid"]
                and after["status"]["containerStatuses"][0]["restartCount"] == 0, "neighbor restarted")
        require(all(result[k]["neighbor_calls"] >= 120 for k in ("baseline", "candidate")), "short traffic trial")
    require(int(health["sample"]["property_of"](SERVICE, "MainPID")) == pid, "server restarted")
    print(json.dumps(result))


if __name__ == "__main__":
    main()
