#!/usr/bin/env python3
r"""Compare Linux process memory across roles, from live PIDs or saved smaps.

Examples:
  memory-attribution.py --pid leader=123 --elf /usr/local/bin/litek8s
  memory-attribution.py --smaps leader=leader.smaps --smaps follower:lk2=lk2.smaps \
    --metrics leader=leader.prom --metrics follower:lk2=lk2.prom \
    --elf litek8s.debug --profile-symbols kubernetes.roles.gz

Use the matching unstripped ELF for symbol groups. With a stripped ELF,
--nm-output accepts the matching 'llvm-nm -n -S --defined-only' output.
Only pagemap identifies which file pages are present. Without it the report
distributes file PSS uniformly over each VMA, an estimate of section costs.
Use --rollup for saved smaps_rollup data and --metrics for a Prometheus
scrape or trial JSONL. Reuse each ROLE[:NODE] name across its input files.
"""

import argparse
from collections import Counter, defaultdict
import gzip
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess


HEADER = re.compile(r"^([\da-f]+)-([\da-f]+)\s+(\S+)\s+([\da-f]+)\s+\S+\s+\d+\s*(.*)$", re.I)
PSS = ("Pss", "Pss_Anon", "Pss_File", "Pss_Shmem")
GAUGES = {"litek8s_store_history_bytes", "litek8s_tsdb_series", "litek8s_tsdb_index_bytes",
          "litek8s_agent_streams"}


def parse_smaps(text):
    vmas = []
    for line in text.splitlines():
        match = HEADER.match(line)
        if match:
            start, end, perms, offset, path = match.groups()
            vmas.append(dict(start=int(start, 16), end=int(end, 16), perms=perms, offset=int(offset, 16),
                             path=path.removesuffix(" (deleted)") or "[anonymous]", kib={}))
        elif vmas:
            key, _, value = line.partition(":")
            if key in (*PSS, "Anonymous", "Rss"):
                vmas[-1]["kib"][key] = int(value.split()[0])
    if not vmas:
        raise ValueError("no smaps mappings")
    for vma in vmas:
        k = vma["kib"]
        if "Pss_Anon" in k and "Pss_File" in k:
            k.setdefault("Pss", k["Pss_Anon"] + k["Pss_File"] + k.get("Pss_Shmem", 0))
        if vma["end"] <= vma["start"] or "Pss" not in k:
            raise ValueError(f"incomplete smaps mapping at {vma['start']:x}")
        # Linux generally exposes the split only in smaps_rollup. Anonymous
        # is RSS, not PSS: use its fraction for mixed copy-on-write VMAs.
        if "Pss_Anon" not in k and "Pss_File" not in k:
            vma["split"] = "estimated"
            path = vma["path"]
            if k.get("Rss") and "Anonymous" in k:
                anon = k["Pss"] * k["Anonymous"] / k["Rss"]
            else:
                anon = k["Pss"] if path.startswith("[") else 0
            k["Pss_Anon"] = anon
            if path.startswith(("/dev/shm/", "/memfd:", "/SYSV", "[anon_shmem:")):
                k.setdefault("Pss_Shmem", k["Pss"] - anon)
        else:
            vma["split"] = "reported"
        k.setdefault("Pss_Shmem", 0)
        remaining = k["Pss"] - k["Pss_Shmem"]
        k.setdefault("Pss_Anon", max(0, remaining - k.get("Pss_File", 0)))
        k.setdefault("Pss_File", max(0, remaining - k["Pss_Anon"]))
    return vmas


def parse_metrics(text):
    """Read a Prometheus scrape, JSON object or the last checkpoint in trial JSONL."""
    if text.lstrip().startswith("{"):
        try:
            obj = json.loads(text)
        except json.JSONDecodeError:
            obj = next((r for r in map(json.loads, reversed(text.splitlines())) if "metrics" in r), {})
        metrics = obj.get("metrics", obj)
        result = {key: metrics[key] for key in GAUGES & metrics.keys()}
    else:
        result = {parts[0]: float(parts[1]) for line in text.splitlines()
                  if (parts := line.split()) and parts[0] in GAUGES}
    if not result:
        raise ValueError("no matching store, TSDB or stream metrics")
    return result


