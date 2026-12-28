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
        watch = selection["watch"] = dict(assignment="b" * 64, revision=1, run="support-41", generation=1,
                                           cancelOnFinding=True, maxPolls=120)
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

    def test_component_scoping(self):
        site = render(self.site, "trusted-http")
        stock = render(self.site, "inventory")
        objects = index({"items": site["items"] + stock["items"]})
        deployments = {name: v for (kind, name), v in objects.items() if kind == "Deployment"}
        self.assertEqual(set(deployments), {"actors-" + role for role in ("coordinator", "runner", "connector", "inventory")})
        for name, deployment in deployments.items():
            spec = deployment["spec"]
            pod = spec["template"]["spec"]
            self.assertEqual(spec["replicas"], 1)
            self.assertEqual(spec["strategy"], {"type": "Recreate"})
            self.assertFalse(pod["automountServiceAccountToken"])
            account = RUNNER if name == "actors-runner" else name
            self.assertEqual(pod["serviceAccountName"], account)
            self.assertEqual("actors-host-evidence" in json.dumps(pod), name in ("actors-runner", "actors-coordinator"))
            self.assertEqual("serviceAccountToken" in json.dumps(pod), name == "actors-runner")
            self.assertFalse(objects["ServiceAccount", account]["automountServiceAccountToken"])
            self.assertEqual([v["secret"]["secretName"] for v in pod["volumes"] if "secret" in v], [name + "-tls"])
            self.assertEqual(pod["containers"][0]["image"], self.site["image"])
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
        for name in ("actors-coordinator", "actors-runner"):
            settings = json.loads(objects["ConfigMap", name]["data"]["config.json"])
            self.assertEqual(settings["verifierKeys"], "/etc/actors/tls/verifier-jwks.json")
            self.assertEqual(settings["evidence"], "/etc/host-evidence/proofs.json")
        with self.assertRaises(ValueError):
            render(dict(self.site, managedPods=["owned"]), "trusted-http")

    def test_route_conflict_and_missing_enrollment(self):
        self.assertTrue(self.bridge["operatorRestartRequired"])
        self.assertFalse(self.bridge["requiredGateway"]["dispatchEnabled"])
        signer = self.bridge["signerConfig"]
        self.assertEqual(signer["placement"], self.site["placement"])
        self.assertNotEqual(signer["coordinator"]["identity"], signer["connector"]["identity"])
        self.assertFalse(render(self.site, "bridge")["operatorRestartRequired"])
        for patch in [{"existingBridge": None}, {"existingBridge": {"agentGatewayRoute": "different"}},
                      {"image": "example.test/tag:latest"}, {"writerGeneration": False}, {"unsafe": True}]:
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
