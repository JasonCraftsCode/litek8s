#!/usr/bin/env python3
"""Verify release artifacts against a site-selected source and signer, without executing them."""
import argparse
import hashlib
from pathlib import Path
import re
import subprocess
import sys

PROGRAMS = ("litek8s-actors", "helm-adapter", "site-verifier", "notify", "timeline")


def validate(folder, architecture, repository, tag, commit):
    if not (architecture in ("amd64", "arm64") and re.fullmatch(r"[\w.-]+/[\w.-]+", repository, re.ASCII)
            and not any(p in (".", "..") for p in repository.split("/"))
            and re.fullmatch(r"actors-v[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?", tag)
            and re.fullmatch(r"[0-9a-f]{40}", commit)):
        raise ValueError("invalid site policy")
    expected = {f"{program}-linux-{architecture}" for program in PROGRAMS}
    expected.update({"verify_host.py", f"actors-{architecture}.tar.gz"})
    names = expected | {"SHA256SUMS"}
    if folder.is_symlink() or {p.name for p in folder.iterdir()} != names:
        raise ValueError("expected a dedicated directory with exactly one architecture")
    for name in names:
        path = folder / name
        if path.is_symlink() or not path.is_file() or path.stat().st_size == 0:
            raise ValueError("expected nonempty regular files")
    manifest = folder / "SHA256SUMS"
    if manifest.stat().st_size > 4096:
        raise ValueError("invalid manifest size")
    remaining = set(expected)
    for line in manifest.read_text(encoding="ascii").splitlines():
        sha, _, name = line.partition("  ")
        if name not in remaining or not re.fullmatch("[0-9a-f]{64}", sha):
            raise ValueError("unrecognized or repeated entry")
        remaining.remove(name)
        with (folder / name).open("rb") as stream:
            digest = hashlib.sha256()
            for block in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(block)
        if digest.hexdigest() != sha:
            raise ValueError(f"checksum mismatch for {name}")
    if remaining:
        raise ValueError("incomplete checksum list")
    for name in sorted(names):
        subprocess.run(["gh", "attestation", "verify", str((folder / name).absolute()),
                        "--repo", repository, "--signer-workflow", repository + "/.github/workflows/actors.yml",
                        "--source-ref", "refs/tags/" + tag, "--source-digest", commit],
                       check=True, stdin=subprocess.DEVNULL, timeout=90)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    for flag in ("architecture", "repository", "tag", "commit"):
        parser.add_argument("--" + flag, required=True)
    args = parser.parse_args()
    try:
        validate(args.directory, args.architecture, args.repository, args.tag, args.commit)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"refusing actor release: {error}")
