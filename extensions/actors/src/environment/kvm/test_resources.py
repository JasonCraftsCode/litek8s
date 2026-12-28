"""Host-only negative tests. No guest or project program runs here."""
import copy
import os
from pathlib import Path
import signal
import tempfile
import unittest
import uuid

import resources as r


class ResourceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.work = Path(self.temp.name)
        self.openssl = Path(os.environ.get("OPENSSL", "/usr/bin/openssl"))

    def test_no_external_inputs_or_replayed_results(self):
        (self.work / "init").write_bytes(b"inert")
        pin = r.sha(b"inert")
        r.image(self.work, pin, "restart", "a" * 32)
        path = self.work / "guest.cpio"
        self.assertLess(path.stat().st_size, 8192)
        path.unlink()
        for name, nonce in [("shell", "a" * 32), ("restart", "bad")]:
            with self.assertRaises(ValueError):
                r.image(self.work, pin, name, nonce)
        with self.assertRaises(ValueError):
            r.image(self.work, "0" * 64, "disk", "a" * 32)
        for frame in [["ACTORS-PROBE", "nonce", "boot", "time"],
                      ["ACTORS-ARMED", "other", "boot", "time"],
                      ["ACTORS-ARMED", "nonce", "old", "time"],
                      ["ACTORS-ARMED", "nonce", "boot", "time", "extra"]]:
            with self.assertRaises(ValueError):
                r.ready(frame, "time", "nonce", "boot")

    def test_audit_requires_independent_key_all_probes_and_fresh_boot(self):
        signer = r.Issuer(self.work, self.openssl, "fixture")
        manifest = {"probes": r.PROBES}
        pin = r.sha(r.canonical(manifest))
        reports = []
        for name, outcome in r.PROBES.items():
            body = {"manifest": pin, "attempt": uuid.uuid4().hex, "boot": str(uuid.uuid4()),
                    "initrd": "b" * 64, "probe": name, "outcome": outcome, "destroyed": True,
                    "vmExit": -signal.SIGKILL if name == "time" else 0,
                    "elapsedMillis": 1100, "hostPeakBytes": 42, "hostCpuMillis": 80}
            reports.append(signer.sign(r.DOMAIN, body))
        doc = {"manifest": manifest, "executed": True, "siteQualified": False, "runs": reports,
               "supervisorKey": signer.public, "sha256": pin}

        def verify(evidence, key=signer.public):
            return r.verify(evidence, pin, key, self.openssl)

        self.assertFalse(verify(doc)["publicationAuthorized"])
        with self.assertRaises(ValueError):
            verify(doc, "0" * 64)
        with self.assertRaises(ValueError):
            verify({**doc, "runs": reports[:-1]})
        for change in [{"destroyed": False}, {"boot": reports[0]["payload"]["boot"]},
                       {"outcome": "passed"}, {"elapsedMillis": 30001}]:
            altered = copy.deepcopy(doc)
            altered["runs"][1] = signer.sign(r.DOMAIN, {**reports[1]["payload"], **change})
            with self.assertRaises(ValueError):
                verify(altered)


if __name__ == "__main__":
    unittest.main()
