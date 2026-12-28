"""Read the fixed evidence archive without extracting files or executing its fixture."""
import hashlib
import json
from pathlib import Path
from statistics import median
import tarfile

ARCHIVE = Path(__file__).with_name("paired.tar.xz")
SHA256 = "fb78320a1c8c593bc9fbf70ffe606cf76ec7ef66f82bee2f7c9afe9a86cdb5b8"
PGO = "bf50777d419350df60116f8d337df1d835dcb60490d18b82abbd22a8beb86910"


def window(files, path, tag, summary):
    details = summary["windows"][tag]
    raw = json.loads(files[path + tag + ".json"])
    extra = [json.loads(s) for s in files[path + tag + "-extra.jsonl"].splitlines()]
    events = [json.loads(s) for s in files[path + "timeline.jsonl"].splitlines()]
    pids = next(e["other"] for e in events if e["step"] == tag + "-end")
    server, = [pid for pid, entry in pids.items() if entry["program"] == "litek8s"]
    shims = [pid for pid, entry in pids.items() if entry["program"] == "litek8s-shim"]
    roles = set(raw["pids"]) - {"inventory"}
    expected = {"coordinator", "gateway"}
    if summary["arm"] == "separate":
        expected.update(("runner", "connector", "bridge", "verifier"))
    if roles != expected or len(extra) != 301 or len(raw["measurements"]) != 301:
        raise ValueError("incomplete sample set")

    # Join by one-second frame index. Each median below is over simultaneous sums.
    frames = []
    for app, host in zip(raw["measurements"], extra, strict=True):
        ext = sum(app["roles"][name]["pssKiB"] for name in roles)
        native = host["processes"][server]["pssKiB"]
        monitors = sum(host["processes"][pid]["pssKiB"] for pid in shims)
        site = ext + native + monitors + app["roles"]["inventory"]["pssKiB"]
        frames.append((ext, ext + native, site))
    extension, with_server, site = zip(*frames)
    if median(site) != details["site"]["pssKiB"]["median"] or max(site) != details["site"]["pssKiB"]["peak"]:
        raise ValueError("site total differs from original measurement")

    def child_ticks(frame):
        return sum(frame["processes"][p]["reapedChildTicks"] for p in [server, *shims])

    report = raw["summary"]
    ext_cpu = sum(report[key][role] for key in ("corePercentByRole", "reapedChildCorePercentByRole")
                  for role in sorted(roles))
    probe_cpu = 100 * (child_ticks(extra[-1]) - child_ticks(extra[0])) / (
        summary["hz"] * (extra[-1]["t"] - extra[0]["t"]))
    site_cpu = (report["corePercentWithReapedChildren"] + details["server"]["processCpuPercent"]
                + details["shims"]["processCpuPercent"] + probe_cpu)
    return {
        "samples": len(frames),
        "medianPssKiB": {
            "extension": median(extension),
            "extensionWithServer": median(with_server),
            "site": median(site),
            "server": details["server"]["pssKiB"]["median"],
            "shims": details["shims"]["pssKiB"]["median"],
            "roles": report["medianByRoleKiB"],
        },
        "peakSitePssKiB": max(site),
        "medianGuestUsedKiB": details["guest"]["medianUsedKiB"],
        "medianSiteCgroupBytes": details["site"]["cgroupMemoryBytes"]["median"],
        "extensionCpuPercentWithChildren": round(ext_cpu, 5),
        "siteCpuPercentWithChildren": round(site_cpu, 5),
        "siteCgroupCpuPercent": round(details["site"]["cgroupCpuPercent"], 5),
    }


def main():
    if hashlib.sha256(ARCHIVE.read_bytes()).hexdigest() != SHA256:
        raise ValueError("unexpected evidence digest")
    with tarfile.open(ARCHIVE, "r|xz") as archive:
        files = {m.name.removeprefix("paired/"): archive.extractfile(m).read() for m in archive if m.isfile()}
    for line in files["checksums.txt"].decode().splitlines():
        digest, name = line.split(None, 1)
        if hashlib.sha256(files[name]).hexdigest() != digest:
            raise ValueError(f"invalid checksum for {name}")

    results = {}
    for arm, run in (("base", "separate1"), ("combined", "combined2")):
        proof = json.loads(files[f"{arm}/evidence/builds-proof.json"])
        if (proof["release"] is not True or proof["pgoSha256"] != PGO or proof["ordering"] is not False
                or any(p != {"opt-level": "s", "codegen-units": 1} for p in proof["profiles"].values())):
            raise ValueError("mismatched optimization settings")
        directory = f"{arm}/results/{run}/"
        summary = json.loads(files[directory + "summary.json"])
        results[summary["arm"]] = {tag: window(files, directory + "results/", tag, summary)
                                   for tag in ("idle", "post")}
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
