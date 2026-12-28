import gzip
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from order import (
    hot_symbols,
    layout,
    match_symbols,
    place,
    profile_counts,
    read_coverage,
    read_roles,
    write_coverage,
    write_roles,
)


class Ordering(unittest.TestCase):
    def test_release_role_maps_match_native_workloads(self):
        here = Path(__file__).resolve().parent
        core = {"worker", "follower", "single", "leader"}
        for arch, expected in (("aarch64", core), ("x86_64", core | {"microvm"})):
            with self.subTest(arch=arch):
                checksum = here.parents[1] / "pgo" / f"{arch}-unknown-linux-musl.profdata.sha256"
                digest = checksum.read_text().split()[0]
                roles = read_roles(here / "roles" / f"{digest}.gz")
                self.assertEqual(set().union(*roles.values()), expected)

    def link_map(self, symbols):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        path = Path(directory.name) / "map"
        path.write_text("".join(f"  a.o:(.text.{name})\n" for name in symbols))
        return path

    def test_peak_counts_ties_and_module_prefixes(self):
        profile = """Counters:
  z:
    Block counts: [1, 5]
  a:
    Block counts: [3, 2]
  module.rs;a:
    Block counts: [5, 0]
  cold:
    Block counts: [0]
  invalid:name:
    Block counts: [9]
  _Rfoo:
    Block counts: [20]
"""
        counts = profile_counts(profile.splitlines())
        self.assertEqual(counts["cold"], 0)
        self.assertEqual(hot_symbols(counts), ["_Rfoo", "a", "z"])

    def test_exact_match_wins_and_ambiguous_paths_are_skipped(self):
        old, new, other = (f"_ZN3foo17h{i:016x}E" for i in range(3))
        self.assertEqual(match_symbols([old], {new}), [new])
        self.assertEqual(match_symbols([old], {new, other}), [])
        self.assertEqual(match_symbols([old, "bar", new], {"bar", new}), ["bar", new])
        self.assertEqual(match_symbols([old, other], {new}), [new])
        self.assertEqual(match_symbols(["_Rfoo"], {"_Rbar"}), [])

    def test_role_bands_preserve_frequency_and_form_one_worker_prefix(self):
        counts = {"leader": 50, "shared": 10, "worker": 40, "voters": 20, "unknown": 30, "follower": 25,
                  "guest": 45, "all": 10, "local": 5, "pair": 35, "cold": 0, "common": 15}
        roles = {
            "leader": {"leader"}, "shared": {"worker", "single"}, "worker": {"worker"},
            "voters": {"follower", "leader"}, "guest": {"microvm"}, "follower": {"follower"},
            "all": {"worker", "leader", "follower", "single"}, "local": {"worker", "microvm"},
            "pair": {"follower", "single"}, "common": {"worker", "follower"},
        }
        path = self.link_map(counts)
        flat = ["leader", "guest", "worker", "pair", "unknown", "follower", "voters", "common", "all", "shared", "local"]
        self.assertEqual(place(counts, path), flat)
        self.assertEqual(place(counts, path, roles=None), flat)
        ordered = place(counts, path, roles=roles)
        self.assertEqual(ordered, [
            "common", "all", "shared", "worker", "local", "pair", "follower", "voters", "leader", "guest", "unknown",
        ])
        worker = {name for name, seen in roles.items() if "worker" in seen}
        self.assertEqual(set(ordered[:len(worker)]), worker)
        self.assertTrue(worker.isdisjoint(ordered[len(worker):]))

    def test_legacy_match_respects_bands_and_exact_matches_across_bands(self):
        old, new, other = (f"_ZN3foo17h{i:016x}E" for i in range(3))
        path = self.link_map(["server", new])
        counts = {"server": 8, old: 1}
        roles = {old: {"worker"}, "server": {"leader"}}
        self.assertEqual(place(counts, path, roles=roles), [new, "server"])
        self.assertEqual(place(counts, self.link_map(["server", new, other]), roles=roles), ["server"])
        counts[new] = 2
        self.assertEqual(place(counts, path, roles=roles), ["server", new])

    def test_roles_preserve_helper_groups_and_prefer_worker_copies(self):
        path = self.link_map(["z", "a", "a.llvm.1", "z.llvm.3", "z.llvm.2", "hit", "helper",
                              "cold.llvm.1", "cold", "invalid:name"])
        counts = {"a": 10, "z": 1, "cold": 0}
        roles = {"z": {"worker"}, "a": {"leader"}}
        coverage = {"hit"}
        flat = ["a", "z", "a.llvm.1", "z.llvm.2", "z.llvm.3", "hit", "helper"]
        self.assertEqual(place(counts, path, coverage, roles=None), flat)
        self.assertEqual(place(counts, path, roles=roles), ["z", "a"])
        self.assertEqual(place(counts, path, coverage, roles),
                         ["z", "a", "z.llvm.2", "z.llvm.3", "a.llvm.1", "hit", "helper"])
        self.assertEqual(place({"missing": 1}, path, coverage, roles), [])

    def test_roles_are_deterministic_and_only_record_nonzero_counts(self):
        with tempfile.TemporaryDirectory() as directory:
            a, b = (Path(directory) / name for name in ("a", "b"))
            write_roles({"worker": {"z": 1, "a": 2, "cold": 0}, "leader": {"z": 0, "a": 4}}, a)
            write_roles({"leader": {"a": 1}, "worker": {"a": 8, "z": 3}}, b)
            self.assertEqual(a.read_bytes(), b.read_bytes())
            self.assertEqual(a.read_bytes()[4:8], bytes(4))
            self.assertEqual(read_roles(a), {"a": {"leader", "worker"}, "z": {"worker"}})
            with self.assertRaises(FileExistsError):
                write_roles({"worker": {"z": 1}}, a)

    def test_reject_invalid_role_maps(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "roles.gz"
            for counts in ({}, {"worker": {"cold": 0}}, {"bad": {"a": 1}}, {"worker": {"a\nb": 1}}):
                with self.subTest(counts=counts), self.assertRaises(ValueError):
                    write_roles(counts, path)
                self.assertFalse(path.exists())
            for text in ("", "\n", "a\n", "a bad\n", "bad:name worker\n", "a worker worker\n",
                         "a worker leader\n", "z leader\na worker\n", "a worker\na leader\n", "a  worker\n"):
                path.write_bytes(gzip.compress(text.encode("ascii")))
                with self.subTest(text=text), self.assertRaises(ValueError):
                    read_roles(path)

    def test_unmeasured_helpers_and_hot_llvm_copies_precede_cold_functions(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "map"
            path.write_text("""  200 200 10 4 a.o:(.text.helper)
  210 210 4 4 b.o:(.text.small)
  214 214 4 4 c.o:(.text.unlikely.cold.llvm.3)
  218 218 8 4 d.o:(.text.hot.fast.llvm.1)
  220 220 4 4 e.o:(.text.unlikely.cold)
  224 224 4 4 f.o:(.text.hot.fast)
  228 228 4 4 g.o:(.text.helper)
""")
            counts = {"fast": 7, "cold": 0}
            self.assertEqual(place(counts, path), ["fast"])
            self.assertEqual(place(counts, path, {"small"}), ["fast", "fast.llvm.1", "small", "helper"])
            self.assertEqual(
                place(counts, path, {"cold"}),
                ["fast", "fast.llvm.1", "cold", "cold.llvm.3", "helper", "small"],
            )
            self.assertEqual(place({"absent": 1}, path, {"small"}), [])

    def test_coverage_only_records_new_hits(self):
        with tempfile.TemporaryDirectory() as directory:
            paths = [Path(directory) / name for name in ("a", "b")]
            for path in paths:
                write_coverage({"base": 1, "cold": 0}, {"base": 12, "cold": 2, "new": 3, "idle": 0}, path)
                self.assertEqual(read_coverage(path), {"cold", "new"})
            self.assertEqual(paths[0].read_bytes(), paths[1].read_bytes())
            with self.assertRaises(ValueError):
                write_coverage({"base": 1}, {"base": 2}, paths[0])

    def test_link_map_uses_function_sections(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "map"
            path.write_text("""  200 200 4 4 foo.o:(.text.hot.fast)
  204 204 4 4 foo.o:(.rodata.unused)
  210 210 4 4 foo.rlib(a.o):(.text.normal)
  214 214 4 4 foo.o:(.text.unlikely.slow)
""")
            self.assertEqual(list(layout(path)), ["fast", "normal", "slow"])


if __name__ == "__main__":
    unittest.main()
