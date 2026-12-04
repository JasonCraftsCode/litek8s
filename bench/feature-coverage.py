#!/usr/bin/env python3
"""Summarize LLVM source coverage from a litek8s benchmark process."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
# Direct implementation modules. Shared dispatchers remain visible in the full LLVM profile.
MODULES = {
    "CSI": ("agent/csi/", "controllers/csi.rs"),
    "etcd": ("etcd/",),
    "CRI": ("agent/cri.rs", "agent/cri/"),
    "DRA": ("agent/dra/", "controllers/dra.rs", "controllers/dra/"),
    "HPA": ("controllers/hpa/",),
    "/scale": ("server/scale.rs",),
    "RolloutPolicy": ("controllers/rollout.rs",),
}
# Operations that require an actual consumer on the bundled no-feature fixture.
# Resolve names against the matched source so that moving a function is harmless,
# and fail if its executable line disappears from the coverage map.
OPERATIONS = {
    "agent/csi/mod.rs": ("run", "connect_driver", "publish", "unpublish"),
    "controllers/csi.rs": ("reconcile_claim", "reconcile_volume"),
    "etcd/mod.rs": ("open_inner", "open_watch"),
    "agent/cri.rs": ("run_sandbox", "run_container"),
    "agent/dra/mod.rs": ("run", "prepare", "rpc"),
    "controllers/dra.rs": ("choose", "reserve", "reconcile_claim"),
    "controllers/hpa/mod.rs": ("reconcile",),
    "server/scale.rs": ("scale", "load_scale", "update_hpa_scale", "write_scale"),
    "controllers/rollout.rs": ("reconcile_at",),
}
CONTROLS = {"controllers/deployment.rs": ("reconcile",), "agent/crun/mod.rs": ("run_container",)}
# The clean WAL/crun fixture still checks resource types, protects old state
# and initializes empty HPA controller state. Everything else is unexpected.
IDLE_HELPERS = {
    "controllers/csi.rs": {
        "verify_disabled", "claims", "pod_protected", "assignment_annotation",
        "prepare_volume_assignment", "remove_assignment", "preserve_assignment",
        "publication_keys", "restore_publication_annotations", "retain_pod_cleanup",
    },
    "etcd/mod.rs": {"validate_data_dir"},
    "etcd/multi.rs": {"current_term"},
    "controllers/dra.rs": {
        "list", "has_claims", "validate_pod", "has_finalizer", "pod_protected", "verify_disabled",
    },
    "controllers/dra/api.rs": {"versioned"},
    "controllers/hpa/api.rs": {"versioned"},
    "controllers/hpa/mod.rs": {"default"},
}
FN = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+(\w+)")

def command(args):
    proc = subprocess.run(args, capture_output=True, text=True)
    if proc.stderr:
        print(proc.stderr, file=sys.stderr, end="")
    if proc.returncode or re.search(r"mismatch|malformed|out of date", proc.stderr, re.I):
        raise RuntimeError(f"coverage command failed or rejected data: {args[0]}")
    return proc.stdout

def llvm_tool(name):
    override = os.environ.get(name.upper().replace("-", "_"))
    if override:
        return override
    if shutil.which("rustc"):
        info = command(["rustc", "-vV"])
        host = re.search(r"^host: (.+)$", info, re.M).group(1)
        path = Path(command(["rustc", "--print", "sysroot"]).strip()) / "lib/rustlib" / host / "bin" / name
        if path.is_file():
            return str(path)
    if shutil.which(name):
        return name
    raise RuntimeError(f"Install matching llvm-tools-preview or set {name.upper().replace('-', '_')}")

def group(path):
    for feature, paths in MODULES.items():
        if any(path == spec or (spec.endswith("/") and path.startswith(spec)) for spec in paths):
            return feature
    return None

def ranges(numbers):
    result = []
    for n in sorted(numbers):
        if result and result[-1][1] + 1 == n:
            result[-1][1] = n
        else:
            result.append([n, n])
    return result

def collect(binary, profile):
    cov = llvm_tool("llvm-cov")
    base = [cov, "export", str(binary), "-instr-profile", str(profile)]
    inventory = json.loads(command(base + ["-summary-only"]))["data"][0]["files"]
    sources = {}
    for f in inventory:
        match = re.search(r"(?:^|/)src/kube/(.+)$", f["filename"])
        if match and (group(match[1]) or match[1] in CONTROLS):
            if match[1] in sources.values():
                raise ValueError(f"Ambiguous source mapping for {match[1]}")
            sources[f["filename"]] = match[1]
    if not sources:
        raise ValueError("No litek8s coverage maps found in this executable")
    records = {}
    for line in command(base + ["-format=lcov", *sources]).splitlines():
        if line.startswith("SF:"):
            path = sources[line[3:]]
            records[path] = {}
        elif line.startswith("DA:"):
            lineno, count, *_ = line[3:].split(",")
            records[path][int(lineno)] = int(count)
    return records

def summarize(records):
    features = {name: {"covered": 0, "mapped": 0, "files": {}} for name in MODULES}
    checks = {}
    for path, counts in records.items():
        expected = set(OPERATIONS.get(path, ()) + CONTROLS.get(path, ()))
        found = set()
        touched = [n for n, count in counts.items() if count]
        entries = []
        source = (ROOT / "src/kube" / path).read_text().splitlines()
        for n, count in sorted(counts.items()):
            name = FN.match(source[n - 1])
            if not name:
                continue
            fn = name[1]
            if fn in expected:
                if fn in found:
                    raise ValueError(f"Ambiguous monitored function {path}::{fn}")
                found.add(fn)
                checks[path + "::" + fn] = count
            if count:
                entries.append({"name": fn, "line": n, "count": count})
        if expected - found:
            raise ValueError(f"Missing mapped functions in {path}: {sorted(expected - found)}")
        feature = group(path)
        if feature:
            row = features[feature]
            row["covered"] += len(touched)
            row["mapped"] += len(counts)
            row["files"][path] = {"covered": len(touched), "mapped": len(counts),
                                  "executed_ranges": ranges(touched), "hit_declarations": entries}
    missing = (OPERATIONS.keys() | CONTROLS.keys()) - records.keys()
    if missing or not all(row["mapped"] for row in features.values()):
        raise ValueError(f"Incomplete feature coverage maps. Missing files: {sorted(missing)}")
    return features, checks

def digest(path):
    with path.open("rb") as f:
        h = hashlib.sha256()
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary", type=Path)
    p.add_argument("raw", type=Path, nargs="+")
    p.add_argument("--output", required=True, type=Path)
    p.add_argument("--check-unused", action="store_true",
                   help="check a completed bundled crun Deployment workload with no optional resources")
    args = p.parse_args()
    with tempfile.TemporaryDirectory() as d:
        profile = Path(d) / "merged.profdata"
        command([llvm_tool("llvm-profdata"), "merge", "-sparse", *args.raw, "-o", profile])
        features, checks = summarize(collect(args.binary, profile))
    problems = []
    if args.check_unused:
        for feature in features.values():
            for path, file in feature["files"].items():
                if not file["covered"]:
                    continue
                if path not in IDLE_HELPERS:
                    problems.append(f"unexpected execution in {path} ({file['covered']} lines)")
                    continue
                for fn in file["hit_declarations"]:
                    if fn["name"] not in IDLE_HELPERS[path]:
                        problems.append(f"unexpected execution {path}::{fn['name']} on line {fn['line']}")
        for key, count in checks.items():
            path, _ = key.split("::")
            if path in CONTROLS and not count:
                problems.append(f"missing workload control {key}")
    report = {"binary_sha256": digest(args.binary), "profiles": [
        {"name": raw.name, "sha256": digest(raw)} for raw in args.raw],
        "features": features, "entry_line_counts": checks,
        "checked_unused": args.check_unused, "violations": problems}
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    for name, row in features.items():
        print(f"{name:14} {row['covered']:5} / {row['mapped']:5} executable lines")
    if problems:
        print("\n".join(problems), file=sys.stderr)
        return 1
    return 0

if __name__ == "__main__":
    sys.exit(main())
