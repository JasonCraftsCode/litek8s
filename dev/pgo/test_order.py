import tempfile
import unittest
from pathlib import Path

from order import hot_symbols, layout, match_symbols


class Ordering(unittest.TestCase):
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
        self.assertEqual(hot_symbols(profile.splitlines()), ["_Rfoo", "a", "z"])

    def test_exact_match_wins_and_ambiguous_paths_are_skipped(self):
        old, new, other = (f"_ZN3foo17h{i:016x}E" for i in range(3))
        self.assertEqual(match_symbols([old], {new}), [new])
        self.assertEqual(match_symbols([old], {new, other}), [])
        self.assertEqual(match_symbols([old, "bar", new], {"bar", new}), ["bar", new])
        self.assertEqual(match_symbols([old, other], {new}), [new])
        self.assertEqual(match_symbols(["_Rfoo"], {"_Rbar"}), [])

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
