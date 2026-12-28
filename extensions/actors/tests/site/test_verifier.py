"""Offline verification of operator scoping and host evidence refusal."""
import copy
import json
from pathlib import Path
import sys
import tempfile
import unittest
import struct
from unittest.mock import patch

DEPLOY = Path(__file__).resolve().parents[2] / "deploy"
sys.path.insert(0, str(DEPLOY))
from render import render
from verify_site import settings, MEDIATOR, INSPECTOR, JOBS, RUNNER, FULL
from verify_host import arp_guard, check_table, expected, runtime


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
                implicit[1]["rule"]["handle"] = 9
                with patch("verify_host.kernel_arp") as check:
                    check_table(implicit, name, family, policy)
                    check.assert_called_once_with(name, "from_pod", 9)
                with patch("verify_host.kernel_arp", side_effect=ValueError), self.assertRaises(ValueError):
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

    def test_arp_requires_kernel_ethertype_comparison(self):
        def be(i):
            return struct.pack("!I", i)

        def attrs(*args):
            return b"".join(struct.pack("=HH", 4 + len(v), i + 1) + v + bytes(-len(v) % 4)
                            for i, v in enumerate(args))

        load = {1: b"payload\0", 2: attrs(be(1), be(0), be(12), be(2))}
        compare = {1: b"cmp\0", 2: attrs(be(1), be(0), attrs(b"\x08\x06"))}
        arp_guard([load, compare])
        # Actual Fedora 45 / nft 1.1.6 NETLINK_NETFILTER attributes.
        prefix = [{1: b"meta\0", 2: bytes.fromhex("08000200000000080800010000000001")},
                  {1: b"cmp\0", 2: bytes.fromhex("080001000000000108000200000000000c0003000600010001000000")}]
        if sys.byteorder == "little":
            arp_guard(prefix + [
                {1: b"payload\0", 2: bytes.fromhex("08000100000000010800020000000000080003000000000c0800040000000002")},
                {1: b"cmp\0", 2: bytes.fromhex("080001000000000108000200000000000c0003000600010008060000")}])
        native = [{1: b"meta\0", 2: attrs(be(1), be(8))},
                  {1: b"cmp\0", 2: attrs(be(1), be(0), attrs(struct.pack("=H", 1)))}]
        arp_guard(native + [load, compare])
        with self.assertRaises(ValueError):
            arp_guard(native)
        with self.assertRaises(ValueError):
            arp_guard(native + [{1: b"payload\0", 2: attrs(be(1), be(1), be(14), be(4))}, compare])
        arp_guard([{1: b"meta\0", 2: attrs(be(1), be(1))}, compare])
        for bad in [attrs(be(1), be(1), be(12), be(2)), attrs(be(2), be(0), be(12), be(2)),
                    attrs(be(1), be(0), be(10), be(2))]:
            with self.assertRaises(ValueError):
                arp_guard([{1: b"payload\0", 2: bad}, compare])
        for bad in [attrs(be(1), be(0), attrs(b"\x08\x00")), attrs(be(1), be(1), attrs(b"\x08\x06"))]:
            with self.assertRaises(ValueError):
                arp_guard([load, {1: b"cmp\0", 2: bad}])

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
