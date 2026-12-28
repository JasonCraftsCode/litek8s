"""Run the real paired Rust connector against ephemeral fixture signers only."""
import os
from pathlib import Path
import secrets
import shutil
import tempfile
import time
import unittest
import uuid
from unittest.mock import patch

import audit_repository
import repository as bridge
import stage
import trial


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
