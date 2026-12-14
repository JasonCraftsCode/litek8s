"""Authenticated loopback-only OCI fixture for spec15-images.sh."""

import base64
import gzip
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, HTTPServer
import io
import json
from pathlib import Path
import secrets
import sys
import tarfile


def digest(data):
    return "sha256:" + sha256(data).hexdigest()


def layer(*files):
    output = io.BytesIO()
    with tarfile.open(fileobj=output, mode="w", format=tarfile.PAX_FORMAT) as archive:
        for name in files:
            entry = tarfile.TarInfo("fixture/" + name)
            data = b"" if ".wh." in name else b"original\n"
            if name == "owned":
                entry.uid, entry.gid, entry.mode = 1234, 2345, 0o640
                entry.pax_headers["SCHILY.xattr.user.spec15"] = "retained"
            entry.size = len(data)
            archive.addfile(entry, io.BytesIO(data))
    return output.getvalue()


def image(base):
    layers = [base, layer("deleted", "opaque/old", "owned"),
              layer(".wh.deleted", "opaque/.wh..wh..opq", "opaque/new")]
    routes = {}
    config = json.dumps({
        "architecture": "amd64", "os": "linux", "config": {"Env": ["PATH=/bin:/usr/bin"]},
        "rootfs": {"type": "layers", "diff_ids": [digest(item) for item in layers]},
    }).encode()

    def blob(kind, data):
        media = "application/vnd.oci.image." + kind
        routes["/v2/spec15/blobs/" + digest(data)] = (media, data)
        return {"mediaType": media, "digest": digest(data), "size": len(data)}

    media = "application/vnd.oci.image.manifest.v1+json"
    manifest = json.dumps({
        "schemaVersion": 2, "mediaType": media, "config": blob("config.v1+json", config),
        "layers": [blob("layer.v1.tar+gzip", gzip.compress(item, mtime=0)) for item in layers],
    }).encode()
    routes["/v2/spec15/manifests/test"] = (media, manifest)
    return routes, digest(manifest)


class Registry(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass  # Never record headers, credentials or client input.

    def do_GET(self):
        if not secrets.compare_digest(self.headers.get("Authorization", ""), self.server.authorization):
            self.send_response(401)
            self.send_header("WWW-Authenticate", 'Basic realm="spec15"')
            self.end_headers()
            print("challenge", flush=True)
            return
        resource = self.server.routes.get(self.path)
        if resource is None:
            self.send_error(404)
            return
        media, data = resource
        self.send_response(200)
        self.send_header("Content-Type", media)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Docker-Content-Digest", digest(data))
        self.end_headers()
        self.wfile.write(data)
        print("authorized", media, flush=True)


def main(directory):
    routes, manifest = image((directory / "busybox.tar").read_bytes())
    with HTTPServer(("127.0.0.1", 0), Registry) as server:
        server.routes = routes
        host = f"127.0.0.1:{server.server_port}"
        auth = base64.b64encode(f"fixture:{secrets.token_hex(32)}".encode()).decode()
        server.authorization = "Basic " + auth
        (directory / "config.json").write_text(json.dumps({"auths": {host: {"auth": auth}}}))
        (directory / "reference.tmp").write_text(f"{host}/spec15:test {manifest}\n")
        (directory / "reference.tmp").rename(directory / "reference")
        server.serve_forever()


if __name__ == "__main__":
    main(Path(sys.argv[1]))