def elf_sections(path):
    """Read the allocated, file-backed section ranges of a Linux ELF64 binary."""
    with path.open("rb") as stream:
        hdr = stream.read(64)
        if len(hdr) != 64 or hdr[:6] != b"\x7fELF\x02\x01":
            raise ValueError(f"expected little-endian ELF64: {path}")
        offset, = struct.unpack_from("<Q", hdr, 40)
        size, count, names_index = struct.unpack_from("<HHH", hdr, 58)
        if size != 64 or not 0 < names_index < count:
            raise ValueError("invalid ELF section table")
        stream.seek(offset)
        headers = [struct.unpack("<IIQQQQIIQQ", stream.read(size)) for _ in range(count)]
        names = headers[names_index]
        stream.seek(names[4])
        strings = stream.read(names[5])
    sections = []
    for index, kind, flags, addr, off, length, *_ in headers:
        if flags & 2 and kind != 8 and length:  # SHF_ALLOC, excluding SHT_NOBITS
            name = strings[index:strings.index(b"\0", index)].decode()
            sections.append((off, off + length, name, addr, flags))
    if not any(s[4] & 4 for s in sections):
        raise ValueError("no file-backed ELF executable sections")
    return sorted(sections), any(h[1] == 2 for h in headers)  # SHT_SYMTAB


def symbol_group(name, profile):
    rust = name.startswith(("_R", "_ZN"))
    if "compiler_builtins" in name or re.match(r"^__(?:u?div|u?mod|mul|ashl|ashr|lshr|clz|ctz|float|fix)\w*[234]$", name):
        group = "compiler-builtins"
    elif rust:
        group = "rust"
    elif re.match(r"(?i)^(?:aws_lc|aws_lc_sys|boringssl|openssl_|aes_|sha(?:1|256|512)_|bn_|chacha20)", name):
        group = "aws-lc"
    elif re.match(r"^(?:__?(?:libc|pthread|malloc|stdio|syscall|musl)|pthread_|memcpy$|memset$|memmove$|"
                  r"malloc$|calloc$|free$|realloc$|strlen$|strcmp$|mmap$|munmap$|fwrite$|fread$)", name):
        group = "musl"
    else:
        group = "other"
    if profile is None:
        return group
    return group + ("/profiled" if name in profile else "/no-profile-match")


def symbol_ranges(lines, sections, profile):
    """Translate nm link addresses to file offsets. Count aliases only once."""
    code = [(addr, addr + end - start, start - addr) for start, end, _, addr, flags in sections if flags & 4]
    ranges = []
    for line in lines:
        parts = line.rstrip().split(maxsplit=3)
        if len(parts) != 4 or parts[2] not in ("T", "t", "W", "w", "i", "I"):
            continue
        addr, size = (int(s, 16) for s in parts[:2])
        for lo, hi, delta in code:
            if lo <= addr < hi and size:
                ranges.append((addr + delta, min(addr + size, hi) + delta, symbol_group(parts[3], profile)))
                break
    if not ranges:
        raise ValueError("no sized text symbols match the ELF executable sections")
    disjoint = []
    last = 0
    for lo, hi, group in sorted(ranges, key=lambda r: (r[0], not r[2].endswith("/profiled"), -r[1])):
        if hi > last:
            disjoint.append((max(last, lo), hi, group))
            last = hi
    return disjoint


