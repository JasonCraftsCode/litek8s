"""Measure PATCH response and write-to-watch latency using two HTTPS connections."""
import base64
from http.client import HTTPSConnection
import json
import math
from pathlib import Path
from queue import Queue
import ssl
import sys
from threading import Thread
from time import perf_counter_ns
from urllib.parse import urlencode, urlparse


def probe(kubeconfig, collection, samples, phase):
    config = json.loads(kubeconfig.read_text(encoding="utf-8"))
    cluster = config["clusters"][0]["cluster"]
    user = config["users"][0]["user"]
    endpoint = urlparse(cluster["server"])
    context = ssl.create_default_context(cadata=base64.b64decode(cluster["certificate-authority-data"]).decode())
    certificate = kubeconfig.with_name("probe-cert.pem")
    key = kubeconfig.with_name("probe-key.pem")
    certificate.write_bytes(base64.b64decode(user["client-certificate-data"]))
    key.write_bytes(base64.b64decode(user["client-key-data"]))
    context.load_cert_chain(certificate, key)

    writer = HTTPSConnection(endpoint.hostname, endpoint.port, context=context, timeout=10)
    watcher = HTTPSConnection(endpoint.hostname, endpoint.port, context=context, timeout=10)
    writer.request("GET", collection)
    response = writer.getresponse()
    if response.status != 200:
        raise RuntimeError(f"list failed with HTTP {response.status}")
    rv = json.loads(response.read())["metadata"]["resourceVersion"]
    query = urlencode({"watch": "true", "resourceVersion": rv, "fieldSelector": "metadata.name=a"})
    events = Queue()

    def watch():
        try:
            watcher.request("GET", f"{collection}?{query}")
            response = watcher.getresponse()
            if response.status != 200:
                raise RuntimeError(f"watch failed with HTTP {response.status}")
            while line := response.readline():
                arrived = perf_counter_ns()
                event = json.loads(line)
                if event["type"] != "MODIFIED":
                    raise RuntimeError(f"unexpected watch event type {event['type']}")
                metadata = event["object"]["metadata"]
                events.put((metadata["annotations"]["probe"], metadata["resourceVersion"], arrived))
            raise RuntimeError("watch closed before receiving all samples")
        except (ValueError, KeyError, OSError, RuntimeError) as error:
            events.put(error)
        finally:
            watcher.close()

    Thread(target=watch, daemon=True).start()
    headers = {"Content-Type": "application/merge-patch+json"}
    writes = []
    deliveries = []
    elapsed_start = 0
    try:
        # One warmup write forces the watch to deliver an event before timing.
        for index in range(-1, samples):
            marker = f"{phase}-{index}"
            body = json.dumps({"metadata": {"annotations": {"probe": marker}}})
            started = perf_counter_ns()
            writer.request("PATCH", f"{collection}/a", body, headers)
            response = writer.getresponse()
            result = response.read()
            completed = perf_counter_ns()
            if response.status != 200:
                raise RuntimeError(f"PATCH failed with HTTP {response.status}")
            event = events.get(timeout=12)
            if isinstance(event, Exception):
                raise event
            observed, observed_rv, arrived = event
            written_rv = json.loads(result)["metadata"]["resourceVersion"]
            if observed != marker or observed_rv != written_rv or int(written_rv) <= int(rv):
                raise RuntimeError("watch missed an event or returned data at the wrong resourceVersion")
            rv = written_rv
            if index == 0:
                elapsed_start = started
            if index >= 0:
                writes.append(completed - started)
                deliveries.append(arrived - started)
    finally:
        writer.close()

    def milliseconds(values):
        ordered = sorted(values)
        return {
            f"p{p}": ordered[math.ceil(p * len(ordered) / 100) - 1] / 1_000_000
            for p in (50, 99)
        }

    print(json.dumps({
        "phase": phase,
        "samples": samples,
        "writes_per_second": samples * 1_000_000_000 / (max(arrived, completed) - elapsed_start),
        "write_ms": milliseconds(writes),
        "write_to_watch_ms": milliseconds(deliveries),
    }))


if __name__ == "__main__":
    probe(Path(sys.argv[1]), sys.argv[2], int(sys.argv[3]), sys.argv[4])
