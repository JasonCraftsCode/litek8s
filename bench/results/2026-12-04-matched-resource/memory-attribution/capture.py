"""Read-only allocation accounting for the disposable arm64/musl benchmark guest."""

import collections
import json
import os
import re
import signal
import struct
import subprocess
import time
import traceback
from pathlib import Path

page = os.sysconf("SC_PAGE_SIZE")
assert page == 4096
pid = int(
    subprocess.check_output(
        ["systemctl", "show", "litek8s-apiserver", "-p", "MainPID", "--value"]
    )
)
proc = Path("/proc", str(pid))
assert os.readlink(proc / "exe") == "/usr/local/bin/litek8s"


# Parse section ranges. Sharing a boundary page splits its contribution in bytes.
def elf_sections():
    with (proc / "exe").open("rb") as f:
        hdr = f.read(64)
        assert hdr[:6] == b"\x7fELF\x02\x01"
        off = struct.unpack_from("<Q", hdr, 40)[0]
        ents, count, idx = struct.unpack_from("<HHH", hdr, 58)
        f.seek(off)
        sections = [struct.unpack("<IIQQQQIIQQ", f.read(ents)) for _ in range(count)]
        f.seek(sections[idx][4])
        names = f.read(sections[idx][5])
        return [
            (s[3], s[3] + s[5], names[s[0] :].split(b"\0")[0].decode())
            for s in sections
            if s[2] & 2 and s[1] != 8 and s[5]
        ]