def file_extents(vma, pagemap, page):
    """Yield file offsets of present, non-COW pages, without requiring physical frame numbers."""
    lo, hi = vma["start"], vma["end"]
    if pagemap is None:
        return [(vma["offset"], vma["offset"] + hi - lo)]
    if lo % page or hi % page:
        raise ValueError("unaligned VMA, check --page-size")
    size = (hi - lo) // page * 8
    pagemap.seek(lo // page * 8)
    raw = pagemap.read(size)
    if len(raw) != size:
        raise ValueError("short pagemap read")
    mask = (1 << 63) | (1 << 61)
    extents = []
    for i, (entry,) in enumerate(struct.iter_unpack("<Q", raw)):
        if entry & mask == mask:
            off = vma["offset"] + i * page
            extents.append((off, off + page))
    return extents


def overlaps(extents, ranges):
    """Intersect sorted file ranges in bytes, including shared boundary pages."""
    counts = Counter()
    index = 0
    for start, end in extents:
        while index < len(ranges) and ranges[index][1] <= start:
            index += 1
        pos = index
        while pos < len(ranges) and ranges[pos][0] < end:
            lo, hi, name = ranges[pos][:3]
            counts[name] += min(end, hi) - max(start, lo)
            pos += 1
    return counts


def attribute(vmas, mapped_path, sections, symbols, pagemap, page):
    selected = [v for v in vmas if v["path"] == mapped_path]
    if not selected:
        raise ValueError(f"no mapping for {mapped_path}, check --mapped-path")
    result = defaultdict(Counter)
    for vma in selected:
        extents = file_extents(vma, pagemap, page)
        size = sum(end - start for start, end in extents)
        file_pss = vma["kib"]["Pss_File"]
        if not size:
            if file_pss:
                raise ValueError("nonzero file PSS without present file pages, check pagemap and --page-size")
            continue
        totals = overlaps(extents, sections)
        totals["[headers/padding]"] = size - sum(totals.values())
        groups = [("section", totals)]
        if symbols:
            code = overlaps(extents, [s for s in sections if s[4] & 4])
            coverage = overlaps(extents, symbols)
            coverage["[no symbol]"] = sum(code.values()) - sum(coverage.values())
            groups.append(("symbol_group", coverage))
        for kind, counts in groups:
            if pagemap is not None:
                result[kind + "_resident_bytes"].update(counts)
            result[kind + "_estimated_file_pss_kib"].update({k: v * file_pss / size for k, v in counts.items()})
    return result


def snapshot(path, metrics=None, rollup=None):
    vmas = parse_smaps(path.read_text(errors="replace"))
    totals = Counter()
    mappings = defaultdict(Counter)
    for v in vmas:
        values = {k: v["kib"][k] for k in PSS}
        totals.update(values)
        mappings[v["path"]].update(values)
    result = dict(totals_kib=totals, mappings_kib=mappings)
    if rollup:
        # Preserve the kernel's exact process split separately from VMA
        # estimates and their per-mapping KiB rounding.
        fields = {}
        for line in rollup.read_text().splitlines():
            key, _, value = line.partition(":")
            if key in PSS:
                fields[key] = int(value.split()[0])
        if not {"Pss", "Pss_Anon", "Pss_File"} <= fields.keys():
            raise ValueError(f"missing PSS split in {rollup}")
        result["rollup_kib"] = fields
    if metrics:
        result["metrics"] = parse_metrics(metrics.read_text())
    return vmas, result


def combine(items, weights, field=None):
    """Weighted sum for role means and leader minus mean follower.

    Absent mappings contribute zero. Compare optional measurements only
    when every input has evidence.
    """
    if not isinstance(items[0], dict):
        return sum(w * n for w, n in zip(weights, items))
    keys = [set(item) for item in items]
    common = set.intersection(*keys) if field in (None, "metrics") else set.union(*keys)
    return {key: combine([item.get(key, {} if field == "mappings_kib" else 0) for item in items],
                         weights, key) for key in common}


def keyed(values):
    result = {}
    for value in values:
        key, sep, path = value.partition("=")
        if not key or not sep or not path or key in result:
            raise ValueError(f"expected unique ROLE[:NODE]=VALUE, got {value}")
        result[key] = path
    return result


def read_symbols(args, sections, has_symbols):
    profile = None
    if args.profile_symbols:
        opener = gzip.open if args.profile_symbols.suffix == ".gz" else open
        with opener(args.profile_symbols, "rt") as f:
            profile = {line.split()[0] for line in f if line.strip()}
        if not profile:
            raise ValueError("empty profile symbol list")
    if args.nm_output:
        with args.nm_output.open() as lines:
            return symbol_ranges(lines, sections, profile)
    if not has_symbols:
        if profile is not None:
            raise ValueError("profile matching requires an unstripped ELF or --nm-output")
        return []
    nm = args.nm or shutil.which("llvm-nm") or "nm"
    output = subprocess.check_output([nm, "-n", "-S", "--defined-only", args.elf], text=True)
    return symbol_ranges(output.splitlines(), sections, profile)


def report(args):
    pids = keyed(args.pid)
    inputs = keyed(args.smaps + [f"{k}=/proc/{int(pid)}/smaps" for k, pid in pids.items()])
    metrics, pagemaps, rollups = keyed(args.metrics), keyed(args.pagemap), keyed(args.rollup)
    if not inputs or (metrics.keys() | pagemaps.keys() | rollups.keys()) - inputs.keys():
        raise ValueError("give matching --pid or --smaps for each input")
    if args.page_size is not None and (args.page_size < 1 or args.page_size & (args.page_size - 1)):
        raise ValueError("page size must be a power of two")
    if args.elf:
        sections, has_symbols = elf_sections(args.elf)
        symbols = read_symbols(args, sections, has_symbols)
    elif args.profile_symbols or args.nm_output or pagemaps:
        raise ValueError("ELF attribution requires --elf")
    samples, grouped = {}, defaultdict(list)
    for key, path in inputs.items():
        role = key.split(":", 1)[0]
        rollup = Path(rollups[key]) if key in rollups else None
        if key in pids and not rollup and Path(path).with_name("smaps_rollup").exists():
            rollup = Path(path).with_name("smaps_rollup")
        vmas, values = snapshot(Path(path), Path(metrics[key]) if key in metrics else None, rollup)
        if args.elf:
            pagemap = pagemaps.get(key)
            if key in pids and not pagemap:
                pagemap = Path(path).with_name("pagemap")
            page = args.page_size or (os.sysconf("SC_PAGE_SIZE") if key in pids else 4096)
            if pagemap:
                with open(pagemap, "rb", buffering=0) as stream:
                    values.update(attribute(vmas, args.mapped_path, sections, symbols, stream, page))
            else:
                values.update(attribute(vmas, args.mapped_path, sections, symbols, None, page))
        grouped[role].append(values)
        samples[key] = dict(role=role, source=path, vmas=vmas, **values)
    means = {role: combine(group, [1 / len(group)] * len(group)) for role, group in grouped.items()}
    result = dict(samples=samples, role_means=means,
                  method="VMA PSS splits use reported fields or the anonymous RSS fraction. "
                         "File PSS is prorated over present file pages with pagemap, otherwise the full VMA. "
                         "Symbol groups use name heuristics. Profile matches use exact supplied names.")
    if {"leader", "follower"} <= means.keys():
        result["leader_minus_follower"] = combine([means["leader"], means["follower"]], [1, -1])
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name, value in (("smaps", "FILE"), ("pid", "PID"), ("pagemap", "FILE"), ("rollup", "FILE"),
                        ("metrics", "FILE")):
        parser.add_argument("--" + name, metavar=f"ROLE[:NODE]={value}", action="append", default=[])
    parser.add_argument("--elf", type=Path, help="ELF64 executable with matching section layout")
    parser.add_argument("--mapped-path", default="/usr/local/bin/litek8s", help="Executable path inside the guest")
    parser.add_argument("--page-size", type=int, help="Bytes per pagemap entry (saved default 4096, live host page size)")
    parser.add_argument("--nm", help="Path to GNU nm or llvm-nm")
    parser.add_argument("--nm-output", type=Path, help="Saved nm -n -S --defined-only output")
    parser.add_argument("--profile-symbols", type=Path, help="One mangled symbol per line or a PGO .roles.gz map")
    args = parser.parse_args()
    try:
        print(json.dumps(report(args), indent=2, sort_keys=True, allow_nan=False))
    except (OSError, ValueError, struct.error, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
