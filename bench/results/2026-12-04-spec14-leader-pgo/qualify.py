"""Verify the refreshed Spec 14 native release and trace its leader profile."""

import argparse
import csv
import gzip
import hashlib
import json
from pathlib import Path
import re
import runpy
import subprocess

HERE = Path(__file__).resolve().parent
PREVIOUS = HERE.parent / "2026-12-04-verified-release-resource"
REVISION = "bf8ac05827df3c000d6aebf3bda29e7758b7438f"


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def records(tool, profile, selector):
    report = subprocess.check_output([tool, "show", "--counts", "--function=" + selector, profile], text=True)
    return {(name, cfg): [int(count) for count in counts.split(", ")] for name, cfg, counts in re.findall(
        r"^  (\S+):\n    Hash: (0x[0-9a-f]+)\n    Counters: \d+\n    Block counts: \[(.+)\]", report, re.M
    )}


def leader_evidence(work, profdata, build, merge_log=None):
    leader = work / "roles/leader.profdata"
    merged = work / "roles/kubernetes.profdata"
    if merge_log is None:
        merge_log = HERE / "raw/build/merge.log"
    merge = merge_log.read_text()
    multiplier = int(re.search(r"^PGO leader: \d+ counts × (\d+)$", merge, re.M)[1])
    log = (work / "diagnose-build.log").read_text(errors="replace")
    accepted = set(re.findall(r"^block-frequency-info: (_ZN\S+E)$", log, re.M))
    evidence = {"leader_profile_sha256": sha(leader), "leader_merge_multiplier": multiplier,
                "probes": []}
    for selector in ("12client_write", "15propose_command", "21leader_append_entries"):
        before = records(profdata, leader, selector)
        after = records(profdata, merged, selector)
        for (record, cfg), counts in before.items():
            symbol = record.rsplit(";", 1)[-1]
            if symbol not in accepted or (record, cfg) not in after or not max(counts):
                continue
            index = counts.index(max(counts))
            combined = after[record, cfg][index]
            if combined < counts[index] * multiplier:
                raise ValueError(f"leader input contribution missing for {record}")
            evidence["probes"].append({"function": selector, "record": record, "cfg": cfg,
                                        "counter": index, "leader_count": counts[index], "merged_count": combined})
    if not any(p["function"] == "12client_write" for p in evidence["probes"]):
        raise ValueError("missing accepted leader client-write probe")
    with gzip.open(build / "lookups-bin.tsv.gz", "rt") as stream:
        evidence["leader_append_entries_lookup_failures"] = [
            row for row in csv.DictReader(stream, delimiter="\t") if "21leader_append_entries" in row["function"]
        ]
    for row in evidence["leader_append_entries_lookup_failures"]:
        symbol = row["function"]
        row["profile_counts_by_role"] = {
            role: [{"cfg": cfg, "counter_sum": sum(counters)} for (_, cfg), counters in
                   records(profdata, work / "roles" / f"{role}.profdata", symbol).items()]
            for role in ("shim", "worker", "follower", "single", "leader", "kubernetes")
        }
    return evidence


def qualify(work, readelf, profdata):
    build = HERE / "raw/build/spec14-refresh"
    artifact = work / "bin/spec14-refresh/litek8s"
    actual = sha(artifact)
    if actual != sha(artifact.with_name("litek8s-diagnose")) or actual != sha(artifact.with_name("litek8s-optimize")):
        raise ValueError("release and diagnostic replay hashes differ")
    profile = work / "roles/kubernetes.profdata"
    elfs = subprocess.check_output([readelf, "-h", "-l", "-d", "-SW", artifact], text=True)
    if not re.search(r"Machine:\s+AArch64", elfs) or re.search(
        r"\bINTERP\b|\(NEEDED\)|\.symtab\b|llvm_(cov|prf)|\.debug_", elfs
    ):
        raise ValueError("expected a stripped static AArch64 release ELF")
    (build / "elf.txt").write_text(elfs)
    version = (work / "diagnose-build.log").read_text(errors="replace").splitlines()
    profile_sha = sha(profile)
    manifest = json.loads((PREVIOUS / "raw/build/spec14/provenance.json").read_text())
    if (manifest["source_archive_sha256"] not in version[1] or manifest["cargo_lock_sha256"] not in version[2]
            or "architecture=arm64" not in version[0] or "host: aarch64-unknown-linux-musl" not in version
            or not any(line == f"{profile_sha}  /results/kubernetes.profdata" for line in version)):
        raise ValueError("native replay source, lockfile, toolchain or profile differs")
    original = (work / "optimize-build.log").read_text(errors="replace").splitlines()
    if not any(line == f"{actual}  /evidence/litek8s-optimize" for line in original):
        raise ValueError("native optimized build receipt differs from transferred bytes")
    end = version.index(f"{profile_sha}  /results/kubernetes.profdata")
    (build / "toolchain.txt").write_text("\n".join(version[:end + 1]) + "\n")
    compile_flags = runpy.run_path(str(PREVIOUS / "record-pgo.py"))["compiler_args"]
    effective = {kind: compile_flags(build / f"rustc-{kind}.txt", profile_sha) for kind in ("lib", "bin")}
    (build / "leader-profile-use.json").write_text(json.dumps(leader_evidence(work, profdata, build), indent=2) + "\n")
    manifest.update(
        revision=REVISION, build_kind="release configuration + fresh five-role PGO reconstruction",
        binary_sha256=actual, profile_sha256=profile_sha, stripped_bytes=artifact.stat().st_size,
        diagnostic_replay_sha256=actual, effective_rust_codegen=effective,
        training_origin="Fresh shim, worker, follower, single-node server and instrumented six-node Raft leader",
        leader_profile_evidence="leader-profile-use.json", pgo_status="Byte-identical replay accepted leader counts",
    )
    (build / "expected.sha256").write_text(f"{actual}  litek8s\n")
    (build / "provenance.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(actual)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scratch", type=Path)
    parser.add_argument("--readelf", default="llvm-readelf")
    parser.add_argument("--profdata", default="llvm-profdata")
    args = parser.parse_args()
    qualify(args.scratch, args.readelf, args.profdata)
