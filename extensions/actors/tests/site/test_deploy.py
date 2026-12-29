"""Exercise every generated profile without cluster access."""
import copy
import json
import sys
import unittest
from pathlib import Path

DEPLOY = Path(__file__).resolve().parents[2] / "deploy"
sys.path.insert(0, str(DEPLOY))
from render import JOBS, RUNNER, SYSTEM, render, unique


def index(data):
    items = data["items"]
    by_name = {(v["kind"], v["metadata"]["name"]): v for v in items}
    if len(items) != len(by_name):
        raise ValueError("duplicate object")
    return by_name


class Deployment(unittest.TestCase):
    def setUp(self):
        self.site = json.loads((DEPLOY / "site.example.json").read_text(), object_pairs_hook=unique)
        self.site["placement"].update(namespaceUid="n1", clusterUid="c1")
        self.bridge = render(self.site, "bridge")
        self.site["existingBridge"] = self.bridge["startupConfig"]

    def test_supervisor_is_a_separate_bounded_job_with_only_the_registered_client_key(self):
        with self.assertRaises(ValueError):
            render(self.site, "supervisor")
        selection = self.site["oversight"] = {
            "auditKey": "e" * 64, "owner": "user/mira", "permissions": ["report", "notify", "pause", "cancel"]}
        site = index(render(self.site, "trusted-http"))
        self.assertNotIn(("Job", "actors-supervise"), site)
        coordinator = json.loads(site["ConfigMap", "actors-coordinator"]["data"]["config.json"])
        self.assertEqual(coordinator["oversight"]["supervisors"][0]["revision"], "sha256:" + "a" * 64)
        self.assertEqual(coordinator["auditKey"], selection["auditKey"])
        with self.assertRaises(ValueError):
            render(self.site, "supervisor")
        watch = selection["watch"] = {"assignment": "b" * 64, "revision": 1, "run": "support-41", "generation": 1,
                                           "cancelOnFinding": True, "maxPolls": 120}
        data = render(self.site, "supervisor")
        objects = index(data)
        self.assertEqual({kind for kind, _ in objects}, {"NetworkPolicy", "ConfigMap", "ServiceAccount", "Job"})
        job = objects["Job", "actors-supervise"]["spec"]
        self.assertEqual(job["backoffLimit"], 0)
        pod = job["template"]["spec"]
        self.assertFalse(pod["automountServiceAccountToken"])
        self.assertEqual(pod["restartPolicy"], "Never")
        self.assertEqual([v["name"] for v in pod["volumes"]], ["config", "tls"])
        self.assertEqual(pod["volumes"][1]["secret"]["secretName"], "actors-supervise-tls")
        self.assertNotIn("serviceAccountToken", json.dumps(data))
        self.assertNotIn("auditKey", json.dumps(data))
        self.assertNotIn("hostPath", json.dumps(pod))
        self.assertNotIn("9443", json.dumps(data))
        self.assertEqual(pod["containers"][0]["ports"], [])
        self.assertEqual(pod["containers"][0]["securityContext"]["capabilities"]["drop"], ["ALL"])
        for key, value in (("generation", False), ("maxPolls", 0), ("run", "../other"),
                           ("coordinator", "https://other"), ("assignment", "")):
            altered = copy.deepcopy(self.site)
            altered["oversight"]["watch"][key] = value
            with self.assertRaises(ValueError):
                render(altered, "supervisor")
        selection["permissions"].remove("cancel")
        with self.assertRaises(ValueError):
            render(self.site, "supervisor")
        watch["cancelOnFinding"] = False
        render(self.site, "supervisor")

    def test_management_is_private_and_independent(self):
        data = render(self.site, "management")
        objects = index(data)
        self.assertEqual([name for kind, name in objects if kind == "Deployment"], ["actors-coordinator"])
        self.assertFalse(any("Role" in kind or kind == "Secret" for kind, _ in objects))
        self.assertNotIn("serviceAccountToken", json.dumps(data))
        self.assertNotIn("9443", json.dumps(data))
        self.assertNotIn("gateway", json.dumps(data))
        self.assertEqual(objects["NetworkPolicy", "actors-coordinator"]["spec"]["egress"], [])
        self.assertEqual(objects["Service", "actors"]["spec"]["type"], "ClusterIP")
        self.assertEqual(objects["PersistentVolumeClaim", "actors-coordinator"]["spec"]["accessModes"],
                         ["ReadWriteOnce"])

    def test_private_review_model_route_never_reaches_workers_or_gateway(self):
        cfg = self.site["review"] = {
            "requester": "user/ana", "owner": "user/mira", "image": self.site["placement"]["image"],
            "harness": "rig@1", "tools": ["read_file", "propose_patch", "request_test"],
            "snapshot": {"files": {"src/lib.rs": "source text", "Cargo.toml": "manifest"}, "editable": "src/lib.rs"},
            "modelAddress": "10.42.0.1:19447"}
        rendered = index(render(self.site, "trusted-http"))
        config = json.loads(rendered["ConfigMap", "actors-coordinator"]["data"]["config.json"])
        self.assertEqual(config["execution"]["review"]["model"]["url"], "https://10.42.0.1:19447")
        policy = rendered["NetworkPolicy", "actors-coordinator"]["spec"]["egress"][-1]
        self.assertEqual(policy, {"ports": [{"port": 19447, "protocol": "TCP"}],
                                  "to": [{"ipBlock": {"cidr": "10.42.0.1/32"}}]})
        for (_, name), obj in rendered.items():
            if name != "actors-coordinator":
                self.assertNotIn("19447", json.dumps(obj))
                self.assertNotIn("source text", json.dumps(obj))
        self.assertNotIn("source text", json.dumps(render(self.site, "management")))
        for key, value in [("tools", ["shell"]), ("tools", ["request_test"]), ("harness", "goose@1"),
                           ("image", self.site["image"]), ("modelAddress", "8.8.8.8:9444"),
                           ("modelAddress", "10.42.0.1:6443"), ("modelAddress", "https://private:8443"),
                           ("snapshot", dict(cfg["snapshot"], files={"../lib": "data", "src/lib.rs": "text"}))]:
            changed = dict(self.site, review=dict(cfg, **{key: value}))
            with self.assertRaises(ValueError):
                render(changed, "trusted-http")

    def test_skill_enrollment_is_explicit_and_coordinator_only(self):
        review = self.site["review"] = {
            "requester": "user/ana", "owner": "user/mira", "image": self.site["placement"]["image"],
            "harness": "goose-managed@1", "tools": ["load_skill"],
            "snapshot": {"files": {"src/lib.rs": "text", "Cargo.toml": "manifest"}, "editable": "src/lib.rs"},
            "modelAddress": "10.42.0.1:19447"}
        for invalid in [{}, {"../skill": "text"}, {"a": " "}, {"a": "x"*2047}, {"local": {"path": "/tmp"}},
                        {f"skill-{i}": "text" for i in range(9)}]:
            review["snapshot"]["skills"] = invalid
            with self.assertRaises(ValueError):
                render(self.site, "trusted-http")
        review["snapshot"]["skills"] = {"stock-check": "Check the approved stock."}
        rendered = index(render(self.site, "trusted-http"))
        for key, resource in rendered.items():
            self.assertEqual("Check the approved stock." in json.dumps(resource), key == ("ConfigMap", "actors-coordinator"))
        review["tools"] = []
        with self.assertRaises(ValueError):
            render(self.site, "trusted-http")

    def test_stock_review_binds_the_base_and_exact_two_files(self):
        stock = json.loads((DEPLOY.parent / "src/pilot/repository/stock.json").read_text())
        repo = {"id": "example/stock", "base": "fcf76b04b589ef68a1c7da90818fbea99933a599",
                    "snapshotDigest": "sha256:9cf119f62ff023485affa951a37e6f40e31329a7c28d48f54f7da91b775fae79"}
        files = {"src/lib.rs": stock["source"], "Cargo.toml": stock["manifest"]}
        self.site["review"] = {
            "requester": "user/ana", "owner": "user/mira", "image": self.site["placement"]["image"],
            "harness": "pi@1", "tools": ["read_file"], "repository": repo, "modelAddress": "10.42.0.1:19447",
            "snapshot": {"files": files, "editable": "src/lib.rs"}}
        rendered = index(render(self.site, "trusted-http"))
        config = json.loads(rendered["ConfigMap", "actors-coordinator"]["data"]["config.json"])
        self.assertEqual(config["execution"]["review"]["repository"], repo)
        files["private.txt"] = "hidden"
        with self.assertRaises(ValueError):
            render(self.site, "trusted-http")
        del files["private.txt"]
        files["docs/reference.txt"] = "read-only documentation"
        rendered = index(render(self.site, "trusted-http"))
        config = json.loads(rendered["ConfigMap", "actors-coordinator"]["data"]["config.json"])
        self.assertEqual(config["execution"]["review"]["snapshot"]["files"], files)
        pinned = repo["base"]
        repo["base"] = "f" * 40
        with self.assertRaises(ValueError):
            render(self.site, "trusted-http")
        repo["base"] = pinned
        files["Cargo.toml"] += "\n"
        with self.assertRaises(ValueError):
            render(self.site, "trusted-http")

    def test_component_scoping(self):
        site = render(self.site, "trusted-http")
        stock = render(self.site, "inventory")
        objects = index({"items": site["items"] + stock["items"]})
        deployments = {name: v for (kind, name), v in objects.items() if kind == "Deployment"}
        self.assertEqual(set(deployments), {"actors-coordinator", "actors-agentgateway", "actors-inventory"})
        for name, deployment in deployments.items():
            spec = deployment["spec"]
            pod = spec["template"]["spec"]
            self.assertEqual(spec["replicas"], 1)
            self.assertEqual(spec["strategy"], {"type": "Recreate"})
            self.assertFalse(pod["automountServiceAccountToken"])
            coordinator = name == "actors-coordinator"
            gateway = name == "actors-agentgateway"
            account = RUNNER if coordinator else name
            self.assertEqual(pod["serviceAccountName"], account)
            self.assertEqual("actors-host-evidence" in json.dumps(pod), coordinator)
            self.assertEqual("serviceAccountToken" in json.dumps(pod), coordinator)
            self.assertEqual("persistentVolumeClaim" in json.dumps(pod), not gateway)
            self.assertFalse(any(pod.get(k) for k in ("hostNetwork", "hostIPC", "hostPID")))
            self.assertNotIn("hostPath", json.dumps(pod))
            self.assertTrue(pod["securityContext"]["runAsNonRoot"])
            app, = pod["containers"]
            self.assertEqual(app["securityContext"], {
                "readOnlyRootFilesystem": True, "allowPrivilegeEscalation": False, "capabilities": {"drop": ["ALL"]}})
            self.assertEqual(app["readinessProbe"]["tcpSocket"]["port"], 9443 if gateway else 8443)
            if coordinator:
                token, = [v["projected"]["sources"][0]["serviceAccountToken"] for v in pod["volumes"] if "projected" in v]
                self.assertEqual(token, {"path": "token", "expirationSeconds": 600,
                                         "audience": "https://kubernetes.default.svc.cluster.local"})
                self.assertEqual([p["containerPort"] for p in app["ports"]], [8443, 9443, 19444])
            if gateway:
                self.assertEqual(app["args"], ["-f", "/etc/actors/config.json"])
                self.assertTrue(all(m["readOnly"] for m in app["volumeMounts"]))
            self.assertFalse(objects["ServiceAccount", account]["automountServiceAccountToken"])
            self.assertEqual([v["secret"]["secretName"] for v in pod["volumes"] if "secret" in v], [name + "-tls"])
            self.assertEqual(app["image"], self.site["gatewayImage" if gateway else "image"])
        self.assertNotIn("Deployment", json.dumps(render(self.site, "bootstrap")))
        self.assertEqual(objects["Service", "actors"]["spec"]["ports"][0]["port"], 8443)
        self.assertEqual(objects["Service", "actors-internal"]["spec"]["ports"][0]["port"], 9443)
        self.assertEqual(objects["Role", RUNNER]["metadata"]["namespace"], JOBS)
        grants = {r["resources"][0]: set(r["verbs"]) for r in objects["Role", RUNNER]["rules"]}
        self.assertEqual(grants, {"jobs": {"create", "get", "patch", "delete", "list", "watch"},
                                  "serviceaccounts": {"create", "get", "delete"}})
        self.assertEqual(objects["ClusterRole", "actors-enrolled-namespaces"]["rules"],
                         [{"apiGroups": [""], "resources": ["namespaces"], "verbs": ["get"],
                           "resourceNames": ["kube-system", JOBS]}])
        for (kind, _), v in objects.items():
            if kind.endswith("Binding"):
                self.assertEqual(v["subjects"], [{"kind": "ServiceAccount", "name": RUNNER, "namespace": SYSTEM}])
            if kind == "Service":
                self.assertEqual(v["spec"]["type"], "ClusterIP")

    def test_mediated_access_does_not_grant_direct_pod_or_helm_storage_access(self):
        items = render(self.site, "trusted-http")["items"]
        objects = index({"items": items})
        self.assertEqual(RUNNER, "litek8s-actors-runner")
        for item in items:
            for rule in item.get("rules", []):
                self.assertTrue(set(rule["resources"]) <= {"jobs", "serviceaccounts", "namespaces"})
                self.assertNotIn("*", rule["verbs"])
        settings = json.loads(objects["ConfigMap", "actors-coordinator"]["data"]["config.json"])
        self.assertEqual(settings["verifierKeys"], "/etc/actors/tls/verifier-jwks.json")
        self.assertEqual(settings["evidence"], "/etc/host-evidence/proofs.json")
        execution = settings["execution"]
        self.assertEqual(execution["tlsConfig"], "/etc/actors/tls/bridge.json")
        self.assertNotIn("gatewayKeys", settings)
        self.assertNotIn("signingKey", execution)
        self.assertNotIn("keyId", execution)
        self.assertEqual(execution["inventory"]["url"], execution["reconciliation"]["url"])
        self.assertNotEqual(execution["inventory"]["identity"], execution["reconciliation"]["identity"])
        self.assertFalse(execution["executionMcp"])
        with self.assertRaises(ValueError):
            render(dict(self.site, managedPods=["owned"]), "trusted-http")

    def test_tls_route_and_pod_network_boundary(self):
        for mcp in (False, True):
            objects = index(render(dict(self.site, executionMcp=mcp), "trusted-http"))
            backend = "actors-gateway.actors-system.svc:19444"
            for service, port, role in (("agentgateway", 9443, "agentgateway"), ("actors-gateway", 19444, "coordinator")):
                spec = objects["Service", service]["spec"]
                self.assertEqual(spec["selector"], {"actors.litek8s.dev/role": role})
                self.assertEqual(spec["ports"], [{"name": "https", "port": port, "targetPort": port}])
            coordinator = json.loads(objects["ConfigMap", "actors-coordinator"]["data"]["config.json"])
            self.assertEqual(coordinator["execution"]["executionMcp"], mcp)
            self.assertNotIn("gatewayKeys", coordinator)
            self.assertNotIn("signingKey", coordinator["execution"])
            self.assertEqual("continuationKey" in coordinator["execution"], mcp)
            self.assertEqual("continuationKeyId" in coordinator["execution"], mcp)
            if mcp:
                self.assertEqual(coordinator["execution"]["continuationKey"], "/etc/actors/tls/mcp-continuation.pem")
            config = json.loads(objects["ConfigMap", "actors-agentgateway"]["data"]["config.json"])
            self.assertNotIn("gateway-key.pem", json.dumps(config))
            self.assertNotIn("inventory-client.pem", json.dumps(config))
            listener = config["gateways"]["actors"]
            self.assertEqual((listener["protocol"], listener["bindAddress"], listener["port"]), ("HTTPS", "0.0.0.0", 9443))
            self.assertEqual(listener["tls"]["cert"], "/etc/actors/tls/listener.pem")
            self.assertEqual(len(config["routes"]), 2 if mcp else 1)
            for route in config["routes"]:
                target, = route["backends"]
                self.assertEqual(target["host"], backend)
                self.assertEqual(target["policies"]["backendTLS"]["hostname"], backend.split(":")[0])
                policy = route["policies"]
                self.assertEqual(policy["transformations"]["request"]["set"][":authority"], json.dumps(backend))
                self.assertEqual(policy["jwtAuth"]["mode"], "strict")
                self.assertEqual(policy["jwtAuth"]["audiences"], ["litek8s.dev/agentgateway"])
                self.assertTrue(policy["jwtAuth"]["preserveToken"])
                self.assertEqual(policy["buffer"]["request"], {"maxBytes": 65536, "failureMode": "failClosed"})
        gateway_net = objects["NetworkPolicy", "actors-agentgateway"]["spec"]
        self.assertEqual(gateway_net["ingress"], [{"from": [{"ipBlock": {"cidr": "10.42.0.1/32"}}],
                                                  "ports": [{"port": 9443, "protocol": "TCP"}]}])
        self.assertEqual({p["port"] for r in gateway_net["egress"] for p in r["ports"]}, {53, 19444})
        net = objects["NetworkPolicy", "actors-coordinator"]["spec"]
        self.assertEqual({p["port"] for r in net["egress"] for p in r["ports"]}, {53, 443, 6443, 8443})
        caller, = [i["from"] for i in net["ingress"] if i["ports"][0]["port"] == 19444]
        self.assertEqual(caller[0]["podSelector"]["matchExpressions"][0]["values"], ["agentgateway"])
        inventory = index(render(self.site, "inventory"))["NetworkPolicy", "actors-inventory"]["spec"]
        peer, = inventory["ingress"][0]["from"]
        self.assertEqual(peer["podSelector"]["matchExpressions"][0]["values"], ["coordinator"])
        self.assertEqual(inventory["egress"], [])

    def test_route_conflict_and_missing_enrollment(self):
        self.assertTrue(self.bridge["operatorRestartRequired"])
        self.assertFalse(self.bridge["requiredGateway"]["dispatchEnabled"])
        self.assertNotIn("signerConfig", self.bridge)
        self.assertEqual(self.bridge["startupConfig"]["agentGatewayService"], "agentgateway.actors-system.svc:9443")
        self.assertEqual(self.bridge["requiredGateway"]["backend"], "https://actors-gateway.actors-system.svc:19444")
        self.assertFalse(render(self.site, "bridge")["operatorRestartRequired"])
        for patch in [{"existingBridge": None}, {"existingBridge": {"agentGatewayRoute": "different"}},
                      {"existingBridge": dict(self.site["existingBridge"], agentGatewayService="attacker.other.svc:9443")},
                      {"image": "example.test/tag:latest"}, {"gatewayImage": "example.test/tag:latest"},
                      {"executionMcp": 1}, {"writerGeneration": False}, {"unsafe": True}]:
            with self.assertRaises(ValueError):
                render(dict(self.site, **patch), "trusted-http")
        for patch in [{"namespace": SYSTEM}, {"namespaceUid": ""}, {"image": "test:tag"}, {"account": "root"}]:
            site = copy.deepcopy(self.site)
            site["placement"].update(patch)
            with self.assertRaises(ValueError):
                render(site, "trusted-http")
        with self.assertRaises(ValueError):
            json.loads('{"tenant":"a","tenant":"b"}', object_pairs_hook=unique)


if __name__ == "__main__":
    unittest.main()
