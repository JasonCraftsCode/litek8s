"""Fail closed on incomplete downloads, incorrect hashes and an untrusted signer."""
import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "ci"))
import verify_release


class Release(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)
        self.policy = (self.folder, "arm64", "example/actors", "actors-v0.1.0-alpha.1", "a" * 40)
        names = [p + "-linux-arm64" for p in verify_release.PROGRAMS] + ["actors-arm64.tar.gz", "verify_host.py"]
        self.manifest = self.folder / "SHA256SUMS"
        entries = []
        for name in names:
            data = name.encode()
            (self.folder / name).write_bytes(data)
            entries.append(hashlib.sha256(data).hexdigest() + "  " + name)
        self.manifest.write_text("\n".join(entries) + "\n")

    @patch("verify_release.subprocess.run")
    def test_pins_each_subject_and_refuses_missing_provenance(self, verify):
        verify_release.validate(*self.policy)
        self.assertEqual(verify.call_count, 8)
        for args, opts in verify.call_args_list:
            self.assertEqual(args[0][:3], ["gh", "attestation", "verify"])
            self.assertIn("example/actors/.github/workflows/actors.yml", args[0])
            self.assertIn("refs/tags/" + self.policy[3], args[0])
            self.assertIn(self.policy[4], args[0])
            self.assertTrue(opts["check"])
        verify.side_effect = subprocess.CalledProcessError(1, "gh")
        with self.assertRaises(subprocess.CalledProcessError):
            verify_release.validate(*self.policy)

    @patch("verify_release.subprocess.run")
    def test_rechecks_cached_bytes_and_rejects_path_substitution(self, verify):
        original = self.manifest.read_text()
        for wrong in (original + original, original.split("\n", 1)[1], original.replace("verify_host.py", "../probe")):
            self.manifest.write_text(wrong)
            with self.assertRaises(ValueError):
                verify_release.validate(*self.policy)
        self.manifest.write_text(original)
        probe = self.folder / "verify_host.py"
        probe.write_text("changed")
        with self.assertRaises(ValueError):
            verify_release.validate(*self.policy)
        probe.unlink()
        probe.symlink_to(self.manifest)
        with self.assertRaises(ValueError):
            verify_release.validate(*self.policy)
        verify.assert_not_called()
