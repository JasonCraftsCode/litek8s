"""Construct a closed, deterministic Linux initramfs for a synthetic Rust test."""
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import subprocess


HERE = Path(__file__).resolve().parent
TARGET = "x86_64-unknown-linux-musl"
HOST = "x86_64-unknown-linux-gnu"
RECIPE = ["cargo", "test", "--locked", "--offline"]
CASES = ("pass", "fail", "missing", "cancel", "expire", "partition")
MAX_IMAGE = 1024 * 1024 * 1024
MANIFEST = b'''[package]
name = "stock-test"
version = "1.0.0"
edition = "2024"
[lib]
doctest = false
[dependencies]
stock-dependency = { path = "vendor" }
[profile.test]
debug = 0
incremental = false
'''
LOCK = b'''version = 4

[[package]]
name = "stock-dependency"
version = "1.0.0"

[[package]]
name = "stock-test"
version = "1.0.0"
dependencies = [
 "stock-dependency",
]
'''
SOURCE = b"""pub const STOCK: u8 = 2;
#[test]
fn reviewed_stock() {
    assert_eq!(STOCK, stock_dependency::EXPECTED);
}
"""
VENDOR = {
    "vendor/Cargo.toml": b'[package]\nname = "stock-dependency"\nversion = "1.0.0"\nedition = "2024"\n',
    "vendor/src/lib.rs": b'pub const EXPECTED: u8 = 3;\n',
    # Explicitly compiled and executed under guest limits before Cargo.
    "prepare.rs": b'fn main(){std::fs::write("/work/prepared", b"stock-dependency 1.0.0").unwrap();}\n',
}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def canonical(value):
    # All signed fields here are ASCII strings, integers and booleans.
    return json.dumps(value, ensure_ascii=True, sort_keys=True, separators=(",", ":")).encode()


def sha(data):
    return hashlib.sha256(data).hexdigest()


def digest(path):
    with path.open("rb") as source:
        result = hashlib.sha256()
        for piece in iter(lambda: source.read(1024 * 1024), b""):
            result.update(piece)
        return result.hexdigest()


def fixture(case):
    require(case in CASES, "unknown recipe")
    after = b"= 4;" if case == "fail" else b"= 3;"
    source = SOURCE.replace(b"= 2;", after)
    files = {"Cargo.toml": MANIFEST, "Cargo.lock": LOCK, "src/lib.rs": source, **VENDOR}
    if case == "missing":
        del files["vendor/Cargo.toml"]
    record = {"case": case, "recipe": RECIPE, "source": sha(SOURCE),
              "patch": sha(canonical(["src/lib.rs", "= 2;", after.decode()])),
              "reviewed": sha(source), "lockfile": sha(LOCK),
              "vendor": sha(canonical({k: sha(files[k]) for k in VENDOR if k in files})),
              "files": {k: sha(v) for k, v in files.items()}}
    return files, record


class Archive:
    """Write only sorted, explicitly supplied paths. Never copy a checkout."""

    def __init__(self):
        self.entries = {}

    def add(self, name, source=None, mode=0o444, device=None):
        path = PurePosixPath(name)
        require(not path.is_absolute() and str(path) == name and ".." not in path.parts
                and name not in ("", ".", "TRAILER!!!") and len(name) <= 240
                and re.fullmatch(r"[A-Za-z0-9_.+/-]+", name), "invalid archive path")
        for parent in reversed(path.parents):
            if parent != PurePosixPath("."):
                self.entries.setdefault(str(parent), (None, stat.S_IFDIR | 0o555, None))
                require(stat.S_ISDIR(self.entries[str(parent)][1]), "file used as directory")
        kind = stat.S_IFCHR if device else stat.S_IFDIR if source is None else stat.S_IFREG
        value = (source, mode | kind, device)
        require(name not in self.entries or self.entries[name] == value, "conflicting archive path")
        self.entries[name] = value

    def write(self, output):
        inventory = {}
        for number, name in enumerate([*sorted(self.entries), "TRAILER!!!"], 1):
            source, mode, device = self.entries.get(name, (None, 0, None))
            data = source.read_bytes() if isinstance(source, Path) else source or b""
            require(len(data) + output.tell() < MAX_IMAGE, "initramfs too large")
            raw = name.encode() + b"\0"
            fields = [number, mode, 0, 0, 1, 0, len(data), 0, 0, *(device or (0, 0)), len(raw), 0]
            output.write(b"070701" + b"".join(f"{v:08x}".encode() for v in fields) + raw)
            output.write(b"\0" * (-output.tell() % 4))
            output.write(data)
            output.write(b"\0" * (-output.tell() % 4))
            if source is not None:
                inventory[name] = sha(data)
        output.write(b"\0" * (-output.tell() % 512))
        return inventory


