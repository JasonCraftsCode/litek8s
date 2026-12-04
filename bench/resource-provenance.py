"""Verify the measured stripped ELF and record the sizes from its build."""

import argparse
import hashlib
import json
from pathlib import Path
import re


def record(binary, output, revision, archive):
    content = binary.read_bytes()
    sha = hashlib.sha256(content).hexdigest()
    elf = (output / "elf.txt").read_text()
    if "AArch64" not in elf or re.search(r"INTERP|\(NEEDED\)|\.debug_info | \.symtab ", elf):
        raise ValueError(f"expected a stripped, static AArch64 ELF in {binary}")
    details = {
        "revision": revision, "target": "aarch64-unknown-linux-musl", "linkage": "static musl",
        "binary_sha256": sha, "stripped_bytes": len(content), "stripped_mib": len(content) / 1024**2,
        "unstripped_bytes": None, "unstripped_mib": None,
    }
    if archive:
        checksums = dict(line.split()[::-1] for line in (output / "SHA256SUMS").read_text().splitlines())
        if checksums[archive.name] != hashlib.sha256(archive.read_bytes()).hexdigest():
            raise ValueError("upstream archive does not match its published checksum")
        details.update(archive_sha256=checksums[archive.name],
                       source="https://github.com/jairoFernandez/litek8s/releases/tag/v0.2.26",
                       workflow=f"https://github.com/jairoFernandez/litek8s/blob/{revision}/.github/workflows/release.yml")
    else:
        log = (output / "retail-build.log").read_text()
        debug_sha = re.search(r"^([a-f0-9]{64})\s+\S+/litek8s\.debug$", log, re.M)[1]
        expected = re.search(r"^([a-f0-9]{64})\s+\S+/litek8s$", log, re.M)[1]
        debug = int(re.search(r"^\s*(\d+)\s+\S+/litek8s\.debug$", log, re.M)[1])
        if expected != sha or ".debug_info" not in (output / "debug-sections.txt").read_text():
            raise ValueError("retail checksum or debug sections do not match the build")
        profile = (output / "profile.sha256").read_text().split()[0]
        if not re.search(r"^" + profile + r"\s+.*\.profdata$", log, re.M):
            raise ValueError("PGO profile checksum does not match the build")
        origin = ("new six-node and single-node training" if (output / "merge.log").exists()
                  else "retained revision-specific five-role training")
        details.update(
            toolchain={"rustc": log.splitlines()[0], "rust_host": "aarch64-unknown-linux-gnu",
                       "llvm": "20.1.8", "musl": "1.2.4-2",
                       "cc": re.search(r"^aarch64-linux-gnu-gcc.*$|^gcc.*$", log, re.M)[0]},
            release_flags=["--release", "--locked", "LITEK8S_RELEASE=1", "opt-level=3",
                           "debuginfo=2", "-Cprofile-use=<revision-specific profile>", "strip --strip-all"],
            profile_sha256=profile, unstripped_sha256=debug_sha,
            unstripped_bytes=debug, unstripped_mib=debug / 1024**2,
            profile_origin=origin,
        )
    (output / "provenance.json").write_text(json.dumps(details, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("revision")
    parser.add_argument("--archive", type=Path)
    args = parser.parse_args()
    record(**vars(args))