def snapshot():
    sections = elf_sections()
    rollup = {}
    for line in (proc / "smaps_rollup").read_text().splitlines():
        if re.match(r"^(Rss|Pss|Pss_Anon|Pss_File|Pss_Shmem):", line):
            k, v, *_ = line.split()
            rollup[k[:-1]] = int(v) * 1024
    weights = {}
    per_section = collections.Counter()
    mapcounts = {}
    mappings = []
    with (
        (proc / "pagemap").open("rb", buffering=0) as pm,
        open("/proc/kpagecount", "rb", buffering=0) as kc,
    ):
        for line in (proc / "maps").read_text().splitlines():
            region, perm, offset, dev, inode, *path = line.split(maxsplit=5)
            lo, hi = [int(a, 16) for a in region.split("-")]
            path = path[0] if path else ""
            mappings.append((lo, hi, perm, path))
            n = (hi - lo) // page
            raw = os.pread(pm.fileno(), 8 * n, lo // page * 8)
            for i, (ent,) in enumerate(struct.iter_unpack("<Q", raw)):
                if not ent >> 63:
                    continue
                addr = lo + i * page
                pfn = ent & ((1 << 55) - 1)
                assert pfn, "PFNs unavailable for benchmark probe"
                if pfn not in mapcounts:
                    mapcounts[pfn] = struct.unpack(
                        "<Q", os.pread(kc.fileno(), 8, pfn * 8)
                    )[0]
                count = mapcounts[pfn]
                if not count:
                    continue  # special kernel pages have no userspace mapcount
                w = 1 / count
                weights[addr] = w
                if path != "/usr/local/bin/litek8s" or not (ent & (1 << 61)):
                    continue
                rem = page
                for a, b, name in sections:
                    overlap = min(addr + page, b) - max(addr, a)
                    if overlap > 0:
                        per_section[name] += overlap * w
                        rem -= overlap
                assert rem >= 0
                per_section["padding/headers"] += rem * w

    # Count bytes on present pages, dividing shared pages by their map count.
    def physical(start, end):
        total = 0.0
        for p in range(start // page * page, end, page):
            total += weights.get(p, 0) * (min(end, p + page) - max(start, p))
        return total

    result = {"rollup_bytes": rollup, "elf_file_pss_bytes": per_section}
    try:
        with (proc / "mem").open("rb", buffering=0) as mem:

            def read(addr, n):
                data = os.pread(mem.fileno(), n, addr)
                assert len(data) == n
                return data

            # musl mallocng places its first metadata area after a guard page.
            area = next(
                lo
                for lo, hi, perm, path in mappings
                if path == "[heap]" and perm.startswith("rw")
            )
            areas = set()
            groups = {}
            secret = None
            while area:
                assert area % 4096 == 0 and area not in areas
                areas.add(area)
                signature, nxt, nslots = struct.unpack("<QQi", read(area, 20))
                assert nslots == 101 and (secret is None or signature == secret)
                secret = signature
                for i in range(nslots):
                    meta = area + 24 + 40 * i
                    _, _, addr, avail, freed, bits = struct.unpack(
                        "<QQQIIQ", read(meta, 40)
                    )
                    if not addr:
                        continue
                    last = bits & 31
                    sc = (bits >> 6) & 63
                    mlen = bits >> 12
                    assert sc < 48 or sc == 63
                    assert not (avail & freed) and (avail | freed) < (1 << (last + 1))
                    assert (
                        addr not in groups
                        and struct.unpack("<Q", read(addr, 8))[0] == meta
                    )
                    groups[addr] = (last, sc, mlen, avail | freed)
                area = nxt
            classes = [
                1,
                2,
                3,
                4,
                5,
                6,
                7,
                8,
                9,
                10,
                12,
                15,
                18,
                20,
                25,
                31,
                36,
                42,
                50,
                63,
                72,
                84,
                102,
                127,
                146,
                170,
                204,
                255,
                292,
                340,
                409,
                511,
                584,
                682,
                818,
                1023,
                1169,
                1364,
                1637,
                2047,
                2340,
                2730,
                3276,
                4095,
                4680,
                5460,
                6552,
                8191,
            ]
            payload = empty = space = requested = nlive = 0
            nr = set()
            allroots = []
            segments = []
            # Free masks describe empty slots. Other slots hold a nominal allocation
            # or an allocator group nested inside the slot. Visit each payload once.
            for addr, (last, sc, mlen, free) in groups.items():
                stride = mlen * 4096 - 16 if not last and mlen else 16 * classes[sc]
                assert stride > 0
                for idx in range(last + 1):
                    start = addr + 16 + idx * stride
                    end = start + stride - 4
                    if free >> idx & 1:
                        empty += physical(start, start + stride)
                        continue
                    header = read(start - 3, 3)
                    ptr = start
                    if header[0] >> 5 == 7:
                        ptr += 16 * int.from_bytes(header[1:], "little")
                    hdr = read(ptr - 4, 4)
                    kind = hdr[1] >> 5
                    assert (hdr[1] & 31) == idx and start <= ptr <= end
                    off = (
                        int.from_bytes(hdr[2:4], "little")
                        if not hdr[0]
                        else int.from_bytes(read(ptr - 8, 4), "little")
                    )
                    assert ptr == addr + 16 + 16 * off
                    if kind == 6:
                        assert ptr in groups and groups[ptr][2] == 0
                        nr.add(ptr)
                        continue
                    assert kind <= 5
                    tail = (
                        kind if kind < 5 else int.from_bytes(read(end - 4, 4), "little")
                    )
                    assert 0 <= tail <= end - ptr and read(end - tail, 1) == b"\0"
                    size = end - tail - ptr
                    requested += size
                    nlive += 1
                    payload += physical(ptr, ptr + size)
                    segments.append((ptr, ptr + size))
            # Only outer groups contribute footprint. Any residual after live payload
            # and empty slots is internal slack, padding and headers.
            for addr, (last, sc, mlen, _) in groups.items():
                if addr in nr:
                    continue
                length = mlen * 4096 if mlen else 16 + (last + 1) * classes[sc] * 16
                allroots.append((addr, addr + length))
                space += physical(addr, addr + length)

            def disjoint(extents):
                e = sorted(extents)
                return all(b <= c for (_, b), (c, _) in zip(e, e[1:]))

            assert disjoint(allroots) and disjoint(segments)
            assert nlive and space >= payload + empty - 1
            meta_pss = sum(physical(a, a + 4096) for a in areas)
            result["allocator_bytes"] = {
                "live_requested": requested,
                "resident_live_payload": payload,
                "resident_empty_slots": empty,
                "resident_slack_headers_padding": space - payload - empty,
                "resident_metadata_pages": meta_pss,
                "resident_total": space + meta_pss,
                "live_allocations": nlive,
                "groups": len(groups),
                "metadata_pages": len(areas),
            }
    except Exception:
        result["allocator_error"] = traceback.format_exc()
    return result


os.kill(pid, signal.SIGSTOP)
try:
    for _ in range(100):
        if all(
            re.search(r"^State:\s+T", p.read_text(), re.M)
            for p in (proc / "task").glob("*/status")
        ):
            break
        time.sleep(0.01)
    else:
        raise RuntimeError("process did not stop")
    report = snapshot()
finally:
    os.kill(pid, signal.SIGCONT)
print(json.dumps(report))
