"""Regression checks for microVM benchmark evidence."""

import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from microvm_pgo import IMAGE, check_cold_store, helper_exits, pulled_manifest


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
