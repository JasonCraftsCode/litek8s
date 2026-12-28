#!/usr/bin/env python3
"""Read-only host probe for the bundled, single-server litek8s crun worker.

Called by site-verifier. All configuration comes from the operator's private
directory. No workload path, executable or network target is accepted.
"""
import hashlib
import http.client
import ipaddress
import json
from pathlib import Path
import re
import socket
import ssl
import struct
import subprocess
import sys
import time


def require(ok):
    if not ok:
        raise ValueError("site observation missing or inconsistent")


def read(path):
    return json.loads(Path(path).read_bytes())


def dns(ip, tcp, port=1053):
    ident = bytes.fromhex("a702")
    name = b"".join(bytes([len(x)]) + x for x in b"kubernetes.default.svc.cluster.local".split(b"."))
    query = ident + bytes.fromhex("01000001000000000000") + name + bytes.fromhex("0000010001")
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM if tcp else socket.SOCK_DGRAM) as sock:
        sock.settimeout(0.6)
        sock.connect((ip, port))
        if tcp:
            sock.sendall(struct.pack("!H", len(query)) + query)
            length = struct.unpack("!H", sock.recv(2, socket.MSG_WAITALL))[0]
            require(length < 2048)
            answer = sock.recv(length, socket.MSG_WAITALL)
        else:
            sock.send(query)
            answer = sock.recv(2048)
    require(len(answer) >= 12 and answer[:2] == ident and answer[2] & 128 and
            answer[3] == 3 and answer[6:8] == b"\x00\x00")


def check_bridge(config, placement):
    ip, port = placement["bridge"].split(":")
    policy = read(config["egressConfig"])
    require(policy == {"listen": placement["bridge"], "agentGatewayRoute": placement["route"],
                       "agentGatewayService": "agentgateway.actors-system.svc:9443", "routes": {}})
    dns(ip, False)
    dns(ip, True)
    challenge(ip, int(port), config["gatewayCa"])


def challenge(ip, port, ca, source=None):
    trust = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    trust.minimum_version = ssl.TLSVersion.TLSv1_3
    trust.load_verify_locations(cafile=ca)
    client = http.client.HTTPSConnection(ip, int(port), timeout=1, context=trust)
    try:
        client.connect()
        if source:
            require(client.sock.getsockname()[0] == source)
        client.request("POST", "/v1alpha1/operations", b"{}", {"Content-Type": "application/json"})
        require(client.getresponse().status in (401, 403))
    finally:
        client.close()


def table(nft, family, name):
    reply = subprocess.run([nft, "-j", "list", "table", family, name], check=True, timeout=1,
                           stdin=subprocess.DEVNULL, capture_output=True)
    return json.loads(reply.stdout)["nftables"]


def match(left, right):
    return {"match": {"op": "==", "left": left, "right": right}}


def field(proto, name):
    return {"payload": {"protocol": proto, "field": name}}


def expected(sandbox_id, ip, bridge):
    """Exact semantic rules installed by src/kube/agent/netpol.rs."""
    host, port = bridge.split(":")
    port = int(port)
    name = "lkeg_" + hashlib.sha256(sandbox_id.encode()).hexdigest()[:24]
    mark = {"meta": {"key": "mark"}}
    cookie = int("1" + name[5:12], 16)
    add = {"mangle": {"key": mark, "value": cookie}}
    clear = {"mangle": {"key": mark, "value": 0}}
    nat = {"dnat": {"addr": host, "port": 1053}}
    accept = {"accept": None}
    src = match(field("ip", "saddr"), ip)
    dst = match(field("ip", "daddr"), host)
    plain = match({"&": [field("ip", "frag-off"), 16383]}, 0)
    dns = match(field("udp", "dport"), 53)
    tagged = match(mark, cookie)
    allowed = [
        [src, dst, plain, match(field("tcp", "dport"), {"set": sorted([53, port])}), add, accept],
        [src, dst, plain, dns, add, accept],
    ]
    return name, {
        "netdev": {"from_pod": ("filter", "ingress", -500, "drop", "lk" + sandbox_id[:12], [
            [match(field("ether", "type"), "arp"), match(field("arp", "saddr ip"), ip),
             match(field("arp", "daddr ip"), host), accept],
            *allowed,
        ])},
        "ip": {
            "restricted_dns": ("nat", "prerouting", -110, "accept", None, [
                [tagged, src, dst, dns, nat],
                [tagged, src, dst, match(field("tcp", "dport"), 53), nat],
            ]),
            "translated": ("filter", "prerouting", -80, "accept", None, [
                [tagged, src, dst, match(field("tcp", "dport"), {"set": sorted([1053, port])}), clear, accept],
                [tagged, src, dst, match(field("udp", "dport"), 1053), clear, accept],
                [tagged, src, {"drop": None}],
            ]),
        },
    }


