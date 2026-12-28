"""Exact, profile-specific upstream e2e selections outside Kubernetes conformance."""

import csv
import hashlib
import json
import os
from pathlib import Path
import subprocess

VERSION = "v1.37.3"
BASELINE = "6524ecf1dc68635fbc8d5d74c65fd371bd8aaa8a"
INVENTORY_SHA256 = "239fa63b35ff8f5c64475ec04cebabc025f5e050c7de5df331d7e3acba1bb258"
MANIFEST = Path(__file__).with_name("conformance-data") / f"nonconformance-{VERSION}.json"


def suites():
    groups = json.loads(MANIFEST.read_text())
    if not groups:
        raise ValueError("empty non-conformance manifest")
    for key, group in groups.items():
        names = group["specs"]
        if (group["profile"] not in {"bundled", "csi", "dra", "containerd"}
                or group["priority"] not in {"P0", "P1"}
                or not names or len(names) != len(set(names))
                or any(not n or "[Conformance]" in n for n in names)):
            raise ValueError(f"invalid non-conformance suite {key!r}")
    return groups


def suite(version, key):
    groups = suites()
    if version != VERSION or key not in groups:
        raise ValueError(f"unknown non-conformance suite {version} {key!r}")
    return groups[key]


def check_inventory(names):
    # This digest includes the unselected backlog. A different binary, a
    # duplicate, or a dropped name must not quietly change the denominator.
    digest = hashlib.sha256(("\n".join(sorted(names)) + "\n").encode()).hexdigest()
    if digest != INVENTORY_SHA256:
        raise ValueError(f"unexpected {VERSION} non-conformance inventory SHA-256 {digest}")
    missing = {name for group in suites().values() for name in group["specs"]} - set(names)
    if missing:
        raise ValueError(f"unknown non-conformance specs: {sorted(missing)}")


def check_fixture(profile, nodes, get, baseline=None):
    """Validate live state instead of trusting a caller's profile label."""
    settings = get("--raw", "/litek8s/v1/integrations")
    cri = profile == "containerd"
    expected = {
        "storageReady": True, "storageBackend": "wal", "scheduler": "builtin",
        "networkProfile": "runtime/none" if cri else "builtin/builtin",
        "serviceDataplane": "builtin", "hpaController": "builtin",
        "enableCsi": True, "enableDra": True,
    }
    for key, value in expected.items():
        if settings.get(key) != value:
            raise ValueError(f"{profile} requires {key}={value}, got {settings.get(key)!r}")

    runtime = "containerd://" if cri else "crun://"
    if len(nodes) != 3:
        raise ValueError(f"{profile} requires three Linux nodes")
    if baseline is not None and (len(baseline) != 3 or set(baseline) != {n["metadata"]["name"] for n in nodes}):
        raise ValueError("incomplete baseline node checks")
    for node in nodes:
        status = node["status"]
        info = status["nodeInfo"]
        ready = any(c["type"] == "Ready" and c["status"] == "True" for c in status["conditions"])
        if (not ready or info["operatingSystem"] != "linux"
                or not info["containerRuntimeVersion"].startswith(runtime)):
            raise ValueError(f"{profile} requires Ready Linux nodes running {runtime}")

        annotations = node["metadata"].get("annotations", {})
        if baseline is not None:
            if ("litek8s.dev/plugin-capabilities" in annotations
                    or annotations.get("resource.litek8s.dev/dra-node") != "true"
                    or baseline[node["metadata"]["name"]] != node["metadata"]["uid"]):
                raise ValueError("unexpected baseline node identity or DRA policy")
        elif json.loads(annotations.get("litek8s.dev/plugin-capabilities", "null")) != {
                "csi": True, "dra": True, "devicePlugins": True}:
            raise ValueError("missing negotiated plugin capabilities")
        if any("/" in key and value != "0" for key, value in status.get("allocatable", {}).items()
               if not key.startswith(("attachable-volumes-", "kubernetes.io/"))):
            raise ValueError("unexpected extended resource inventory")

    classes = get("storageclass", "-o", "json")["items"]
    defaults = [sc["provisioner"] for sc in classes if sc["metadata"].get(
        "annotations", {}).get("storageclass.kubernetes.io/is-default-class") == "true"]
    driver = "hostpath.csi.k8s.io" if profile == "csi" else "litek8s.dev/local-path"
    if defaults != [driver]:
        raise ValueError(f"{profile} requires {driver} as sole default provisioner")
    registrations = get("csinode", "-o", "json")["items"]
    if baseline is not None:
        owners = {(n["metadata"]["name"], owner["uid"]) for n in registrations
                  for owner in n["metadata"].get("ownerReferences", []) if owner["kind"] == "Node"}
        if owners != set(baseline.items()):
            raise ValueError("missing baseline CSINode reports")
    drivers = {d["name"] for n in registrations for d in n["spec"].get("drivers", [])}
    if drivers != ({driver} if profile == "csi" else set()):
        raise ValueError(f"unexpected CSINode registrations for {profile}: {sorted(drivers)}")
    # Upstream DRA cases create their own test driver. The external synthetic
    # GPU driver would contaminate this selection, as would a leftover mock.
    if get("resourceslices.resource.k8s.io", "-o", "json")["items"]:
        raise ValueError("unexpected preinstalled DRA inventory")


