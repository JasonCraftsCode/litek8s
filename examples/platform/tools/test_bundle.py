import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from bundle import CONFIG, LAYERS, MANIFEST, inventory, plan, stage


class Bundle(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.source, self.target = self.root / "source", self.root / "target"
        self.blobs = self.source / "blobs" / "sha256"
        self.blobs.mkdir(parents=True)

        def add(value, kind):
            data = json.dumps(value).encode()
            sha = hashlib.sha256(data).hexdigest()
            (self.blobs / sha).write_bytes(data)
            return {"mediaType": kind, "digest": "sha256:" + sha, "size": len(data)}
        config = add({"architecture": "arm64", "os": "linux"}, CONFIG)
        layer = add("fixture", sorted(LAYERS)[0])
        self.layer = self.blobs / layer["digest"][7:]
        manifest = add({"schemaVersion": 2, "config": config, "layers": [layer]}, MANIFEST)
        self.pin = manifest["digest"]
        (self.source / "index.json").write_text(json.dumps({"schemaVersion": 2, "manifests": [manifest]}))
        (self.source / "oci-layout").write_text('{"imageLayoutVersion":"1.0.0"}')
        self.lock = {"version": 1, "packages": {
            "registry": {"owner": "local", "version": "3", "requires": [], "manifests": [self.pin]},
            "secrets": {"owner": "external", "version": "1"},
            "app": {"owner": "local", "version": "v1", "requires": ["registry", "secrets"], "manifests": [self.pin]}}}

    def test_independent_packages_and_cycle(self):
        self.assertFalse(plan(self.lock, ["secrets"])[1])
        self.assertEqual(list(plan(self.lock, ["registry"])[0]), ["registry"])
        self.assertEqual(list(plan(self.lock, ["app"])[0]), ["registry", "secrets", "app"])
        self.lock["packages"]["registry"]["requires"].append("app")
        with self.assertRaisesRegex(ValueError, "cycle"):
            plan(self.lock, ["app"])

    def test_verified_copy_retry_and_return(self):
        (self.source / "credentials").write_text("excluded")
        self.assertTrue(stage(self.source, self.target, "arm64", [self.pin]))
        self.assertFalse((self.target / "credentials").exists())
        self.assertFalse(stage(self.source, self.target, "arm64", [self.pin]))
        self.layer.unlink()
        self.assertTrue(stage(self.target, self.root / "return", "arm64", [self.pin]))
        self.assertEqual(len(inventory(self.root / "return", "arm64", [self.pin])[0]), 3)

    def test_reject_tampering_before_writes(self):
        with self.assertRaisesRegex(ValueError, "platform"):
            stage(self.source, self.target, "amd64", [self.pin])
        self.layer.write_bytes(b"!" * self.layer.stat().st_size)
        with self.assertRaisesRegex(ValueError, "checksum"):
            stage(self.source, self.target, "arm64", [self.pin])
        self.assertFalse(self.target.exists())
