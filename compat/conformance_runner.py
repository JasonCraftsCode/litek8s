#!/usr/bin/env python3
"""Run Kubernetes e2e with pinned tools, an inventory preflight and retained reports."""

import argparse
from contextlib import redirect_stdout
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET

import nonconformance
from conformance_summary import (
    DATA, PHASES, check_inventory, check_split, print_summary, read_junit, summarize,
)

ROOT = Path(__file__).resolve().parent
CACHE = ROOT / ".work" / "conformance"
DEFAULT_VERSION = "v1.37.3"
DEFAULT_FOCUS = r"\[Conformance\]"
RELEASES = json.loads((DATA / "checksums.json").read_text())
BIN_DIR = Path("kubernetes/test/bin")


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", default=os.environ.get("CONFORMANCE_VERSION") or DEFAULT_VERSION,
                        choices=RELEASES, help=f"pinned suite version (default {DEFAULT_VERSION})")
    parser.add_argument("--target", default="cluster", help="label for the results")
    parser.add_argument("--provider", choices=("skeleton", "local"), default="skeleton",
                        help="use local only for focused diagnostics on a prepared local fixture")
    parser.add_argument("--node-os-distro", choices=("debian", "ubuntu", "gci", "coreos", "windows", "custom"),
                        help="actual node distribution for upstream OS-specific tests (defaults to e2e.test's choice)")
    parser.add_argument("--nodes", type=int, help="parallel Ginkgo workers (1 for named non-conformance suites, otherwise 8)")
    parser.add_argument("--seed", type=int, default=int(time.time()), help="Ginkgo random seed")
    parser.add_argument("--non-conformance", choices=nonconformance.suites(),
                        help="require every spec in this profile-specific suite to pass")
    parser.add_argument("--spec18-baseline", type=Path, metavar="BINARY",
                        help="verify the pre-policy A binary and explicit plugin flags in each Spec 12 VM")
    parser.add_argument("--focus", help="Ginkgo focus regex")
    parser.add_argument("--skip", default="", help="Ginkgo skip regex")
    parser.add_argument("--no-serial", action="store_true", help="omit the serial phase")
    parser.add_argument("--qualify", action="store_true", help="require every pinned spec to pass")
    parser.add_argument("--list-only", action="store_true",
                        help="verify tools and list phase selections without contacting the cluster")
    parser.add_argument("--out", type=Path, help="new results directory")
    for key in ("revision", "build-flags", "runtime", "network-profile"):
        parser.add_argument(f"--{key}", help="cluster build or profile metadata, required to qualify")
    args = parser.parse_args()
    if args.spec18_baseline and (not args.non_conformance or args.list_only
                                 or args.revision != nonconformance.BASELINE):
        parser.error("--spec18-baseline requires live --non-conformance and the full Spec 18 A revision")
    if args.version not in RELEASES:
        parser.error(f"no pinned release for {args.version}")
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]*", args.target):
        parser.error("--target must be a name containing only letters, digits, dots, '_' or '-'")
    if args.nodes is None:
        args.nodes = 1 if args.non_conformance else 8
    if args.nodes < 1:
        parser.error("--nodes must be positive")
    if not 0 < args.seed < 2**63:
        parser.error("--seed must be a positive 64-bit signed integer")
    if args.provider == "local":
        if not args.focus or args.focus == DEFAULT_FOCUS or args.qualify or args.non_conformance:
            parser.error("--provider=local requires a focused diagnostic run")
        if not args.list_only and not os.environ.get("KUBECONFIG"):
            parser.error("--provider=local requires an explicit fixture KUBECONFIG")
    if args.non_conformance:
        if args.version != nonconformance.VERSION or args.qualify or args.focus is not None or args.skip or args.no_serial:
            parser.error("--non-conformance requires v1.37.3 without --qualify or selection overrides")
        if not args.list_only and not os.environ.get("KUBECONFIG"):
            parser.error("--non-conformance requires an explicit fixture KUBECONFIG")
        names = nonconformance.suite(args.version, args.non_conformance)["specs"]
        # Ginkgo matches the suite description, one space, then the spec text.
        args.focus = " (" + "|".join(map(re.escape, names)) + ")$"
    elif args.focus is None:
        args.focus = DEFAULT_FOCUS
    args.full = args.focus == DEFAULT_FOCUS and not args.skip and not args.no_serial
    if args.qualify and not args.full:
        parser.error("--qualify requires the full suite, including the serial phase")
    if args.qualify and not args.list_only:
        for key in ("revision", "build_flags", "runtime", "network_profile"):
            if not (getattr(args, key) or "").strip():
                parser.error(f"--qualify requires --{key.replace('_', '-')}")
    return args


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def verify(path, expected):
    actual = sha256(path)
    if actual != expected:
        raise ValueError(f"SHA-256 mismatch for {path}: expected {expected}, got {actual}")


