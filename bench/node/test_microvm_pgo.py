"""Regression checks for microVM benchmark evidence."""

import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from microvm_pgo import VmmProfiles, IMAGE, check_cold_store, helper_exits, pulled_manifest


class ColdCache(unittest.TestCase):
    def test_empty_store_to_verified_registry_manifest(self):
        with tempfile.TemporaryDirectory() as scratch:
            store = Path(scratch)
            blobs = store / "blobs/sha256"
            blobs.mkdir(parents=True)
            check_cold_store(store)
            digest = hashlib.sha256(b"manifest").hexdigest()
            manifest = "sha256:" + digest
            ids = ["docker.io/library/busybox@" + manifest]
            (blobs / digest).write_bytes(b"manifest")
            with self.assertRaises(RuntimeError):
                check_cold_store(store)
            index = store / "refs.json"
            index.write_text(json.dumps({"images": {IMAGE: {"manifest": manifest}}}))
            self.assertEqual(pulled_manifest(store, ids), manifest)
            with self.assertRaises(RuntimeError):
                pulled_manifest(store, ["different"])
            index.write_text(json.dumps({"images": {IMAGE: {"manifest": manifest, "loaded": True}}}))
            with self.assertRaises(RuntimeError):
                pulled_manifest(store, ids)


class VmmTraining(unittest.TestCase):
    def test_pins_counter_inode_across_cleanup_and_collects_once(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            profiles = VmmProfiles("default_123.profraw")
            profiles.pin("abc", root)
            profiles.pin("abc", root)
            raw = root / profiles.name
            raw.write_bytes(b"training")
            raw.unlink()
            with self.assertRaises(RuntimeError):
                profiles.collect({"different"}, root / "bad")
            self.assertEqual(profiles.collect({"abc"}, root / "out"),
                             {"abc": hashlib.sha256(b"training").hexdigest()})
            self.assertEqual((root / "out/abc.profraw").read_bytes(), b"training")

    def test_rejects_escapes_and_missing_counts(self):
        with self.assertRaises(ValueError):
            VmmProfiles("../outside.profraw")
        with tempfile.TemporaryDirectory() as scratch:
            profiles = VmmProfiles("test.profraw")
            profiles.pin("abc", Path(scratch))
            with self.assertRaisesRegex(RuntimeError, "empty"):
                profiles.collect({"abc"}, Path(scratch) / "out")


class HelperExits(unittest.TestCase):
    def test_requires_clean_wait_status_for_each_generation(self):
        with tempfile.TemporaryDirectory() as scratch:
            directory = Path(scratch)
            generations = {"a", "b"}
            (directory / "a").write_text("0\n")
            with self.assertRaisesRegex(RuntimeError, "missing"):
                helper_exits(directory, generations, 0)
            for status in (9, 256):
                (directory / "b").write_text(f"{status}\n")
                with self.assertRaisesRegex(RuntimeError, "unclean"):
                    helper_exits(directory, generations, 0)
            (directory / "b").write_text("0\n")
            self.assertEqual(helper_exits(directory, generations, 0), {"a": 0, "b": 0})
            with self.assertRaisesRegex(RuntimeError, "unexpected"):
                helper_exits(directory, {"b"}, 0)


if __name__ == "__main__":
    unittest.main()
