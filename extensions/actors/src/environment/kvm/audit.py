#!/usr/bin/env python3
"""Audit a completed disposable six-boot KVM record. Never authorize an action."""
import argparse
import json
from pathlib import Path
import re
import signal
import subprocess
import tempfile

from stage import CASES, RECIPE, canonical, fixture, require, sha
from trial import EXPECTED, LIMITS, OBSERVATION_DOMAIN, REPORT_DOMAIN, SOURCE_DOMAIN, boot_id


def unique(pairs):
    value = dict(pairs)
    require(len(pairs) == len(value), "repeated JSON property")
    return value


def read(path):
    with path.open("rb") as source:
        data = source.read(131073)
    require(0 < len(data) <= 131072, "invalid evidence size")
    return json.loads(data, object_pairs_hook=unique)


def verify(work, binary, public, domain, proof):
    require(set(proof) == {"payload", "signature"} and re.fullmatch(r"[a-f0-9]{64}", public),
            "invalid proof or public key")
    data = canonical([domain, proof["payload"]])
    require(len(data) <= 8192 and re.fullmatch(r"[a-f0-9]{128}", proof["signature"]), "invalid proof size")
    (work / "public.der").write_bytes(bytes.fromhex("302a300506032b6570032100" + public))
    (work / "message").write_bytes(data)
    (work / "signature").write_bytes(bytes.fromhex(proof["signature"]))
    completed = subprocess.run([binary, "pkeyutl", "-verify", "-pubin", "-keyform", "DER",
                                "-inkey", "public.der", "-sigfile", "signature", "-rawin", "-in", "message"],
                               cwd=work, env={"HOME": str(work), "LC_ALL": "C"}, timeout=10,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    require(completed.returncode == 0, "invalid signature")
    return proof["payload"]


def audit(document, approved, source_key, host_key, openssl):
    manifest = document["manifest"]
    require(document["executed"] is True and document["siteQualified"] is False and
            document["sha256"] == approved == sha(canonical(manifest)), "manifest mismatch")
    require(document["sourceKey"] == source_key and document["supervisorKey"] == host_key
            and source_key != host_key, "wrong issuer")
    require(len(document["runs"]) == len(CASES), "incomplete trial")
    boots, attempts = set(), set()
    observations = []
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        for name, run in zip(CASES, document["runs"]):
            source = verify(work, openssl, source_key, SOURCE_DOMAIN, run["source"])
            require(source == fixture(name)[1] and sha(canonical(source)) == manifest["fixtures"][name],
                    "wrong source or recipe")
            assignment = run["assignment"]
            nonce = assignment["attempt"]
            require(re.fullmatch("[a-f0-9]{32}", nonce) and nonce not in attempts, "attempt reused")
            attempts.add(nonce)
            boot_id(["ACTORS-READY", nonce, assignment["boot"]], nonce, boots)
            require(assignment["candidate"] == sha(canonical(source)) and assignment["generation"] == 1
                    and assignment["recipient"] == "user/disposable" and assignment["architecture"] == "x86_64"
                    and assignment["runtimeQualification"] == approved and assignment["inventory"] == manifest["inventory"]
                    and assignment["dependencies"] == {"lockfile": source["lockfile"], "vendor": source["vendor"]}
                    and re.fullmatch("[a-f0-9]{64}", assignment["image"]) and assignment["limits"] == LIMITS,
                    "wrong assignment")
            report = verify(work, openssl, host_key, REPORT_DOMAIN, run["report"])
            observation = verify(work, openssl, host_key, OBSERVATION_DOMAIN, run["observation"])
            require(report["assignment"] == sha(canonical([REPORT_DOMAIN, RECIPE, assignment]))
                    and report["boot"] == assignment["boot"] and observation["report"] == sha(canonical(report)),
                    "report substitution")
            forced = name in ("cancel", "expire", "partition")
            require(observation["outcome"] == EXPECTED[name] and observation["scope"] == "synthetic-only"
                    and observation["vmExit"] == (-signal.SIGKILL if forced else 0)
                    and observation["authorized"] is (name not in ("cancel", "expire"))
                    and report["cancelled"] is forced and report["exitCode"] == (0 if name == "pass" else 1),
                    "wrong observed outcome")
            require(all(report[k] is True for k in ("destroyed", "dedicatedMicrovm", "hostLeaseEnforced",
                                                    "privateScratch", "readOnlyInputs"))
                    and all(report[k] == 0 for k in ("interfaces", "credentials", "outboundBytes")),
                    "isolation or cleanup unverified")
            require(0 < assignment["issuedAt"] <= report["startedAt"] <= report["destroyedAt"]
                    < assignment["issuedAt"] + LIMITS["seconds"]
                    and assignment["expiresAt"] == assignment["issuedAt"] + LIMITS["seconds"],
                    "invalid recorded lease")
            for key, ceiling in [("peakProcesses", LIMITS["processes"]),
                                 ("peakMemoryBytes", LIMITS["memoryMiB"] << 20),
                                 ("peakScratchBytes", LIMITS["scratchMiB"] << 20),
                                 ("outputBytes", LIMITS["outputBytes"]),
                                 ("cpuMillis", LIMITS["seconds"] * LIMITS["cpu"] * 1000),
                                 ("costMicros", LIMITS["maximumMicros"])]:
                require(type(report[key]) is int and 0 <= report[key] <= ceiling, "resource limit")
            require(report["peakProcesses"] and report["peakMemoryBytes"] and
                    (report["outputBytes"] == 0) == forced, "missing measurements")
            observations.append({"case": name, "boot": report["boot"], "outcome": observation["outcome"]})
    return {"verifiedHistoricalTrials": observations, "siteQualified": False, "publicationAuthorized": False}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("evidence", type=Path)
    parser.add_argument("--approved", required=True)
    parser.add_argument("--source-key", required=True)
    parser.add_argument("--supervisor-key", required=True)
    parser.add_argument("--openssl", type=Path, default=Path("/usr/bin/openssl"))
    args = parser.parse_args()
    print(json.dumps(audit(read(args.evidence), args.approved, args.source_key, args.supervisor_key,
                           args.openssl), indent=2))
