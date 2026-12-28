"""Check a benchmark executable against a trusted release qualification and LLVM replay."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import sys

HERE = Path(__file__).resolve().parent
DEFAULT_RECEIPT = HERE / "results/2026-12-04-feature-ablation/qualification/spec14-retail-receipt.json"
PUBLIC_RECORD = HERE / "results/2026-12-04-matched-resource/raw/build/public/provenance.json"
ARM64 = "aarch64-unknown-linux-musl"
AMD64 = "x86_64-unknown-linux-musl"


def verify(binary_sha, receipt, revision=None, target=ARM64):
    """Return the approved SHA or raise before the benchmark provisions a guest."""
    record = json.loads(receipt.read_text())
    approved = record["binary_sha256"]
    if binary_sha != approved or not re.fullmatch(r"[0-9a-f]{64}", approved):
        raise ValueError(f"candidate SHA-256 {binary_sha} differs from approved {approved}")
    source = record["source_revision"]
    if not re.fullmatch(r"[0-9a-f]{40}", source) or (revision and source != revision):
        raise ValueError(f"release source revision {source} differs from the requested revision")
    size_release = record["opt_level"] == "s" and record.get("codegen_units") == 1
    if (record["cargo_profile"] != "release" or (record["opt_level"] != 3 and not size_release)
            or target not in (ARM64, AMD64) or record["target"] != target):
        raise ValueError(f"qualification must identify the optimized {target} release configuration")

    # The release build and the compiler replay have separate identity records.
    # Both must refer to the candidate. A profile hash alone only identifies an input.
    def evidence(key):
        return (receipt.parent / record[key]).read_text()

    profile = record["profile_sha256"]
    if not re.fullmatch(r"[0-9a-f]{64}", profile):
        raise ValueError("missing PGO profile identity")
    provenance = evidence("release_provenance")
    lines = set(provenance.splitlines())
    if (target == AMD64 or size_release) and not {
            f"host: {target}", f"{profile}  {target}.profdata"}.issubset(lines):
        raise ValueError(f"missing native {target} compiler or profile identity")
    if size_release and not {"opt-level=s", "codegen-units=1"}.issubset(lines):
        raise ValueError("release provenance lacks the size-optimized code generation settings")
    for value in (source, approved, profile):
        if not re.search(r"^" + value + r"(?:\s|$)", provenance, re.M):
            raise ValueError(f"release provenance lacks {value}")
    replay = evidence("replay_identity").splitlines()
    if not replay or not replay[0].startswith(approved + "  "):
        raise ValueError("LLVM replay output differs from the qualified executable")
    probe = evidence("llvm_probe").splitlines()
    if not probe or probe[0] != "pgo-view-counts: " + record["hot_symbol"]:
        raise ValueError("missing LLVM profile-use output for the qualified hot function")
    for line in probe[1:]:
        if line == "block-frequency-info: " + record["hot_symbol"]:
            continue
        if not line.lstrip().startswith("-"):
            break
        count = re.search(r"\bcount = (\d+)\s*$", line)
        if count and int(count[1]) > 0:
            return approved
    raise ValueError("LLVM probe lacks an accepted nonzero block count")


def benchmark_identity(binary_sha, receipt=None, revision=None, target=ARM64):
    if receipt is None:
        if target != ARM64:
            raise ValueError("an explicit receipt is required for x86_64")
        public = json.loads(PUBLIC_RECORD.read_text())
        if revision == public["revision"] and binary_sha == public["binary_sha256"]:
            print("Verified Public v0.2.26 as shipped (without PGO)", file=sys.stderr)
            return binary_sha
        receipt = DEFAULT_RECEIPT
    return verify(binary_sha, receipt, revision, target)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--target", choices=(ARM64, AMD64), default=ARM64)
    parser.add_argument("--receipt", type=Path, default=os.environ.get("BENCH_RETAIL_PGO_RECEIPT"),
                        help="independently reviewed PGO receipt (default: qualified Spec 14 release)")
    parser.add_argument("--revision", default=os.environ.get("BENCH_EXPECTED_SOURCE_REVISION") or
                        os.environ.get("LITEK8S_COMMIT"), help="expected full source commit")
    args = parser.parse_args()
    try:
        sha = hashlib.sha256(args.binary.read_bytes()).hexdigest()
        print(benchmark_identity(sha, args.receipt, args.revision, args.target))
    except (OSError, ValueError, KeyError, TypeError) as exc:
        sys.exit(f"release preflight failed: {exc}")


if __name__ == "__main__":
    main()
