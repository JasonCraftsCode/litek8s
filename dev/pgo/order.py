"""Emit a deterministic LLD ordering file from an LLVM IR instrumentation profile."""
import argparse
import gzip
import re
import subprocess
import tempfile
from collections import defaultdict
from pathlib import Path


SYMBOL = re.compile(r"[A-Za-z_.$][A-Za-z_.$0-9]*")
SERVERS = {"follower", "leader", "single"}
ROLES = SERVERS | {"worker", "microvm"}


def profile_counts(lines):
    """Retain zeroes to distinguish unexecuted code from uninstrumented code."""
    counts = {}
    name = None
    for line in lines:
        if line.startswith("  ") and not line.startswith("    ") and line.rstrip().endswith(":"):
            name = line.strip()[:-1].rsplit(";", 1)[-1]
        elif name and "Block counts: [" in line:
            if SYMBOL.fullmatch(name):
                peak = max(map(int, re.findall(r"\d+", line)), default=0)
                counts[name] = max(counts.get(name, 0), peak)
            name = None
    return counts


def hot_symbols(counts):
    return sorted((symbol for symbol, count in counts.items() if count), key=lambda key: (-counts[key], key))


def read_profile(profdata, profile):
    with subprocess.Popen([profdata, "show", "--all-functions", "--counts", profile],
                          stdout=subprocess.PIPE, text=True) as process:
        counts = profile_counts(process.stdout)
        if process.wait() or not any(counts.values()):
            raise SystemExit("failed to read nonzero block counts from profile")
    return counts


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


def write_coverage(base, workload, path):
    """Only additional nonzero symbols are needed. Do not change PGO weights."""
    extra = sorted(set(hot_symbols(workload)) - set(hot_symbols(base)))
    if not extra:
        raise ValueError("no additional functions observed")
    with path.open("xb") as file, gzip.GzipFile(filename="", fileobj=file, mode="wb", mtime=0) as out:
        out.write("".join(name + "\n" for name in extra).encode("ascii"))


def read_coverage(path):
    with gzip.open(path, "rt", encoding="ascii") as source:
        names = source.read().splitlines()
    if not names or names != sorted(set(names)) or not all(map(SYMBOL.fullmatch, names)):
        raise ValueError("invalid workload function list")
    return set(names)


def write_roles(role_counts_by_name, path):
    """Record only presence. The merged profile still supplies all weights."""
    roles = defaultdict(set)
    for role, counts in role_counts_by_name.items():
        if role not in ROLES:
            raise ValueError("invalid training role")
        for name, count in counts.items():
            if not SYMBOL.fullmatch(name):
                raise ValueError("invalid role function name")
            if count:
                roles[name].add(role)
    if not roles:
        raise ValueError("no functions observed for training roles")
    with path.open("xb") as file, gzip.GzipFile(filename="", fileobj=file, mode="wb", mtime=0) as out:
        for name in sorted(roles):
            out.write(f"{name} {' '.join(sorted(roles[name]))}\n".encode("ascii"))


def read_roles(path):
    roles = {}
    previous = ""
    with gzip.open(path, "rt", encoding="ascii") as source:
        for line in source:
            name, *seen = line.removesuffix("\n").split(" ")
            if (not SYMBOL.fullmatch(name) or name <= previous or not seen
                    or seen != sorted(set(seen)) or not ROLES.issuperset(seen)):
                raise ValueError("invalid training role map")
            roles[name] = set(seen)
            previous = name
    if not roles:
        raise ValueError("empty training role map")
    return roles


def role_band(seen):
    if "worker" in seen:
        return 1 if SERVERS.isdisjoint(seen) else 0
    if "follower" in seen:
        return 2
    return 3


def place(counts, link_map, coverage=None, roles=None):
    """Keep frequency order within each band and match all bands together."""
    linked = set(layout(link_map))
    hot = hot_symbols(counts)
    if roles is not None:
        hot.sort(key=lambda name: role_band(roles.get(name, ())))
    ordered = match_symbols(hot, linked)
    if not ordered or coverage is None:
        return ordered
    # LLVM can promote internal functions and append .llvm.<id> to the
    # name. Keep every copy distinct. Append the hot copies first, then
    # additional workload hits, then uninstrumented helpers. LLD retains
    # its original order for the measured cold tail.
    measured = set(hot)
    helpers = []
    for name in linked.difference(ordered):
        if not SYMBOL.fullmatch(name):
            continue
        root = name.partition(".llvm.")[0]
        if root in measured or root in coverage or root not in counts:
            worker_copy = roles is not None and root in measured and "worker" in roles.get(root, ())
            helpers.append((root not in measured, not worker_copy, root not in coverage, name))
    return ordered + [name for _, _, _, name in sorted(helpers)]


def main():
    parser = argparse.ArgumentParser(description="Collect role presence from per-workload profiles.")
    parser.add_argument("--llvm-profdata", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("workloads", nargs="+", choices=sorted(ROLES))
    args = parser.parse_args()
    counts = {}
    for role in args.workloads:
        profile = args.output.parent / f"{role}.profdata"
        observed = read_profile(args.llvm_profdata, profile)
        counts[role] = {name: count for name, count in observed.items() if count}
    # A repeated benchmark may replace an earlier map. Publish only complete files.
    with tempfile.TemporaryDirectory(dir=args.output.parent) as directory:
        path = Path(directory) / args.output.name
        write_roles(counts, path)
        path.replace(args.output)


if __name__ == "__main__":
    main()
