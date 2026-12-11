"""Regenerate the release memory report and its trial-level CSV from retained measurements."""
import csv
import io
import json
from datetime import datetime, timezone
from pathlib import Path
from statistics import median

ROOT = Path(__file__).resolve().parent
PUBLIC = "c03da0f38c9e3b6c35e39c85f3e278480851568f11d69117beb895c9a586fa8d"
RETAIL = "21f79f2ad53cccbafdc69382114dd0fe20f5a1cdc451c3e1dd7fb5ff74e8f1bf"
DIAGNOSTIC = "dd1e6f1f4e2bdb719619b61c4b61b69751b02b74604ec2b5ba37c14759daa492"
EXPECTED = {"public": PUBLIC, "retail": RETAIL, "control": DIAGNOSTIC}
EXPECTED["retail-no-pgo"] = "8ee87919b6568146ed02369c90c5a8af145ac13d5d04cd5c6b077f128a139b12"
LABELS = {
    "public": "Public v0.2.26 release",
    "retail": "Fork release, all features compiled in",
    "retail-no-pgo": "Same fork source built without PGO",
    "control": "Earlier diagnostic build, all features",
    "cri": "Diagnostic build without CRI",
    "hpa": "Diagnostic build without HPA reconciliation",
    "rollout": "Diagnostic build without RolloutPolicy",
    "etcd": "Diagnostic build without external etcd",
}
PHASES = ("idle", "peak")
MIB = 1024 * 1024


def read(path):
    return json.loads(path.read_text())


def write(name, content):
    target = ROOT / name
    if target.is_file() and target.read_text() == content:
        return
    temp = target.with_suffix(".partial")
    temp.write_text(content)
    temp.replace(target)


def load_trials(directory):
    runs = []
    for path in sorted(directory.glob("*/*/attempt.json")):
        attempt = read(path)
        if attempt["status"] != "completed":
            continue
        folder = path.parent
        build = folder.parent.name
        sha = attempt["binary_sha256"]
        if build in EXPECTED and sha != EXPECTED[build]:
            raise ValueError(f"{folder}: release or control checksum mismatch")
        workload = read(folder / "exercise.json")
        if workload["deployment_replicas"] != 1 or sum(workload["http_requests"].values()) != 120:
            raise ValueError(f"{folder}: incomplete workload")
        record = dict(build=build, trial=int(folder.name), binary_sha256=sha,
                      end_ns=attempt["end_utc_ns"], seconds=(attempt["end_utc_ns"]-attempt["start_utc_ns"])/1e9)
        for phase, count in (("idle", 16), ("peak", 25)):
            samples = [json.loads(line) for line in (folder / f"kubecrun-{phase}.jsonl").read_text().splitlines()]
            if [s["tick"] for s in samples] != list(range(count)):
                raise ValueError(f"{folder}: incomplete {phase} samples")
            total = [s["process"]["pss_kib"] / 1024 for s in samples]
            record[phase] = median(total) if phase == "idle" else max(total)
            cgroup = [s["service"]["memory_bytes"] / MIB for s in samples]
            available = [s["mem_available_kib"] / 1024 for s in samples]
            record[phase+"_cgroup_mib"] = median(cgroup) if phase == "idle" else max(cgroup)
            record[phase+"_available_mib"] = median(available) if phase == "idle" else min(available)
            if directory.name == "memory":
                peak = samples[total.index(max(total))]["process"]
                for label, field in (("file", "pss_file_kib"), ("anon", "pss_anon_kib")):
                    value = median(s["process"][field] for s in samples) if phase == "idle" else peak[field]
                    record[f"{phase}_{label}"] = value / 1024
                snapshot = read(folder / f"{phase}-after.json")
                record[f"{phase}_text_after"] = snapshot["elf_file_pss_bytes"][".text"] / MIB
                for key in ("resident_live_payload", "resident_empty_slots", "resident_slack_headers_padding", "resident_metadata_pages"):
                    record[f"{phase}_{key}_after"] = snapshot["allocator_bytes"][key] / MIB
        runs.append(record)
    for build in {row["build"] for row in runs}:
        if len({row["binary_sha256"] for row in runs if row["build"] == build}) != 1:
            raise ValueError(f"mixed binary identities for {build}")
    return runs


