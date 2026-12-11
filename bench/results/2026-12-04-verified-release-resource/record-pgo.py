"""Record the release input checksums and approve a byte-identical LLVM replay."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import shlex
import subprocess
import tarfile


STUDY = Path(__file__).resolve().parent
TARGET = "aarch64-unknown-linux-musl"
SPECS = {
    "pre": ("9957e58db63f89eb5461bc0b66014456870ce702", "release configuration + PGO reconstruction"),
    "spec12": ("5e3332fc440edd86df1f4e0ffa89d8fee2098add", "historically qualified PGO build"),
    "spec13": ("1e80735971d5f102289ea84c32c147424a2802bb", "historically qualified PGO build"),
    "spec14": ("bf8ac05827df3c000d6aebf3bda29e7758b7438f", "qualified retail release"),
}


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def archive_entry(receipt, filename):
    return next(line.split()[0] for line in receipt.splitlines()
                if len(line.split()) == 2 and line.split()[1].removeprefix("./") == filename)


def compiler_args(path, profile):
    args = shlex.split(path.read_text())
    index = args.index("--target")
    codegen = [args[i + 1] for i, arg in enumerate(args) if arg == "-C"]
    codegen += [arg[2:] for arg in args if arg.startswith("-C") and len(arg) > 2]
    expected = profile if profile.startswith("/") else f"/work/target/musl/pgo-profiles/{profile}.profdata"
    if (args[index + 1] != TARGET or f"profile-use={expected}" not in codegen
            or not {"opt-level=3", "strip=symbols"}.issubset(codegen)
            or any("profile-generate" in arg or "instrument-coverage" in arg or "debuginfo=" in arg for arg in codegen)):
        raise ValueError(f"unexpected effective compiler arguments in {path}")
    return codegen


def record(key, scratch, readelf):
    revision, kind = SPECS[key]
    directory = STUDY / "raw/build" / key
    inputs = scratch / "bin" / key
    binary = inputs / "litek8s"
    profile = inputs / "kubernetes.profdata"
    archive = scratch / "source" / f"{key}.tar.gz"
    actual_sha, profile_sha, archive_sha = sha(binary), sha(profile), sha(archive)
    replay_sha = sha(inputs / "litek8s-diagnose")
    if replay_sha != actual_sha:
        raise ValueError(f"{key} diagnostic replay did not reproduce the candidate")
    if key == "pre":
        original = (directory / "native-optimized-build.sha256").read_text()
        if (actual_sha, profile_sha) != tuple(archive_entry(original, name) for name in (
            "optimize", "kubernetes.profdata"
        )):
            raise ValueError("Pre-Spec 12 artifact differs from the initial native build or profile")
    if key in {"spec12", "spec13"}:
        historical = (directory / "historical-SHA256SUMS").read_text()
        if (actual_sha, profile_sha, archive_sha) != tuple(archive_entry(historical, name) for name in (
            "litek8s", "kubernetes.profdata", "source.tgz"
        )) or (directory / "historical-revision.txt").read_text().strip() != revision:
            raise ValueError(f"{key} inputs do not match the retained historical receipts")
    if key == "spec14":
        if (actual_sha, profile_sha, archive_sha) != (
            "21f79f2ad53cccbafdc69382114dd0fe20f5a1cdc451c3e1dd7fb5ff74e8f1bf",
            "6a5cff9bbe91f3cc20c6a3e745af60537051c222dbc30457e778a4eb4c86d937",
            "23c09b49d53f8f352abc0822f77e6bc8dc17c4a3373c162ad333bd74cd0c3a9c",
        ):
            raise ValueError("Spec 14 inputs differ from the retained release qualification")

    toolchain = scratch / ("pre-diagnose-build.log" if key == "pre" else f"{key}-build.log")
    prelude = toolchain.read_text(errors="replace").splitlines()
    image, source, lock = prelude[:3]
    if archive_sha not in source or f"host: {TARGET}" not in prelude or "architecture=arm64" not in image:
        raise ValueError(f"{key} source archive or native builder has the wrong identity")
    with tarfile.open(archive) as snapshot:
        lockfile = snapshot.extractfile("Cargo.lock").read()
        if snapshot.pax_headers.get("comment") != revision or hashlib.sha256(lockfile).hexdigest() != lock.split()[0]:
            raise ValueError(f"{key} archive revision or lockfile differs from the native replay")
    end = next(index for index, line in enumerate(prelude) if line.endswith("  /results/kubernetes.profdata"))
    if prelude[end].split()[0] != profile_sha:
        raise ValueError(f"{key} compiler replay used a different profile")
    (directory / "toolchain.txt").write_text("\n".join(prelude[:end + 1]) + "\n")

    applied = {}
    codegen = {}
    for crate in ("lib", "bin"):
        applied[crate] = json.loads((directory / f"diagnostics-{crate}.json").read_text())
        codegen[crate] = compiler_args(directory / f"rustc-{crate}.txt",
                                       profile_sha if key == "spec14" else "/results/kubernetes.profdata")
    if not applied["lib"]["probes"]["server"] or not applied["bin"]["product_accepted_nonzero"]:
        raise ValueError(f"{key} lacks positive-count hot product evidence")
    if applied["lib"]["product_accepted_nonzero"] <= (
        applied["lib"]["product_missing"] + applied["lib"]["product_mismatched"]
    ):
        raise ValueError(f"{key} missing and mismatched product lookups dominate accepted nonzero lookups")

    elf = subprocess.check_output([readelf, "-h", "-l", "-d", "-SW", binary], text=True)
    if not re.search(r"Machine:\s+AArch64", elf) or re.search(
        r"\bINTERP\b|\(NEEDED\)|\.symtab\b|__llvm_(cov|prf)|\.debug_", elf
    ):
        raise ValueError(f"{key} ELF must be stripped static ARM64 without generation instrumentation")
    (directory / "elf.txt").write_text(elf)

    receipt = {
        "approved": True, "build_kind": kind, "revision": revision, "target": TARGET, "linkage": "static musl",
        "binary_sha256": actual_sha, "stripped_bytes": binary.stat().st_size,
        "profile_sha256": profile_sha, "diagnostic_replay_sha256": replay_sha,
        "source_archive_sha256": archive_sha, "cargo_lock_sha256": lock.split()[0],
        "container": "docker.io/library/rust@sha256:b4b54b176a74db7e5c68fdfe6029be39a02ccbcfe72b6e5a3e18e2c61b57ae26",
        "rustc": "1.90.0 (1159e78c4 2025-09-14)", "host": TARGET, "llvm": "20.1.8",
        "linker": "native cc (Alpine GCC 14.2.0) / GNU ld 2.44",
        "cargo_command": "dev/cargo build --release --locked" if key == "spec14" else
                         f"cargo build --release --locked --bin litek8s --target {TARGET}",
        "release_profile": {"opt-level": 3, "debug": 0, "strip": "symbols"},
        "release_env": {
            "LITEK8S_RELEASE": "1", "CARGO_PROFILE_RELEASE_STRIP": "symbols",
            "CARGO_TARGET_DIR": "/work/target/musl" if key == "spec14" else "/cache/pgo-musl",
            "CARGO_BUILD_JOBS": 10 if key == "spec14" else 7,
            **({} if key == "spec14" else {"LITEK8S_GIT_COMMIT": revision}),
        },
        "effective_rust_codegen": codegen,
        "training_origin": {
            "pre": "Exact-source worker, single-node and leader workload from Pre-Spec 12. "
                   "Standalone shim and follower training scenarios were introduced later.",
            "spec12": "Retained ARM64 shim, worker, follower, single-node and leader training with 5:4:3:2:1 weighting.",
            "spec13": "Retained ARM64 five-role training with 5:4:3:2:1 weighting plus admission and resize exercise.",
            "spec14": "Qualified five-role ARM64 profile from the retained HPA-enabled release training run.",
        }[key],
        "pgo_status": "Nonzero application counts accepted in a byte-identical diagnostic replay",
        "diagnostics": {crate: f"diagnostics-{crate}.json" for crate in applied},
        "toolchain_evidence": "toolchain.txt", "elf_evidence": "elf.txt", "workflow_receipt": "release.yml",
    }
    (directory / "expected.sha256").write_text(f"{actual_sha}  litek8s\n")
    (directory / "provenance.json").write_text(json.dumps(receipt, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("row", choices=SPECS)
    parser.add_argument("scratch", type=Path)
    parser.add_argument("--readelf", default="llvm-readelf")
    args = parser.parse_args()
    record(args.row, args.scratch, args.readelf)