def command(args, work, libraries=None):
    environment = {"HOME": str(work), "TMPDIR": str(work), "PATH": "/usr/bin:/bin", "LC_ALL": "C"}
    if libraries:
        environment["LD_LIBRARY_PATH"] = str(libraries)
    return subprocess.run(args, cwd=work, env=environment, text=True, check=True,
                          stdout=subprocess.PIPE, timeout=90).stdout.strip()


def dependencies(executable, sysroot, work):
    # These are only the operator's trusted toolchain binaries. No user input
    # or generated project program is ever inspected with the host loader.
    lines = command(["/usr/bin/ldd", executable], work, sysroot / "lib")
    libs = {}
    for line in lines.splitlines():
        require("not found" not in line, "missing host toolchain library")
        path = line.split("=>",1)[-1].strip().split(" ", 1)[0]
        if not path.startswith("/"):
            continue
        original = Path(path)
        resolved = original.resolve(strict=True)
        if resolved.is_relative_to(sysroot):
            dest = f"tool/lib/{original.name}"
        else:
            require(any(resolved.is_relative_to(p) for p in ["/usr/lib64", "/usr/lib", "/lib64", "/lib"]),
                    "unapproved runtime library")
            dest = str(original).lstrip("/")
        libs[dest] = resolved
    return libs


def prepare(work, kernel, qemu, sysroot, supplied=None):
    work = work.resolve()
    sysroot = sysroot.resolve(strict=True)
    rustc = sysroot / "bin/rustc"
    version = command([rustc, "-vV"], work, sysroot / "lib")
    require(f"host: {HOST}" in version and "release: 1.99." in version, "expected trusted GNU Rust 1.99")
    require(qemu.is_file() and kernel.is_file(), "missing VMM or kernel")
    shutil.copyfile(kernel, work / "kernel")
    shutil.copyfile(HERE / "guest.rs", work / "guest.rs")
    command([rustc, "--edition", "2024", "--target", TARGET, "-C", "linker=rust-lld",
             "-C", "strip=symbols", "--remap-path-prefix", f"{work}=/build", "-O", "guest.rs", "-o", "init"], work, sysroot / "lib")
    archive = Archive()
    for directory in ["dev", "proc", "sys", "work"]:
        archive.add(directory, mode=0o555)
    archive.add("dev/console", mode=0o600, device=(5, 1))
    archive.add("dev/null", mode=0o666, device=(1, 3))
    archive.add("init", work / "init", mode=0o555)
    tools = {name: sysroot / f"bin/{name}" for name in ["rustc", "rustdoc", "cargo"]}
    tools["rust-lld"] = sysroot / f"lib/rustlib/{HOST}/bin/rust-lld"
    for name, binary in tools.items():
        require(binary.is_file(), "missing compiler component")
        archive.add(f"tool/bin/{name}", binary, mode=0o555)
        for guest, library in dependencies(binary, sysroot, work).items():
            archive.add(guest, library, mode=0o555)
    target = sysroot / f"lib/rustlib/{TARGET}/lib"
    require((target / "self-contained/libc.a").is_file(), "missing musl standard library")
    for path in sorted(target.rglob("*")):
        if path.is_file():
            require(not path.is_symlink() and path.suffix in (".rlib", ".rmeta", ".a", ".o", ".so"),
                    "unexpected compiler input")
            archive.add("tool/" + str(path.relative_to(sysroot)), path)
    with (work / "base.cpio").open("xb") as out:
        inventory = archive.write(out)
    base = digest(work / "base.cpio")
    if supplied:
        require(digest(supplied) == base, "supplied initrd differs from the reviewed recipe")
    manifest = {"kernel": digest(work / "kernel"), "vmm": digest(qemu), "initrd": base,
                "inventory": sha(canonical(inventory)), "guest": inventory["init"],
                "host": sha((HERE / "trial.py").read_bytes()), "stager": sha(Path(__file__).read_bytes()),
                "fixtures": {case: sha(canonical(fixture(case)[1])) for case in CASES},
                "runtime": "qemu-kvm/no-nic", "architecture": "x86_64"}
    return manifest


def bundle(work, files, record, nonce):
    require(re.fullmatch("[a-f0-9]{32}", nonce), "invalid boot challenge")
    wanted_files, wanted = fixture(record["case"])
    require(files == wanted_files and record == wanted, "changed build inputs")
    archive = Archive()
    archive.add("attempt", nonce.encode())
    for path, content in files.items():
        archive.add("source/" + path, content)
    image = work / "guest.cpio"
    shutil.copyfile(work / "base.cpio", image)
    with image.open("ab") as out:
        archive.write(out)
    return digest(image)
