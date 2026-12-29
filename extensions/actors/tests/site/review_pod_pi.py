"""Pack a separate immutable Pi runtime layer without copying operator state."""
import gzip
import io
import json
import tarfile
from hashlib import sha256
from pathlib import Path

NODE_SHA256 = "0f8949d1028f6d61506b2d5bc57e7e6fe893d7b1997509b7847294fc9c616584"
SDK_SHA256 = "e091d05822ac1f015aba10db808e736544e22538ff8f5104dd1c6222188f2c6f"


def stage(guest, node, sdk):
    import builds
    if builds.digest(node) != NODE_SHA256:
        raise ValueError("requires the pinned Node 24.21.0 Linux ARM64 runtime")
    files = {}
    remaining = 512 * 1024 * 1024 - node.stat().st_size
    registry = guest / "registry"
    layer = registry / "runtime"
    diff = sha256()

    class Writer:
        def write(self, block):
            diff.update(block)
            return stream.write(block)

    with layer.open("xb") as path, gzip.GzipFile(filename="", fileobj=path, mode="wb", compresslevel=1,
                                                mtime=0) as stream, tarfile.open(fileobj=Writer(), mode="w|") as out:
        member = tarfile.TarInfo("opt/actors/node")
        member.mode = 0o555
        member.size = node.stat().st_size
        with node.open("rb") as source:
            out.addfile(member, source)
        with tarfile.open(sdk, "r|gz") as archive:
            for item in archive:
                if item.isdir():
                    continue
                name = Path(item.name)
                remaining -= item.size
                if (not item.isfile() or name.is_absolute() or ".." in name.parts or ".bin" in name.parts
                        or name in files or len(name.parts) > 24 or len(files) >= 50000 or remaining < 0):
                    raise ValueError("invalid Pi inventory")
                payload = archive.extractfile(item).read()
                files[name] = sha256(payload).digest()
                member = tarfile.TarInfo(f"opt/actors/sdk/{name}")
                member.mode = 0o444
                member.size = len(payload)
                out.addfile(member, io.BytesIO(payload))
    # Same path ordering and length-prefix framing as harness/pi/inventory.rs.
    inventory = sha256()
    for name in sorted(files, key=lambda path: path.parts):
        inventory.update(len(bytes(name)).to_bytes(8, "big"))
        inventory.update(bytes(name))
        inventory.update(files[name])
    if inventory.hexdigest() != SDK_SHA256:
        raise ValueError("requires the inventoried Pi 1.12.0 SDK and dependencies")
    digest = builds.digest(layer)
    metadata = {
        "diff": "sha256:" + diff.hexdigest(),
        "layer": {"mediaType": "application/vnd.oci.image.layer.v1.tar+gzip",
                  "size": layer.stat().st_size, "digest": "sha256:" + digest},
    }
    layer.rename(registry / digest)
    (guest / "fixture/pi-runtime.json").write_text(json.dumps(metadata))
    return {"node": {"version": "24.21.0", "sha256": NODE_SHA256},
            "pi": {"version": "1.12.0", "inventorySha256": SDK_SHA256}}


def extend(image, registry):
    """Combine the base worker and SDK layers with this pinned guest's loader."""
    runtime = json.loads(Path("pi-runtime.json").read_text())
    manifest = json.loads((registry / image.split(":")[-1]).read_bytes())
    config = json.loads((registry / manifest["config"]["digest"].split(":")[-1]).read_bytes())

    def put(content, kind):
        raw = json.dumps(content, sort_keys=True).encode()
        digest = sha256(raw).hexdigest()
        (registry / digest).write_bytes(raw)
        return {"mediaType": f"application/vnd.oci.image.{kind}.v1+json", "digest": "sha256:" + digest, "size": len(raw)}

    manifest["layers"].append(runtime["layer"])
    config["rootfs"]["diff_ids"].append(runtime["diff"])
    manifest["config"] = put(config, "config")
    return image.split("@")[0] + "@" + put(manifest, "manifest")["digest"]


def libraries():
    names = ["libdl.so.2", "libstdc++.so.6", "libm.so.6", "libgcc_s.so.1", "libpthread.so.0", "libc.so.6"]
    paths = ["lib/ld-linux-aarch64.so.1", *(f"lib/aarch64-linux-gnu/{name}" for name in names)]
    return {path: Path("/", path).read_bytes() for path in paths}
