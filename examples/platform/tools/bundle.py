"""Preflight optional services and stage digest-pinned OCI images without network access."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import tempfile

MANIFEST = "application/vnd.oci.image.manifest.v1+json"
CONFIG = "application/vnd.oci.image.config.v1+json"
LAYERS = {"application/vnd.oci.image.layer.v1.tar" + suffix for suffix in ("", "+gzip", "+zstd")}
DIGEST = re.compile(r"sha256:([0-9a-f]{64})")


def verified(root, desc, types):
    match = DIGEST.fullmatch(desc["digest"])
    if not match or desc["mediaType"] not in types or "urls" in desc:
        raise ValueError("unsupported descriptor")
    path = root / "blobs" / "sha256" / match[1]
    if path.resolve() != path or not path.is_file() or path.stat().st_size != desc["size"]:
        raise ValueError("missing or unsafe blob")
    checksum = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            checksum.update(chunk)
    if checksum.hexdigest() != match[1]:
        raise ValueError("blob checksum mismatch")
    return path


def read(path):
    if path.resolve() != path or not path.is_file() or path.stat().st_size > 4 * 1024 * 1024:
        raise ValueError("unsafe or oversized document")
    return json.loads(path.read_bytes())


def inventory(root, arch, pins):
    """A sealed, single-platform OCI layout. Reject indexes within indexes."""
    if arch not in ("amd64", "arm64") or not pins:
        raise ValueError("expected a platform and pinned manifests")
    root = root.resolve(strict=True)
    if read(root / "oci-layout") != {"imageLayoutVersion": "1.0.0"}:
        raise ValueError("unsupported layout")
    index = read(root / "index.json")
    if index["schemaVersion"] != 2:
        raise ValueError("unsupported index")
    paths, descriptors = {}, []
    for digest in sorted(set(pins)):
        desc, = [d for d in index["manifests"] if d["digest"] == digest]
        path = paths[digest] = verified(root, desc, {MANIFEST})
        image = read(path)
        if image["schemaVersion"] != 2 or image.get("mediaType", MANIFEST) != MANIFEST:
            raise ValueError("unsupported manifest")
        config = image["config"]
        path = paths[config["digest"]] = verified(root, config, {CONFIG})
        metadata = read(path)
        if (metadata["os"], metadata["architecture"]) != ("linux", arch):
            raise ValueError("image platform mismatch")
        for layer in image["layers"]:
            paths[layer["digest"]] = verified(root, layer, LAYERS)
        # Do not carry source index metadata, unrequested images or credentials.
        descriptors.append({k: desc[k] for k in ["digest", "size", "mediaType"]})
    return paths, descriptors


def plan(lock, selected):
    packages = lock["packages"]
    if lock["version"] != 1 or not selected:
        raise ValueError("expected a v1 lock and at least one package")
    active, ordered, images = set(), {}, set()

    def visit(name):
        if name in active:
            raise ValueError("dependency cycle")
        if name in ordered:
            return
        entry = packages[name]
        if entry["owner"] == "external":
            ordered[name] = {"action": "checkExternal", "version": entry["version"]}
            return
        if entry["owner"] != "local" or not entry["manifests"]:
            raise ValueError("missing local image pins or disabled dependency")
        active.add(name)
        for required in entry["requires"]:
            visit(required)
        active.remove(name)
        if any(not DIGEST.fullmatch(pin) for pin in entry["manifests"]):
            raise ValueError("unpinned image")
        images.update(entry["manifests"])
        ordered[name] = {"action": "preload", "version": entry["version"]}
    for name in selected:
        visit(name)
    return ordered, images


def stage(source, destination, arch, pins):
    """Publish an independently verified layout in a fresh directory. Never overwrite data."""
    paths, descriptors = inventory(source, arch, pins)
    if destination.exists():
        old, current = inventory(destination, arch, pins)
        if current != descriptors or set(old) != set(paths):
            raise ValueError("destination inventory differs")
        return False
    with tempfile.TemporaryDirectory(dir=destination.parent) as tmp:
        target = Path(tmp) / "layout"
        blobs = target / "blobs" / "sha256"
        blobs.mkdir(parents=True)
        for path in paths.values():
            shutil.copyfile(path, blobs / path.name)
        (target / "oci-layout").write_text(json.dumps({"imageLayoutVersion": "1.0.0"}))
        (target / "index.json").write_text(json.dumps({"schemaVersion": 2, "manifests": descriptors}))
        inventory(target, arch, pins)
        target.rename(destination)
    return True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lock", type=Path, help="independently approved lock file")
    parser.add_argument("source", type=Path)
    parser.add_argument("arch", choices=["amd64", "arm64"])
    parser.add_argument("packages", nargs="+")
    parser.add_argument("--stage", type=Path, help="optional new local OCI layout")
    args = parser.parse_args()
    ordered, images = plan(read(args.lock.resolve(strict=True)), args.packages)
    paths = inventory(args.source, args.arch, images)[0] if images else {}
    print(json.dumps({"order": ordered, "uniqueBlobBytes": sum(p.stat().st_size for p in paths.values())}))
    if args.stage and images:
        stage(args.source, args.stage, args.arch, images)


if __name__ == "__main__":
    main()
