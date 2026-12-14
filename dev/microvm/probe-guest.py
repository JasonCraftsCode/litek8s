#!/usr/bin/env python3
"""Check the boot identity of a guest via a private Dragonball vsock socket."""

import argparse
import json
import socket
import struct
import uuid


VERSION = 1
MAX_FRAME = 4096


def read_exact(stream, size):
    data = stream.read(size)
    if len(data) != size:
        raise ValueError("guest closed the connection during its reply")
    return data


def probe(path, release):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
        conn.settimeout(10)
        conn.connect(path)
        with conn.makefile("rb") as stream:
            conn.sendall(b"CONNECT 1025\n")
            status = stream.readline(64)
            port = status.removeprefix(b"OK ").removesuffix(b"\n")
            if not status.startswith(b"OK ") or not status.endswith(b"\n") or not port.isdigit():
                raise ValueError("Dragonball rejected the connection to guest vsock port 1025")

            hello = json.dumps({"type": "hello", "version": VERSION}).encode()
            conn.sendall(struct.pack("!IBI", len(hello) + 5, 0, 0) + hello)
            size, = struct.unpack("!I", read_exact(stream, 4))
            if not 5 <= size <= MAX_FRAME:
                raise ValueError(f"invalid guest frame length {size}")
            body = read_exact(stream, size)
            if body[:5] != b"\0" * 5:
                raise ValueError("expected a guest control frame on stream 0")
    reply = json.loads(body[5:])
    if not isinstance(reply, dict) or reply.get("type") != "ready" or reply.get("version") != VERSION:
        raise ValueError(f"guest did not accept protocol version {VERSION}")
    if reply.get("release") != release:
        raise ValueError(f"guest release {reply.get('release')!r} does not match {release!r}")
    uuid.UUID(str(reply.get("boot_id")))
    return reply


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("socket", help="private Dragonball hybrid vsock Unix socket")
    parser.add_argument("--release", required=True, help="expected litek8s release version")
    args = parser.parse_args()
    try:
        reply = probe(args.socket, args.release)
    except (OSError, ValueError) as error:
        parser.exit(1, f"microVM guest probe failed: {error}\n")
    print(json.dumps(reply, sort_keys=True))


if __name__ == "__main__":
    main()
