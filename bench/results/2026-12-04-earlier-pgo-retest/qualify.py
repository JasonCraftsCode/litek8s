"""Approve a stripped native ARM64 build with byte-identical LLVM replay evidence."""

import argparse
import gzip
import hashlib
import json
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tarfile

HERE = Path(__file__).resolve().parent
BENCH = HERE.parents[1]
ORIGINAL = HERE.parent / "2026-12-04-verified-release-resource"
SPEC14 = HERE.parent / "2026-12-04-spec14-leader-pgo"
FIXTURE_REVISION = "bf8ac05827df3c000d6aebf3bda29e7758b7438f"


def sha(path):
    with path.open("rb") as stream:
        digest = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
        return digest.hexdigest()


def write_json(path, data):
    path.write_text(json.dumps(data, indent=2) + "\n")


def qualify(key, scratch, readelf, profdata):
    results = HERE / key
    build = results / f"raw/build/{key}-refresh"
    control = ORIGINAL / "raw/build" / key
    manifest = json.loads((control / "provenance.json").read_text())
    archive = BENCH.parent / "target/verified-release-resource/source" / f"{key}.tar.gz"
    lock_sha = manifest["cargo_lock_sha256"]
    archive_sha = manifest["source_archive_sha256"]
    with tarfile.open(archive) as source:
        lock = source.extractfile("Cargo.lock")
        if (source.pax_headers.get("comment") != manifest["revision"]
                or hashlib.sha256(lock.read()).hexdigest() != lock_sha or sha(archive) != archive_sha):
            raise ValueError("native build source revision or lockfile differs from the pinned archive")

    artifact = scratch / "bin" / f"{key}-refresh" / "litek8s"
    executable_sha = sha(artifact)
    profile_sha = sha(scratch / "roles/kubernetes.profdata")
    for mode in ("optimize", "diagnose"):
        log = scratch / f"{mode}-build.log"
        lines = log.read_text(errors="replace").splitlines()
        profile_line = f"{profile_sha}  /results/kubernetes.profdata"
        if (manifest["container"].split("@")[1] not in lines[0] or "architecture=arm64" not in lines[0]
                or archive_sha != lines[1].split()[0] or lock_sha != lines[2].split()[0]
                or f"rustc {manifest['rustc']}" not in lines or f"host: {manifest['host']}" not in lines
                or f"LLVM version: {manifest['llvm']}" not in lines
                or profile_line not in lines):
            raise ValueError(f"{mode} toolchain or pinned build input identity differs")
        if (sha(artifact.with_name(f"litek8s-{mode}")) != executable_sha
                or f"{executable_sha}  /evidence/litek8s-{mode}" not in lines):
            raise ValueError(f"{mode} did not reproduce the candidate's measured bytes")
        if mode == "diagnose":
            (build / "toolchain.txt").write_text("\n".join(lines[:lines.index(profile_line) + 1]) + "\n")
        with log.open("rb") as stream, gzip.open(build / f"{mode}-build.log.gz", "wb") as output:
            shutil.copyfileobj(stream, output)

    elf = subprocess.check_output([readelf, "-h", "-l", "-d", "-SW", artifact], text=True)
    if not re.search(r"Machine:\s+AArch64", elf) or re.search(
        r"\bINTERP\b|\(NEEDED\)|\.symtab\b|llvm_(cov|prf)|\.debug_", elf
    ):
        raise ValueError("the measured executable must be a stripped static AArch64 ELF")
    (build / "elf.txt").write_text(elf)

    compiler_args = runpy.run_path(str(ORIGINAL / "record-pgo.py"))["compiler_args"]
    effective = {kind: compiler_args(build / f"rustc-{kind}.txt", "/results/kubernetes.profdata")
                 for kind in ("lib", "bin")}
    diagnostics = {kind: json.loads((build / f"diagnostics-{kind}.json").read_text())
                   for kind in ("lib", "bin")}
    library, binary = diagnostics["lib"], diagnostics["bin"]
    if (not library["probes"]["server"] or not binary["product_accepted_nonzero"]
            or library["product_accepted_nonzero"] <= library["product_missing"] + library["product_mismatched"]):
        raise ValueError("insufficient evidence of matching hot application code")
    leader_evidence = runpy.run_path(str(SPEC14 / "qualify.py"))["leader_evidence"]
    write_json(build / "leader-profile-use.json",
               leader_evidence(scratch, profdata, build, build / "merge.log"))

    shutil.copyfile(control / "release.yml", build / "release.yml")
    control_copy = results / "raw/build" / key
    shutil.copytree(control, control_copy, dirs_exist_ok=True)
    control_binary = scratch / "bin" / key / "litek8s"
    control_binary.parent.mkdir(exist_ok=True)
    if sha(scratch / "roles/stock") != manifest["binary_sha256"]:
        raise ValueError("control executable differs from its qualification")
    if not control_binary.exists():
        shutil.copy2(scratch / "roles/stock", control_binary)
    expected = build / "expected.sha256"
    if expected.exists() and expected.read_text().split() != [executable_sha, "litek8s"]:
        raise ValueError("the candidate differs from the previously approved executable")
    manifest.update(
        build_kind="release configuration + fresh five-role PGO reconstruction",
        binary_sha256=executable_sha,
        profile_sha256=profile_sha,
        stripped_bytes=artifact.stat().st_size,
        diagnostic_replay_sha256=executable_sha,
        effective_rust_codegen=effective,
        training_origin="Fresh historical shim, worker and follower workloads plus matched single-node server and instrumented six-node Raft leader",
        training_harness_revision=FIXTURE_REVISION,
        training_inputs="../training-inputs.sha256",
        training_profiles="../../training/profiles.sha256",
        leader_profile_evidence="leader-profile-use.json",
        pgo_status="Byte-identical native diagnostic replay accepted hot server and Raft leader counts",
    )
    expected.write_text(f"{executable_sha}  litek8s\n")
    write_json(build / "provenance.json", manifest)
    print(f"{key} approved {executable_sha} with profile {profile_sha}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", choices=("pre", "spec12", "spec13"))
    parser.add_argument("scratch", type=lambda path: Path(path).resolve())
    parser.add_argument("--readelf", default="llvm-readelf")
    parser.add_argument("--profdata", default="llvm-profdata")
    args = parser.parse_args()
    qualify(args.release, args.scratch, args.readelf, args.profdata)
