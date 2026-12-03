"""Small shared work queue and Prometheus exporter for the HPA fixture."""
import collections
import json
import os
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, HTTPServer


class Queue(BaseHTTPRequestHandler):
    pending = collections.deque()
    workers = {}
    completed = collections.Counter()
    paused = True
    hidden = None
    next_job = 0

    def log_message(self, *_):
        pass

    def reply(self, data, content_type="application/json"):
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.end_headers()
        self.wfile.write(data.encode())

    def do_GET(self):
        state = type(self)
        depth = len(self.pending)
        if self.path != "/metrics":
            self.reply(json.dumps({"depth": depth, "completed": self.completed}))
            return
        namespace = os.environ["POD_NAMESPACE"]
        now = time.monotonic()
        state.workers = {pod: seen for pod, seen in self.workers.items() if now - seen < 10}
        per_worker = (depth + max(1, len(self.workers)) - 1) // max(1, len(self.workers))
        series = []
        for pod in sorted(self.workers):
            labels = f'namespace="{namespace}",pod="{pod}"'
            if self.hidden != "Pods":
                series.append(f'queue_worker_backlog{{{labels},queue="work"}} {per_worker}')
            series.append(f'queue_worker_backlog{{{labels},queue="unrelated"}} 900')
        labels = f'namespace="{namespace}",service="queue"'
        if self.hidden != "Object":
            series.append(f'queue_service_backlog{{{labels},queue="work"}} {depth}')
        series.append(f'queue_service_backlog{{{labels},queue="unrelated"}} 900')
        labels = f'namespace="{namespace}"'
        if self.hidden != "External":
            series.extend([
                f'queue_external_backlog{{{labels},queue="work",shard="a"}} {depth // 2}',
                f'queue_external_backlog{{{labels},queue="work",shard="b"}} {depth - depth // 2}',
            ])
        series.append(f'queue_external_backlog{{{labels},queue="unrelated",shard="a"}} 900')
        self.reply("\n".join(series) + "\n", "text/plain; version=0.0.4")

    def do_POST(self):
        state = type(self)
        url = urllib.parse.urlsplit(self.path)
        args = urllib.parse.parse_qs(url.query)
        result = None
        if url.path == "/enqueue":
            for _ in range(int(args["jobs"][0])):
                state.next_job += 1
                self.pending.append(state.next_job)
        elif url.path == "/paused":
            state.paused = args["value"][0] == "true"
        elif url.path == "/hide":
            state.hidden = args["source"][0]
        elif url.path == "/claim":
            self.workers[args["pod"][0]] = time.monotonic()
            if self.pending and not self.paused:
                result = self.pending.popleft()
        elif url.path == "/finish":
            self.completed[args["pod"][0]] += 1
        else:
            self.send_error(404)
            return
        self.reply(json.dumps(result))


def request(path, **params):
    url = "http://queue:8080" + path
    if params:
        url += "?" + urllib.parse.urlencode(params)
    with urllib.request.urlopen(url, data=b"" if params else None, timeout=3) as response:
        return json.load(response)


def work():
    pod = os.environ["HOSTNAME"]
    while True:
        try:
            if request("/claim", pod=pod) is not None:
                time.sleep(0.2)
                request("/finish", pod=pod)
            else:
                time.sleep(0.25)
        except (OSError, urllib.error.URLError):
            time.sleep(1)


if __name__ == "__main__":
    if sys.argv[1] == "server":
        HTTPServer(("0.0.0.0", 8080), Queue).serve_forever()
    elif sys.argv[1] == "worker":
        work()
    else:
        print(json.dumps(request(sys.argv[1], **dict(arg.split("=", 1) for arg in sys.argv[2:]))))
