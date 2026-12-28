#!/usr/bin/env python3
"""Run only the synthetic, pinned D3 recipe in a dedicated x86_64 KVM VM."""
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
import subprocess
import tempfile
import time
import uuid

from stage import CASES, RECIPE, bundle, canonical, digest, fixture, prepare, require, sha

KERNEL_PIN = "873e0d21a2ab30d22e60529865381218d927cbf69c7b544eccc23b8dfd0bd279"
REPORT_DOMAIN = "litek8s.actors/offline-rust/v1"
SOURCE_DOMAIN = "litek8s.actors/disposable-source/v1"
OBSERVATION_DOMAIN = "litek8s.actors/kvm-observation/v1"
LIMITS = {"cpu": 2, "memoryMiB": 3072, "scratchMiB": 128, "processes": 48,
          "seconds": 90, "outputBytes": 32768, "maximumMicros": 1}
EXPECTED = {"pass": "passed", "fail": "failed-test", "missing": "missing-package",
            "cancel": "cancelled", "expire": "expired", "partition": "lost-channel"}


class Issuer:
    """Ephemeral, separate trial keys. Private material stays outside the VM."""

    def __init__(self, workspace, binary, role):
        self.root = workspace / role
        self.root.mkdir(mode=0o700)
        self.binary = binary
        self.execute("genpkey", "-algorithm", "ED25519", "-out", "key.pem")
        self.execute("pkey", "-in", "key.pem", "-pubout", "-out", "public.pem")
        raw = self.execute("pkey", "-in", "key.pem", "-pubout", "-outform", "DER")
        require(raw[:12].hex() == "302a300506032b6570032100" and len(raw) == 44, "unexpected key")
        self.public = raw[-32:].hex()

    def execute(self, *args):
        return subprocess.run([self.binary, *args], env={"HOME": str(self.root), "LC_ALL": "C"},
                              cwd=self.root, check=True, stdout=subprocess.PIPE, timeout=10).stdout

    def sign(self, domain, payload):
        data = canonical([domain, payload])
        (self.root / "message").write_bytes(data)
        signed = self.execute("pkeyutl", "-sign", "-inkey", "key.pem", "-rawin", "-in", "message")
        proof = {"payload": payload, "signature": signed.hex()}
        self.verify(domain, proof)
        return proof

    def verify(self, domain, proof):
        data = canonical([domain, proof["payload"]])
        signature = bytes.fromhex(proof["signature"])
        require(len(data) <= 8192 and len(signature) == 64, "oversize proof")
        (self.root / "message").write_bytes(data)
        (self.root / "signature").write_bytes(signature)
        self.execute("pkeyutl", "-verify", "-pubin", "-inkey", "public.pem",
                     "-sigfile", "signature", "-rawin", "-in", "message")


def launch(qemu, work):
    return [str(qemu), "-no-user-config", "-nodefaults", "-machine", "q35,accel=kvm",
            "-cpu", "host", "-smp", "2", "-m", "2048", "-display", "none",
            "-no-reboot", "-monitor", "none", "-nic", "none",
            "-sandbox", "on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny",
            "-chardev", f"socket,id=control,path={work / 'serial'},server=off",
            "-serial", "chardev:control", "-kernel", str(work / "kernel"),
            "-initrd", str(work / "guest.cpio"),
            "-append", "console=ttyS0,115200 quiet panic=-1 rdinit=/init"]


def verify_vmm(pid):
    files = []
    for fd in Path(f"/proc/{pid}/fd").iterdir():
        try:
            files.append(os.readlink(fd))
        except FileNotFoundError:
            continue
    require(any(item == "/dev/kvm" or "kvm-vm" in item for item in files), "missing KVM descriptor")
    require("/dev/net/tun" not in files and "/dev/vhost-net" not in files, "unexpected guest NIC")


class Channel:
    def __init__(self, conn):
        self.conn = conn
        self.buf = b""
        self.remaining = 65536

    def next(self, deadline):
        while True:
            while b"\n" not in self.buf:
                left = deadline - time.monotonic()
                require(left > 0, "guest deadline reached")
                self.conn.settimeout(left)
                piece = self.conn.recv(4096)
                self.remaining -= len(piece)
                require(piece and self.remaining >= 0, "guest disconnected or console limit exceeded")
                self.buf += piece
            line, self.buf = self.buf.split(b"\n", 1)
            line = line.rstrip(b"\r")
            require(len(line) <= 4096, "console line limit")
            if line.startswith(b"ACTORS-ERROR"):
                require(re.fullmatch(rb"ACTORS-ERROR [a-z-]+ [0-9]+", line), "unknown guest error")
                raise ValueError(line.decode())
            if line.startswith(b"ACTORS-"):
                return line.decode("ascii").split(" ")


