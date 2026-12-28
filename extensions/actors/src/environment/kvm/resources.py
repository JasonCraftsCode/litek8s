#!/usr/bin/env python3
"""Separate seven-boot KVM limit probes. No project files or publication."""
import argparse
import json
import os
from pathlib import Path
import platform
import re
import secrets
import shutil
import signal
import socket
import struct
import subprocess
import tempfile
import time

import audit
from stage import Archive, HERE, HOST, TARGET, canonical, command, digest, require, sha
from trial import Channel, Issuer, KERNEL_PIN, boot_id, launch, verify_vmm, wait_for_vm

DOMAIN = "litek8s.actors/resource-probe/v1"
PROBES = {
    "processes": "48-processes-eagain", "memory": "2gib-address-space-rejected",
    "disk": "128mib-tmpfs-enospc", "cpu": "1s-cpu-sigkill", "output": "32769-bytes-discarded",
    "time": "1s-host-lease-expired", "restart": "fresh-scratch-readonly-input",
}


def inventory(work, kernel, qemu, sysroot, kernel_pin):
    require(digest(kernel) == kernel_pin, "wrong kernel")
    shutil.copyfile(kernel, work / "kernel")
    require(digest(work / "kernel") == kernel_pin, "kernel changed")
    shutil.copyfile(HERE / "resource_guest.rs", work / "resource_guest.rs")
    rustc = sysroot / "bin/rustc"
    version = command([rustc, "-vV"], work, sysroot / "lib")
    require(f"host: {HOST}" in version and "release: 1.99." in version, "expected GNU Rust 1.99")
    command([rustc, "--edition", "2024", "--target", TARGET, "-C", "linker=rust-lld",
             "-C", "strip=symbols", "--remap-path-prefix", f"{work}=/build", "-O",
             "resource_guest.rs", "-o", "init"], work, sysroot / "lib")
    return {"kernel": kernel_pin, "vmm": digest(qemu), "guest": digest(work / "init"),
            "source": digest(work / "resource_guest.rs"), "compiler": digest(rustc),
            "controller": {name: digest(HERE / name) for name in ("resources.py", "trial.py", "stage.py")},
            "architecture": "x86_64", "probes": PROBES, "runtime": "qemu-kvm/no-nic"}


def image(work, guest, name, nonce):
    require(name in PROBES and re.fullmatch("[a-f0-9]{32}", nonce), "invalid probe")
    archive = Archive()
    for directory in ["dev", "proc", "sys", "work"]:
        archive.add(directory, mode=0o555)
    archive.add("dev/console", mode=0o600, device=(5, 1))
    archive.add("dev/null", mode=0o666, device=(1, 3))
    archive.add("init", work / "init", mode=0o555)
    archive.add("attempt", nonce.encode())
    archive.add("probe", name.encode())
    path = work / "guest.cpio"
    with path.open("xb") as out:
        require(archive.write(out)["init"] == guest, "guest changed")
    return digest(path)


def ready(frame, name, nonce, boot):
    expected = "ACTORS-ARMED" if name == "time" else "ACTORS-PROBE"
    require(name in PROBES and frame == [expected, nonce, boot, name], "wrong resource probe")