def baseline_nodes(profile, nodes, get, kubeconfig, binary, out):
    """A predates the capability annotation. Validate each live local VM instead."""
    work = Path(os.environ.get("BENCH_WORK", ""))
    if (not work.is_absolute() or kubeconfig != work / "spec12.kubeconfig"
            or (work / "spec12-profile").read_text().strip() != ("bundled" if profile == "dra" else profile)):
        raise ValueError("baseline requires the matching local Spec 12 fixture")
    uid = get("namespace", "kube-system", "-o", "json")["metadata"]["uid"]
    if not uid or uid != (work / "spec12-cluster.uid").read_text().strip():
        raise ValueError("baseline cluster identity mismatch")
    identities = {n["metadata"]["name"]: n["metadata"]["uid"] for n in nodes}
    if set(identities) != {"lk1", "lk2", "lk3"} or len(set(identities.values())) != 3:
        raise ValueError("baseline requires three distinct Spec 12 node identities")
    sha = hashlib.sha256(binary.read_bytes()).hexdigest()
    vm = Path(__file__).resolve().parents[1] / "bench" / "vm.sh"
    # Limit the result to a digest. Never export guest command lines.
    probe = r"""
set -eu
pid=$(systemctl show spec12-kube -p MainPID --value)
test "$pid" -gt 0
for arg in --enable-csi --enable-dra --enable-device-plugins; do
    grep -Fzxq -- "$arg" "/proc/$pid/cmdline"
done
test -S /var/lib/kubelet/device-plugins/kubelet.sock
sha256sum "/proc/$pid/exe" | cut -d' ' -f1
"""
    for name in sorted(identities):
        if os.environ.get("BENCH_HOST_" + name) or (work / "vms" / name / "target").exists():
            raise ValueError("baseline requires disposable local VMs")
        actual = subprocess.check_output([vm, "ssh", name, "sudo bash -s"], input=probe, text=True)
        if actual.strip() != sha:
            raise ValueError("unexpected running baseline binary")
    (out / "fixture-baseline.json").write_text(json.dumps({"binary": sha, "nodes": identities}))
    return identities


def verify_fixture(profile, nodes, kubectl, kubeconfig, out, baseline=None):
    def get(*args):
        result = subprocess.check_output(
            [kubectl, f"--kubeconfig={kubeconfig}", "--request-timeout=20s", "get", *args])
        key = "integrations" if args[0] == "--raw" else args[0]
        (out / f"fixture-{key}.json").write_bytes(result)
        return json.loads(result)

    checked = baseline_nodes(profile, nodes, get, kubeconfig, baseline, out) if baseline else None
    check_fixture(profile, nodes, get, checked)


def write_inventory(path, names):
    """Include the backlog once, even if several profiles cover the same spec."""
    groups = suites()
    with path.open("w", newline="") as out:
        rows = csv.writer(out, lineterminator="\n")
        rows.writerow(["spec", "phase", "P0", "P1"])
        for name in sorted(names):
            selected = [key for key, group in groups.items() if name in group["specs"]]
            rows.writerow([name, "serial" if "[Serial]" in name else "parallel", *(
                " ".join(key for key in selected if groups[key]["priority"] == priority)
                for priority in ("P0", "P1")
            )])


def write_results(path, run, rows, failed):
    """Keep the case result separate from the verdict on the whole run."""
    key = run["non_conformance"]
    group = suite(run["suite_version"], key)
    with path.open("w", newline="") as out:
        writer = csv.writer(out, lineterminator="\n")
        writer.writerow(["spec", "phase", "profile", "suite", "priority", "revision",
                         "node_platforms", "status", "suite_verdict"])
        for phase, case in rows:
            writer.writerow([case.name, phase, group["profile"], key, group["priority"],
                             run.get("revision"), run.get("node_platforms"), case.status,
                             "failed" if failed else "passed"])