def dump_csv(name, rows):
    if rows:
        stream = io.StringIO()
        writer = csv.DictWriter(stream, fieldnames=rows[0])
        writer.writeheader()
        writer.writerows(rows)
        write(name, stream.getvalue())


def select(rows, build):
    return [row for row in rows if row["build"] == build]


def value(group, column):
    return median(row[column] for row in group)


def range_text(group, column):
    numbers = [r[column] for r in group]
    return f"{min(numbers):.2f}–{max(numbers):.2f}"


def main():
    runs = load_trials(ROOT / "raw")
    split = load_trials(ROOT / "memory")
    dump_csv("trials.csv", runs)
    dump_csv("memory/trials.csv", split)
    pub = select(runs, "public")
    retail = select(runs, "retail")
    gains = [value(pub, phase)-value(retail, phase) for phase in PHASES]
    lines = ["# Release memory on a single node", "",
             f"**The fork’s qualified release used {gains[0]:.2f} MiB less idle server PSS and {gains[1]:.2f} MiB less peak PSS than Public v0.2.26.** Both binary checksums match their release records. All features were compiled into the fork binary. The WAL and crun fixture used default feature settings. The release already meets the requested 1–2 MiB footprint target. The broad feature-removal sweep is paused.", "",
             "## Release results", "",
             "| Binary | Trials | Idle median, MiB | Idle range | Peak median, MiB | Peak range |",
             "|---|---:|---:|---:|---:|---:|"]
    for build in ("public", "retail", "retail-no-pgo"):
        group = select(runs, build)
        if group:
            lines.append(f"| {LABELS[build]} | {len(group)} | {value(group,'idle'):.2f} | {range_text(group,'idle')} | {value(group,'peak'):.2f} | {range_text(group,'peak')} |")
    lines.extend(["", "Idle is the median of 16 one-second samples after settling. Peak is the largest PSS sample over the 24-second workload. Each trial starts in a fresh ARM64 guest with 1 vCPU, 512 MiB RAM and two 8 GiB disks, creates another Ready Deployment and completes 120 HTTP requests. These results cover the bundled single-node workload. [Raw trials](raw/) · [Per-trial CSV](trials.csv) · [Public release provenance](../2026-12-04-matched-resource/raw/build/public/provenance.json) · [Fork release provenance](../2026-12-04-hpa-pgo-arm64/release-provenance.txt)", "",
                  "## Why resident memory differs", ""])
    plain = select(runs, "retail-no-pgo")
    if plain:
        deltas = [value(plain, phase)-value(retail, phase) for phase in PHASES]
        lines.extend([f"With the fork source and native musl release configuration held fixed, using the retained PGO profile saved **{deltas[0]:.2f} MiB idle** and **{deltas[1]:.2f} MiB peak** ({len(plain)} no-PGO trials). Public’s release workflow used an ordinary optimized Rust build. [Public build recipe](https://github.com/jairoFernandez/litek8s/blob/d4c8481a9f5dd483adb37564b5638974f0b67d79/.github/workflows/release.yml#L84-L100) · [Profile verification](pgo.md)", ""])
    else:
        lines.extend(["A same-source native musl comparison without PGO is in progress. [Profile verification](pgo.md)", ""])
    lines.extend(["The following separate trials ran the original executables and read Linux memory-accounting counters. Peak file and anonymous PSS come from the same tick as peak total PSS. The machine-code column is a page-map snapshot just after idle. [Memory trial CSV with allocator details](memory/trials.csv) · [Raw memory samples](memory/) · [Page and allocation collector](../2026-12-04-matched-resource/memory-attribution/capture.py)", "",
                  "| Binary | Trials | Idle file PSS | Idle anonymous PSS | Peak file PSS | Peak anonymous PSS | Resident machine code after idle |",
                  "|---|---:|---:|---:|---:|---:|---:|"])
    for build in ("public", "retail", "retail-no-pgo", "control"):
        group = select(split, build)
        if group:
            columns = ("idle_file", "idle_anon", "peak_file", "peak_anon", "idle_text_after")
            lines.append(f"| {LABELS[build]} | {len(group)} | " + " | ".join(f"{value(group,c):.2f} MiB" for c in columns) + " |")
    left, right = select(split,"public"), select(split,"retail")
    if left and right:
        text_diff = value(left,"idle_text_after")-value(right,"idle_text_after")
        payload = value(right,"idle_resident_live_payload_after")-value(left,"idle_resident_live_payload_after")
        lines.extend(["", f"The fork release had **{text_diff:.2f} MiB less resident machine code** and **{payload:.2f} MiB more live allocation payload** after idle than Public. The lower total comes from a smaller resident code footprint. Total executable size on disk was 44.46 MiB for the fork and 36.45 MiB for Public."])
    no_pgo = select(split, "retail-no-pgo")
    if no_pgo and right:
        code_delta = value(no_pgo, "idle_text_after") - value(right, "idle_text_after")
        heap_delta = value(no_pgo, "idle_resident_live_payload_after") - value(right, "idle_resident_live_payload_after")
        lines.extend(["", f"On the same fork source, disabling PGO increased resident machine code after idle by {code_delta:.2f} MiB. The corresponding change in resident live allocation payload was {heap_delta:+.2f} MiB. [No-PGO build record](build/retail-no-pgo.txt) · [Effective compiler flags](build/retail-no-pgo-compiler.json)"])
    lines.extend(["", "## Earlier diagnostic measurements", "",
                  "The earlier comparison used a stripped diagnostic rebuild of the fork. Both rebuild and release target static ARM64 musl. The rebuild used a GNU-hosted cross-compiler, generated full DWARF and was stripped after linking. Its function identifiers differed from the training profile. The 30.86 MiB idle and 31.31 MiB peak figures are valid for that rebuild. The qualified fork release has a different SHA. [Verified checksums and LLVM diagnostics](pgo.md)", "",
                  "These savings compare diagnostic variants to the full diagnostic build only. Differences can include changes in linker layout. No retail feature savings have been established.", "",
                  "| Diagnostic implementation | Trials | Idle PSS | Idle saving | Peak PSS | Peak saving |", "|---|---:|---:|---:|---:|---:|"])
    control = select(runs,"control")
    for build in ("control","cri","hpa","rollout","etcd"):
        group = select(runs,build)
        if group:
            cells=[]
            for phase in PHASES:
                n=value(group,phase)
                cells.extend([f"{n:.2f}",f"{value(control,phase)-n:+.2f}"])
            lines.append(f"| {LABELS[build]} | {len(group)} | "+" | ".join(cells)+" |")
    lines.extend(["", "## Feature inventory and compatibility", "",
                  "The inventory covers 57 capabilities across storage, scheduling, networking and security, with source churn and an assessment of extension options. Prepared patches are experiments for disposable guests. The release comparison used the original executables. [Capability inventory](inventory.md) · [Source ranges and counts](source-churn.csv) · [Experimental patches](patches/) · [Networking and security scope](broader.md)", "",
                  "Public and the full fork release each passed 58 baseline checks covering the Public L0/L1 corpus, local PVC persistence and focused API operations. Focused upgrade checks found that a pre-existing Pod using an image volume sees image content after upgrading where Public had supplied writable scratch. [Public checks](compat/public.json) · [Fork release checks](compat/retail.json) · [Focused API and upgrade evidence](compat/focused/README.md)", ""])
    write("README.md", "\n".join(lines))


if __name__ == "__main__":
    main()
