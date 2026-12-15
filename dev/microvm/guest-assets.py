#!/usr/bin/env python3
"""Build or verify an opt-in Linux/amd64 microVM guest asset directory."""

import argparse
import gzip
import hashlib
import json
import mmap
from pathlib import Path
import re
import runpy
import shutil
import struct
import sys
import tempfile
import urllib.request
import zlib

HERE = Path(__file__).resolve().parent
ASSETS = ("vmlinux", "root.img", "initrd.gz", "PACKAGES.txt")
MANIFEST_VERSION = 1
GUEST_PROTOCOL_VERSION = 1
MODULES = (
    "kernel/drivers/block/virtio_blk.ko.gz",
    "kernel/drivers/net/virtio_net.ko.gz",
    "kernel/net/vmw_vsock/vmw_vsock_virtio_transport.ko.gz",
    "kernel/fs/fuse/virtiofs.ko.gz",
    "kernel/fs/overlayfs/overlay.ko.gz",
    "kernel/fs/romfs/romfs.ko.gz",
)
SHARED_MODULE = "kernel/drivers/net/macvlan.ko.gz"


def digest(path):
    result = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(chunk)
    return result.hexdigest()


def check_file(path, expected):
    if path.is_symlink() or not path.is_file() or not path.stat().st_size:
        raise ValueError(f"missing regular asset: {path}")
    if digest(path) != expected:
        raise ValueError(f"SHA-256 mismatch: {path}")


def download_apk(mirror, relative_path, expected, cache):
    apk = cache / Path(relative_path).name
    if apk.exists():
        check_file(apk, expected)
        return apk
    with tempfile.NamedTemporaryFile(dir=cache, delete=False) as tmp:
        partial = Path(tmp.name)
        try:
            url = f"{mirror}/{relative_path}"
            print(f"fetching {url}", file=sys.stderr)
            with urllib.request.urlopen(url, timeout=60) as response:
                shutil.copyfileobj(response, tmp)
            tmp.close()
            check_file(partial, expected)
            partial.replace(apk)
        finally:
            partial.unlink(missing_ok=True)
    return apk


def check_static_amd64_elf(data):
    if len(data) < 64 or data[:7] != b"\x7fELF\x02\x01\x01":
        raise ValueError("expected a 64-bit little-endian ELF executable")
    elf_type, machine = struct.unpack_from("<HH", data, 16)
    if elf_type not in (2, 3) or machine != 62:
        raise ValueError("expected an amd64 ELF executable")
    offset = struct.unpack_from("<Q", data, 32)[0]
    size, count = struct.unpack_from("<HH", data, 54)
    if size != 56 or not count or offset < 64 or offset + size * count > len(data):
        raise ValueError("invalid ELF program header table")
    segments = {struct.unpack_from("<I", data, offset + i * size)[0] for i in range(count)}
    if 3 in segments or 1 not in segments:
        raise ValueError("expected a statically linked ELF executable")


def extract_vmlinux(compressed):
    # x86 boot protocol. Both payload fields are relative to protected-mode code.
    if len(compressed) < 0x250 or compressed[0x202:0x206] != b"HdrS":
        raise ValueError("expected an x86 Linux bzImage")
    payload_offset, payload_size = struct.unpack_from("<II", compressed, 0x248)
    start = ((compressed[0x1F1] or 4) + 1) * 512 + payload_offset
    end = start + payload_size
    if end > len(compressed) or compressed[start:start + 2] != b"\x1f\x8b":
        raise ValueError("expected a gzip-compressed kernel payload")
    # The x86 boot protocol appends an unpacked-size trailer after the gzip stream.
    data = zlib.decompress(compressed[start:end], wbits=31)
    check_static_amd64_elf(data)
    return data


def install_modules(module_dir, destination):
    dependencies = {}
    for line in (module_dir / "modules.dep").read_text().splitlines():
        module, children = line.split(":", 1)
        dependencies[module] = children.split()

    ordered = {}

    def add(module):
        if module not in ordered:
            for child in dependencies[module]:
                add(child)
            ordered[module] = None

    for module in MODULES:
        add(module)
    for index, module in enumerate(ordered):
        name = Path(module).name.removesuffix(".gz")
        installed = destination / f"{index:03d}-{name}"
        # The initramfs is compressed as a whole. Feed insmod the unpacked ELF
        # directly so it does not attempt an invalid load before decompressing.
        with gzip.open(module_dir / module, "rb") as source, installed.open("wb") as output:
            shutil.copyfileobj(source, output)
        installed.chmod(0o644)


def install_shared_module(module_dir, root):
    # The guest loads this module only when launching its first shared sandbox.
    dependencies = (module_dir / "modules.dep").read_text().splitlines()
    if f"{SHARED_MODULE}:" not in (line.rstrip() for line in dependencies):
        raise ValueError("expected a dependency-free macvlan module in the pinned guest kernel")
    installed = root / "lib/modules/litek8s/macvlan.ko"
    installed.parent.mkdir(parents=True, exist_ok=True)
    with gzip.open(module_dir / SHARED_MODULE, "rb") as source, installed.open("wb") as output:
        shutil.copyfileobj(source, output)
    installed.chmod(0o644)


