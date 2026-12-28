#!/usr/bin/env python3
"""Record additional linker hits from a three-voter instrumented workload."""

import argparse
import hashlib
import subprocess
import tempfile
from pathlib import Path

from order import read_profile, write_coverage


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--llvm-profdata", type=Path, required=True)
    parser.add_argument("--profile", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("raw", type=Path, nargs=3)
    args = parser.parse_args()
    if len({path.resolve() for path in args.raw}) != 3:
        parser.error("supply a distinct profile from each voter")
    digest = hashlib.sha256(args.profile.read_bytes()).hexdigest()
    base = read_profile(args.llvm_profdata, args.profile)
    with tempfile.TemporaryDirectory() as temp:
        merged = Path(temp) / "workload.profdata"
        subprocess.run([args.llvm_profdata, "merge", "-o", merged, *args.raw], check=True)
        workload = read_profile(args.llvm_profdata, merged)
    args.output.mkdir(parents=True, exist_ok=True)
    path = args.output / (digest + ".gz")
    write_coverage(base, workload, path)
    print(path)


if __name__ == "__main__":
    main()
