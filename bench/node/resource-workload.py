"""Run the pinned resident Pod workload through the bundled API."""

from concurrent.futures import ThreadPoolExecutor
import json
import sys
import time
import urllib.request

from probe import kube

IMAGE = "docker.io/library/busybox@sha256:bd44eb136a95dcc8dc58995e43abc40a413f2e8e3d4a2aae6bccbe94686acb05"
URL = "https://127.0.0.1:6443"
PODS = "/api/v1/namespaces/default/pods"
DEPLOYMENTS = "/apis/apps/v1/namespaces/default/deployments"
RAFT = "/apis/server.litek8s.dev/v1/"


def request(path, method="GET", body=None):
    return kube(URL, method, path, body)


def obj(kind, name, spec, labels=None, version="v1"):
    return {"apiVersion": version, "kind": kind,
            "metadata": {"name": name, "labels": labels or {}}, "spec": spec}


def pod_spec(policy):
    return {
        "terminationGracePeriodSeconds": 1,
        "containers": [{
            "name": "web", "image": IMAGE, "imagePullPolicy": policy,
            "command": ["sh", "-ec", "mkdir -p /www; echo ready >/www/index.html; exec httpd -f -vv -p 8080 -h /www"],
            "ports": [{"containerPort": 8080}],
            "resources": {"requests": {"cpu": "20m", "memory": "8Mi"}},
            "readinessProbe": {"tcpSocket": {"port": 8080}, "periodSeconds": 2},
        }],
    }


def ready(item):
    return any(c["type"] == "Ready" and c["status"] == "True"
               for c in item.get("status", {}).get("conditions", []))


def wait_for(predicate, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(.25)
    raise RuntimeError(f"timed out after {seconds}s waiting for {predicate.__name__}")


def snapshot(nodes):
    node_list = request("/api/v1/nodes")["items"]
    pods = request(PODS)["items"]
    resident = [pod for pod in pods if pod["metadata"].get("labels", {}).get("app") == "resident"]
    placement = {pod["metadata"]["name"]: pod["spec"]["nodeName"] for pod in resident if ready(pod)}
    if {node["metadata"]["name"] for node in node_list if ready(node)} != set(nodes):
        raise RuntimeError("unexpected Ready node set")
    if placement != {f"resident-{node}": node for node in nodes}:
        raise RuntimeError(f"unexpected Ready resident Pod placement {placement}")
    for pod in resident:
        statuses = pod["status"]["containerStatuses"]
        if len(statuses) != 1 or not statuses[0]["imageID"].endswith(IMAGE.split("@")[1]):
            raise RuntimeError(f'resident image mismatch on {pod["spec"]["nodeName"]}')
    raft_status = request(RAFT + "servers") if len(nodes) > 1 else {}
    raft = raft_status.get("servers", [])
    if raft and (sum(server["leader"] for server in raft) != 1 or
                 {server["name"] for server in raft if server["voter"]} != set(nodes[:3])):
        raise RuntimeError(f"unexpected Raft membership {raft}")
    return {"utc_ns": time.time_ns(), "nodes": node_list, "pods": pods,
            "placements": placement, "raft": raft, "raft_term": raft_status.get("term"),
            "events": request("/api/v1/events")["items"]}


def prepare(nodes, policy):
    def nodes_ready():
        return {n["metadata"]["name"] for n in request("/api/v1/nodes")["items"] if ready(n)} == set(nodes)

    wait_for(nodes_ready, 90)
    for node in nodes:
        request(PODS, "POST", obj("Pod", f"resident-{node}",
                                 {**pod_spec(policy), "nodeName": node}, {"app": "resident"}))

    def pods_ready():
        pods = request(PODS)["items"]
        return len(pods) == len(nodes) and all(ready(pod) for pod in pods)

    wait_for(pods_ready, 90)
    return snapshot(nodes)


def exercise(nodes, starts, seconds):
    pods = request(PODS + "?labelSelector=app%3Dresident")["items"]
    addresses = [pod["status"]["podIP"] for pod in pods]
    replicas = len(nodes)
    labels = {"app": "load"}
    name = "load"
    expires = starts + seconds * 1_000_000_000
    # Keep the client outside the measured service cgroup. Send fixed-rate Pod
    # requests and record any throughput or readiness shortfall.
    def traffic(address):
        count = 0
        for tick in range(seconds * 5):
            target = starts + tick * 200_000_000
            time.sleep(max(0, (target - time.time_ns()) / 1e9))
            with urllib.request.urlopen(f"http://{address}:8080/", timeout=2) as response:
                if response.read() != b"ready\n":
                    raise RuntimeError(f"bad response from {address}")
            count += 1
        return count

    time.sleep(max(0, (starts - time.time_ns()) / 1e9))
    with ThreadPoolExecutor(max_workers=len(addresses)) as pool:
        hits = {address: pool.submit(traffic, address) for address in addresses}
        request(DEPLOYMENTS, "POST", obj("Deployment", name, {
            "replicas": replicas, "selector": {"matchLabels": labels},
            "template": {"metadata": {"labels": labels}, "spec": pod_spec("Never")},
        }, version="apps/v1"))

        def deployment_ready():
            state = request(f"{DEPLOYMENTS}/{name}").get("status", {})
            return state.get("readyReplicas") == replicas

        wait_for(deployment_ready, seconds - 3)
        ready_at = time.time_ns()
        results = {address: job.result() for address, job in hits.items()}
    if ready_at >= expires:
        raise RuntimeError("Deployment became ready after the sampled workload")
    return {"utc_ns": starts, "ready_utc_ns": ready_at,
            "deployment_replicas": replicas, "http_requests": results}


def hpa():
    labels = {"app": "hpa-test"}
    request(DEPLOYMENTS, "POST", obj("Deployment", "hpa-test", {
        "replicas": 1, "selector": {"matchLabels": labels},
        "template": {"metadata": {"labels": labels}, "spec": pod_spec("Never")},
    }, version="apps/v1"))
    path = "/apis/autoscaling/v2/namespaces/default/horizontalpodautoscalers"
    request(path, "POST", obj("HorizontalPodAutoscaler", "hpa-test", {
        "scaleTargetRef": {"apiVersion": "apps/v1", "kind": "Deployment", "name": "hpa-test"},
        "minReplicas": 1, "maxReplicas": 2,
        "metrics": [{"type": "Resource", "resource": {"name": "memory",
                     "target": {"type": "AverageValue", "averageValue": "256Ki"}}}],
    }, version="autoscaling/v2"))

    def scaled():
        status = request(path + "/hpa-test")["status"]
        replicas = request(DEPLOYMENTS + "/hpa-test")["status"].get("readyReplicas")
        return status if status.get("lastScaleTime") and replicas == 2 else None

    return {"status": wait_for(scaled, 125), "ready_replicas": 2}


def cleanup():
    request(DEPLOYMENTS + "/load", "DELETE")
    for pod in request(PODS + "?labelSelector=app%3Dresident")["items"]:
        request(f'{PODS}/{pod["metadata"]["name"]}', "DELETE")
    wait_for(lambda: not request(PODS)["items"], 45)
    return {"pod_cleanup": True}


if __name__ == "__main__":
    action, names, *args = sys.argv[1:]
    nodes = names.split(",")
    if action == "prepare":
        result = prepare(nodes, *args)
    elif action == "exercise":
        result = exercise(nodes, *map(int, args))
    elif action == "snapshot":
        result = snapshot(nodes)
    elif action == "hpa":
        result = hpa()
    elif action == "cleanup":
        result = cleanup()
    else:
        raise ValueError(action)
    print(json.dumps(result))
