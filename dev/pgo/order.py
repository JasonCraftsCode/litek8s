"""Emit a deterministic LLD ordering file from an LLVM IR instrumentation profile."""
import re
import subprocess
from collections import defaultdict


def hot_symbols(lines):
    counts = {}
    name = None
    for line in lines:
        if line.startswith("  ") and not line.startswith("    ") and line.rstrip().endswith(":"):
            name = line.strip()[:-1].rsplit(";", 1)[-1]
        elif name and "Block counts: [" in line:
            if re.fullmatch(r"[A-Za-z_.$][A-Za-z_.$0-9]*", name):
                peak = max(map(int, re.findall(r"\d+", line)), default=0)
                if peak:
                    counts[name] = max(counts.get(name, 0), peak)
            name = None
    return sorted(counts, key=lambda key: (-counts[key], key))


def read_profile(profdata, profile):
    with subprocess.Popen([profdata, "show", "--all-functions", "--counts", profile],
                          stdout=subprocess.PIPE, text=True) as process:
        symbols = hot_symbols(process.stdout)
        if process.wait() or not symbols:
            raise SystemExit("failed to read nonzero block counts from profile")
    return symbols


def layout(path):
    """Read the actual function sections, even when the release binary is stripped."""
    with path.open(errors="replace") as lines:
        for line in lines:
            if ":(.text." in line:
                name = line.rsplit(":(.text.", 1)[1].rstrip().removesuffix(")")
                yield re.sub(r"^(?:hot|unlikely|startup|exit)\.", "", name)


def match_symbols(hot, linked):
    # Older Rust profiles use legacy mangling. A crate revision can change
    # the hash suffix even for unchanged functions. Only transfer a rank to
    # an unambiguous path. Never guess among different monomorphizations.
    suffix = re.compile(r"17h[0-9a-f]{16}E$")
    candidates = defaultdict(set)
    for symbol in linked:
        if symbol.startswith("_ZN") and suffix.search(symbol):
            candidates[symbol[:-20]].add(symbol)
    exact = set(hot) & linked
    order = {}
    for name in hot:
        if name in exact:
            order[name] = None
        elif name.startswith("_ZN") and suffix.search(name):
            matches = candidates.get(name[:-20], ())
            if len(matches) == 1:
                match = next(iter(matches))
                if match not in exact:
                    order[match] = None
    return list(order)