def download(url, cache_file, expected):
    if cache_file.is_file():
        verify(cache_file, expected)
        return
    # Keep partial downloads isolated and publish only verified bytes.
    with tempfile.TemporaryDirectory(dir=cache_file.parent) as temp:
        part = Path(temp) / cache_file.name
        subprocess.run(["curl", "-fsSL", "--retry", "3", "-o", part, url], check=True)
        verify(part, expected)
        part.replace(cache_file)


def tools(args, client, temp):
    version = args.version
    pins = RELEASES[version][client]
    os_name, arch = client.split("-")
    CACHE.mkdir(parents=True, exist_ok=True)
    archive = CACHE / f"{version}-kubernetes-test-{client}.tar.gz"
    kubectl_cache = CACHE / f"{version}-kubectl-{client}"
    download(f"https://dl.k8s.io/{version}/kubernetes-test-{client}.tar.gz", archive, pins["archive"])
    download(f"https://dl.k8s.io/release/{version}/bin/{os_name}/{arch}/kubectl",
             kubectl_cache, pins["kubectl"])
    # Always extract the verified archive into a fresh directory. Old extracted
    # binaries are not part of the checksum cache.
    subprocess.run(["tar", "xzf", archive, "-C", temp, BIN_DIR / "e2e.test", BIN_DIR / "ginkgo"],
                   check=True)
    binary = temp / BIN_DIR
    kubectl = binary / "kubectl"
    kubectl.write_bytes(kubectl_cache.read_bytes())
    kubectl.chmod(0o755)
    # Downloaded tar entries can carry quarantine attributes on macOS.
    if os_name == "darwin":
        subprocess.run(["xattr", "-dr", "com.apple.quarantine", binary],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
    return binary


def capture(command, log):
    log.parent.mkdir(parents=True, exist_ok=True)
    with log.open("wb") as output:
        return subprocess.run(command, stdout=output, stderr=subprocess.STDOUT).returncode


def phase_command(binary, args, phase, path, *, kubeconfig, dry_run=False):
    command = [binary / "ginkgo", "--timeout=24h", "--no-color", "--output-interceptor-mode=none",
               f"--seed={args.seed}", f"--focus={args.focus}",
               "--label-filter=" + ("Serial" if phase == "serial" else "!Serial")]
    if args.skip:
        command.append(f"--skip={args.skip}")
    if dry_run:
        command.append("--dry-run")
    else:
        command.extend(["--fail-on-empty", f"--procs={args.nodes if phase == 'parallel' else 1}"])
    command.extend([binary / "e2e.test", "--", f"--kubeconfig={kubeconfig}",
                    f"--kubectl-path={binary / 'kubectl'}", f"--provider={args.provider}",
                    "--disable-log-dump", "--dump-logs-on-failure=false", f"--report-dir={path}"])
    if args.node_os_distro:
        command.append(f"--node-os-distro={args.node_os_distro}")
    return command


def preflight(binary, args, out):
    list_path = out / "list-tests.txt"
    if capture([binary / "e2e.test", "--list-tests"], list_path):
        raise ValueError("e2e.test --list-tests failed. See list-tests.txt")
    others = check_inventory(args.version, list_path, non_conformance=bool(args.non_conformance))
    if args.non_conformance:
        nonconformance.write_inventory(out / "inventory.csv", others)

    selection = {}
    for phase in PHASES[:1] if args.no_serial else PHASES:
        path = out / "preflight" / phase
        command = phase_command(binary, args, phase, path, kubeconfig=os.devnull, dry_run=True)
        if capture(command, path / "e2e.log"):
            raise ValueError(f"{phase} preflight failed. See preflight/{phase}/e2e.log")
        cases, errors = read_junit(path / "junit_01.xml", dry_run=True, seed=args.seed, workers=1)
        if errors:
            raise ValueError(f"{phase} preflight: {'; '.join(errors)}")
        selection[phase] = [case.name for case in cases if case.is_spec and case.status == "passed"]
    if not any(selection.values()):
        raise ValueError("no specs selected")
    if args.full or args.non_conformance:
        check_split(args.version, selection, args.non_conformance)
    return selection


def cluster_metadata(kubectl, kubeconfig, out, profile=None, baseline=None):
    command = [kubectl, f"--kubeconfig={kubeconfig}", "--request-timeout=20s", "get", "nodes", "-o", "json"]
    with (out / "nodes.stderr").open("wb") as err:
        data = subprocess.check_output(command, stderr=err)
    items = json.loads(data)["items"]
    if profile:
        nonconformance.verify_fixture(profile, items, kubectl, kubeconfig, out, baseline)
    nodes = []
    for item in items:
        info = item["status"].get("nodeInfo", {})
        nodes.append({
            "name": item["metadata"]["name"],
            "operating_system": info.get("operatingSystem"),
            "architecture": info.get("architecture"),
            "container_runtime_version": info.get("containerRuntimeVersion"),
            "kubelet_version": info.get("kubeletVersion"),
        })
    (out / "nodes.json").write_text(json.dumps(nodes, indent=2) + "\n")
    platforms = {f"{n['operating_system'] or 'unknown'}-{n['architecture'] or 'unknown'}"
                 for n in nodes}
    return len(nodes), ", ".join(sorted(platforms))


def write_json(path, value):
    temporary = path.with_suffix(".tmp")
    temporary.write_text(json.dumps(value, indent=2) + "\n")
    temporary.replace(path)


def main():
    args = arguments()
    os_name = platform.system().lower()
    arch = platform.machine().lower()
    arch = {"aarch64": "arm64", "x86_64": "amd64"}.get(arch, arch)
    client = f"{os_name}-{arch}"
    if client not in RELEASES[args.version]:
        raise SystemExit(f"no pinned tools for {args.version} on {client}")
    out = (args.out or ROOT / "results" /
           f"conformance-{time.strftime('%Y%m%d-%H%M%S')}-{args.target}").resolve()
    try:
        out.mkdir(parents=True)
    except FileExistsError:
        raise SystemExit(f"results directory already exists: {out}")
    print(f"results: {out}", flush=True)

    run = {
        "target": args.target,
        "mode": "list-only" if args.list_only else "qualification" if args.qualify else "diagnostic",
        "suite_version": args.version,
        "non_conformance": args.non_conformance,
        "spec18_baseline": bool(args.spec18_baseline),
        "checksums": RELEASES[args.version][client],
        "revision": args.revision,
        "build_flags": args.build_flags,
        "client_platform": client,
        "runtime": args.runtime,
        "network_profile": args.network_profile,
        "node_os_distro": args.node_os_distro,
        "provider": args.provider,
        "node_count": None,
        "seed": args.seed,
        "parallel_workers": args.nodes,
        "serial_workers": 0 if args.no_serial else 1,
        "focus": args.focus,
        "skip": args.skip,
        "exit_codes": {},
        "problems": [],
    }
    selection = {}
    start = time.monotonic()
    metadata = out / "run.json"
    write_json(metadata, run)
    try:
        with tempfile.TemporaryDirectory(prefix="litek8s-conformance-") as work:
            binary = tools(args, client, Path(work))
            selection = preflight(binary, args, out)
            write_json(out / "selection.json", selection)
            if not args.list_only:
                kubeconfig = Path(os.environ.get("KUBECONFIG") or Path.home() / ".kube/config").absolute()
                profile = (nonconformance.suite(args.version, args.non_conformance)["profile"]
                           if args.non_conformance else None)
                try:
                    run["node_count"], run["node_platforms"] = cluster_metadata(
                        binary / "kubectl", kubeconfig, out, profile, args.spec18_baseline)
                    if args.qualify and not run["node_count"]:
                        raise ValueError("qualification requires at least one registered Node")
                except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as err:
                    if args.non_conformance:
                        raise
                    if args.qualify:
                        raise ValueError("could not record cluster node metadata. See nodes.stderr") from err
                    # Focused callers still get a report from the test binary if
                    # their kubeconfig cannot list Nodes.
                    run["node_metadata_warning"] = (
                        f"Could not record cluster node metadata ({type(err).__name__}). See nodes.stderr"
                    )
                write_json(metadata, run)
                for phase, names in selection.items():
                    if names:
                        path = out / phase
                        command = phase_command(binary, args, phase, path, kubeconfig=kubeconfig)
                        run["exit_codes"][phase] = capture(command, path / "e2e.log")
                        write_json(metadata, run)
    except KeyboardInterrupt:
        run["problems"].append("runner interrupted")
    except (KeyError, OSError, ValueError, ET.ParseError, subprocess.CalledProcessError) as err:
        run["problems"].append(str(err))
    run["seconds"] = int(time.monotonic() - start)
    write_json(metadata, run)
    (out / "exit-codes").write_text("".join(f"{p} exit {code}\n" for p, code in run["exit_codes"].items()))
    (out / "seconds").write_text(f"{run['seconds']}\n")
    rows, problems, failed = summarize(out, run, selection)
    if args.non_conformance and not args.list_only:
        nonconformance.write_results(out / "cases.csv", run, rows, failed)
    with (out / "summary.md").open("w") as summary, redirect_stdout(summary):
        print_summary(run, selection, rows, problems, failed)
    print("\n".join((out / "summary.md").read_text().splitlines()[:30]))
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
