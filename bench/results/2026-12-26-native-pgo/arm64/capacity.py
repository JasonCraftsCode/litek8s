"""Check matched single-node capacity runs and print medians of 3 per build."""

import gzip
import json
from pathlib import Path
from statistics import median

ROOT = Path(__file__).parent
ROLES = {"head": "qualification", "size": "size-replay"}


def totals(samples):
    result = {}
    for n in (1, 5, 20):
        rows = [s for r in samples for s in r["steps"] if s["pods"] == n]
        if len(rows) != 3:
            raise ValueError(f"expected three measurements of {n} Pods")
        result[n] = {
            "server_mib": median(s["server"]["Pss"] / 1024 for s in rows),
            "shims_mib": median(s["shims"]["Pss"] / 1024 for s in rows),
            "combined_mib": median((s["shims"]["Pss"] + s["server"]["Pss"]) / 1024 for s in rows),
            "anon_mib": median((s["shims"]["Pss_Anon"] + s["server"]["Pss_Anon"]) / 1024 for s in rows),
            "idle_pct": median((s["server_cpu_us"] + s["shim_cpu_us"]) / (10000 * s["idle_s"]) for s in rows),
            "list_cpu_us": median(s["list_pods"]["batch_cpu_usec"] / 1000 for s in rows),
            "p99_ms": median(s["list_pods"]["p99_ms"] for s in rows),
        }
    result["after_delete_mib"] = median(r["after_delete"]["Pss"] / 1024 for r in samples)
    return result


def summarize(rows):
    expected = ["head1", "size1", "size2", "head2", "head3", "size3"]
    if [r["tag"] for r in rows] != ["scale-" + tag for tag in expected]:
        raise ValueError("missing or misordered comparison")
    result = {}
    for name, profile in ROLES.items():
        record = (ROOT / profile / "provenance.txt").read_text().splitlines()
        server, shim = [line.split()[0] for line in record if "  target/musl/" in line]
        samples = [r for r in rows if r["tag"].startswith("scale-" + name)]
        for row in samples:
            if row["binary_sha256"] != server or row["nodes"] != ["pgo1"] or row["topology"] != "capacity":
                raise ValueError("unexpected server")
            if [s["pods"] for s in row["steps"]] != [1, 5, 20]:
                raise ValueError("incomplete steps")
            for s in row["steps"]:
                p = s["list_pods"]
                if (s["shims"]["count"] != s["pods"] or s["shims"]["shim_sha256"] != shim or
                        s["idle_s"] < 15 or p["samples"] != 200 or p["batch_requests"] != 1000 or
                        p["batch_cpu_usec"] <= 0):
                    raise ValueError("invalid monitor or CPU measurements")
        result[name] = totals(samples)
    return result


if __name__ == "__main__":
    with gzip.open(ROOT / "capacity.json.gz", "rt") as stream:
        print(json.dumps(summarize(json.load(stream)), indent=2))
