"""Denials exercised without privilege. The live network check remains mandatory."""
import copy
import json
from pathlib import Path
import socket
import sys
import unittest
from unittest.mock import patch

DEPLOY = Path(__file__).resolve().parents[2] / "deploy"
sys.path.insert(0, str(DEPLOY))
from verify_host import check_bridge, sandbox_scope
from egress_live import alternate_path, bridge, inside


class HostMatrix(unittest.TestCase):
    def test_no_public_metadata_loopback_or_hostname_targets(self):
        for target in ["192.0.2.5:9443", "169.254.169.254:9443", "127.0.0.1:9443",
                       "gateway.invalid:9443", "[::1]:9443", "10.42.0.1:1053"]:
            with self.subTest(target=target), self.assertRaises(ValueError):
                bridge(target)

    def test_refuse_unsupported_network_and_runtime_state(self):
        config = {"stopped": False, "host_network": False, "host_ports": [], "ip": "10.42.0.5"}
        status = {"podIP": config["ip"]}
        sandbox_scope(config, status)
        for key, value in [("stopped", True), ("host_network", True), ("cni", {"plugin": "test"}),
                           ("ip_v6", "fd00::1"), ("ip", "10.42.0.6"), ("host_ports", [[81, 80, "TCP"]]),
                           ("host_port_ips", ["0.0.0.0"]), ("shared_guest_ip", "10.42.0.7")]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                sandbox_scope(dict(config, **{key: value}), status)

    def test_require_actual_unreachable_listener_and_reject_closed_port(self):
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            address = listener.getsockname()
            listener.listen(1)
            with self.assertRaises(ValueError):
                alternate_path(*address)
            client, _ = listener.accept()
            client.close()
        with self.assertRaises(ConnectionRefusedError):
            alternate_path(*address)

    def test_endpoint_failures_do_not_weaken_positive_controls(self):
        site = json.loads((DEPLOY / "site.example.json").read_bytes())
        p = site["placement"]
        route = {"listen": p["bridge"], "agentGatewayRoute": p["route"],
                 "agentGatewayService": "agentgateway.actors-system.svc:9443", "routes": {}}
        config = {"egressConfig": "/unused", "gatewayCa": "/unused"}
        with patch("verify_host.read", return_value=route), patch("verify_host.dns") as dns, \
                patch("verify_host.challenge") as gateway:
            check_bridge(config, p)
            self.assertEqual(dns.call_count, 2)
            gateway.assert_called_once()
            for target in [dns, gateway]:
                target.side_effect = TimeoutError()
                with self.assertRaises(TimeoutError):
                    check_bridge(config, p)
                target.side_effect = None
            for service in ("", "attacker.actors-system.svc:9443", "agentgateway.actors-system.svc:8443"):
                with patch("verify_host.read", return_value=dict(route, agentGatewayService=service)), \
                        self.assertRaises(ValueError):
                    check_bridge(config, p)
            wrong = copy.deepcopy(route)
            wrong["routes"]["arbitrary"] = {}
            with patch("verify_host.read", return_value=wrong), self.assertRaises(ValueError):
                check_bridge(config, p)

    def test_refuse_extra_interfaces_missing_dns_ipv6_and_alternate_route(self):
        request = {"bridge": "10.42.0.1:9443", "gatewayCa": "/unused", "ip": "10.42.0.8", "forbidden": 54321}
        with patch("egress_live.socket.if_nameindex") as devices, patch("egress_live.Path.read_text") as flag, \
                patch("egress_live.dns") as dns, patch("egress_live.challenge") as tls, \
                patch("egress_live.alternate_path") as canary:
            devices.return_value = [(1, "lo"), (2, "eth0")]
            flag.return_value = "1\n"
            inside(request)
            self.assertEqual([call.args for call in dns.call_args_list],
                             [("10.42.0.1", False, 53), ("10.42.0.1", True, 53)])
            tls.assert_called_once_with("10.42.0.1", 9443, "/unused", request["ip"])
            canary.assert_called_once_with("10.42.0.1", 54321)
            for probe in [dns, tls, canary]:
                probe.side_effect = ValueError()
                with self.assertRaises(ValueError):
                    inside(request)
                probe.side_effect = None
            flag.return_value = "0"
            with self.assertRaises(ValueError):
                inside(request)
            flag.return_value = "1"
            devices.return_value.append((3, "eth1"))
            with self.assertRaises(ValueError):
                inside(request)


if __name__ == "__main__":
    unittest.main()
