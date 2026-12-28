from pathlib import Path
import re
import tempfile
import unittest

from tunnel import publish, render


class Tunnel(unittest.TestCase):
    def setUp(self):
        self.grants = {"example.test": {"namespace": "site", "ingressUid": "123"}}
        self.service = {"kind": "Service", "apiVersion": "v1", "metadata": {"namespace": "site", "name": "web"},
                        "spec": {"selector": {"app": "web"}, "clusterIP": "10.0.0.1",
                                 "ports": [{"name": "http", "port": 80}]}}
        self.paths = [{"pathType": kind, "path": path, "backend": {
            "service": {"name": "web", "port": {"name": "http"} if kind == "Exact" else {"number": 80}}}}
                      for kind, path in [("Prefix", "/"), ("Prefix", "/v1.1/"), ("Exact", "/v1.1")]]
        self.ingress = {"kind": "Ingress", "apiVersion": "networking.k8s.io/v1",
                        "metadata": {"namespace": "site", "uid": "123"},
                        "spec": {"ingressClassName": "litek8s-tunnel",
                                 "rules": [{"host": "example.test", "http": {"paths": self.paths}}]}}
        self.resources = [self.ingress, self.service]

    def test_match_precedence_and_boundaries(self):
        exact, prefix, root, end = render(self.grants, self.resources)["ingress"]
        self.assertEqual(end, {"service": "http_status:404"})
        self.assertEqual(root["service"], "http://web.site.svc.cluster.local:80")
        self.assertIsNone(re.search(exact["path"], "/v1.1/test"))
        self.assertTrue(re.search(prefix["path"], "/v1.1/test"))
        self.assertIsNone(re.search(prefix["path"], "/v1.10"))
        self.assertIsNone(re.search(prefix["path"], "/v1X1"))

    def test_last_valid_and_deletion(self):
        with tempfile.TemporaryDirectory() as folder:
            target = Path(folder) / "ingress"
            publish(target, self.grants, self.resources)
            initial = target.stat()
            publish(target, self.grants, self.resources)
            self.paths.append(self.paths[0])
            with self.assertRaises(ValueError):
                publish(target, self.grants, self.resources)
            self.assertEqual(initial.st_ino, target.stat().st_ino)
            self.ingress["spec"]["ingressClassName"] = "other"
            publish(target, self.grants, self.resources)
            self.assertNotIn("example.test", target.read_text())

    def test_reject_stale_authority_and_external_origin(self):
        self.ingress["metadata"]["uid"] = "124"
        with self.assertRaises(ValueError):
            render(self.grants, self.resources)
        self.ingress["metadata"]["uid"] = "123"
        self.service["spec"]["type"] = "ExternalName"
        with self.assertRaises(ValueError):
            render(self.grants, self.resources)
