import hashlib
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from builds import ACTOR, GATEWAY, combined, manifest, verify
from cost import verify_processes, window


class ReleaseEvidence(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.binary = self.root / ACTOR
        self.binary.write_bytes(b"synthetic executable")
        self.cfg = {"reason": "build-script-executed", "package_id": "actors", "cfgs": ["actors_optimized_release"]}
        self.artifact = {"reason": "compiler-artifact", "package_id": "actors", "executable": str(self.binary),
                         "target": {"kind": ["bin"], "name": ACTOR},
                         "profile": {"debug_assertions": False, "opt_level": "3", "test": False}}
        self.finish = {"reason": "build-finished", "success": True}
        self.builds = manifest([self.cfg, self.artifact, self.finish])

    def test_combined_measurements_require_both_matching_builds(self):
        def stream(name, level="s"):
            return [self.cfg, dict(self.artifact, target={"name": name, "kind": ["bin"]},
                                   profile={**self.artifact["profile"], "opt_level": level}), self.finish]
        details = combined(stream(ACTOR), stream("litek8s"))
        self.assertEqual(set(details), {ACTOR, "litek8s"})
        self.assertEqual(verify("litek8s", self.binary, details)["optLevel"], "s")
        for old, new in [(stream(ACTOR), stream("litek8s", "3")), (stream(ACTOR, "3"), stream("litek8s")),
                         (stream(ACTOR), stream(ACTOR)), (stream(ACTOR), stream("litek8s")[1:])]:
            with self.assertRaises(ValueError):
                combined(old, new)

    def test_only_complete_optimized_release_builds(self):
        for profile in [{"opt_level": "0"}, {"test": True}, {"debug_assertions": True}]:
            artifact = dict(self.artifact, profile={**self.artifact["profile"], **profile})
            with self.subTest(profile=profile), self.assertRaises(ValueError):
                manifest([self.cfg, artifact, self.finish])
        for messages in [[self.artifact, self.finish],
                         [dict(self.cfg, package_id="other"), self.artifact, self.finish],
                         [self.cfg, self.artifact], [self.cfg, self.artifact, dict(self.finish, success=False)],
                         [self.cfg, self.artifact, self.artifact, self.finish]]:
            with self.assertRaises(ValueError):
                manifest(messages)

    def test_installed_digest_and_profile_are_both_required(self):
        expected = hashlib.sha256(self.binary.read_bytes()).hexdigest()
        for role in ["bridge", "connector", "runner", "coordinator", "inventory"]:
            self.assertEqual(verify(role, self.binary, self.builds)["sha256"], expected)
        for role in ["verifier", "gateway", "monitor"]:
            with self.assertRaises(ValueError):
                verify(role, self.binary, self.builds)
        for override in [{"profile": "dev"}, {"debugAssertions": True}, {"optLevel": "0"}]:
            with self.assertRaises(ValueError):
                verify("bridge", self.binary, {ACTOR: {**self.builds[ACTOR], **override}})
        with patch("platform.machine", return_value="aarch64"), patch("builds.digest", return_value=GATEWAY["aarch64"]):
            self.assertEqual(verify("gateway", self.binary, {})["release"], "1.8.1")
        self.binary.write_bytes(b"replaced")
        with self.assertRaises(ValueError):
            verify("coordinator", self.binary, self.builds)

    def test_process_check_binds_the_actual_executable(self):
        directory = self.root / "42"
        directory.mkdir()
        (directory / "stat").write_text("42 (renamed) S " + " ".join(map(str, range(4, 23))))
        (directory / "exe").symlink_to(self.binary)
        roles = {"bridge": 42}
        self.assertEqual(verify_processes(roles, self.builds, self.root)["bridge"]["startTicks"], 22)
        self.binary.write_bytes(b"untracked")
        with self.assertRaises(ValueError):
            verify_processes(roles, self.builds, self.root)

    def test_failure_precedes_first_sample(self):
        with patch("cost.sys.platform", "linux"), patch("cost.stat", return_value=(1, 0, 0)), patch("cost.frame") as frame:
            with self.assertRaisesRegex(ValueError, "lacks verified"):
                window({"bridge": 42}, 1, builds={})
            frame.assert_not_called()
