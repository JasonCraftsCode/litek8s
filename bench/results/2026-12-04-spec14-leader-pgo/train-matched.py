"""Capture the instrumented standalone server and the six-node Raft leader."""

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile

HERE = Path(__file__).resolve().parent
BENCH = HERE.parents[1]


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def capture(results, fixture, work, role, training_sha, stock_sha):
    for _ in range(3):
        tag = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S.%fZ")
        output = results / "raw/training" / role / tag
        output.mkdir(parents=True)
        profile = output / "profiles"
        profile.mkdir()
        env = {**os.environ, "BENCH_WORK": str(work / "trials"), "BENCH_VM_ARCH": "arm64",
               "BENCH_RESOURCE_TRIAL": "1", "BENCH_LAN_PORT": "58513", "PORT_KUBECRUN": "22780",
               "BENCH_IMAGE_SHA256": fixture["guest_image_sha256"],
               "BENCH_EXPECTED_WORKLOAD_IMAGE": fixture["workload_image"],
               "BENCH_EXPECTED_BINARY_SHA256": training_sha, "BENCH_TRAIN_PROFILES": str(profile),
               "LITEK8S_HOME": str(work / "home"), "OUT": str(output),
               "LITEK8S_BIN": str(work / "roles/train")}
        for flag in ("BENCH_RESOURCE_MEASUREMENT", "BENCH_RESOURCE_BUILD_RECEIPT", "BENCH_RETAIL_PGO_RECEIPT",
                     "BENCH_VERIFY_HPA", "BENCH_TRAIN_LEADER_STOCK", "BENCH_LAN_MCAST"):
            env.pop(flag, None)
        topology, node = ("six", "lk1") if role == "leader" else ("single", "kubecrun")
        if role == "leader":
            env.update(BENCH_TRAIN_LEADER_STOCK=str(work / "roles/stock"),
                       BENCH_TRAIN_LEADER_STOCK_SHA256=stock_sha)
            command = [BENCH / "ha.sh", "resource-trial", node, "22790", work / "roles/train", output]
        else:
            command = [BENCH / "run.sh", "kube-crun"]
        print(f"{tag} train {role}", flush=True)
        with (output / "run.log").open("wb") as log:
            result = subprocess.run(command, env=env, stdout=log, stderr=subprocess.STDOUT)
        if result.returncode != 0:
            print(f"{tag} failed {role}: {result.returncode}", flush=True)
            continue
        receipt = json.loads((output / f"{node}-after-sampling-identity.json").read_text())
        assert receipt["running_sha256"] == training_sha
        pid = receipt["pid"]
        with tarfile.open(profile / f"{topology}-{node}.tar.gz") as archive:
            members = [m for m in archive.getmembers() if m.isfile()
                       and re.fullmatch(rf"{pid}-[0-9]+(?:_[0-9]+)?\.profraw", Path(m.name).name)]
            if not members:
                raise RuntimeError(f"no profile for verified {role} PID {pid}")
            raw = work / "roles/raw"
            raw.mkdir(exist_ok=True)
            for member in members:
                dest = raw / f"{role}-{tag}-{Path(member.name).name}"
                dest.write_bytes(archive.extractfile(member).read())
                if dest.stat().st_size == 0:
                    raise RuntimeError(f"empty profile for {role} PID {pid}")
        print(f"{tag} captured {role} PID {pid}", flush=True)
        return
    raise RuntimeError(f"three profile attempts failed for {role}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scratch", type=lambda path: Path(path).resolve())
    parser.add_argument("--results", type=lambda path: Path(path).resolve(), default=HERE)
    parser.add_argument("--role", action="append", choices=("single", "leader"))
    args = parser.parse_args()
    directory = args.scratch
    fixture = json.loads((args.results / "raw/fixture.json").read_text())
    if any(os.environ.get(f"BENCH_HOST_{node}") for node in ("kubecrun", *(f"lk{i}" for i in range(1, 7)))):
        raise RuntimeError("training requires fresh local VMs")
    inputs = dict(line.split()[::-1] for line in (args.results / "raw/build/training-inputs.sha256").read_text().splitlines())
    for key in ("stock", "train"):
        if sha(directory / "roles" / key) != inputs[key]:
            raise RuntimeError(f"checksum mismatch for {key}")
    for filename, field in [("resource-images.tar.gz", "image_cache_sha256"),
                            ("runtime-debs.tar.gz", "runtime_debs_sha256")]:
        if sha(directory / "trials" / filename) != fixture[field]:
            raise RuntimeError(f"checksum mismatch for {filename}")
    for role in args.role or ("single", "leader"):
        capture(args.results, fixture, directory, role, inputs["train"], inputs["stock"])
