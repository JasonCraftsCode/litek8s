"""Trusted host-only planner. Input and output contain private Helm records.

Always run as an isolated subprocess. Nothing returned by this module is
suitable for actor API responses, durable actor history or diagnostic logs.
"""
import base64
import gzip
import io
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))
import private_api as api  # noqa: E402

CHART = ROOT / "chart"
VALUES = ROOT / "values.json"
FILES = ["Chart.yaml", "values.yaml", "templates/setting.yaml"]
CHART_DIGEST = "da5e42a5e429e29de0017683bf30eaa04ec72529da7efc691efe429d8cbecd98"
HELM = b"v4.0.0 99cd1964357c793351be481d55abbe21c6b2f4ec"
SENTINEL = "synthetic-test-value-never-export"
HEADER = "---\n# Source: actor-setting/templates/setting.yaml\n"
MAX_BYTES = 2_097_152
require = api.require


def profile():
    require(not CHART.is_symlink() and not VALUES.is_symlink())
    entries = list(CHART.rglob("*"))
    require(all(not f.is_symlink() for f in entries))
    require(sorted(str(f.relative_to(CHART)) for f in entries if f.is_file()) == sorted(FILES))
    require(api.sha(b"".join((CHART / f).read_bytes() for f in FILES)) == CHART_DIGEST)
    require(api.load(VALUES) == {"value": "upgrade"})


def manifest(text, snap):
    require(text.startswith(HEADER))
    obj = api.decode(text[len(HEADER):])
    value = obj["data"]["value"]
    require(value in ("initial", "upgrade"))
    require(obj == {"apiVersion": "v1", "kind": "ConfigMap",
                    "metadata": {"name": snap.name + "-setting", "namespace": snap.ns},
                    "data": {"value": value}})
    return obj


def metadata(obj, kind, name, snap):
    require(obj["kind"] == kind and obj["apiVersion"] == "v1")
    meta = obj["metadata"]
    require(meta["namespace"] == snap.ns and meta["name"] == name)
    require(meta["uid"] and meta["resourceVersion"])
    require(set(meta) <= {"name", "namespace", "uid", "resourceVersion", "labels", "annotations",
                          "creationTimestamp", "managedFields", "generation"})
    return meta


def inspect_slot(obj, snap, version, status):
    meta = metadata(obj, "Secret", snap.record + str(version), snap)
    require(set(obj) == {"apiVersion", "kind", "metadata", "type", "data"})
    require(not meta.get("annotations") and obj["type"] == "helm.sh/release.v1")
    labels = meta["labels"]
    require(labels["owner"] == "helm" and labels["name"] == snap.name and
            labels["status"] == status and labels["version"] == str(version))
    require(set(labels) <= {"owner", "name", "status", "version", "modifiedAt", "createdAt"})
    require(set(obj["data"]) == {"release"})
    raw = base64.b64decode(base64.b64decode(obj["data"]["release"], validate=True), validate=True)
    with gzip.GzipFile(fileobj=io.BytesIO(raw)) as stream:
        raw = stream.read(MAX_BYTES + 1)
    require(len(raw) <= MAX_BYTES)
    rel = api.decode(raw)
    require(rel["name"] == snap.name and rel["namespace"] == snap.ns and
            rel["version"] == version and rel["info"]["status"] == status)
    require(not rel.get("hooks") and rel.get("apply_method") == "csa")
    chart = rel["chart"]
    require(chart["metadata"] == {"name": "actor-setting", "version": "0.1.0",
                                  "apiVersion": "v2", "type": "application"})
    require(not any(chart.get(k) for k in ("schema", "files", "dependencies", "lock")))
    require(chart["values"] == {"value": "initial"})
    template, = chart["templates"]
    require(template["name"] == FILES[-1] and
            base64.b64decode(template["data"], validate=True) == (CHART / FILES[-1]).read_bytes())
    # No values, rendered bytes or hook output ever leave the host via status.
    return manifest(rel["manifest"], snap)


def verify(snap):
    latest = len(snap.objects) - 1
    require(1 <= latest <= 8)
    history = {}
    for i in range(1, latest + 1):
        history[i] = inspect_slot(snap.objects[snap.record + str(i)], snap, i,
                                  "deployed" if i == latest else "superseded")
    name = snap.name + "-setting"
    cm = snap.objects[name]
    meta = metadata(cm, "ConfigMap", name, snap)
    require(set(cm) == {"apiVersion", "kind", "metadata", "data"})
    require(meta["labels"] == {"app.kubernetes.io/managed-by": "Helm"})
    require(meta["annotations"] == {"meta.helm.sh/release-name": snap.name,
                                    "meta.helm.sh/release-namespace": snap.ns})
    require(cm["data"] == history[latest]["data"])
    return history


def plan(request):
    profile()
    binary = Path(request["binary"])
    require(binary.is_absolute() and api.sha(binary.read_bytes()) == request["sha256"])
    snap = api.Snapshot(request["namespace"], request["release"], request["records"])
    action = request["action"]
    if action == "observe":
        return {"revision": len(verify(snap))}
    require(api.run(binary, snap, ["version", "--template", "{{.Version}} {{.GitCommit}}"]) == HELM)
    base = ["--server-side=false", "--no-hooks"]
    params = [*base, "--disable-openapi-validation"]
    name = snap.name
    if action == "install":
        # Fixture only. The live executor cannot create or install anything.
        require(not snap.objects)
        api.run(binary, snap, ["install", name, str(CHART), *params, "--set", "private=" + SENTINEL])
        return {"revision": len(verify(snap)), "records": snap.objects}

    history = verify(snap)
    latest = len(history)
    if action == "uninstall":
        api.run(binary, snap, ["uninstall", name, "--no-hooks"])
        require(not snap.objects)
        return {"revision": latest, "records": {}}
    if action == {"upgrade": {"chartDigest": CHART_DIGEST, "valuesDigest": api.sha(VALUES.read_bytes())}}:
        inputs = [name, str(CHART), "--values", str(VALUES)]
        rendered = api.run(binary, snap, ["template", *inputs, "--include-crds", "--is-upgrade"])
        desired = manifest(rendered.decode(), snap)
        api.run(binary, snap, ["upgrade", *inputs, *params, "--history-max", "0"])
        pending = "pending-upgrade"
    else:
        revision = action["rollback"]["revision"]
        require(action == {"rollback": {"revision": revision}} and 0 < revision < latest)
        desired = history[revision]
        api.run(binary, snap, ["rollback", name, str(revision), *base, "--history-max", "0"])
        pending = "pending-rollback"
    method, _, slot = snap.changes[0]
    require(method == "POST" and inspect_slot(slot, snap, latest + 1, pending) == desired)
    require(verify(snap) == {**history, latest + 1: desired})
    return {"revision": latest, "records": snap.objects, "pending": slot, "rendered": desired}


if __name__ == "__main__":
    try:
        raw = sys.stdin.buffer.read(MAX_BYTES + 1)
        require(len(raw) <= MAX_BYTES)
        response = json.dumps(plan(api.decode(raw)), separators=(",", ":")).encode()
        require(len(response) <= MAX_BYTES)
        sys.stdout.buffer.write(response)
    except Exception:
        sys.exit("private Helm plan refused")
