#!/usr/bin/env python3
"""Active, negative route qualification for an exclusive disposable Job.

The child enters only its network namespace. The only packet targets
are the existing private bridge and a temporary host control listener.
"""
import argparse
import ipaddress
import json
from pathlib import Path
import socket
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from live import Cluster, JOBS
from verify_host import challenge, dns, probe, read, records, require


def bridge(value):
    host, port = value.split(":")
    require(any(ipaddress.IPv4Address(host) in ipaddress.ip_network(net)
                for net in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")))
    require(port.isdigit() and 1024 <= int(port) <= 65535 and int(port) != 1053)
    return host, int(port)


def alternate_path(host, port):
    # A closed listener, local socket failure or routing error does not
    # demonstrate a drop. Only a timeout passes, after the positive controls.
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.settimeout(0.25)
        try:
            sock.connect((host, port))
        except socket.timeout:
            return
        raise ValueError("unrestricted bridge port reachable")


def inside(request):
    # Only the network namespace is joined. Python, this file and the
    # pinned CA come from the host. No workload file or process is trusted.
    host, port = bridge(request["bridge"])
    require(1024 <= request["forbidden"] <= 65535 and request["forbidden"] not in (1053, port))
    require({name for _, name in socket.if_nameindex()} == {"lo", "eth0"})
    require(Path("/proc/sys/net/ipv6/conf/eth0/disable_ipv6").read_text().strip() == "1")
    dns(host, False, 53)
    dns(host, True, 53)
    challenge(host, int(port), request["gatewayCa"], request["ip"])
    alternate_path(host, request["forbidden"])


def packet_probe(sandbox, config, placement):
    net = Path("/run/netns/litek8s-" + sandbox["id"][:12])
    require(sandbox["netns"] == str(net) and not net.is_symlink() and net.is_file())
    require(net.stat().st_ino != Path("/proc/self/ns/net").stat().st_ino)
    host, _ = bridge(placement["bridge"])
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
        listener.bind((host, 0))
        listener.listen(2)
        listener.settimeout(0.5)
        address = listener.getsockname()
        with socket.create_connection(address, timeout=0.5) as control:
            accepted, peer = listener.accept()
            with accepted:
                require(peer == control.getsockname())
        info = {"bridge": placement["bridge"], "ip": sandbox["ip"],
                "gatewayCa": config["gatewayCa"], "forbidden": address[1]}
        command = ["/usr/bin/nsenter", "--net=" + str(net), "--", "/usr/bin/python3", "-IB",
                   str(Path(__file__).resolve()), "--inside"]
        subprocess.run(command, input=json.dumps(info).encode(), env={}, timeout=3,
                       capture_output=True, check=True)
        # A delayed TCP handshake reaching the listener is also a failure.
        listener.setblocking(False)
        try:
            client, _ = listener.accept()
        except BlockingIOError:
            return
        client.close()
        raise ValueError("alternate path bypassed the guard")


def check(args):
    config = read(args.host)
    placement = config["placement"]
    bridge(placement["bridge"])
    require(placement["namespace"] == JOBS and placement["clusterUid"] == args.cluster_uid
            and placement["namespaceUid"] == args.namespace_uid)
    # Confirm the configured destination without opening a connection.
    command = ["kubectl", "--kubeconfig", str(args.kubeconfig), "--context", args.context,
               "config", "view", "--minify", "-o", "json"]
    site = json.loads(subprocess.check_output(command, timeout=5))
    target, = site["clusters"]
    require(target["cluster"]["server"].startswith("https://127.0.0.1:")
            and target["cluster"]["server"].split(":")[-1].isdigit()
            and not target["cluster"].get("proxy-url"))
    cluster = Cluster(args)
    require(cluster.get("namespace", JOBS)["metadata"]["uid"] == args.namespace_uid)

    def selected():
        pod = cluster.get("pod", args.name, "-n", JOBS)
        require(pod["metadata"]["uid"] == args.uid and pod["status"]["phase"] == "Running"
                and not pod["metadata"].get("deletionTimestamp")
                and pod["spec"]["nodeName"] == placement["node"]
                and pod["spec"]["containers"][0]["image"] == placement["image"]
                and pod["metadata"]["annotations"]["litek8s.dev/egress-endpoint"] == placement["bridge"])
        return {"placement": placement, "check": "running", "uid": args.uid, "status": pod["status"]}

    before = selected()
    probe(config, before)
    sandbox, = records(Path(config["runtimeRoot"]) / "sandboxes", args.uid)
    packet_probe(sandbox, config, placement)
    after = selected()
    require(before["status"]["podIP"] == after["status"]["podIP"]
            and before["status"]["containerStatuses"][0]["containerID"] ==
            after["status"]["containerStatuses"][0]["containerID"])
    probe(config, after)
    print(json.dumps({"uid": args.uid, "dnsUdpDenied": True, "dnsTcpDenied": True,
                      "gatewayChallenged": True, "alternatePortDropped": True}))


if __name__ == "__main__":
    if sys.argv[1:] == ["--inside"]:
        inside(json.load(sys.stdin))
    else:
        parser = argparse.ArgumentParser(description=__doc__)
        for arg in ("kubeconfig", "host"):
            parser.add_argument("--" + arg, type=Path, required=True)
        for arg in ("context", "cluster-uid", "namespace-uid", "name", "uid"):
            parser.add_argument("--" + arg, required=True)
        check(parser.parse_args())
