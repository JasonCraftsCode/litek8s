"""Enrich one trusted placement record using Fleet's read-only Get host API.

Pass a read-only Fleet API token on standard input. The origin comes from the
operator and must match the provisioned binding. No API response can update
membership, credentials, maintenance authority or inventory revision.
"""
import argparse
from contextlib import closing
from datetime import datetime
import http.client
import json
from pathlib import Path
import ssl
import sys
import time
from urllib.parse import urlsplit
from uuid import UUID

MAX_BODY = 2 * 1024 * 1024


def check(ok, message):
    if not ok:
        raise ValueError(message)


def instant(value):
    stamp = datetime.fromisoformat(value.replace("Z", "+00:00"))
    check(stamp.tzinfo is not None, "missing time zone")
    return stamp.timestamp()


def get_host(origin, host_id, token, ca=None):
    url = urlsplit(origin)
    check(url.scheme == "https" and url.hostname and not url.username and not url.password
          and not url.path and not url.query and not url.fragment and "@" not in url.netloc,
          "expected an HTTPS origin")
    check(type(host_id) is int and host_id > 0, "expected a numeric host ID")
    check(token and token.isascii() and token.isprintable() and " " not in token, "invalid API token")
    context = ssl.create_default_context(cafile=ca)
    with closing(http.client.HTTPSConnection(url.hostname, url.port, timeout=10, context=context)) as connection:
        connection.request("GET", f"/api/v1/fleet/hosts/{host_id}",
                           headers={"Authorization": "Bearer " + token, "Accept": "application/json"})
        response = connection.getresponse()
        # Never follow a redirect with an inventory credential.
        check(response.status == 200, f"Fleet returned HTTP {response.status}")
        body = response.read(MAX_BODY + 1)
        check(len(body) <= MAX_BODY, "oversized host report")
        return json.loads(body)["host"]


def enrich(record, origin, token, now, ca=None):
    source = record["fleet"]
    check(source["origin"] == origin, "untrusted Fleet origin")
    check(type(source["hostId"]) is int and source["hostId"] > 0 and
          (source["fleetId"] is None or type(source["fleetId"]) is int and source["fleetId"] > 0),
          "invalid Fleet binding")
    expected = UUID(source["uuid"])
    check(expected.int != 0, "missing hardware identity")
    host = get_host(origin, source["hostId"], token, ca)
    # The API can fall back to a serial number or hostname for an unknown ID.
    check(type(host["id"]) is int and host["id"] == source["hostId"] and UUID(host["uuid"]) == expected and
          type(host["fleet_id"]) is type(source["fleetId"]) and host["fleet_id"] == source["fleetId"],
          "host identity or fleet assignment changed")
    seen = instant(host["seen_time"])
    check(seen <= now and 0 <= record["confirmedAt"] <= now, "invalid observation time")
    facts = {k: host[k] for k in ("platform", "os_name", "os_version", "cpu_type", "detail_updated_at")}
    check(all(isinstance(v, str) and 0 < len(v) <= 256 for v in facts.values()), "incomplete OS report")
    check(instant(facts["detail_updated_at"]) <= now, "invalid inventory time")
    facts["last_restarted_at"] = host.get("last_restarted_at")
    if facts["last_restarted_at"]:
        check(instant(facts["last_restarted_at"]) <= now, "invalid restart time")
    # A manager heartbeat never refreshes stale cluster evidence.
    return dict(record, confirmedAt=min(record["confirmedAt"], seen),
                online=record["online"] is True and host["status"] == "online", hostFacts=facts)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inventory", type=Path)
    parser.add_argument("--origin", required=True, help="trusted Fleet HTTPS origin")
    parser.add_argument("--ca", type=Path, help="optional trusted CA bundle")
    args = parser.parse_args()
    try:
        source = json.loads(args.inventory.read_bytes())
        token = sys.stdin.readline(8193).rstrip("\r\n")
        check(len(token) <= 8192, "invalid token")
        report = enrich(source, args.origin, token, time.time(), args.ca)
    except (KeyError, TypeError, AttributeError, OSError, ValueError, OverflowError, http.client.HTTPException):
        # Do not reflect provider error bodies, tokens or raw inventory.
        sys.exit("Hold. Fleet inventory unavailable or inconsistent with the registered host.")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
