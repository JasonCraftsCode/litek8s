"""Combine verified local server counters. Never replace a checked-in release profile."""

import argparse
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import re
import subprocess


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def merge(tool, release, single, rollout, output):
    def show(path, *flags):
        return subprocess.check_output([tool, "show", *flags, path], text=True)

    def counts(path):
        match = re.search(r"^Total count: ([1-9][0-9]*)$", show(path), re.MULTILINE)
        if not match:
            raise ValueError(f"no execution counts in {path}")
        return int(match[1])

    inputs = {"release": release, "single": single, "rollout": rollout}
    totals = {name: counts(path) for name, path in inputs.items()}
    if len({digest(path) for path in inputs.values()}) != len(inputs):
        raise ValueError("duplicate profile inputs")
    result = {"inputs": {name: {"sha256": digest(path), "counts": totals[name]} for name, path in inputs.items()}}
    for name, path in (("single", single), ("rollout", rollout)):
        covered = show(path, "--covered").splitlines()
        if not any("7litek8s4kube" in symbol for symbol in covered):
            raise ValueError(f"no server coverage in {path}")
        verdict = any("7rollout11application" in symbol and "6Report7verdict" in symbol for symbol in covered)
        if verdict != (name == "rollout"):
            raise ValueError(f"unexpected rollout verdict coverage in {path}")
        result["inputs"][name]["rollout_verdict_covered"] = verdict
    output.mkdir(exist_ok=False)
    for variant, shares in (("trained", {"single": 3, "rollout": 1}),
                            ("blend", {"release": 6, "single": 3, "rollout": 1})):
        ratios = {key: Fraction(share, totals[key]) for key, share in shares.items()}
        weights = {key: round(10 * ratio / min(ratios.values())) for key, ratio in ratios.items()}
        args = [f"--weighted-input={weight},{inputs[key]}" for key, weight in weights.items()]
        final = output / f"{variant}.profdata"
        subprocess.run([tool, "merge", "-o", final, *args], check=True)
        expected = sum(totals[key] * weight for key, weight in weights.items())
        actual = counts(final)
        if actual != expected:
            raise ValueError(f"unexpected count after merge, {actual} vs {expected}")
        result[variant] = {"sha256": digest(final), "counts": actual, "weights": weights}
    (output / "profiles.json").write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for arg in ("tool", "release", "single", "rollout", "output"):
        cli.add_argument(arg, type=Path)
    merge(**vars(cli.parse_args()))