# Linux uapi/linux/netfilter/nf_tables.h. Read one rule by handle rather
# than inferring the protocol guard from human-readable nft output.
def attrs(raw):
    while raw:
        length, kind = struct.unpack_from("=HH", raw)
        end = (length + 3) & ~3
        require(4 <= length <= end <= len(raw))
        yield kind & 0x3fff, raw[4:length]
        raw = raw[end:]


def fields(raw):
    pairs = list(attrs(raw))
    result = dict(pairs)
    require(len(result) == len(pairs))
    return result


def arp_guard(expressions):
    # The compiler can first establish that the ingress device uses
    # Ethernet framing (NFT_META_IIFTYPE == ARPHRD_ETHER, native u16).
    # That condition alone never substitutes for an EtherType check.
    def be(i):
        return struct.pack("!I", i)

    def equal(expr, register, expected):
        require(register != be(0) and len(register) == 4 and expr[1] == b"cmp\0")
        test = fields(expr[2])
        require(set(test) == {1, 2, 3} and test[1] == register and test[2] == be(0)
                and fields(test[3]) == {1: expected})

    require(len(expressions) >= 2)
    prefix = expressions[0]
    if prefix[1] == b"meta\0" and fields(prefix[2]).get(2) == be(8):
        data = fields(prefix[2])
        require(set(data) == {1, 2} and len(expressions) >= 4)
        equal(expressions[1], data[1], struct.pack("=H", 1))
        expressions = expressions[2:]
    load, compare = expressions[:2]
    key, data = load[1], fields(load[2])
    register = data[1]
    if key == b"payload\0":
        require(data == {1: register, 2: be(0), 3: be(12), 4: be(2)})
    else:
        require(key == b"meta\0" and data == {1: register, 2: be(1)})
    equal(compare, register, b"\x08\x06")


def kernel_arp(name, chain, handle):
    def attr(tag, data):
        return struct.pack("=HH", 4 + len(data), tag) + data + bytes(-len(data) % 4)

    # NFPROTO_NETDEV, NFNL_SUBSYS_NFTABLES, NFT_MSG_GETRULE. Receive the
    # exact kernel reply only; no transaction, dump or mutation flags.
    table = name.encode() + b"\0"
    group = chain.encode() + b"\0"
    index = struct.pack("!Q", handle)
    body = bytes([5, 0, 0, 0]) + attr(1, table) + attr(2, group) + attr(3, index)
    header = struct.pack("=IHHII", 16 + len(body), 0x0a07, 1, 1, 0)
    with socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, 12) as conn:
        conn.settimeout(0.5)
        conn.sendto(header + body, (0, 0))
        raw, source = conn.recvfrom(65536)
        require(source == (0, 0))
    length, kind, _, seq, _ = struct.unpack_from("=IHHII", raw)
    require(length == len(raw) and kind == 0x0a06 and seq == 1 and raw[16] == 5)
    rule = fields(raw[20:])
    require(rule[1] == table and rule[2] == group and rule[3] == index)
    expressions = []
    for kind, expression in attrs(rule[4]):
        require(kind == 1)
        expressions.append(fields(expression))
    arp_guard(expressions)


def check_table(items, name, family, policy):
    chains = {}
    for item in items:
        if "metainfo" in item or "table" in item:
            continue
        require(len(item) == 1)
        record = next(iter(item.values()))
        require(record["family"] == family and record["table"] == name)
        if "chain" in item:
            require(record["name"] not in chains)
            chains[record["name"]] = (record["type"], record["hook"], record["prio"],
                                      record["policy"], record.get("dev"), [])
        else:
            require("rule" in item)
            rules = record["expr"]
            # nft prints protocol dependencies explicitly on some releases
            # and anonymous constant sets in kernel insertion order.
            for expr in rules:
                m = expr.get("match", {})
                if isinstance(m.get("right"), dict) and set(m["right"]) == {"set"}:
                    m["right"]["set"].sort()
            # nft 1.1.6 suppresses the implicit EtherType dependency in
            # JSON when decoding the two ARP payload fields. Accept only
            # that exact first rule, including both addresses and verdict.
            chain = record["chain"]
            if family == "netdev" and chain == "from_pod" and not chains[chain][-1]:
                arp = policy[chain][-1][0]
                if rules == arp[1:]:
                    kernel_arp(name, chain, record["handle"])
                    rules = [arp[0], *rules]
            chains[chain][-1].append(rules)
    require(chains == policy)


