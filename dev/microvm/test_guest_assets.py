"""Offline checks for the executables shipped in the microVM ROMFS."""

import hashlib
from pathlib import Path
import runpy
import struct
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
Romfs = runpy.run_path(str(HERE.parent / "vm/build-guest.py"))["Romfs"]
verify_guest_binary = runpy.run_path(str(HERE / "guest-assets.py"))["verify_guest_binary"]


class GuestExecutables(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name) / "root"
        self.image = self.root.parent / "root.img"
        self.shim = self.root / "sbin/litek8s-shim"
        self.shim.parent.mkdir(parents=True)

        # Minimal ELF64 header and a single PT_LOAD program header.
        data = bytearray(120)
        data[:7] = b"\x7fELF\x02\x01\x01"
        struct.pack_into("<HH", data, 16, 3, 62)
        struct.pack_into("<Q", data, 32, 64)
        struct.pack_into("<HH", data, 54, 56, 1)
        struct.pack_into("<I", data, 64, 1)
        self.shim.write_bytes(data)
        self.shim.chmod(0o755)
        self.expected = hashlib.sha256(data).hexdigest()

    def check_shim(self, expected=None):
        self.image.write_bytes(Romfs(str(self.root)).build())
        verify_guest_binary(self.image, "litek8s-shim", expected)

    def test_release_shim_matches_guest(self):
        self.check_shim(self.expected)
        with self.assertRaisesRegex(ValueError, "does not match"):
            self.check_shim("0" * 64)

    def test_guest_requires_an_executable_shim_even_without_release_files(self):
        self.check_shim()
        self.shim.write_bytes(b"invalid")
        with self.assertRaisesRegex(ValueError, "ELF"):
            self.check_shim()
        self.shim.chmod(0o644)
        with self.assertRaisesRegex(ValueError, "invalid guest executable"):
            self.check_shim()
        self.shim.unlink()
        with self.assertRaisesRegex(ValueError, "missing /sbin/litek8s-shim"):
            self.check_shim()


if __name__ == "__main__":
    unittest.main()
