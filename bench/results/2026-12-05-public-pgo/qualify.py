"""Bind the measured Public PGO executable to its source, training data and LLVM evidence."""

import argparse
import gzip
import hashlib
import json
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys
import tarfile

HERE = Path(__file__).resolve().parent
BENCH = HERE.parents[1]
ORIGINAL = HERE.parent / "2026-12-04-verified-release-resource"
REVISION = "d4c8481a9f5dd483adb37564b5638974f0b67d79"
TARGET = "aarch64-unknown-linux-musl"
IMAGE = "docker.io/library/rust@sha256:b4b54b176a74db7e5c68fdfe6029be39a02ccbcfe72b6e5a3e18e2c61b57ae26"


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def qualify(work, readelf):
    evidence = HERE / "raw/build/public-pgo"
    candidate = work / "bin/public-pgo/litek8s"
    executable_sha = sha(candidate)
    if sha(candidate.with_name("litek8s-diagnose")) != executable_sha:
        raise ValueError("the diagnostic replay produced different executable bytes")
    source = work / "source.tar.gz"
    profile = work / "roles/kubernetes.profdata"
    archive_sha, profile_sha = sha(source), sha(profile)
    merge_log = (evidence / "merge.log").read_text()
    weights = {role: {"counts": int(count), "merge_multiplier": int(multiplier)}
               for role, count, multiplier in re.findall(r"^PGO (\w+): (\d+) counts × (\d+)$", merge_log, re.M)}
    if set(weights) != {"shim", "worker", "follower", "single", "leader"} or not all(
            min(role.values()) > 0 for role in weights.values()):
        raise ValueError("the merged benchmark profile lacks positive counters for a training role")
    if f"{profile_sha}  /results/kubernetes.profdata" not in merge_log.splitlines():
        raise ValueError("the role merge and compiler profile hashes differ")
    baseline = json.loads((ORIGINAL / "raw/build/public/provenance.json").read_text())
    with tarfile.open(source) as archive:
        lock_sha = hashlib.sha256(archive.extractfile("Cargo.lock").read()).hexdigest()
        if archive.pax_headers.get("comment") != REVISION or lock_sha != baseline["cargo_lock_sha256"]:
            raise ValueError("source revision or Cargo.lock differs from Public")
    for mode in ("optimize", "diagnose"):
        log = work / f"{mode}-build.log"
        lines = log.read_text(errors="replace").splitlines()
        if (not any(IMAGE.split("@")[1] in line and "architecture=arm64" in line for line in lines)
                or not any(line.startswith(archive_sha + "  ") and line.endswith("source.tar.gz") for line in lines)
                or not any(line.startswith(lock_sha + "  ") and line.endswith("Cargo.lock") for line in lines)
                or f"host: {TARGET}" not in lines or "rustc 1.90.0 (1159e78c4 2025-09-14)" not in lines
                or "LLVM version: 20.1.8" not in lines
                or f"{profile_sha}  /results/kubernetes.profdata" not in lines
                or f"{executable_sha}  /evidence/litek8s-{mode}" not in lines):
            raise ValueError(f"{mode} build log does not match the source, toolchain, profile or executable")
        if mode == "diagnose":
            end = lines.index(f"{profile_sha}  /results/kubernetes.profdata")
            (evidence / "toolchain.txt").write_text("\n".join(lines[:end + 1]) + "\n")
        with log.open("rb") as src, gzip.open(evidence / f"{mode}-build.log.gz", "wb") as dst:
            shutil.copyfileobj(src, dst)

    compile_flags = runpy.run_path(str(ORIGINAL / "record-pgo.py"))["compiler_args"]
    flags = {crate: compile_flags(evidence / f"rustc-{crate}.txt", "/results/kubernetes.profdata")
             for crate in ("lib", "bin")}
    diags = {crate: json.loads((evidence / f"diagnostics-{crate}.json").read_text())
             for crate in ("lib", "bin")}
    lib = diags["lib"]
    if (not any(p["maximum_block_count"] > 0 for p in lib["probes"]["server"])
            or not diags["bin"]["product_accepted_nonzero"]):
        raise ValueError("missing positive application profile counts in the byte-identical replay")
    if lib["product_accepted_nonzero"] <= lib["product_missing"] + lib["product_mismatched"]:
        raise ValueError("product library lookup failures dominate its accepted nonzero counts")
    elf = subprocess.check_output([readelf, "-h", "-l", "-d", "-SW", candidate], text=True)
    if not re.search(r"Machine:\s+AArch64", elf) or re.search(
        r"\bINTERP\b|\(NEEDED\)|\.symtab\b|llvm_(cov|prf)|\.debug_", elf
    ):
        raise ValueError("the candidate must be a stripped static AArch64 ELF")
    (evidence / "elf.txt").write_text(elf)
    manifest = {
        "approved": True, "build_kind": "Public v0.2.26 release configuration with fresh benchmark PGO",
        "revision": REVISION, "target": TARGET, "linkage": "static musl",
        "binary_sha256": executable_sha, "stripped_bytes": candidate.stat().st_size,
        "profile_sha256": profile_sha, "diagnostic_replay_sha256": executable_sha,
        "source_archive_sha256": archive_sha, "cargo_lock_sha256": lock_sha, "container": IMAGE,
        "rustc": "1.90.0 (1159e78c4 2025-09-14)", "host": TARGET, "llvm": "20.1.8",
        "cargo_command": f"cargo build --release --locked --bin litek8s --target {TARGET}",
        "release_profile": {"opt-level": 3, "debug": 0, "strip": "symbols"},
        "release_env": {"LITEK8S_RELEASE": "1", "CARGO_PROFILE_RELEASE_STRIP": "symbols",
                        "CARGO_TARGET_DIR": "/cache/pgo-musl", "CARGO_BUILD_JOBS": 7,
                        "LITEK8S_GIT_COMMIT": REVISION},
        "effective_rust_codegen": flags, "diagnostics": {crate: f"diagnostics-{crate}.json" for crate in diags},
        "pgo_status": "Byte-identical replay accepted nonzero hot application counts",
        "toolchain_evidence": "toolchain.txt", "elf_evidence": "elf.txt",
        "workflow_receipt": "../public/release.yml", "training_inputs": "../training-inputs.sha256",
        "training_profiles": "../../training/profiles.sha256",
        "training_origin": "Fresh benchmark captures of shim, worker, follower, standalone server and Raft leader",
        "training_role_weights": weights, "merge_evidence": "merge.log",
    }
    expected = evidence / "expected.sha256"
    checksum = f"{executable_sha}  litek8s\n"
    if expected.exists() and expected.read_text() != checksum:
        raise ValueError("existing approval names a different executable")
    expected.write_text(checksum)
    (evidence / "provenance.json").write_text(json.dumps(manifest, indent=2) + "\n")
    sys.path.insert(0, str(BENCH))
    import resource_summary
    resource_summary.check_approval(evidence, manifest)
    print(f"Approved {executable_sha}, profile {profile_sha}, "
          f"{lib['product_accepted_nonzero']} positive-count product library functions")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scratch", type=lambda path: Path(path).resolve())
    parser.add_argument("--readelf", default="llvm-readelf")
    args = parser.parse_args()
    qualify(args.scratch, args.readelf)
