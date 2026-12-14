"""Exact, profile-specific upstream e2e selections outside Kubernetes conformance."""

import hashlib
import json
from pathlib import Path
import subprocess

VERSION = "v1.37.3"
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


def check_fixture(profile, nodes, get):
    """Validate live state instead of trusting a caller's profile label."""
    settings = get("--raw", "/litek8s/v1/integrations")
    cri = profile == "containerd"
    expected = {
        "storageReady": True, "storageBackend": "wal", "scheduler": "builtin",
        "networkProfile": "runtime/none" if cri else "builtin/builtin",
        "serviceDataplane": "builtin", "hpaController": "builtin",
        "enableCsi": profile == "csi", "enableDra": profile == "dra",
    }
    for key, value in expected.items():
        if settings.get(key) != value:
            raise ValueError(f"{profile} requires {key}={value}, got {settings.get(key)!r}")

    runtime = "containerd://" if cri else "crun://"
    if len(nodes) != 3:
        raise ValueError(f"{profile} requires three Linux nodes")
    for node in nodes:
        status = node["status"]
        info = status["nodeInfo"]
        ready = any(c["type"] == "Ready" and c["status"] == "True" for c in status["conditions"])
        if (not ready or info["operatingSystem"] != "linux"
                or not info["containerRuntimeVersion"].startswith(runtime)):
            raise ValueError(f"{profile} requires Ready Linux nodes running {runtime}")

    classes = get("storageclass", "-o", "json")["items"]
    defaults = [sc["provisioner"] for sc in classes if sc["metadata"].get(
        "annotations", {}).get("storageclass.kubernetes.io/is-default-class") == "true"]
    driver = "hostpath.csi.k8s.io" if profile == "csi" else "litek8s.dev/local-path"
    if defaults != [driver]:
        raise ValueError(f"{profile} requires {driver} as sole default provisioner")
    if profile == "csi":
        registrations = get("csinode", "-o", "json")["items"]
        if not any(d["name"] == driver for n in registrations for d in n["spec"].get("drivers", [])):
            raise ValueError(f"no CSINode registration for {driver}")


def verify_fixture(profile, nodes, kubectl, kubeconfig, out):
    def get(*args):
        result = subprocess.check_output(
            [kubectl, f"--kubeconfig={kubeconfig}", "--request-timeout=20s", "get", *args])
        key = "integrations" if args[0] == "--raw" else args[0]
        (out / f"fixture-{key}.json").write_bytes(result)
        return json.loads(result)

    check_fixture(profile, nodes, get)
