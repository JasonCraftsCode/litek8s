"""Host-only denial tests. The actual VM trial is always a separate command."""
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import unittest
import uuid

import audit
import stage
import trial


class QualificationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.work = Path(self.temp.name)

    def test_cargo_199_offline_classifier(self):
        # Native unit test of the isolated diagnostic parser only. Neither
        # the PID 1 entry point nor any guest recipe executes on this host.
        binary = self.work / "diagnostics"
        subprocess.run(["rustc", "--edition", "2024", "--test", stage.HERE / "guest.rs", "-o", binary],
                       check=True, timeout=90)
        result = subprocess.run([binary], text=True, stdout=subprocess.PIPE, check=True, timeout=10)
        self.assertIn("1 passed", result.stdout)

    def test_exact_inputs_and_missing_dependency_are_distinct(self):
        (self.work / "base.cpio").write_bytes(b"")
        nonce = "3" * 32
        files, approved = stage.fixture("pass")
        image = stage.bundle(self.work, files, approved, nonce)
        self.assertEqual(image, stage.bundle(self.work, files, approved, nonce))
        self.assertNotEqual(image, stage.bundle(self.work, files, approved, "4" * 32))
        self.assertNotEqual(image, stage.bundle(self.work, *stage.fixture("missing"), nonce))
        for field in ("Cargo.lock", "src/lib.rs", "vendor/src/lib.rs", "prepare.rs", "unexpected"):
            with self.assertRaises(ValueError):
                stage.bundle(self.work, {**files, field: b"changed"}, approved, nonce)
        with self.assertRaises(ValueError):
            stage.bundle(self.work, files, {**approved, "recipe": ["sh"]}, nonce)
        for path in ("/etc/passwd", "x/../y", "./x", "x//y", "TRAILER!!!"):
            with self.assertRaises(ValueError):
                stage.Archive().add(path, b"data")

    def test_fresh_guest_and_result_identity_and_limit(self):
        boot, nonce = str(uuid.uuid4()), "0" * 32
        seen = set()
        ready = ["ACTORS-READY", nonce, boot]
        self.assertEqual(trial.boot_id(ready, nonce, seen), boot)
        for attempt in [ready, ["ACTORS-READY", "wrong", boot]]:
            with self.assertRaises(ValueError):
                trial.boot_id(attempt, nonce, seen)
        frame = ["ACTORS-RESULT", nonce, boot, "passed", "200"]
        self.assertEqual(trial.result(frame, nonce, boot, "pass"), ("passed", 200))
        for index, value in [(0, "bogus"), (1, "old"), (2, str(uuid.uuid4())), (3, "failed-test"),
                             (4, "32769"), (4, "-1"), (4, "0")]:
            wrong = frame.copy()
            wrong[index] = value
            with self.assertRaises(ValueError):
                trial.result(wrong, nonce, boot, "pass")

    def test_no_nic_machine_or_host_shares_and_truncated_output(self):
        args = trial.launch(Path("/usr/bin/qemu-system-x86_64"), self.work)
        self.assertEqual(args[args.index("-nic") + 1], "none")
        self.assertIn("q35,accel=kvm", args)
        self.assertEqual(args[args.index("-monitor") + 1], "none")
        self.assertFalse(set(args).intersection({"-qmp", "-netdev", "-device", "-drive", "-virtfs", "-fsdev"}))
        for data in [b"x" * 4097 + b"\n", b"ACTORS-READY incomplete", b"ACTORS-ERROR recipe 0\n"]:
            left, right = socket.socketpair()
            with left, right:
                left.sendall(data)
                left.shutdown(socket.SHUT_WR)
                with self.assertRaises(ValueError):
                    trial.Channel(right).next(time.monotonic() + 1)

    def test_signed_input_domain_key_and_substitution(self):
        openssl = Path(os.environ.get("OPENSSL", "/usr/bin/openssl"))
        signer = trial.Issuer(self.work, openssl, "source")
        host = trial.Issuer(self.work, openssl, "supervisor")
        data = stage.fixture("pass")[1]
        proof = signer.sign(trial.SOURCE_DOMAIN, data)
        self.assertEqual(audit.verify(self.work, openssl, signer.public, trial.SOURCE_DOMAIN, proof), data)
        for key, domain, changed in [(host.public, trial.SOURCE_DOMAIN, proof),
                                     (signer.public, trial.REPORT_DOMAIN, proof),
                                     (signer.public, trial.SOURCE_DOMAIN, {**proof, "payload": stage.fixture("fail")[1]})]:
            with self.assertRaises(ValueError):
                audit.verify(self.work, openssl, key, domain, changed)


if __name__ == "__main__":
    unittest.main()
