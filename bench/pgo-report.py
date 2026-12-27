#!/usr/bin/env python3
"""Summarize a completed pgo-run.sh comparison."""

import argparse
import hashlib
import json
import math
import pathlib
import statistics

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("build_dir", type=pathlib.Path)
parser.add_argument("tag", help="tag passed to the comparison runner")
mode = parser.add_mutually_exclusive_group()
mode.add_argument("--paired", action="store_true", help="report pgo-run.sh pair or pair-all")
mode.add_argument("--shim", action="store_true", help="report pgo-run.sh compare-shim")
mode.add_argument("--microvm", choices=("crun", "dedicated", "shared"), help="report pgo-run.sh compare-microvm")
parser.add_argument("--unstripped-bytes", type=int, nargs=2, metavar=("BEFORE", "AFTER"),
                    help="sizes of matching builds with symbols retained, in bytes")
args = parser.parse_args()
results_dir = args.build_dir / "results"

baseline, candidate = ("base", "head") if args.paired else ("stock", "optimize")
before_label, after_label = ("Base", "Head") if args.paired else ("Stock", "PGO")
if args.shim:
    baseline, candidate = "optimize-core", "optimize"
    first_result = results_dir / f"{args.tag}-shim-1.json"
    if first_result.is_file() and first_result.stat().st_size and json.loads(first_result.read_text())["stage"] == "optimize":
        baseline, candidate = "optimize", "optimize-shim"
    before_label, after_label = "Core PGO", "Core and shim PGO"
elif args.microvm:
    baseline, candidate = "optimize", "optimize-microvm"
    before_label, after_label = "Existing PGO", "PGO with microVM guest"

def measurements(rows, *keys):
    values = []
    for row in rows:
        value = row
        for key in keys:
            value = value[key]
        values.append(value)
    return values

def median(rows, *keys):
    return statistics.median(measurements(rows, *keys))

def metric(label, unit, scale, *keys):
    before, after = (median(rows, *keys) * scale for rows in (stock, pgo))
    bands = ""
    if args.paired or args.shim or args.microvm:
        for rows in stock, pgo:
            values = measurements(rows, *keys)
            bands += f" {min(values)*scale:.3f}–{max(values)*scale:.3f} |"
    print(f"| {label} ({unit}) | {before:.3f} | {after:.3f} | {after-before:+.3f} |{bands}")

all_roles = ("shim", "worker", "follower", "single", "leader")
available = {role for role in all_roles if any(results_dir.glob(f"{args.tag}-{role}-*.json"))}
if args.shim:
    roles = ("shim",)
elif args.microvm:
    roles = ({"crun": "microvm-crun", "dedicated": "microvm", "shared": "microvm-shared"}[args.microvm],)
elif available & {"shim", "follower"}:
    roles = all_roles
elif args.paired:
    roles = ("single",)
else:
    roles = ("worker", "single", "leader") if "worker" in available else ("single", "leader")
