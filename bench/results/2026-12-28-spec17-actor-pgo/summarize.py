"""Check the archived builds and report the two extension Pods separately from inventory."""
import gzip
from hashlib import sha256
import json
from pathlib import Path
from statistics import median
import tarfile

HERE = Path(__file__).resolve().parent
ARCHIVE = HERE / "signing.tar.xz"
DIGEST = "fa4d1b8aefc8344573838f02cb21063898ac367142f48a283f6865aa6d3a9b37"
SERVER_PGO = "bf50777d419350df60116f8d337df1d835dcb60490d18b82abbd22a8beb86910"
PROFILE = HERE.parents[2] / "pgo" / "litek8s-actors-x86_64-unknown-linux-musl.profdata.gz"
ROLES = ("coordinator", "gateway")


def window(raw):
    frames = raw["measurements"]
    if len(frames) != 301 or set(raw["pids"]) != {*ROLES, "inventory"}:
        raise ValueError("incomplete sampling window")
    # Take the median of simultaneous sums. The fixture's "actors" total includes inventory.
    pss = [sum(f["roles"][role]["pssKiB"] for role in ROLES) for f in frames]
    cpu = sum(raw["summary"][key][role] for role in ROLES
              for key in ("corePercentByRole", "reapedChildCorePercentByRole"))
    return {"extension.medianPss": median(pss) / 1024, "extension.peakPss": max(pss) / 1024,
            "extension.cpuWithReapedChildrenPercent": cpu}


def main():
    if sha256(ARCHIVE.read_bytes()).hexdigest() != DIGEST:
        raise ValueError("unexpected archive")
    with tarfile.open(ARCHIVE, "r|xz") as archive:
        files = {m.name.removeprefix("signing/"): archive.extractfile(m).read() for m in archive if m.isfile()}
    for line in files["checksums.txt"].decode().splitlines():
        digest, name = line.split(None, 1)
        if sha256(files[name]).hexdigest() != digest:
            raise ValueError(f"checksum mismatch for {name}")
    trained = sha256(gzip.decompress(PROFILE.read_bytes())).hexdigest()
    focus = json.loads(files["focus.json"])
    results = {}
    shared = set()
    for arm in ("signed", "unsigned", "dedicated"):
        proof = json.loads(files[f"{arm}/evidence/builds-proof.json"])
        binaries = proof["artifacts"]
        actor = binaries["litek8s-actors"]
        profile = trained if arm == "dedicated" else SERVER_PGO
        shared.add(tuple(binaries[b]["sha256"] for b in ("litek8s", "litek8s-shim", "agentgateway-linux-amd64")))
        if (proof["release"] is not True or proof["ordering"] is not False or proof["pgoSha256"] != SERVER_PGO
                or any(p != {"opt-level": "s", "codegen-units": 1} for p in proof["profiles"].values())
                or actor["flags"] != [f"-Cprofile-use={profile}.profdata"] or actor["profile"]["debug_assertions"]):
            raise ValueError(f"unexpected build settings for {arm}")
        table = "comparison-dedicated.json" if arm == "dedicated" else "comparison.json"
        metrics = {row["metric"]: row[arm] for row in json.loads(files[table])}
        for tag in ("idle", "post"):
            values = window(json.loads(files[f"{arm}/results/{arm}1/results/{tag}.json"]))
            metrics.update({f"{tag}.{key}": value for key, value in values.items()})
        repeats = [r["ms"] for r in focus[arm]["authenticatedCalls"] if r["worker"] and r["status"] == 202][1:]
        if median(repeats) != focus[arm]["pendingRepeatedMedianMs"] or focus[arm]["exitCode"] != 0:
            raise ValueError("inconsistent supplemental trial")
        results[arm] = {
            "actorBytes": actor["size"], "actorSha256": actor["sha256"], "actorPgoSha256": profile,
            "repeatedCalls": len(repeats), "medianRepeatedMs": median(repeats),
            "dispatchMs": focus[arm]["dispatchMs"],
            "waitingCoordinatorCpuPercent": focus[arm]["waitCgroupCpuPercent"]["coordinator"],
            "metrics": metrics,
        }
    if len(shared) != 1:
        raise ValueError("mismatched server, shim or gateway")
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
