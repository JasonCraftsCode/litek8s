#!/usr/bin/env python3
"""Recheck the archived trial inventory and signed VM observations offline."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
KVM = HERE.parents[2] / "extensions/actors/src/environment/kvm"
# These pins are for replay of the historical trial only. They never enroll
# a new host, authorize a build, or confer authority to publish a change.
D3 = "1193e8bb/offline/"
TRIALS = (
    (D3 + "d3", "-audit", "audit.py",
     "8b686a1ed4c020fc3449b96729b44d3edffa897633603cdcf7ff0d2c5a38d335",
     "9e3dfc64ee3504b2958f55f7a3495d70ae4638cade41eec9c62a2f1ab524f174",
     "0936cc2dbcdb06b645a38ec4c99339ebbf3e8d95e0a90f593acb8c0465445b0d"),
    ("73ff7d10/resources", ".audit", "resources.py",
     "2c07c455f0a09b8c89efef1618581c3a1d585144ba3e31e683e85a55342bd1d9",
     "a5e68d5b217e1e4d674ea8bf757707c024dfdb44e83726f31cdf0aec7acfbff7", None),
    (D3 + "paired", "-audit", "audit_repository.py",
     "77403f9a577a613a6261655813fd1fe97146a298e652cd646fd4e516bdbd5872",
     "30b8cc210e1d6f1ac7b7a5a96d477a2df78a297fe5ef9648c7a04d022a7a4746",
     "6d9f131af5c3516ab775b1d9c145c158132e27299a2dd3101da5754f1f5fe30d"),
)


def inventory():
    manifest = HERE / "SHA256SUMS"
    actual = {"./" + path.relative_to(HERE).as_posix(): path for path in HERE.rglob("*")
              if path.is_file() and path != manifest}
    for line in manifest.read_text().splitlines():
        digest, name = line.split("  ", 1)
        path = actual.pop(name, None)
        if path is None or path.is_symlink() or sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError(f"missing, repeated or changed evidence {name}")
    if actual:
        raise ValueError(f"unlisted evidence {sorted(actual)}")


def verify(openssl):
    inventory()
    for name, suffix, script, pin, supervisor, source in TRIALS:
        path = HERE / "fedora" / name
        args = [sys.executable, "-B", str(KVM / script)]
        if script == "resources.py":
            args.append("--audit")
        args.extend([str(path) + ".json", "--openssl", str(openssl),
                     "--approved", pin, "--supervisor-key", supervisor])
        if source:
            args.extend(["--source-key", source])
        observed = json.loads(subprocess.check_output(args, timeout=60))
        expected = json.loads(Path(str(path) + suffix + ".json").read_bytes())
        if observed != expected or observed.get("siteQualified") is not False or observed.get("publicationAuthorized") is not False:
            raise ValueError(f"unexpected historical verdict for {name}")
        print("Verified", name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--openssl", required=True, type=Path)
    verify(parser.parse_args().openssl.resolve(strict=True))