pgo_memory = {}
for topology in roles:
    rows = []
    for index in range(1, 7):
        path = results_dir / f"{args.tag}-{topology}-{index}.json"
        if not path.is_file() or not path.stat().st_size:
            parser.error(f"missing completed case: {path}")
        rows.append(json.loads(path.read_text()))
    stock = [row for row in rows if row["stage"] == baseline]
    pgo = [row for row in rows if row["stage"] == candidate]
    if len(stock) != 3 or len(pgo) != 3 or any(row["topology"] != topology for row in rows):
        parser.error(f"expected three {baseline} and three {candidate} results for {topology}")
    if any("binary_sha256" in row for row in rows):
        for build, samples in ((baseline, stock), (candidate, pgo)):
            expected = hashlib.sha256((args.build_dir / build).read_bytes()).hexdigest()
            if any(row.get("binary_sha256") != expected for row in samples):
                parser.error(f"{topology} did not run the expected {build} executable")
    if topology == "shim" or args.microvm:
        # Older single-executable baselines have no separate monitor.
        digests = set()
        for build, group in ((baseline, stock), (candidate, pgo)):
            path = args.build_dir / f"{build}.shim"
            samples = ([row["provenance"] for row in group] if args.microvm else
                       [row["shims"][n] for row in group for n in ("one", "eight")])
            observed = {sample.get("shim_sha256") for sample in samples}
            if observed == {None} and not path.exists():
                continue
            if not path.is_file() or observed != {hashlib.sha256(path.read_bytes()).hexdigest()}:
                parser.error(f"{build} monitor differs from measured executable")
            digests.update(observed)
        if args.microvm and len(digests) > 1:
            parser.error("guest training comparison must use the same monitor")
        if args.shim and digests and len(digests) != 2:
            parser.error("shim comparison requires distinct monitor binaries")
    print(f"\n### {topology}\n")
    if args.microvm and not any("rollout" in row for row in rows):
        print("Steady-state samples only. Rollout and surge qualification remain unmeasured.\n")
    header = f"| Median of three runs | {before_label} | {after_label} | Change |"
    separator = "|---|---:|---:|---:|"
    if args.paired or args.shim or args.microvm:
        header += f" {before_label} min–max | {after_label} min–max |"
        separator += "---:|---:|"
    print(header)
    print(separator)
    if args.microvm:
        configs = {(row["cache"], row["replicas"], row["provenance"]["memory_limit"], row["provenance"]["image"],
                    row["provenance"]["linux_release"], row["provenance"]["node_cpus"], row["provenance"]["node_mem_total_kib"],
                    tuple(row["provenance"]["image_ids"]), row["vm_count"]) for row in rows}
        if len(configs) != 1:
            parser.error("microVM measurements have differing workload or host configurations")
        if not all(row["provenance"]["image_ids"] and all(row["provenance"]["image_ids"]) for row in rows):
            parser.error("microVM measurement is missing the workload image identity")
        for build, group in ((baseline, stock), (candidate, pgo)):
            digest = hashlib.sha256()
            with (args.build_dir / build).open("rb") as executable:
                for chunk in iter(lambda: executable.read(1024 * 1024), b""):
                    digest.update(chunk)
            if {row["provenance"]["binary_sha256"] for row in group} != {digest.hexdigest()}:
                parser.error(f"microVM measurements do not match the {build} executable")
        if stock[0]["provenance"]["binary_sha256"] == pgo[0]["provenance"]["binary_sha256"]:
            parser.error("the two PGO arms ran the same binary")
        if args.microvm == "shared":
            templates = {row["provenance"].get("shared_class_sha256") for row in rows}
            if len(templates) != 1 or not all(templates):
                parser.error("shared PGO trials require one matching RuntimeClass template")
        if args.microvm != "crun":
            assets = set()
            for row in rows:
                provenance = row["provenance"]
                manifest = provenance["guest_manifest"]
                if manifest["litek8sSha256"] != provenance["binary_sha256"]:
                    parser.error("the guest manifest does not match its measured executable")
                assets.add((provenance["helper_sha256"], manifest["kernelRelease"], manifest["guestProtocolVersion"],
                            *(manifest["sha256"][name] for name in ("vmlinux", "initrd.gz", "PACKAGES.txt"))))
                initial = {entry["vm_id"] for entry in row["evidence"]}
                if not row["loaded"] or any(set(sample["vms"]) != initial
                        for sample in (row["idle_start"], row["idle"], *row["loaded"])):
                    parser.error("missing or unexpected microVM in memory samples")
                cohorts = [row["evidence"]]
                if "rollout" in row:
                    cohorts.append(row["rollout"]["evidence"])
                expected_vms = 1 if args.microvm == "shared" else row["replicas"]
                for cohort in cohorts:
                    if (len(cohort) != row["replicas"] or row["vm_count"] != expected_vms
                            or not all(entry.get("kvm_vm_fd") is True for entry in cohort)
                            or len({entry["sandbox_id"] for entry in cohort}) != row["replicas"]
                            or len({entry["vm_id"] for entry in cohort}) != expected_vms
                            or len({entry["boot_id"] for entry in cohort}) != expected_vms):
                        parser.error("invalid initial or replacement microVM runtime evidence")
                generations = {entry["vm_id"] for cohort in cohorts for entry in cohort}
                if len(cohorts) == 2:
                    old, new = cohorts
                    for key in ("pod_uid", "sandbox_id"):
                        if {entry[key] for entry in old} & {entry[key] for entry in new}:
                            parser.error(f"microVM rollout reused {key}")
                    for key in ("vm_id", "boot_id"):
                        before, after = ({entry[key] for entry in cohort} for cohort in cohorts)
                        if (before != after if args.microvm == "shared" else before & after):
                            parser.error(f"unexpected microVM rollout {key}")
                statuses = row.get("helper_wait_status", {})
                if not generations or statuses.keys() != generations or any(
                        type(status) is not int or status != 0 for status in statuses.values()):
                    parser.error("missing or unclean microVM helper exit status")
            if len(assets) != 1:
                parser.error("microVM measurements have differing KVM helper/kernel inputs")

        def working_set(sample):
            return sample["host_agent_cgroup"]["working_set_bytes"] + sample["host_runtime_cgroup"]["working_set_bytes"]

        def cpu(sample):
            return sample["host_agent_cgroup"]["cpu_usec"] + sample["host_runtime_cgroup"]["cpu_usec"]

        def cpu_rate(start, end, counter):
            elapsed_usec = (end["monotonic_ns"] - start["monotonic_ns"]) / 1000
            delta = counter(end) - counter(start)
            if elapsed_usec <= 0 or delta < 0:
                parser.error("microVM CPU samples have a non-monotonic timestamp or counter")
            return 100 * delta / elapsed_usec

        rollout_present = ["rollout" in row for row in rows]
        if any(rollout_present) and not all(rollout_present):
            parser.error("microVM comparison mixes measurements with and without rollout samples")
        if all(rollout_present):
            strategies = {(row["rollout"]["strategy"]["maxSurge"], row["rollout"]["strategy"]["maxUnavailable"],
                           row["rollout"]["min_ready_seconds"]) for row in rows}
            if len(strategies) != 1 or next(iter(strategies))[:2] != (1, 0):
                parser.error("microVM measurements have different surge or availability settings")

        for row in rows:
            idle, start = row["idle"], row["idle_start"]
            row["idle_cpu_core_pct"] = cpu_rate(start, idle, cpu)
            row["peak"] = max(row["loaded"], key=working_set)
            for phase in ("idle", "peak"):
                sample = row[phase]
                sample["incremental_host_working_set_bytes"] = working_set(sample) - working_set(row["baseline"])
                if args.microvm != "crun":
                    for key in ("pss_kib", "pss_anon_kib", "pss_file_kib"):
                        sample[f"guest_{key}"] = sum(
                            vm["guest_pss_kib"][role][key] for vm in sample["vms"].values()
                            for role in ("supervisor", "service"))
                    sample["host_vmm_pss_kib"] = sum(vm["host_vmm_pss_kib"]["Pss"] for vm in sample["vms"].values())
            if "rollout" in row:
                rollout = row["rollout"]
                samples = rollout["samples"]
                if len(samples) < 2 or rollout["min_ready_pods"] < row["replicas"] or not rollout["service"]["surge_successes"]:
                    parser.error("microVM measurement has no verified Ready surge with Service traffic")
                start, end = samples[0], samples[-1]
                peak_host = max(working_set(sample) for sample in samples)
                peak_vmm = max(sample["host_vmm_cgroup"]["working_set_bytes"] for sample in samples)
                rollout["host_working_set_from_baseline"] = peak_host - working_set(row["baseline"])
                rollout["host_working_set_from_steady"] = peak_host - working_set(start)
                rollout["vmm_working_set_from_baseline"] = peak_vmm - row["baseline"]["host_vmm_cgroup"]["working_set_bytes"]
                rollout["vmm_working_set_from_steady"] = peak_vmm - start["host_vmm_cgroup"]["working_set_bytes"]
                rollout["host_cpu_core_pct"] = cpu_rate(start, end, cpu)
                rollout["host_cpu_above_idle_core_pct"] = rollout["host_cpu_core_pct"] - row["idle_cpu_core_pct"]
                rollout["vmm_cpu_core_pct"] = cpu_rate(start, end, lambda sample: sample["host_vmm_cgroup"]["cpu_usec"])
        metric("P50 Pod Ready", "ms", 1, "ready_p50_ms")
        metric("P95 Pod Ready", "ms", 1, "ready_p95_ms")
        metric("Idle host CPU", "% of one core", 1, "idle_cpu_core_pct")
        metric("VM count", "VMs", 1, "vm_count")
        if args.microvm != "crun":
            metric("Boot asset size", "MiB", 1/1024**2, "provenance", "boot_asset_bytes")
        for phase, label in (("idle", "Idle"), ("peak", "Loaded")):
            metric(f"{label} incremental host working set", "MiB", 1/1024**2, phase, "incremental_host_working_set_bytes")
            for key, suffix in (("Pss", "PSS"), ("Pss_Anon", "anonymous PSS"), ("Pss_File", "file-backed PSS")):
                metric(f"{label} host agent {suffix}", "MiB", 1/1024, phase, "host_agent_pss_kib", key)
            if args.microvm != "crun":
                metric(f"{label} host VMM PSS", "MiB", 1/1024, phase, "host_vmm_pss_kib")
                for key, suffix in (("pss_kib", "PSS"), ("pss_anon_kib", "anonymous PSS"), ("pss_file_kib", "file-backed PSS")):
                    metric(f"{label} guest litek8s {suffix}", "MiB", 1/1024, phase, f"guest_{key}")
        if all(rollout_present):
            metric("Rollout time", "ms", 1, "rollout", "elapsed_ms")
            metric("Rollout p50 replacement Pod Ready", "ms", 1, "rollout", "ready_p50_ms")
            metric("Rollout p95 replacement Pod Ready", "ms", 1, "rollout", "ready_p95_ms")
            metric("Rollout peak active Pods", "Pods", 1, "rollout", "max_active_pods")
            metric("Rollout peak VM count", "VMs", 1, "rollout", "peak_vm_count")
            metric("Rollout peak host working set above empty baseline", "MiB", 1/1024**2,
                   "rollout", "host_working_set_from_baseline")
            metric("Rollout peak host working set above steady state", "MiB", 1/1024**2,
                   "rollout", "host_working_set_from_steady")
            metric("Rollout host CPU", "% of one core", 1, "rollout", "host_cpu_core_pct")
            metric("Rollout host CPU above idle", "percentage points of one core", 1,
                   "rollout", "host_cpu_above_idle_core_pct")
            if args.microvm != "crun":
                metric("Rollout peak VMM working set above empty baseline", "MiB", 1/1024**2,
                       "rollout", "vmm_working_set_from_baseline")
                metric("Rollout peak VMM working set above steady state", "MiB", 1/1024**2,
                       "rollout", "vmm_working_set_from_steady")
                metric("Rollout VMM CPU", "% of one core", 1, "rollout", "vmm_cpu_core_pct")
            for name, series in ((before_label, stock), (after_label, pgo)):
                service = [row["rollout"]["service"] for row in series]
                requests = sum(row["requests"] for row in service)
                successes = sum(row["successes"] for row in service)
                surge = sum(row["surge_successes"] for row in service)
                errors = sum(row["errors"] for row in service)
                print(f"\n{name} rollout Service traffic ran {requests} requests with {successes} successes, "
                      f"including {surge} successes during a Ready surge, and {errors} errors.")
        continue
    if topology == "shim":
        for scenario, count in (("one", 1), ("eight", 8)):
            if any(row["shims"][scenario]["count"] != count for row in rows):
                parser.error(f"expected {count} shims in each {scenario} sample")
            for field, label in (("Pss", "PSS"), ("Pss_File", "file-backed PSS"), ("Pss_Anon", "anonymous PSS")):
                metric(f"{count} shim{'s' if count > 1 else ''} total {label}", "KiB", 1, "shims", scenario, field)
            # Older reports predate the embedded memfd executable.
            if all("Pss_Shmem" in row["shims"][scenario] for row in rows):
                metric(f"{count} shim{'s' if count > 1 else ''} total shared-memory PSS", "KiB", 1, "shims", scenario, "Pss_Shmem")
            if count > 1:
                metric("Mean PSS per shim at eight shims", "KiB", 1 / count, "shims", scenario, "Pss")
        continue
    for phase in ("idle", "peak", "settled"):
        metric(f"{phase.capitalize()} PSS", "MiB", 1/1024, f"{phase}_pss_kib", "Pss")
    pgo_memory[topology] = [median(pgo, f"{phase}_pss_kib", "Pss") for phase in ("idle", "peak")]
    metric("Idle file PSS", "MiB", 1/1024, "idle_pss_kib", "Pss_File")
    metric("Idle anonymous PSS", "MiB", 1/1024, "idle_pss_kib", "Pss_Anon")
    metric("Peak sample file PSS", "MiB", 1/1024, "peak_pss_kib", "Pss_File")
    metric("Peak sample anonymous PSS", "MiB", 1/1024, "peak_pss_kib", "Pss_Anon")
    if all("api_ready_ms" in row for row in rows):
        metric("Startup to API ready", "ms", 1, "api_ready_ms")
        metric("Startup to Node Ready", "ms", 1, "node_ready_ms")
    if all("idle_cpu_core_pct" in row for row in rows):
        metric("Idle CPU over 15 s", "% of one core", 1, "idle_cpu_core_pct")
        metric("Idle cgroup memory", "MiB", 1/1024**2, "idle_cgroup_bytes")
        metric("Peak cgroup memory", "MiB", 1/1024**2, "peak_cgroup_bytes")
    if all("scale_ms" in row for row in rows):
        metric("Scale and verify traffic", "s", 0.001, "scale_ms")
    if topology != "worker":
        metric("Pod LIST p50", "ms", 1, "list_pods", "p50_ms")
        metric("Pod LIST p99", "ms", 1, "list_pods", "p99_ms")
        samples = [row["list_pods"] for row in rows]
        if any("samples" in sample for sample in samples):
            paced = samples[0].get("samples")
            if type(paced) is not int or paced <= 0 or any(
                    type(sample.get("samples")) is not int or sample["samples"] != paced
                    for sample in samples):
                parser.error(f"expected matching paced Pod LIST counts for {topology}")
        if any(key.startswith("batch_") for sample in samples for key in sample):
            count = samples[0].get("batch_requests")
            if type(count) is not int or not 1 <= count <= 100_000 or any(
                    type(sample.get("batch_requests")) is not int or sample["batch_requests"] != count
                    or type(sample.get("batch_cpu_usec")) is not int or sample["batch_cpu_usec"] <= 0
                    or type(sample.get("batch_ms")) not in (float, int)
                    or not math.isfinite(sample["batch_ms"]) or sample["batch_ms"] <= 0
                    for sample in samples):
                parser.error(f"expected matching Pod LIST batches with positive CPU and elapsed time for {topology}")
            metric(f"Service CPU per LIST over {count} requests", "µs", 1/count, "list_pods", "batch_cpu_usec")
            metric(f"Elapsed time for {count} LISTs", "ms", 1, "list_pods", "batch_ms")
    for label, key in (("Deploy", "deploy_ms"), ("Rollout", "rollout_ms"),
                       ("Pod recovery", "pod_recovery_ms")):
        metric(label, "s", 0.001, key)
    if topology == "leader":
        metric("Leader failover", "s", 0.001, "leader_failover_ms")
    for name, samples in ((before_label, stock), (after_label, pgo)):
        errors = sum(row["service_errors"] for row in samples)
        requests = sum(row["service_requests"] for row in samples)
        print(f"\n{name} Service probe errors: {errors}/{requests}.")
        if topology == "leader":
            errors = sum(row["failover_service_errors"] for row in samples)
            requests = sum(row["failover_service_requests"] for row in samples)
            print(f"{name} Service probe errors during failover and rejoin: {errors}/{requests}.")

