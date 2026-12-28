"""Run five rounds of matched six-node and single-node benchmarks."""

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import subprocess

import resource_summary as summary

HERE = Path(__file__).resolve().parent


def pending_trials(root, key, topologies, round_numbers, windows):
    pending = {}
    for topology in topologies:
        for number in round_numbers:
            parent = root / "raw/trials" / topology / key / f"round-{number:02}"
            completed = [attempt for path in parent.glob("*/attempt.json")
                         if (attempt := summary.read(path))["status"] == "completed"]
            if any(attempt.get(field, default) != windows[field]
                   for attempt in completed for field, default, _ in summary.TIMING.values()):
                raise RuntimeError(f"completed trial in {parent} used different sampling windows")
            if not completed:
                pending[topology, number] = parent
    return pending


def run_matrix(root, binaries, work, verified=False, builds=None, topologies=None, rounds=5,
               releases=None, comparison_baseline=None, **timing):
    releases = summary.RELEASES if releases is None else releases
    env = {**os.environ, "BENCH_WORK": str(work), "BENCH_VM_ARCH": "arm64",
           "BENCH_RESOURCE_TRIAL": "1", "BENCH_RESOURCE_MEASUREMENT": "1",
           "BENCH_LAN_PORT": "58200", "PORT_KUBECRUN": "22680"}
    windows = summary.trial_timing(**timing)
    env.update({"BENCH_" + name.upper(): str(windows[field]) for name, (field, _, _) in summary.TIMING.items()})
    for flag in ["BENCH_TRAIN_PROFILES", "BENCH_VERIFY_HPA", "BENCH_LAN_MCAST",
                 "BENCH_EXPECTED_BINARY_SHA256", "BENCH_EXPECTED_SHIM_SHA256", "BENCH_TRAIN_LEADER_STOCK"]:
        env.pop(flag, None)
    for node in ["kubecrun", *(f"lk{i}" for i in range(1, 7))]:
        if env.get(f"BENCH_HOST_{node}"):
            raise RuntimeError(f"the matched fixture requires a disposable local VM for {node}")
    inputs = {}
    for key, (_, revision) in releases.items():
        if builds and key not in builds:
            continue
        receipt = root / "raw/build" / key / "provenance.json"
        provenance = summary.read(receipt) if receipt.exists() else {}
        if verified and not provenance.get("approved"):
            continue
        binary = binaries / key / "litek8s"
        sha = provenance["binary_sha256"]
        if verified:
            summary.check_approval(receipt.parent, provenance)
        if provenance["revision"] != revision or hashlib.sha256(binary.read_bytes()).hexdigest() != sha:
            raise RuntimeError(f"{key} retail binary checksum does not match provenance")
        inputs[key] = (revision, binary, sha, provenance.get("shim_sha256"))
    if not inputs:
        raise RuntimeError("no approved binaries selected")

    fixture = summary.read(root / "raw/fixture.json")
    env["BENCH_IMAGE_SHA256"] = fixture["guest_image_sha256"]
    if verified:
        env["BENCH_EXPECTED_WORKLOAD_IMAGE"] = fixture["workload_image"]
    for filename, field in [("resource-images.tar.gz", "image_cache_sha256"),
                            ("runtime-debs.tar.gz", "runtime_debs_sha256")]:
        if hashlib.sha256((work / filename).read_bytes()).hexdigest() != fixture[field]:
            raise RuntimeError(f"fixture checksum mismatch for {filename}")

    env["LITEK8S_HOME"] = str(work / "home")
    runs = list(releases) if verified else list(inputs)
    requested = topologies or ["single", "six"]
    round_numbers = range(1, rounds + 1)
    pending = {key: pending_trials(root, key, requested, round_numbers, windows) for key in inputs}
    failures = []
    for round_number in round_numbers:
        offset = (round_number - 1) % len(runs)
        for topology in requested:
            for key in runs[offset:] + runs[:offset]:
                if key not in inputs or (topology, round_number) not in pending[key]:
                    continue
                revision, binary, sha, shim_sha = inputs[key]
                parent = pending[key][topology, round_number]
                for _ in range(3):
                    tag = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S.%fZ")
                    attempt = parent / tag
                    attempt.mkdir(parents=True)
                    cmd = [HERE / "run.sh", "kube-crun"] if topology == "single" else [
                        HERE / "ha.sh", "resource-trial", "lk1", "22690", binary, attempt]
                    print(f"{tag} round {round_number} {key} {topology}", flush=True)
                    run_env = {**env, "OUT": str(attempt), "LITEK8S_BIN": str(binary), "LITEK8S_COMMIT": revision}
                    if shim_sha is not None:
                        run_env["BENCH_EXPECTED_SHIM_SHA256"] = shim_sha
                    qualification = root / "raw/build" / key / "retail-receipt.json"
                    if qualification.is_file():
                        run_env["BENCH_RETAIL_PGO_RECEIPT"] = str(qualification.resolve())
                    if verified:
                        run_env.update(BENCH_EXPECTED_BINARY_SHA256=sha,
                                       BENCH_RESOURCE_BUILD_RECEIPT=str(root / "raw/build" / key / "provenance.json"))
                    with (attempt / "run.log").open("wb") as log:
                        result = subprocess.run(cmd, env=run_env, stdout=log, stderr=subprocess.STDOUT)
                    metadata = attempt / "attempt.json"
                    if not metadata.exists():
                        metadata.write_text(json.dumps({"status": "failed", "exit_status": result.returncode}) + "\n")
                    state = summary.read(metadata)["status"]
                    print(f"{state} {key} {topology} {round_number}", flush=True)
                    # Ordinary reruns update the full matrix. Comparisons define their own plan.
                    report = summary.generate(root, verified=verified, releases=releases,
                                              comparison_baseline=comparison_baseline,
                                              report_topologies=topologies if comparison_baseline else None,
                                              rounds=rounds if comparison_baseline else 5)
                    summary.write_files(root, report)
                    if state == "completed" and result.returncode == 0:
                        del pending[key][topology, round_number]
                        if not pending[key]:
                            print(f"RELEASE COMPLETE {releases[key][0]}", flush=True)
                        break
                    if state == "completed":
                        raise RuntimeError(f"VM teardown failed for {attempt}")
                else:
                    failures.append(f"{key} {topology} round {round_number}")
    if failures:
        raise RuntimeError("three attempts failed for " + ", ".join(failures))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=lambda value: Path(value).resolve())
    parser.add_argument("binaries", type=lambda value: Path(value).resolve())
    parser.add_argument("scratch", type=lambda value: Path(value).resolve())
    parser.add_argument("--verified", action="store_true", help="Require prior approval and guest identity receipts")
    parser.add_argument("--build", action="append", choices=summary.RELEASES, help="Run only these builds")
    parser.add_argument("--topology", action="append", choices=["single", "six"], help="Run only these topologies")
    parser.add_argument("--rounds", type=int, choices=range(1, 6), default=5)
    summary.add_timing_options(parser)
    args = parser.parse_args()
    run_matrix(args.results, args.binaries, args.scratch, args.verified, args.build, args.topology, args.rounds,
               **{name: getattr(args, name) for name in summary.TIMING})
