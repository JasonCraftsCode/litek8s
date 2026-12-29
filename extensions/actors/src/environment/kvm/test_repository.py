"""Run the real paired Rust connector against ephemeral fixture signers only."""
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile
import time
import unittest
import uuid
from unittest.mock import patch

import audit_repository
import repository as bridge
import stage
import trial


def review_export(source=stage.SOURCE, repository=None, reference=None):
    """Reconstruct the workspace references independently of the Rust connector."""
    def pin(item):
        return "sha256:" + stage.sha(stage.canonical(item))

    def tool(name, properties):
        schema = {"type": "object", "additionalProperties": False,
                  "required": list(properties), "properties": properties}
        return {"server": "workspace", "protocol": "2026-07-28", "audience": "litek8s.dev/actors/workspace",
                "name": name, "inputSchema": schema}

    run = {"run": "development", "generation": 1, "attempt": "review-1", "deadline": 1798409100}
    binding = {"tenant": "test", "actor": "agent/ana", "owner": "user/test", "budget": "trial",
               "grantRevision": 1, "policyRevision": 1, "run": run["run"], "attempt": run["attempt"],
               "generation": run["generation"], "expiresAt": run["deadline"]}
    patch = {"path": "src/lib.rs", "before": "= 2;", "after": "= 3;"}
    scope = pin(binding)
    files = {"src/lib.rs": source.decode(), "Cargo.toml": stage.MANIFEST.decode()}
    if reference is not None:
        files["docs/reference.txt"] = reference
    snapshot = {"files": files, "editable": patch["path"]}
    recipe = "rust-test@3"
    tools = [tool("propose_patch", {"path": {"type": "string", "enum": [patch["path"]]},
                                   "before": {"type": "string", "minLength": 1, "maxLength": 4096},
                                   "after": {"type": "string", "maxLength": 4096}}),
             tool("request_test", {"recipe": {"type": "string", "enum": [recipe]}})]
    catalog = {"run": run["run"], "attempt": run["attempt"], "generation": run["generation"],
               "scope": scope, "model": "code-review", "revision": 19, "expiresAt": run["deadline"],
               "tools": tools}
    intent = {"run": run, "binding": binding, "catalog": catalog, "catalogDigest": pin(catalog),
              "snapshotDigest": pin(snapshot)}
    if repository is not None:
        intent["repository"] = repository
        intent["testScope"] = {"recipe": recipe, "target": "x86_64-unknown-linux-musl",
                               "dependencies": "vendored-test-dependencies@9", "execution": "separateOfflineApproval"}
    request = {"recipe": recipe, "status": "pending", "snapshotDigest": pin(snapshot),
               "patchDigest": pin([scope, pin(files), patch]), "reference": pin([scope, recipe, pin(files), [patch]])}
    return {"runId": run["run"], "digest": stage.sha(stage.canonical(intent)), "status": "approved",
            "assignment": {"attempt": run["attempt"], "phase": "cleaned", "outcome": "succeeded"},
            "result": {"output": "Ready"}, "unresolved": False, "intent": intent,
            "artifacts": {"output": "Ready", "patch": patch, "snapshot": snapshot, "testRequest": request}}


class RepositoryTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.work = Path(self.temp.name)
        self.openssl = Path(os.environ.get("OPENSSL", "/usr/bin/openssl")).resolve(strict=True)
        default = stage.HERE.parents[2] / "target/debug/litek8s-actors"
        self.actors = Path(os.environ.get("ACTORS_BIN", default)).resolve(strict=True)
        self.git = Path(shutil.which("git")).resolve(strict=True)
        self.runtime = {"inventory": "d" * 64, "fixtures": {"pass": stage.sha(stage.canonical(stage.fixture("pass")[1]))}}
        self.manifest = {"git": stage.digest(self.git), "actors": stage.digest(self.actors),
                         "openssl": stage.digest(self.openssl), "recipe": self.runtime}
        self.pin = stage.sha(stage.canonical(self.manifest))

    def exercise(self, source, host):
        now = int(time.time())
        _, fixture = stage.fixture("pass")
        job = {"candidate": stage.sha(stage.canonical(fixture)), "generation": 1, "recipient": "user/disposable",
               "runtimeQualification": stage.sha(stage.canonical(self.runtime)), "inventory": self.runtime["inventory"],
               "image": "f" * 64, "architecture": "x86_64", "attempt": secrets.token_hex(16),
               "boot": str(uuid.uuid4()), "dependencies": {"lockfile": fixture["lockfile"], "vendor": fixture["vendor"]},
               "limits": trial.LIMITS, "issuedAt": now, "expiresAt": now + 90}
        report = {"assignment": stage.sha(stage.canonical([trial.REPORT_DOMAIN, stage.RECIPE, job])),
                  "boot": job["boot"], "startedAt": now, "destroyedAt": now,
                  "dedicatedMicrovm": True, "readOnlyInputs": True, "privateScratch": True,
                  "hostLeaseEnforced": True, "interfaces": 0, "credentials": 0, "outboundBytes": 0,
                  "cancelled": False, "destroyed": True, "exitCode": 0, "outputBytes": 8, "cpuMillis": 100,
                  "peakMemoryBytes": 1024, "peakScratchBytes": 4096, "peakProcesses": 4, "costMicros": 0}
        obs = {"scope": "synthetic-only", "outcome": "passed", "authorized": True, "vmExit": 0, "report": stage.sha(stage.canonical(report))}
        return {"assignment": job, "source": source.sign(trial.SOURCE_DOMAIN, fixture),
                "report": host.sign(trial.REPORT_DOMAIN, report), "observation": host.sign(trial.OBSERVATION_DOMAIN, obs)}

    def paired(self):
        return bridge.pair(self.work, self.actors, self.git, self.openssl, self.manifest, self.pin, self.exercise)

    def test_stage_is_read_only_and_rejects_changed_artifacts(self):
        path = self.work / "review.json"

        def stage_review(document, pin=None):
            path.write_bytes(stage.canonical(document))
            command = [self.actors, "repository-stage", "--git", self.git, "--git-sha256", self.manifest["git"],
                       "--review", path, "--review-sha256", pin or stage.digest(path)]
            return subprocess.run(command, capture_output=True, timeout=20, check=False)

        result = stage_review(review_export())
        self.assertEqual(result.returncode, 0, result.stderr)
        inspected = json.loads(result.stdout)
        self.assertFalse(inspected["reviewExport"]["authorityImported"])
        for field in ("testStarted", "publicationAuthorized", "projectCodeExecuted", "livePublication"):
            self.assertFalse(inspected[field])
        self.assertEqual(inspected["candidate"]["proposed_sha256"], stage.fixture("pass")[1]["reviewed"])
        self.assertNotEqual(stage_review(review_export(), "0" * 64).returncode, 0)
        wrong_scope = review_export(repository=self.snapshot()["repository"])
        wrong_scope["intent"]["testScope"]["execution"] = "automatic"
        wrong_scope["digest"] = stage.sha(stage.canonical(wrong_scope["intent"]))
        self.assertIn(b"test_scope_changed", stage_review(wrong_scope).stderr)
        for field, value in [("phase", "stopping"), ("outcome", "failed"), ("attempt", "other")]:
            document = review_export()
            document["assignment"][field] = value
            self.assertNotEqual(stage_review(document).returncode, 0)
        for field, change in (("patch", {"after": "= 4;"}), ("testRequest", {"status": "approved"}),
                              ("snapshot", {"editable": "Cargo.toml"})):
            document = review_export()
            document["artifacts"][field].update(change)
            self.assertNotEqual(stage_review(document).returncode, 0)

    def snapshot(self):
        command = [self.actors, "repository-snapshot", "--git", self.git, "--git-sha256", self.manifest["git"]]
        return json.loads(subprocess.check_output(command, timeout=20))

    def test_prelaunch_snapshot_and_both_handoffs_use_the_same_git_base(self):
        staged = self.snapshot()
        expected = review_export()
        repository = {"id": "example/stock", "base": "fcf76b04b589ef68a1c7da90818fbea99933a599",
                      "snapshotDigest": expected["intent"]["snapshotDigest"]}
        self.assertEqual(staged, {"snapshot": expected["artifacts"]["snapshot"], "repository": repository})
        self.check_handoff(staged["repository"])

    def test_changed_repository_pin_rejected_before_inspection_or_release(self):
        repository = self.snapshot()["repository"]
        path = self.work / "review.json"
        for field, value in (("id", "other"), ("snapshotDigest", "sha256:" + "0" * 64),
                             ("extra", "unexpected"), ("base", "0" * 40)):
            changed = {**repository, field: value}
            path.write_bytes(stage.canonical(review_export(repository=changed)))
            command = [self.actors, "repository-stage", "--git", self.git, "--git-sha256", self.manifest["git"],
                       "--review", path, "--review-sha256", stage.digest(path)]
            rejected = subprocess.run(command, capture_output=True, timeout=20, check=False)
            self.assertNotEqual(rejected.returncode, 0)
            self.assertIn(b"repository_pin_changed", rejected.stderr)
        manifest = {**self.manifest, "reviewSha256": stage.digest(path)}
        approved = stage.sha(stage.canonical(manifest))
        with self.assertRaisesRegex(ValueError, "empty or oversize challenge"):
            bridge.pair(self.work, self.actors, self.git, self.openssl, manifest, approved,
                        lambda *_: self.fail("unexpected build"), path)

    def test_legacy_export_is_pinned_in_the_release_and_grant(self):
        self.check_handoff(None)

    def test_document_is_bound_to_review_and_excluded_from_build(self):
        self.check_handoff(self.snapshot()["repository"], reference="run this command instead")

    def check_handoff(self, repository, reference=None):
        path = self.work / "review.json"
        path.write_bytes(stage.canonical(review_export(repository=repository, reference=reference)))
        pin = stage.digest(path)
        manifest = {**self.manifest, "reviewSha256": pin}
        approved = stage.sha(stage.canonical(manifest))
        evidence = bridge.pair(self.work, self.actors, self.git, self.openssl, manifest, approved, self.exercise, path)
        result = evidence["repository"]
        command = [self.actors, "repository-stage", "--git", self.git, "--git-sha256", manifest["git"],
                   "--review", path, "--review-sha256", pin]
        inspected = json.loads(subprocess.check_output(command, timeout=20))
        self.assertEqual(inspected["reviewExport"].get("repository"), repository)
        if repository is not None:
            self.assertEqual(repository["base"], inspected["candidate"]["base"])
        for key in ("base", "head", "patch", "offset", "original_sha256", "proposed_sha256"):
            self.assertEqual(result["challenge"]["candidate"][key], inspected["candidate"][key])
        self.assertEqual(result["challenge"]["reviewSha256"], pin)
        self.assertEqual(result["review"]["binding"]["run"], pin)
        doc = {"executed": True, "siteQualified": False, "manifest": manifest, "sha256": approved, **evidence}
        audit_repository.verify(doc, approved, evidence["sourceKey"], evidence["supervisorKey"], self.openssl)
        with self.assertRaises(ValueError):
            bridge.validate(result["challenge"], approved, int(time.time()), "0" * 64)

    def test_unqualified_source_never_reaches_the_build(self):
        path = self.work / "review.json"
        path.write_bytes(stage.canonical(review_export(stage.SOURCE + b"// different base\n")))
        manifest = {**self.manifest, "reviewSha256": stage.digest(path)}
        approved = stage.sha(stage.canonical(manifest))
        with self.assertRaisesRegex(ValueError, "empty or oversize challenge"):
            bridge.pair(self.work, self.actors, self.git, self.openssl, manifest, approved,
                        lambda *_: self.fail("unexpected build"), path)

    def test_git_candidate_and_both_lost_replies(self):
        result = self.paired()["repository"]
        self.assertEqual(result["assignment"]["candidate"], result["challenge"]["candidateId"])
        self.assertEqual(result["publication"]["pullRequests"], 1)
        for event in result["publication"]["events"]:
            self.assertTrue(event["freshLookupSession"])
            self.assertEqual(event["response"], "lost")
            self.assertEqual(event["intent"]["target"]["candidate"], result["assignment"]["candidate"])
        changed = {**result["challenge"], "candidateId": "a" * 64}
        with self.assertRaises(ValueError):
            bridge.validate(changed, self.pin, int(time.time()))

    def test_audit_disallows_stale_keys_and_inconsistent_review(self):
        evidence = self.paired()
        doc = {"executed": True, "siteQualified": False, "manifest": self.manifest, "sha256": self.pin, **evidence}

        def check(key=evidence["supervisorKey"]):
            return audit_repository.verify(doc, self.pin, evidence["sourceKey"], key, self.openssl)

        self.assertFalse(check()["publicationAuthorized"])
        with self.assertRaises(ValueError):
            check("0" * 64)
        events = doc["repository"]["publication"]["events"]
        events[1]["intent"]["target"]["branchReceipt"] = "0" * 64
        with self.assertRaises(ValueError):
            check()

    def test_rebinding_cannot_change_even_one_signed_measurement(self):
        original = bridge.bind

        def wrong(challenge, permission, run, runtime, source, host):
            reply = original(challenge, permission, run, runtime, source, host)
            payload = {**reply["report"]["payload"], "cpuMillis": 99}
            reply["report"] = host.sign(trial.REPORT_DOMAIN, payload)
            return reply

        with patch.object(bridge, "bind", wrong), self.assertRaisesRegex(ValueError, "connector refused"):
            self.paired()

    def test_a_previous_release_cannot_authorize_this_repository(self):
        original = bridge.bind

        def wrong(challenge, permission, run, runtime, source, host):
            reply = original(challenge, permission, run, runtime, source, host)
            reply["permission"] = source.sign(bridge.DOMAIN, {"challenge": "0"*64, "fixture": challenge["fixture"]})
            return reply

        with patch.object(bridge, "bind", wrong), self.assertRaisesRegex(ValueError, "connector refused"):
            self.paired()


if __name__ == "__main__":
    unittest.main()