def exercise(work, qemu, manifest, name, seen, signer):
    nonce = secrets.token_hex(16)
    initrd = image(work, manifest["guest"], name, nonce)
    require(digest(work / "kernel") == manifest["kernel"] and digest(qemu) == manifest["vmm"],
            "boot asset changed")
    start = time.monotonic()
    deadline = start + 30
    serial = work / "serial"
    with socket.socket(socket.AF_UNIX) as listener, (work / "vmm.log").open("wb") as log:
        listener.bind(str(serial))
        listener.listen(1)
        listener.settimeout(10)
        vm = subprocess.Popen(launch(qemu, work), cwd=work, env={"HOME": str(work), "LC_ALL": "C"},
                              stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                              stderr=log, close_fds=True, start_new_session=True)
        try:
            conn, _ = listener.accept()
            with conn:
                pid, uid, _ = struct.unpack("3i", conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
                require(pid == vm.pid and uid == os.getuid(), "wrong serial peer")
                channel = Channel(conn)
                boot = boot_id(channel.next(deadline), nonce, seen)
                verify_vmm(vm.pid)
                require(time.monotonic() < deadline, "expired launch")
                conn.sendall(f"RUN {nonce}\n".encode())
                ready(channel.next(deadline), name, nonce, boot)
                if name == "time":
                    lease = time.monotonic() + 1
                    require(lease < deadline, "insufficient lease")
                    time.sleep(1)
                    require(time.monotonic() >= lease and vm.poll() is None, "premature exit")
                status, usage = wait_for_vm(vm.pid, deadline, name == "time")
                vm.returncode = status
        except BaseException:
            if vm.poll() is None:
                try:
                    os.killpg(vm.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                vm.wait(timeout=5)
            raise
    serial.unlink()
    (work / "guest.cpio").unlink()
    elapsed = int((time.monotonic() - start) * 1000)
    require(status == (-signal.SIGKILL if name == "time" else 0) and elapsed < 30000
            and not Path(f"/proc/{vm.pid}").exists(), "unverified teardown")
    record = {"manifest": sha(canonical(manifest)), "attempt": nonce, "boot": boot, "initrd": initrd,
              "probe": name, "outcome": PROBES[name], "vmExit": status, "destroyed": True,
              "elapsedMillis": elapsed, "hostCpuMillis": int(1000 * (usage.ru_utime + usage.ru_stime)),
              "hostPeakBytes": usage.ru_maxrss * 1024}
    return signer.sign(DOMAIN, record)


def verify(document, approved, key, openssl):
    manifest = document["manifest"]
    require(document["executed"] is True and document["siteQualified"] is False
            and document["supervisorKey"] == key and document["sha256"] == approved == sha(canonical(manifest))
            and manifest["probes"] == PROBES and len(document["runs"]) == len(PROBES), "unapproved trial")
    boots, attempts = set(), set()
    with tempfile.TemporaryDirectory() as tmp:
        for name, run in zip(PROBES, document["runs"]):
            report = audit.verify(Path(tmp), openssl, key, DOMAIN, run)
            nonce = report["attempt"]
            require(re.fullmatch("[a-f0-9]{32}", nonce) and nonce not in attempts, "invalid attempt")
            attempts.add(nonce)
            boot_id(["ACTORS-READY", nonce, report["boot"]], nonce, boots)
            require(report["manifest"] == approved and re.fullmatch("[a-f0-9]{64}", report["initrd"])
                    and report["probe"] == name and report["outcome"] == PROBES[name]
                    and report["destroyed"] is True
                    and report["vmExit"] == (-signal.SIGKILL if name == "time" else 0)
                    and (1000 if name == "time" else 1) <= report["elapsedMillis"] < 30000
                    and 0 < report["hostPeakBytes"] <= 3072 << 20 and 0 < report["hostCpuMillis"] <= 60000,
                    "unverified resource result")
    return {"historicalProbes": list(PROBES), "siteQualified": False, "publicationAuthorized": False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kernel", type=Path)
    parser.add_argument("--kernel-sha256", default=KERNEL_PIN)
    parser.add_argument("--sysroot", type=Path)
    parser.add_argument("--qemu", type=Path, default=Path("/usr/bin/qemu-system-x86_64"))
    parser.add_argument("--openssl", type=Path, default=Path("/usr/bin/openssl"))
    parser.add_argument("--approved")
    parser.add_argument("--audit", type=Path)
    parser.add_argument("--supervisor-key")
    args = parser.parse_args()
    if args.audit:
        require(args.approved and args.supervisor_key, "missing independent pins")
        print(json.dumps(verify(audit.read(args.audit), args.approved, args.supervisor_key, args.openssl)))
        return
    require(platform.system() == "Linux" and platform.machine() == "x86_64" and os.geteuid() != 0
            and os.access("/dev/kvm", os.R_OK | os.W_OK), "requires unprivileged x86_64 KVM")
    require(args.kernel and args.sysroot and not args.supervisor_key, "missing or unexpected option")
    with tempfile.TemporaryDirectory(prefix="actors-probes-", dir="/tmp") as tmp:
        work = Path(tmp)
        qemu = args.qemu.resolve(strict=True)
        manifest = inventory(work, args.kernel, qemu, args.sysroot.resolve(strict=True), args.kernel_sha256)
        pin = sha(canonical(manifest))
        results = {"manifest": manifest, "sha256": pin, "siteQualified": False, "executed": False}
        if args.approved:
            require(pin == args.approved, "unapproved probe image")
            host = Issuer(work, args.openssl, "host")
            seen = set()
            runs = [exercise(work, qemu, manifest, name, seen, host) for name in PROBES]
            results.update(supervisorKey=host.public, executed=True, runs=runs)
            verify(results, args.approved, host.public, args.openssl)
    print(json.dumps(results, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
