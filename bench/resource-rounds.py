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


def run_matrix(root, binaries, work):
    env = {**os.environ, "BENCH_WORK": str(work), "BENCH_VM_ARCH": "arm64",
           "BENCH_RESOURCE_TRIAL": "1", "BENCH_RESOURCE_MEASUREMENT": "1",
           "BENCH_LAN_PORT": "58200", "PORT_KUBECRUN": "22680"}
    for flag in ["BENCH_TRAIN_PROFILES", "BENCH_VERIFY_HPA", "BENCH_LAN_MCAST"]:
        env.pop(flag, None)
    for node in ["kubecrun", *(f"lk{i}" for i in range(1, 7))]:
        if env.get(f"BENCH_HOST_{node}"):
            raise RuntimeError(f"the matched fixture requires a disposable local VM for {node}")
    inputs = {}
    for key, (_, revision) in summary.RELEASES.items():
        provenance = summary.read(root / "raw/build" / key / "provenance.json")
        binary = binaries / key / "litek8s"
        if hashlib.sha256(binary.read_bytes()).hexdigest() != provenance["binary_sha256"]:
            raise RuntimeError(f"{key} retail binary checksum does not match provenance")
        inputs[key] = (revision, binary)

    fixture = summary.read(root / "raw/fixture.json")
    env["BENCH_IMAGE_SHA256"] = fixture["guest_image_sha256"]
    for filename, field in [("resource-images.tar.gz", "image_cache_sha256"),
                            ("runtime-debs.tar.gz", "runtime_debs_sha256")]:
        if hashlib.sha256((work / filename).read_bytes()).hexdigest() != fixture[field]:
            raise RuntimeError(f"fixture checksum mismatch for {filename}")

    runs = list(inputs)
    for round_number in range(1, 6):
        offset = round_number - 1
        for key in runs[offset:] + runs[:offset]:
            revision, binary = inputs[key]
            for topology in ["single", "six"]:
                parent = root / "raw/trials" / topology / key / f"round-{round_number:02}"
                if any(summary.read(path)["status"] == "completed"
                       for path in parent.glob("*/attempt.json")):
                    continue
                for _ in range(3):
                    tag = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S.%fZ")
                    attempt = parent / tag
                    attempt.mkdir(parents=True)
                    cmd = [HERE / "run.sh", "kube-crun"] if topology == "single" else [
                        HERE / "ha.sh", "resource-trial", "lk1", "22690", binary, attempt]
                    print(f"{tag} round {round_number} {key} {topology}", flush=True)
                    with (attempt / "run.log").open("wb") as log:
                        result = subprocess.run(cmd, env={**env, "OUT": str(attempt),
                                                "LITEK8S_BIN": str(binary), "LITEK8S_COMMIT": revision},
                                                stdout=log, stderr=subprocess.STDOUT)
                    metadata = attempt / "attempt.json"
                    if not metadata.exists():
                        metadata.write_text(json.dumps({"status": "failed", "exit_status": result.returncode}) + "\n")
                    state = summary.read(metadata)["status"]
                    print(f"{state} {key} {topology} {round_number}", flush=True)
                    report = summary.generate(root)
                    summary.write_files(root, report)
                    if state == "completed" and result.returncode == 0:
                        release = next(item for item in report["releases"] if item["key"] == key)
                        if all(total == 5 for total in release["completed"].values()):
                            print(f"RELEASE COMPLETE {release['label']}", flush=True)
                        break
                    if state == "completed":
                        raise RuntimeError(f"VM teardown failed for {attempt}")
                else:
                    raise RuntimeError(f"three attempts failed for {key} {topology} round {round_number}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=lambda value: Path(value).resolve())
    parser.add_argument("binaries", type=lambda value: Path(value).resolve())
    parser.add_argument("scratch", type=lambda value: Path(value).resolve())
    args = parser.parse_args()
    run_matrix(args.results, args.binaries, args.scratch)