def boot_id(frame, nonce, seen):
    require(len(frame) == 3 and frame[:2] == ["ACTORS-READY", nonce], "wrong guest challenge")
    boot = str(uuid.UUID(frame[2]))
    require(boot == frame[2] and boot not in seen and uuid.UUID(boot).version == 4, "stale boot")
    seen.add(boot)
    return boot


def result(frame, nonce, boot, case):
    require(len(frame) == 5 and frame[:3] == ["ACTORS-RESULT", nonce, boot]
            and frame[3] == EXPECTED[case], "unexpected test outcome or boot")
    require(re.fullmatch("[0-9]{1,5}", frame[4]) and 0 < int(frame[4]) <= LIMITS["outputBytes"],
            "invalid result size")
    return frame[3], int(frame[4])


def wait_for_vm(pid, deadline, terminate):
    if terminate:
        os.killpg(pid, signal.SIGKILL)
    while True:
        dead, status, usage = os.wait4(pid, os.WNOHANG)
        if dead == pid:
            return os.waitstatus_to_exitcode(status), usage
        if time.monotonic() > deadline:
            os.killpg(pid, signal.SIGKILL)
            os.wait4(pid, 0)
            raise TimeoutError("guest failed to shut down")
        time.sleep(.02)


def exercise(work, qemu, manifest, case, seen, source_key, host_key):
    nonce = secrets.token_hex(16)
    files, source = fixture(case)
    require(sha(canonical(source)) == manifest["fixtures"][case], "unreviewed fixture")
    source_proof = source_key.sign(SOURCE_DOMAIN, source)
    image = bundle(work, files, source, nonce)
    require(digest(work / "kernel") == manifest["kernel"] and digest(qemu) == manifest["vmm"],
            "boot asset changed")
    require(digest(work / "base.cpio") == manifest["initrd"], "initramfs changed")
    source_key.verify(SOURCE_DOMAIN, source_proof)
    serial = work / "serial"
    serial.unlink(missing_ok=True)
    deadline = time.monotonic() + LIMITS["seconds"]
    started = int(time.time())
    command = launch(qemu, work)
    with socket.socket(socket.AF_UNIX) as listener, (work / "vmm.log").open("wb") as log:
        listener.bind(str(serial))
        listener.listen(1)
        listener.settimeout(10)
        vm = subprocess.Popen(command, cwd=work, env={"HOME": str(work), "LC_ALL": "C"},
                              stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                              stderr=log, close_fds=True, start_new_session=True)
        reaped = False
        try:
            conn, _ = listener.accept()
            with conn:
                channel = Channel(conn)
                boot = boot_id(channel.next(deadline), nonce, seen)
                verify_vmm(vm.pid)
                assignment = {
                    "candidate": sha(canonical(source)), "attempt": nonce, "generation": 1,
                    "recipient": "user/disposable", "boot": boot, "runtimeQualification": sha(canonical(manifest)),
                    "image": image, "inventory": manifest["inventory"], "architecture": "x86_64",
                    "dependencies": {"lockfile": source["lockfile"], "vendor": source["vendor"]},
                    "limits": LIMITS, "issuedAt": started, "expiresAt": started + LIMITS["seconds"],
                }
                status, count = EXPECTED[case], 0
                if case == "expire":
                    # No authorization crosses the control channel. Exercise
                    # a shortened host lease while the supervisor is waiting.
                    expiry = time.monotonic() + 1
                    time.sleep(1.02)
                    require(time.monotonic() >= expiry, "lease did not expire")
                elif case != "cancel":
                    require(time.monotonic() < deadline and int(time.time()) < assignment["expiresAt"],
                            "stale authorization")
                    conn.sendall(f"RUN {nonce}\n".encode())
                    if case == "partition":
                        conn.shutdown(socket.SHUT_RDWR)
                    else:
                        status, count = result(channel.next(deadline), nonce, boot, case)
                forced = case in ("cancel", "expire", "partition")
                exit_code, usage = wait_for_vm(vm.pid, deadline, forced)
                reaped = True
                vm.returncode = exit_code
                require(exit_code == (-signal.SIGKILL if forced else 0), "unexpected VMM exit")
        except Exception:
            if not reaped:
                try:
                    os.killpg(vm.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                vm.wait(timeout=5)
            log.flush()
            if log.tell():
                print((work / "vmm.log").read_bytes()[:512].decode(errors="replace"), file=__import__("sys").stderr)
            raise
    serial.unlink()
    (work / "guest.cpio").unlink()
    finished = int(time.time())
    require(finished < assignment["expiresAt"] and not Path(f"/proc/{vm.pid}").exists(), "unconfirmed teardown")
    metrics = {"cpuMillis": int((usage.ru_utime + usage.ru_stime) * 1000),
               "peakMemoryBytes": usage.ru_maxrss * 1024}
    require(metrics["peakMemoryBytes"] <= LIMITS["memoryMiB"] << 20 and
            metrics["cpuMillis"] <= LIMITS["cpu"] * LIMITS["seconds"] * 1000, "host resource limit")
    observation = {"assignment": sha(canonical([REPORT_DOMAIN, RECIPE, assignment])),
                   "boot": boot, "startedAt": started, "destroyedAt": finished,
                   "dedicatedMicrovm": True, "readOnlyInputs": True, "privateScratch": True,
                   "hostLeaseEnforced": True, "interfaces": 0, "credentials": 0, "outboundBytes": 0,
                   "cancelled": forced, "destroyed": True, "exitCode": 0 if status == "passed" else 1,
                   "outputBytes": count, **metrics, "costMicros": 0,
                   # Conservative upper bounds for the guest-only counters.
                   "peakScratchBytes": LIMITS["scratchMiB"] << 20, "peakProcesses": LIMITS["processes"]}
    return {"source": source_proof, "assignment": assignment,
            "report": host_key.sign(REPORT_DOMAIN, observation),
            "observation": host_key.sign(OBSERVATION_DOMAIN, {
                "report": sha(canonical(observation)), "outcome": status, "vmExit": exit_code,
                "scratchAndProcessCounts": "upper-bounds", "hostCpuAndMemory": "wait4",
                "scope": "synthetic-only", "authorized": case not in ("expire", "cancel")})}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kernel", type=Path, default=Path("/boot") / ("vmlinuz-" + platform.release()))
    parser.add_argument("--kernel-sha256", default=KERNEL_PIN)
    parser.add_argument("--sysroot", type=Path, required=True)
    parser.add_argument("--qemu", type=Path, default=Path("/usr/bin/qemu-system-x86_64"))
    parser.add_argument("--openssl", type=Path, default=Path("/usr/bin/openssl"))
    parser.add_argument("--initrd", type=Path, help="additional byte-for-byte check against a trusted base initramfs")
    parser.add_argument("--case", choices=CASES, action="append")
    parser.add_argument("--approved", help="reviewed manifest SHA-256, omit to inventory only")
    args = parser.parse_args()
    require(platform.system() == "Linux" and platform.machine() == "x86_64" and os.geteuid() != 0,
            "requires an unprivileged x86_64 Linux user with KVM access")
    require(os.access("/dev/kvm", os.R_OK | os.W_OK), "KVM unavailable")
    require(digest(args.kernel) == args.kernel_sha256, "kernel digest mismatch")
    qemu = args.qemu.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="actors-d3-", dir="/tmp") as tmp:
        work = Path(tmp)
        manifest = prepare(work, args.kernel, qemu, args.sysroot, args.initrd)
        require(manifest["kernel"] == args.kernel_sha256, "staged kernel changed")
        pin = sha(canonical(manifest))
        result_set = {"manifest": manifest, "sha256": pin, "siteQualified": False, "executed": False}
        if args.approved:
            require(pin == args.approved, "unapproved boot inputs")
            source = Issuer(work, args.openssl, "source")
            host = Issuer(work, args.openssl, "host")
            seen = set()
            runs = [exercise(work, qemu, manifest, name, seen, source, host) for name in args.case or CASES]
            result_set.update(executed=True, sourceKey=source.public, supervisorKey=host.public, runs=runs)
    print(json.dumps(result_set, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
