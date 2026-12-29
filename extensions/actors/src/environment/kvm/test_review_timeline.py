"""Exercise the connector and ephemeral test signers. No real guest or publication."""
import copy
import json
import unittest
from types import SimpleNamespace

import repository
import review_timeline
import stage
import test_repository


class TimelineTests(unittest.TestCase):
    def setUp(self):
        case = self.fixture = test_repository.RepositoryTests()
        self.addCleanup(case.doCleanups)
        case.setUp()
        self.args = SimpleNamespace(
            actors=case.actors, git=case.git, git_sha256=case.manifest["git"],
            review=case.work / "review.json", site=case.work / "site.json",
            paired=None, approved=None, source_key=None, supervisor_key=None, openssl=case.openssl,
        )
        self.review = test_repository.review_export()
        intent = self.review["intent"]
        intent["run"]["placement"] = {"image": "fixture@sha256:" + "a" * 64}
        intent.update({
            "authority": {"mode": "review", "owners": {"agent/ana": "user/test"},
                          "grantRevision": 1, "independent": True,
                          "parents": {"agent/ana": [{"id": "user/private", "role": "restrictive"}]}},
            "actor": "agent/ana", "owner": "user/test", "requester": "user/private",
            "input": "sensitive-prompt", "profile": "review", "harness": "rig@1",
            "reviewQuorum": 1, "maximumMicros": 0, "maximumTurns": 8,
        })
        self.review.update({
            "reviewers": ["user/hidden"], "independentVotes": 1,
            "digest": stage.sha(stage.canonical(intent)),
            "usage": [{"inputTokens": 7, "outputTokens": 3, "totalTokens": 10, "chargedMicros": 0,
                       "providerRequest": "sensitive-request", "requestDigest": "1" * 64, "responseDigest": "2" * 64}],
        })
        proof = {"signature": "ES256 verified", "poduid": "pod", "sha256": "b" * 64}
        self.site = {
            "run": "development", "profile": "rig@1", "usage": self.review["usage"],
            "images": {"worker": intent["run"]["placement"]["image"]}, "podUid": "pod", "jobUid": "job",
            "observed": [["ready", None, 0], ["cleaned", "succeeded", 1]],
            "test": self.review["artifacts"]["testRequest"],
            "signed": [{**proof, "check": "running", "dnsRestricted": True, "workerGuard": True},
                       {**proof, "check": "management", "cleanupAuthorized": True, "checkedDenials": True,
                        "jobOutcome": "succeeded"},
                       {**proof, "check": "destroyed", "stopped": True, "workspaceRemoved": True}],
        }
        self.persist()

    def persist(self):
        self.args.review.write_bytes(stage.canonical(self.review))
        self.args.review_sha256 = stage.digest(self.args.review)
        self.site["exportSha256"] = self.args.review_sha256
        self.args.site.write_bytes(stage.canonical(self.site))
        self.args.site_sha256 = stage.digest(self.args.site)

    def test_partial_is_redacted_and_does_not_infer_missing_values(self):
        report = review_timeline.timeline(self.args)
        self.assertEqual(report["coverage"], "D1-D2-only")
        self.assertFalse(report["publicationAuthorized"])
        for private in ("sensitive", "user/hidden", "user/private", "pub const STOCK", "= 3;", "Ready"):
            self.assertNotIn(private, json.dumps(report))
        events = report["timeline"]
        self.assertEqual(events[0]["reviewerRefs"], [review_timeline.principal("user/hidden")])
        self.assertIsNone(events[1]["cpuMillis"])
        self.assertIsNone(events[1]["toolChargesMicros"])
        self.assertEqual(events[2]["totalTokens"], 10)
        del self.review["reviewers"]
        self.persist()
        self.assertIsNone(review_timeline.timeline(self.args)["timeline"][0]["reviewerRefs"])

    def test_changed_bytes_missing_cleanup_and_inflated_usage_fail_closed(self):
        self.args.review.write_bytes(self.args.review.read_bytes() + b"\n")
        with self.assertRaises(ValueError):
            review_timeline.timeline(self.args)
        self.persist()
        self.args.site.write_bytes(self.args.site.read_bytes() + b"\n")
        with self.assertRaises(ValueError):
            review_timeline.timeline(self.args)
        original = copy.deepcopy(self.site)
        for change in ({"podUid": "other"}, {"profile": "pi@1"}, {"usage": []},
                       {"signed": original["signed"][:-1]}, {"test": {}}):
            self.site = {**original, **change}
            self.persist()
            with self.assertRaises(ValueError):
                review_timeline.timeline(self.args)
        self.site = original
        self.review["usage"][0]["totalTokens"] += 1
        self.site["usage"] = self.review["usage"]
        self.persist()
        with self.assertRaisesRegex(ValueError, "accounting"):
            review_timeline.timeline(self.args)

    def test_site_preview_repository_and_measured_pod_must_match(self):
        repository_pin = self.fixture.snapshot()["repository"]
        intent = self.review["intent"]
        staged = test_repository.review_export(repository=repository_pin, reference="private reference")
        self.review["artifacts"] = staged["artifacts"]
        self.site["test"] = staged["artifacts"]["testRequest"]
        intent.update(staged["intent"])
        intent["run"]["placement"] = {"image": self.site["images"]["worker"]}
        intent["omitted"] = []
        self.review["digest"] = stage.sha(stage.canonical(intent))
        self.site.update({
            "repository": repository_pin, "omitted": [], "previewDigest": self.review["digest"],
            "workerObservation": {"cgroup": "/litek8s/podpod", "empty": True, "cpuUsec": 44901,
                                  "pollMillis": 25, "peakBytes": 123456, "tx": 6543},
            "independentVotes": 1, "workerResources": {"scope": "worker-pod-cgroup-v2-eth0-tx-sampled",
                "cpuMillis": 45, "peakMemoryBytes": 123456, "outboundBytes": 6543},
        })
        self.persist()
        events = review_timeline.timeline(self.args)["timeline"]
        self.assertEqual(events[0]["approvedBase"], repository_pin["base"])
        self.assertEqual(events[1]["peakMemoryBytes"], 123456)
        self.site["workerResources"]["cpuMillis"] = False
        self.persist()
        with self.assertRaises(ValueError):
            review_timeline.timeline(self.args)
        del self.site["workerResources"]
        del self.site["workerObservation"]
        self.site["previewDigest"] = "0" * 64
        self.persist()
        with self.assertRaises(ValueError):
            review_timeline.timeline(self.args)

    def test_paired_requires_matching_export_signatures_and_both_receipts(self):
        f, args = self.fixture, self.args
        manifest = {**f.manifest, "reviewSha256": args.review_sha256}
        args.approved = stage.sha(stage.canonical(manifest))
        proof = repository.pair(f.work, f.actors, f.git, f.openssl, manifest, args.approved, f.exercise, args.review)
        args.paired = f.work / "paired.json"
        args.source_key = proof["sourceKey"]
        args.supervisor_key = proof["supervisorKey"]
        doc = {"manifest": manifest, "sha256": args.approved, "siteQualified": False, "executed": True, **proof}
        args.paired.write_bytes(stage.canonical(doc))
        report = review_timeline.timeline(args)
        self.assertEqual(report["coverage"], "D1-D4-synthetic")
        machine, branch, pull_request = report["timeline"][-3:]
        self.assertEqual(machine["cpuMillis"], 100)
        self.assertTrue(machine["destroyed"])
        self.assertEqual(branch["reconciledReceipt"], pull_request["branchReceipt"])
        self.assertNotEqual(branch["operation"], pull_request["operation"])
        self.assertEqual(pull_request["pullRequest"], 1)
        self.assertIsNone(pull_request["chargedMicros"])
        for key in ("report", "receipt", "export"):
            changed = copy.deepcopy(doc)
            if key == "report":
                changed["machine"]["report"]["payload"]["peakMemoryBytes"] += 1
            elif key == "receipt":
                changed["repository"]["publication"]["events"][1]["reconciled"]["payload"]["pullRequest"] = 2
            else:
                changed["manifest"]["reviewSha256"] = "0" * 64
            args.paired.write_bytes(stage.canonical(changed))
            with self.assertRaises(ValueError):
                review_timeline.timeline(args)
        args.source_key = None
        with self.assertRaisesRegex(ValueError, "incomplete paired"):
            review_timeline.timeline(args)


if __name__ == "__main__":
    unittest.main()
