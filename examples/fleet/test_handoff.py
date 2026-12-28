"""Simulate independent managers, disconnected delivery and a site-local journal."""

import json
import subprocess
import tempfile
import unittest
from pathlib import Path

from checkpoint import begin, record
from executor import advance, status
from handoff import assign, deliver, request
from planner import plan


class Handoff(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.site = self.root / "site"
        self.site.mkdir()
        self.key = self.site, "machine", "patch", 4
        self.calls = []
        self.now = 100
        self.serial = 0
        for name in ("first", "second"):
            folder = self.root / name
            folder.mkdir()
            key = folder / "key"
            subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key], check=True)
            with (self.site / "managers").open("a") as signers:
                signers.write(name + " " + key.with_suffix(".pub").read_text())
        host = dict(
            machineId="machine", nodeName="worker", revision=3, confirmedAt=100, online=True,
            membership="standalone", bootId="before", desiredOS="v2",
        )
        preview = plan(host, "patch", 4, "maintenance", 100, 120, self.fail)
        record(self.site, "machine", lambda _: begin(preview, host, 100))
        self.first = self.transfer("first")

    def transfer(self, manager, site="north"):
        return assign(*self.key, status(*self.key)["revision"], "fleet-a", site, manager)

    def sign(self, manager, command):
        self.serial += 1
        path = self.root / manager / str(self.serial)
        path.write_text(json.dumps(command))
        subprocess.run(
            ["ssh-keygen", "-Y", "sign", "-q", "-f", path.parent / "key", "-n", "litek8s-fleet", path],
            check=True,
        )
        return path, path.with_suffix(".sig")

    def adapter(self, action, state):
        self.calls.append((action, state["intent"]))
        if action == "Apply":
            raise TimeoutError("reboot succeeded, acknowledgement lost")
        event = dict(
            machineId="machine", nodeName="worker", operationId="patch", generation=4, phase="Maintenance",
            clusterId=None, nodeUid=None, online=True, confirmedAt=self.now, windowApproved=True,
            bootId="after", os="v2", healthy=True,
        )
        return dict(intent=state["intent"], result="Observed", event=event)

    def send(self, files):
        return deliver(*self.key, *files, self.adapter, now=lambda: self.now)

    def test_handoff_after_lost_reply_only_inspects_original_action(self):
        original = self.sign("first", request(self.first, 100))
        with self.assertRaises(TimeoutError):
            self.send(original)
        with self.assertRaisesRegex(ValueError, "superseded"):
            self.send(original)
        second = self.transfer("second")
        with self.assertRaisesRegex(ValueError, "untrusted fleet"):
            self.send(original)
        command = request(second, 100)
        self.assertEqual(command["action"], "Inspect")
        self.now = 300
        with self.assertRaisesRegex(ValueError, "expired"):
            self.send(self.sign("second", command))
        current = self.sign("second", request(second, 300))
        self.assertEqual(self.send(current)["phase"], "Complete")
        with self.assertRaisesRegex(ValueError, "no active"):
            self.send(current)
        self.assertEqual(self.calls, [("Apply", second["intent"]), ("Inspect", second["intent"])])

    def test_former_authority_is_never_restored_by_reassignment(self):
        delayed = self.sign("first", request(self.first, 100))
        old = status(*self.key)["revision"]
        self.transfer("second")
        with self.assertRaisesRegex(ValueError, "checkpoint changed"):
            assign(*self.key, old, "fleet-a", "north", "first")
        with self.assertRaisesRegex(ValueError, "different fleet or site"):
            self.transfer("first", site="south")
        self.assertEqual(self.transfer("first")["authority"]["epoch"], 3)
        with self.assertRaisesRegex(ValueError, "superseded"):
            self.send(delayed)
        with self.assertRaisesRegex(ValueError, "signed site"):
            advance(*self.key, self.adapter, now=lambda: 100)
        self.assertEqual(self.calls, [])

    def test_invalid_manager_scope_and_expiry_prevent_dispatch(self):
        command = request(self.first, 100)
        with self.assertRaisesRegex(ValueError, "untrusted fleet"):
            self.send(self.sign("second", command))
        for field, wrong in (("machineId", "other"), ("generation", 5), ("target", "join"), ("expires", 500)):
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "unrelated"):
                self.send(self.sign("first", {**command, field: wrong}))
        self.now = 220
        with self.assertRaisesRegex(ValueError, "expired"):
            self.send(self.sign("first", command))
        self.assertEqual(self.calls, [])
        self.assertEqual(status(*self.key)["state"], self.first)


if __name__ == "__main__":
    unittest.main()
