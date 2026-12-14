#!/usr/bin/env python3
"""Replay the pinned upstream admission corpus on a disposable Spec 12 fixture.

Set BENCH_WORK to the fixture directory. Requires kubectl, PyYAML and requests.
Pass the Spec 13 kubernetes-v1.37.3.tar.gz source archive as the only argument.
Redirect stdout to CSV. An incomplete run or unexpected disposition fails.
"""

import base64
import csv
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory
import time
import uuid

import requests
import yaml

SHA256 = "74ed8d8592cc955897d033ed15023e123038d2b2bc4e63702b248929ffacea73"
CORPUS = re.compile(r"[^/]+/staging/src/k8s.io/pod-security-admission/test/testdata/"
                    r"(baseline|restricted)/v1\.(\d+)/(pass|fail)/([^/]+\.yaml)")


def fixture(session, directory):
    work = Path(os.environ["BENCH_WORK"])
    profile = (work / "spec12-profile").read_text().strip()
    if profile not in ("bundled", "reference-v1.37.3"):
        raise ValueError("expected the bundled or v1.37.3 reference fixture")
    config = json.loads(subprocess.check_output([
        "kubectl", "--kubeconfig", work / "spec12.kubeconfig", "config", "view",
        "--minify", "--raw", "--flatten", "-o", "json",
    ]))
    cluster = config["clusters"][0]["cluster"]
    user = config["users"][0]["user"]
    server = cluster["server"]
    if not re.fullmatch(r"https://127\.0\.0\.1:\d+", server):
        raise ValueError("expected a loopback API tunnel")

    def pem(entry, key):
        path = Path(directory) / key
        path.write_bytes(base64.b64decode(entry[key + "-data"], validate=True))
        return str(path)

    session.trust_env = False
    session.verify = pem(cluster, "certificate-authority")
    session.cert = (pem(user, "client-certificate"), pem(user, "client-key"))

    def request(method, path, **kwargs):
        return session.request(method, server + "/api/v1/namespaces" + path,
                               allow_redirects=False, timeout=15, **kwargs)

    uid = request("GET", "/kube-system").json()["metadata"]["uid"]
    if not uid or uid != (work / "spec12-cluster.uid").read_text().strip():
        raise ValueError("fixture UID mismatch")
    return profile, request


def cases(archive):
    if hashlib.sha256(archive.read_bytes()).hexdigest() != SHA256:
        raise ValueError("unexpected source archive checksum")
    groups = {}
    with tarfile.open(archive) as source:
        for member in source:
            match = CORPUS.fullmatch(member.name)
            if not match:
                continue
            level, minor, expected, name = match.groups()
            pod = yaml.safe_load(source.extractfile(member))
            # Some fixture names include underscores. Keep unrelated name
            # validation out of the admission comparison.
            pod["metadata"]["name"] = "test-pod"
            groups.setdefault((level, int(minor)), []).append((expected, name, pod))
    if len(groups) != 76 or sum(map(len, groups.values())) != 4537:
        raise ValueError("incomplete Pod Security corpus")
    return groups


def run(archive):
    groups = cases(archive)
    out = csv.writer(sys.stdout, lineterminator="\n")
    out.writerow(["level", "version", "allow_201", "deny_403", "invalid_422"])
    with TemporaryDirectory() as directory, requests.Session() as session:
        profile, request = fixture(session, directory)
        prefix = "spec14-" + uuid.uuid4().hex[:12]
        for (level, minor), pods in sorted(groups.items()):
            name = f"{prefix}-{level}-{minor}"
            labels = {"pod-security.kubernetes.io/enforce": level,
                      "pod-security.kubernetes.io/enforce-version": f"v1.{minor}"}
            created = request("POST", "", json={"metadata": {"name": name, "labels": labels}})
            if created.status_code != 201:
                raise RuntimeError(f"failed to create {name}: {created.status_code}")
            path = "/" + name
            counts = {201: 0, 403: 0, 422: 0}
            try:
                for _ in range(100):
                    if request("GET", path + "/serviceaccounts/default").status_code == 200:
                        break
                    time.sleep(0.2)
                else:
                    raise RuntimeError(f"no default ServiceAccount in {name}")
                for expected, file, pod in pods:
                    response = request("POST", path + "/pods?dryRun=All", json=pod)
                    code = response.status_code
                    message = response.json().get("message", "")
                    # Stock validation rejects these before admission.
                    invalid = (profile == "reference-v1.37.3" and minor >= 35
                               and file in ("procmount0.yaml", "procmount1.yaml")
                               and code == 422 and "procMount" in message and "hostUsers" in message)
                    denied = code == 403 and "PodSecurity" in message
                    if not (code == 201 if expected == "pass" else denied or invalid):
                        raise RuntimeError(f"{level}/v1.{minor}/{expected}/{file}: {code} {message}")
                    counts[code] += 1
                out.writerow([level, f"v1.{minor}", *counts.values()])
            finally:
                request("DELETE", path, json={"preconditions": {
                    "uid": created.json()["metadata"]["uid"]}}).raise_for_status()


if __name__ == "__main__":
    run(Path(sys.argv[1]))
