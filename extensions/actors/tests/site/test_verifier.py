"""Offline verification of operator scoping and host evidence refusal."""
import copy
import json
from pathlib import Path
import sys
import tempfile
import unittest

DEPLOY = Path(__file__).resolve().parents[2] / "deploy"
sys.path.insert(0, str(DEPLOY))
from render import render
from verify_site import settings, MEDIATOR, INSPECTOR, JOBS, RUNNER, FULL
from verify_host import check_table, expected, runtime


class Verifier(unittest.TestCase):
    def setUp(self):
        self.site = json.loads((DEPLOY / "site.example.json").read_bytes())
        self.site["placement"].update(clusterUid="cluster", namespaceUid="jobs")
        self.site["existingBridge"] = render(self.site, "bridge")["startupConfig"]
        self.operator = json.loads((DEPLOY / "verifier.example.json").read_bytes())
        self.operator["nodeUid"] = "node"
        self.operator["host"]["serverSha256"] = "b" * 64
        self.selected = {"clusterUid": "cluster", "namespaceUid": "space", "namespace": "shop",
                         "name": "one", "uid": "one-uid", "access": "readOnly"}

    def plans(self):
        return settings(self.site, self.operator, b"certificate")

    def test_webhook_only_intercepts_runner_and_cannot_mutate(self):
        data = self.plans()
        hook, = data["webhook.json"]["webhooks"]
        self.assertEqual(hook["clientConfig"]["url"], "https://127.0.0.1:19443/validate")
        self.assertEqual(hook["failurePolicy"], "Fail")
        self.assertEqual(hook["matchConditions"], [{"name": "runner", "expression":
                         "request.userInfo.username == 'system:serviceaccount:actors-system:" + RUNNER +
                         "' && request.namespace == 'actors-jobs'"}])
        self.assertEqual([r["resources"] for r in hook["rules"]], [["jobs"], ["serviceaccounts"]])
        for obj in data["operator.json"]["items"]:
            if obj["kind"].endswith("Binding"):
                peer, = obj["subjects"]
                self.assertEqual(peer["kind"], "User")
                self.assertIn(peer["name"], (MEDIATOR, INSPECTOR))
            for rule in obj.get("rules", []):
                self.assertNotIn("*", rule["verbs"])
                self.assertNotIn("impersonate", rule["verbs"])
                self.assertNotIn("secrets", rule["resources"])
                if rule["resources"] == ["pods"]:
                    self.assertEqual(obj["metadata"]["namespace"], JOBS)
                if rule["resources"] == ["configmaps"]:
                    self.assertEqual(rule["resourceNames"], ["actors-host-evidence"])
                if rule["resources"] == ["nodes"]:
                    self.assertEqual(rule["resourceNames"], [self.site["placement"]["node"]])
        self.assertNotIn("PRIVATE KEY", json.dumps(data))

    def test_external_names_are_exact_and_empty_rules_never_mean_every_pod(self):
        self.operator["imports"] = [self.selected]
        for access, verbs in (("readOnly", FULL[:3]), ("fullControl", FULL), ("none", [])):
            self.selected["access"] = access
            plan = self.plans()
            role, = [r for r in plan["operator.json"]["items"]
                     if r["kind"] == "Role" and r["metadata"] == {"name": MEDIATOR, "namespace": "shop"}]
            if verbs:
                self.assertEqual(role["rules"], [{"apiGroups": [""], "resources": ["pods"], "verbs": verbs,
                                                  "resourceNames": ["one"]}])
            else:
                self.assertEqual(role["rules"], [])
            self.assertEqual(plan["verifier.json"]["approvedImports"][0]["uid"], "one-uid")
        self.operator["imports"].append(dict(self.selected, uid="replacement"))
        with self.assertRaises(ValueError):
            self.plans()
        for field, value in [("clusterUid", "foreign"), ("access", "All"), ("namespace", "actors-system"),
                             ("uid", ""), ("name", "../pods"), ("namespace", JOBS)]:
            self.operator["imports"] = [dict(self.selected, **{field: value})]
            with self.assertRaises(ValueError):
                self.plans()

    def test_missing_pins_bad_paths_or_conflicting_gateway_block_render(self):
        for field, bad in [("serverPidFile", "relative"), ("serverSha256", "b" * 63), ("nft", "/usr/../bad")]:
            conf = copy.deepcopy(self.operator)
            conf["host"][field] = bad
            with self.assertRaises(ValueError):
                settings(self.site, conf, b"ca")
        self.operator["kubernetes"] = "https://10.42.0.1:6443"
        with self.assertRaises(ValueError):
            self.plans()

    def test_foreign_sandbox_alternate_routes_and_dns_bypass_are_refused(self):
        name, policies = expected("abc123" * 8, "10.42.0.30", "10.42.0.1:9443")
        for family, policy in policies.items():
            records = []
            for chain, (kind, hook, priority, mode, device, rules) in policy.items():
                base = {"family": family, "table": name}
                records.append({"chain": dict(base, name=chain, type=kind, hook=hook, prio=priority,
                                              policy=mode, dev=device)})
                records.extend({"rule": dict(base, chain=chain, expr=expr)} for expr in rules)
            check_table(records, name, family, policy)
            if family == "netdev":
                implicit = copy.deepcopy(records)
                implicit[1]["rule"]["expr"].pop(0)
                check_table(implicit, name, family, policy)
                for index in (0, 1):
                    wrong = copy.deepcopy(implicit)
                    wrong[1]["rule"]["expr"][index]["match"]["right"] = "10.42.0.200"
                    with self.assertRaises(ValueError):
                        check_table(wrong, name, family, policy)
                wrong = copy.deepcopy(records)
                wrong[1]["rule"]["expr"][0]["match"]["right"] = "ip"
                with self.assertRaises(ValueError):
                    check_table(wrong, name, family, policy)
            broken = copy.deepcopy(records)
            broken[-1]["rule"]["expr"] = [{"accept": None}]
            for bad in (broken, records[:-1], records + [records[-1]]):
                with self.assertRaises(ValueError):
                    check_table(bad, name, family, policy)
            with self.assertRaises(ValueError):
                check_table(records, "other", family, policy)

    def test_disappearing_api_pod_is_not_workspace_destruction(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            config = {"runtimeRoot": d, "podsDirectory": str(root / "pods")}
            for folder in ("pods", "sandboxes", "containers", "volumes"):
                (root / folder).mkdir()
            uid = "3feed504-xxx"
            for path in (root / "pods" / uid, root / "volumes/litek8s-ed-3feed504-workspace"):
                path.mkdir()
                with self.assertRaises(ValueError):
                    runtime(config, {}, "destroyed", uid, {})
                path.rmdir()
            runtime(config, {}, "destroyed", uid, {})
            (root / "sandboxes/unverified").mkdir()
            with self.assertRaises(OSError):
                runtime(config, {}, "destroyed", uid, {})


if __name__ == "__main__":
    unittest.main()
