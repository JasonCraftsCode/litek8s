import json
import subprocess
import tempfile
import unittest
from pathlib import Path

from layout import apply, proposal


class ApprovedLayout(unittest.TestCase):
    def test_signed_layout_rechecks_target_and_expiry_and_preserves_other_fields(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            key = root / "private"
            subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key], check=True)
            (root / "owners").write_text("owner " + key.with_suffix(".pub").read_text())
            issue = dict(case="C42", month="2024-02")
            target = dict(app="books", namespaceUid="test", release="release1")
            policy = dict(**target, owner="owner", version=1, revoked=[])
            (root / "policy.json").write_text(json.dumps(policy))
            settings = root / "settings.json"
            old = dict(**target, runningTotal=False, generation=1, mail=False)
            settings.write_text(json.dumps(old))
            path = root / "decision"
            path.write_text(json.dumps(proposal(settings.read_bytes(), issue, policy, 100)))
            subprocess.run(["ssh-keygen", "-Y", "sign", "-q", "-f", key, "-n", "litek8s-layout", path], check=True)

            def commit(now=101):
                return apply(root, issue, path, path.with_suffix(".sig"), lambda: now)

            with self.assertRaises(ValueError):
                commit(1000)
            settings.write_text(json.dumps(dict(old, generation=2)))
            with self.assertRaises(ValueError):
                commit()
            settings.write_text(json.dumps(old))
            self.assertEqual(commit()["case"], "C42-layout")
            saved = json.loads(settings.read_bytes())
            self.assertTrue(saved["runningTotal"])
            self.assertFalse(saved["mail"])
            self.assertEqual(saved["release"], "release1")
            with self.assertRaises(ValueError):
                commit()