def records(path, uid):
    out = []
    for directory in path.iterdir():
        if not directory.is_dir():
            continue
        require(not directory.is_symlink())
        meta = read(directory / "meta.json")
        if meta["labels"].get("litek8s.pod.uid") == uid:
            require(meta["id"] == directory.name and re.fullmatch("[0-9a-f]{12,128}", meta["id"]))
            out.append(meta)
    return out


def sandbox_scope(sandbox, status):
    require(not sandbox["stopped"] and not sandbox["host_network"] and
            not sandbox.get("cni") and not sandbox.get("ip_v6") and
            not sandbox.get("shared_guest_ip") and not sandbox["host_ports"] and
            not sandbox.get("host_port_ips") and
            sandbox["ip"] == str(ipaddress.IPv4Address(status["podIP"])))


def runtime(config, placement, check, uid, status):
    require(re.fullmatch("[a-zA-Z0-9-]{1,128}", uid))
    root = Path(config["runtimeRoot"])
    pods = Path(config["podsDirectory"])
    require(pods.is_dir() and (root / "volumes").is_dir())
    sandboxes = records(root / "sandboxes", uid)
    containers = records(root / "containers", uid)
    volume = root / "volumes" / ("litek8s-ed-" + uid[:8] + "-workspace")
    labels = volume.with_suffix(".labels")
    if check == "destroyed":
        require(not sandboxes and not containers and not volume.exists() and
                not labels.exists() and not (pods / uid).exists())
        return
    require(len(sandboxes) == len(containers) == 1 and volume.is_dir() and
            read(labels)["litek8s.pod.uid"] == uid and (pods / uid).is_dir())
    sandbox, container = sandboxes[0], containers[0]
    require(container["sandbox"] == sandbox["id"] and
            status["containerStatuses"][0]["containerID"] == "crun://" + container["id"])
    sandbox_scope(sandbox, status)
    name, policies = expected(sandbox["id"], sandbox["ip"], placement["bridge"])
    for family, policy in policies.items():
        check_table(table(config["nft"], family, name), name, family, policy)


def probe(config, request):
    placement = request["placement"]
    require(placement == config["placement"] and request["check"] in ("activate", "running", "destroyed"))
    pid = int(Path(config["serverPidFile"]).read_text().strip())
    require(pid > 1)
    process = Path("/proc") / str(pid)
    require(("LITEK8S_EGRESS_CONFIG=" + config["egressConfig"]).encode() in
            (process / "environ").read_bytes().split(b"\x00"))
    with (process / "exe").open("rb") as binary:
        digest = hashlib.sha256()
        for block in iter(lambda: binary.read(1024 * 1024), b""):
            digest.update(block)
    require(digest.hexdigest() == config["serverSha256"])
    if request["check"] != "destroyed":
        approval = read(config["imageApproval"])
        require(approval["image"] == placement["image"] and approval["validUntil"] > int(time.time()))
        check_bridge(config, placement)
    if request["check"] != "activate":
        runtime(config, placement, request["check"], request["uid"], request["status"])
    else:
        # Check both nft hook families in this server's network namespace.
        sample = ("add table netdev lk_site_probe\n"
                  "add chain netdev lk_site_probe guard { type filter hook ingress device lo priority -500; policy drop; }\n"
                  "add table ip lk_site_probe\n"
                  "add chain ip lk_site_probe dns { type nat hook prerouting priority -110; policy accept; }\n")
        subprocess.run([config["nft"], "-c", "-f", "-"], input=sample.encode(), check=True,
                       timeout=1, capture_output=True)


if __name__ == "__main__":
    try:
        req = json.load(sys.stdin)
        probe(read(sys.argv[1]), req)
        print(json.dumps({"verified": req["nonce"]}))
    except (Exception, KeyboardInterrupt):
        sys.exit("site observation failed")