ordering = ("worker", "single", "leader")
if all(role in pgo_memory for role in ordering) and not args.paired:
    for index, phase in enumerate(("idle", "peak")):
        measurements = [pgo_memory[role][index] for role in ordering]
        observed = measurements[0] < measurements[1] < measurements[2]
        sizes = ", ".join(f"{role} {value/1024:.3f} MiB" for role, value in zip(ordering, measurements))
        print(f"\nPGO {phase} PSS order: {'observed' if observed else 'failed'} ({sizes}).")

before, after = (args.build_dir.joinpath(name).stat().st_size for name in (baseline, candidate))
if args.unstripped_bytes:
    before_unstripped, after_unstripped = args.unstripped_bytes
    if before_unstripped < before or after_unstripped < after:
        parser.error("unstripped sizes must be at least the sizes of the measured executables")
    print(f"\n| Executable size (bytes) | {before_label} | {after_label} | Change |")
    print("|---|---:|---:|---:|")
    print(f"| Stripped | {before} | {after} | {after-before:+d} |")
    print(f"| Unstripped | {before_unstripped} | {after_unstripped} | {after_unstripped-before_unstripped:+d} |")
elif args.paired:
    print("\n| Executable size (bytes) | Base | Head | Change |")
    print("|---|---:|---:|---:|")
    print(f"| File size | {before} | {after} | {after-before:+d} |")
else:
    print(f"\n| Executable size | {before_label} | {after_label} | Change |")
    print("|---|---:|---:|---:|")
    before, after = before / 1024**2, after / 1024**2
    print(f"| File size (MiB) | {before:.3f} | {after:.3f} | {after-before:+.3f} |")