def build(args):
    if args.directory.exists() or args.directory.is_symlink():
        raise ValueError(f"asset directory already exists: {args.directory}")
    litek8s = args.litek8s.read_bytes()
    check_static_amd64_elf(litek8s)
    shim = args.shim.read_bytes()
    check_static_amd64_elf(shim)
    image_tools = runpy.run_path(str(HERE.parent / "vm" / "build-guest.py"))
    args.directory.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.directory.parent, prefix=".microvm-assets-") as scratch:
        work = Path(scratch)
        root, initrd, kernel, out = (work / name for name in ("root", "initrd", "kernel", "assets"))
        cache = args.cache or work / "apk"
        cache.mkdir(parents=True, exist_ok=True)
        root.mkdir()
        out.mkdir()

        packages = ["# Alpine amd64 packages, archive SHA-256, license, source"]
        for line in (HERE / "alpine-amd64.lock").read_text().splitlines():
            if not line or line.startswith("#"):
                continue
            path, expected, license_id, commit, source = line.split("\t")
            apk = download_apk(image_tools["MIRROR"], path, expected, cache)
            if apk.name.startswith("linux-virt-"):
                image_tools["unpack_apk"](apk, kernel, lambda name: name == "boot/vmlinuz-virt" or name.startswith("lib/modules/"))
            else:
                image_tools["unpack_apk"](apk, root, lambda name: name.startswith(("bin/", "sbin/", "usr/bin/", "usr/sbin/", "lib/", "usr/lib/")))
            repo = path.split("/")[1]
            source_url = f"https://gitlab.alpinelinux.org/alpine/aports/-/tree/{commit}/{repo}/{source}"
            packages.append(f"{apk.name}\t{expected}\t{license_id}\t{source_url}")
        (out / "PACKAGES.txt").write_text("\n".join(packages) + "\n")

        (module_dir,) = (kernel / "lib/modules").iterdir()
        (out / "vmlinux").write_bytes(extract_vmlinux((kernel / "boot/vmlinuz-virt").read_bytes()))

        for name in ("proc", "sys", "dev", "run", "tmp", "etc", "sbin", "var/lib/litek8s"):
            (root / name).mkdir(parents=True, exist_ok=True)
        (root / "var/run").symlink_to("/run")
        for applet in ("sh", "mount", "umount", "mkdir", "cat", "sleep", "poweroff"):
            (root / "bin" / applet).symlink_to("busybox.static")
        (root / "etc/passwd").write_text("root:x:0:0:root:/root:/bin/sh\n")
        (root / "etc/group").write_text("root:x:0:\n")
        install_shared_module(module_dir, root)
        for name, data in (("litek8s", litek8s), ("litek8s-shim", shim)):
            destination = root / "sbin" / name
            destination.write_bytes(data)
            destination.chmod(0o755)
        if not (root / "usr/bin/crun").is_file():
            raise ValueError("missing guest /usr/bin/crun")
        (out / "root.img").write_bytes(image_tools["Romfs"](str(root)).build())

        initrd.mkdir()
        for name in ("bin", "dev", "proc", "sys", "lib", "lib/modules", "lower", "rw", "root"):
            directory = initrd / name
            directory.mkdir()
            directory.chmod(0o755)
        shutil.copyfile(root / "bin/busybox.static", initrd / "bin/busybox")
        shutil.copyfile(HERE / "initramfs-init.sh", initrd / "init")
        (initrd / "bin/busybox").chmod(0o755)
        (initrd / "init").chmod(0o755)
        install_modules(module_dir, initrd / "lib/modules")
        archive = image_tools["Cpio"]()
        archive.add_tree(str(initrd))
        with (out / "initrd.gz").open("wb") as file:
            with gzip.GzipFile(filename="", fileobj=file, mode="wb", mtime=0) as writer:
                writer.write(archive.finish())

        manifest = {
            "schemaVersion": MANIFEST_VERSION,
            "guestProtocolVersion": GUEST_PROTOCOL_VERSION,
            "os": "linux",
            "architecture": "amd64",
            "release": args.release,
            "kernelRelease": module_dir.name,
            "litek8sSha256": hashlib.sha256(litek8s).hexdigest(),
            "sha256": {name: digest(out / name) for name in ASSETS},
        }
        (out / "manifest.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
        for name in (*ASSETS, "manifest.json"):
            (out / name).chmod(0o644)
        out.chmod(0o755)
        out.rename(args.directory)
    print(args.directory)


def verify_guest_binary(image, name, expected):
    """Walk the two ROMFS directories emitted by the pinned guest builder."""
    with image.open("rb") as source, mmap.mmap(source.fileno(), 0, access=mmap.ACCESS_READ) as fs:
        def name_at(start):
            end = fs.find(b"\0", start, start + 256)
            if end < 0:
                raise ValueError("invalid ROMFS entry name")
            return fs[start:end], (end + 16) & ~15

        def entry(offset):
            if not offset or offset % 16 or offset + 16 >= len(fs):
                raise ValueError("invalid ROMFS entry offset")
            link, child, size = struct.unpack_from(">III", fs, offset)
            name, data = name_at(offset + 16)
            return name, link & ~15, link & 15, child, data, size

        if len(fs) < 32 or fs[:8] != b"-rom1fs-" or struct.unpack_from(">I", fs, 8)[0] != len(fs):
            raise ValueError("invalid ROMFS header")
        _, root = name_at(16)
        current = entry(root)
        for component in (b"sbin", name.encode()):
            if current[2] & 7 != 1:
                raise ValueError("expected a ROMFS directory")
            offset = current[3]
            while offset:
                current = entry(offset)
                if current[0] == component:
                    break
                # The builder emits sibling entries in strictly increasing order.
                if current[1] and current[1] <= offset:
                    raise ValueError("invalid ROMFS directory chain")
                offset = current[1]
            else:
                raise ValueError(f"missing /sbin/{name} in the guest image")
        _, _, mode, _, start, size = current
        if mode != 10 or not size or start + size > len(fs):
            raise ValueError(f"invalid guest executable /sbin/{name}")
        with memoryview(fs)[start:start + size] as data:
            check_static_amd64_elf(data)
            if expected is not None and hashlib.sha256(data).hexdigest() != expected:
                raise ValueError(f"guest /sbin/{name} does not match the release executable")


def verify(args):
    manifest_path = args.directory / "manifest.json"
    if manifest_path.is_symlink() or not manifest_path.is_file():
        raise ValueError(f"missing regular asset: {manifest_path}")
    manifest_data = manifest_path.read_bytes()
    if args.manifest_sha256 and hashlib.sha256(manifest_data).hexdigest() != args.manifest_sha256:
        raise ValueError(f"SHA-256 mismatch: {manifest_path}")
    manifest = json.loads(manifest_data)
    if not isinstance(manifest, dict) or manifest.get("schemaVersion") != MANIFEST_VERSION:
        raise ValueError("unsupported microVM manifest version")
    if manifest.get("guestProtocolVersion") != GUEST_PROTOCOL_VERSION:
        raise ValueError("unsupported microVM guest protocol version")
    if manifest.get("os") != "linux" or manifest.get("architecture") != "amd64":
        raise ValueError("expected Linux/amd64 microVM assets")
    if manifest.get("release") != args.release:
        raise ValueError(f"microVM asset release does not match {args.release}")
    expected_agent = manifest.get("litek8sSha256")
    if not isinstance(expected_agent, str):
        raise ValueError("missing litek8sSha256")
    if args.litek8s:
        check_file(args.litek8s, expected_agent)
    checksums = manifest.get("sha256")
    if not isinstance(checksums, dict) or checksums.keys() != set(ASSETS):
        raise ValueError("invalid microVM asset checksum list")
    for name, expected in checksums.items():
        check_file(args.directory / name, expected)
    image = args.directory / "root.img"
    verify_guest_binary(image, "litek8s", expected_agent)
    # The manifest authenticates the entire image. Release packaging also
    # requires the guest monitor to match the one shipped alongside the agent.
    verify_guest_binary(image, "litek8s-shim", digest(args.shim) if args.shim else None)
    if args.manifest_sha256:
        print(f"verified {args.directory} against the supplied manifest SHA-256")
    else:
        print(f"checked {args.directory} against its local manifest. Supply a trusted --manifest-sha256 for release verification.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for name, action in (("build", build), ("verify", verify)):
        command = commands.add_parser(name)
        command.add_argument("directory", type=Path, help="guest asset directory")
        command.add_argument("--release", required=True, help="litek8s release version")
        command.add_argument("--shim", type=Path, help="static Linux/amd64 litek8s-shim (defaults next to --litek8s)")
        command.set_defaults(action=action)
        if name == "build":
            command.add_argument("--litek8s", type=Path, required=True, help="static Linux/amd64 release executable")
            command.add_argument("--cache", type=Path, help="directory holding verified Alpine APKs")
        else:
            command.add_argument("--litek8s", type=Path, help="compare a standalone executable to the digest recorded when building the root image")
            command.add_argument("--manifest-sha256", type=str.lower, help="SHA-256 of manifest.json from trusted release metadata")
            command.epilog = "Without --manifest-sha256, this checks consistency with the local manifest."
    args = parser.parse_args()
    if args.litek8s and not args.shim:
        args.shim = args.litek8s.with_name("litek8s-shim")
    if not re.fullmatch(r"[0-9A-Za-z][0-9A-Za-z.+-]*", args.release):
        parser.error("invalid release version")
    if args.command == "verify" and args.manifest_sha256 is not None and not re.fullmatch(r"[0-9a-f]{64}", args.manifest_sha256):
        parser.error("invalid manifest SHA-256")
    try:
        args.action(args)
    except (OSError, ValueError, KeyError, zlib.error) as error:
        parser.exit(1, f"microVM guest assets: {error}\n")


if __name__ == "__main__":
    main()
