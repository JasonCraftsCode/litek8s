"""Verify the conditional SELinux checks in a single-worker 924–926 run.

Supply the run's raw audit records (container openat), journalctl -o cat
output of the status view and tracefs selinux_inode_permission returns.
Run --check-live separately. A successful JUnit alone can miss all denials.
"""

import argparse
from pathlib import Path
import re


FLAG = "/sys/fs/selinux/enforce"
FILE = "/mounted_volume/TEST"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def opens(audit):
    calls = {}
    paths = []
    for line in audit.split("\n"):
        fields = dict(re.findall(r'\b(\w+)=("[^"]*"|\S+)', line.partition("\x1d")[0]))
        if fields.get("type") == "SYSCALL" and ":container_t:" in fields.get("subj", ""):
            calls[fields["msg"]] = fields
        if fields.get("type") == "PATH" and fields.get("name") in (f'"{FILE}"', f'"{FLAG}"'):
            paths.append(fields)
    return [(calls[path["msg"]], path) for path in paths if path["msg"] in calls]


def verify(audit, journal, trace):
    events = opens(audit)
    require(len(events) == 15, f"expected three sets of five opens, got {len(events)}")
    reads = re.findall(r"^pid=(\d+) offset=0 bytes=1 first=31$", journal, re.M)
    denials = re.findall(r"^\s*cat-(\d+)\s+.*<- selinux_inode_permission\) result=-13$", trace, re.M)
    require(len(reads) == len(denials) == 3, "missing or extra enforcement reads or SELinux denials")
    for index in range(3):
        batch = events[index * 5:index * 5 + 5]
        calls, paths = zip(*batch)
        require([p["name"].strip('"') for p in paths] == [FILE, FILE, FILE, FLAG, FILE],
                "unexpected open sequence")
        require(paths[0]["nametype"] == "CREATE" and
                len({(p["dev"], p["inode"]) for p in paths[:3]}) == 1 and
                all(p["obj"].endswith(":container_file_t:s0:c0,c1") for p in paths[:3]),
                "creation and matching-label reads must use the same labeled inode")
        require(all(c["subj"].endswith(":container_t:s0:c0,c1") for c in calls[:3]) and
                all(c["subj"].endswith(":container_t:s0:c2,c3") for c in calls[3:]),
                "unexpected workload labels")
        require(calls[0]["ppid"] == calls[1]["ppid"] and calls[3]["ppid"] == calls[4]["ppid"] and
                len({c["ppid"] for c in calls}) == 3, "expected three separate containers")
        require(all(c["comm"] == '"cat"' for c in calls[1:]) and
                all(int(c["exit"]) >= 0 for c in calls[:4]) and calls[4]["exit"] == "-13",
                "expected successful opens followed by EACCES")
        require(calls[3]["pid"] == reads[index] and calls[4]["pid"] == denials[index],
                "status read or SELinux denial came from a different process")
        print(" ".join(c["msg"] for c in calls), "inode", paths[0]["inode"],
              "flag PID", reads[index], "denied PID", denials[index])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("audit", "journal", "trace"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    verify(args.audit.read_text(), args.journal.read_text(), args.trace.read_text())
