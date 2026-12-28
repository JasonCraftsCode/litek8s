"""Prepare x86_64 dependencies and check native release pairs for Spec 16."""

import argparse
import gzip
import hashlib
import io
import json
import os
import subprocess
import tarfile
import tempfile
from pathlib import Path

from node.probe import busybox_image

GITHUB = "https://github.com/"
UBUNTU = "https://archive.ubuntu.com/ubuntu/pool/"
FILES = {
    "kubectl": (
        "https://dl.k8s.io/release/v1.33.13/bin/linux/amd64/kubectl",
        "316d712726d857c20744c57cb36aa47cfc79bc0af7e82cebf3780244b654c073",
    ),
    "crun_1.14.1-1_amd64.deb": (
        UBUNTU + "universe/c/crun/crun_1.14.1-1_amd64.deb",
        "2263368dabe3d126189dffd9da7cc31159d8766c9a9a2e3ca8231ad3fcc11109",
    ),
    "libyajl2_2.1.0-5build1_amd64.deb": (
        UBUNTU + "main/y/yajl/libyajl2_2.1.0-5build1_amd64.deb",
        "faa268c632f7d2931509cf7b8b7ddd810aa775adc26ead88ea158e2ede5208f8",
    ),
}
SERVICES = {
    "agentgateway": (
        "agentgateway/agentgateway/releases/download/v1.8.1/agentgateway-linux-amd64",
        "69ed119d794b772eaeab84e7384043a8557c3b336c7a1988284ad682549bb191",
    ),
    "registry": (
        "distribution/distribution/releases/download/v3.1.5/registry_3.1.5_linux_amd64.tar.gz",
        "7f3a513972b879e16d3dda6f95699b71504c953f27516894c76c025472c1808b",
    ),
    "bao": (
        "openbao/openbao/releases/download/v2.7.4/openbao_2.7.4_linux_amd64.tar.gz",
        "07da74902ea02b35acf06dd5e446e02fd8dd982f82ca06a0ae6c4e27a38d0cd4",
    ),
    "etcd": (
        "etcd-io/etcd/releases/download/v3.6.5/etcd-v3.6.5-linux-amd64.tar.gz",
        "66bad39ed920f6fc15fd74adcb8bfd38ba9a6412f8c7852d09eb11670e88cac3",
    ),
}


def checked(data, expected):
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError("fixture digest mismatch, expected " + expected)
    return data


def download(url):
    return subprocess.check_output(["curl", "--retry", "2", "--max-time", "180", "-fsSL", url])


def image_cache(output, fetch):
    """Build the cache without ever extracting a layer into the host filesystem."""
    ref = busybox_image("x86_64")
    manifest = ref.split("@")[1]
    raw = checked(fetch("manifests", manifest), manifest[7:])
    image = json.loads(raw)
    config = image["config"]["digest"]
    config_data = checked(fetch("blobs", config), config[7:])
    metadata = json.loads(config_data)
    if (metadata["architecture"], metadata["os"]) != ("amd64", "linux"):
        raise ValueError("expected linux/amd64")
    (layer,) = image["layers"]
    (diff,) = metadata["rootfs"]["diff_ids"]
    compressed = checked(fetch("blobs", layer["digest"]), layer["digest"][7:])
    data = checked(gzip.decompress(compressed), diff[7:])
    entry = dict(top=manifest, manifest=manifest, config=config, layers=[diff], last_used=0)
    with tarfile.open(fileobj=output, mode="w", format=tarfile.USTAR_FORMAT) as dest:
        for name, blob in (
            ("refs.json", json.dumps({"images": {ref: entry}}, separators=(",", ":")).encode()),
            ("blobs/sha256/" + config[7:], config_data),
            ("blobs/sha256/" + manifest[7:], raw),
        ):
            info = tarfile.TarInfo(name)
            info.size = len(blob)
            dest.addfile(info, io.BytesIO(blob))
        root = "l/" + diff[7:23] + "/"
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as source:
            for item in source:
                body = source.extractfile(item) if item.isfile() else None
                item.name = root + item.name
                if item.islnk():
                    item.linkname = root + item.linkname
                dest.addfile(item, body)


def prepare(dest, services):
    import urllib.request

    for name, (url, digest) in FILES.items():
        (dest / name).write_bytes(checked(download(url), digest))
    auth = "https://auth.docker.io/token?service=registry.docker.io&scope=repository:library/busybox:pull"
    token = json.loads(download(auth))["token"]

    def fetch(kind, digest):
        url = "https://registry-1.docker.io/v2/library/busybox/" + kind + "/" + digest
        headers = {"Authorization": "Bearer " + token, "Accept": "application/vnd.oci.image.manifest.v1+json"}
        with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=60) as response:
            return response.read()

    with (dest / "resource-images.tar").open("xb") as f:
        image_cache(f, fetch)
    if services:
        for name, (path, digest) in SERVICES.items():
            raw = checked(download(GITHUB + path), digest)
            if name == "agentgateway":
                (dest / name).write_bytes(raw)
                continue
            with tarfile.open(fileobj=io.BytesIO(raw), mode="r:gz") as archive:
                for tool in ("etcd", "etcdctl") if name == "etcd" else (name,):
                    (member,) = [m for m in archive if m.isfile() and Path(m.name).name == tool]
                    (dest / tool).write_bytes(archive.extractfile(member).read())


def check_pair(pair, arch):
    expected = {"amd64": 62, "arm64": 183}[arch]
    for name in ("litek8s", "litek8s-shim"):
        with (pair / name).open("rb") as f:
            header = f.read(20)
        if header[:6] != b"\x7fELF\x02\x01" or int.from_bytes(header[18:20], "little") != expected:
            raise ValueError(f"expected a Linux {arch} executable at {pair / name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    build = commands.add_parser("amd64", help="prepare a pinned offline fixture")
    build.add_argument("output", type=Path)
    build.add_argument(
        "--services", action="store_true", help="include external gateway, registry, OpenBao and etcd"
    )
    check = commands.add_parser("check", help="verify executable architecture before starting VMs")
    check.add_argument("pair", type=Path)
    check.add_argument("arch", choices=["arm64", "amd64"])
    check.add_argument("group")
    args = parser.parse_args()
    if args.command == "check":
        check_pair(args.pair, args.arch)
        if args.group == "switch":
            check_pair(Path(os.environ["PREVIOUS_PAIR"]), args.arch)
        return
    if args.output.exists() or args.output.is_symlink():
        parser.error("supply a new output directory")
    with tempfile.TemporaryDirectory(dir=args.output.parent) as tmp:
        folder = Path(tmp) / "files"
        folder.mkdir(mode=0o700)
        prepare(folder, args.services)
        folder.rename(args.output)


if __name__ == "__main__":
    main()
