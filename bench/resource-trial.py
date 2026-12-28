"""Run one matched resource trial using disposable bench/vm.sh guests.

Set LITEK8S_SHIM to a standalone artifact, BENCH_REQUIRE_SHIM=1 to require
its sibling, or BENCH_LEGACY_SINGLE_BINARY=1 for an embedded-shim baseline.
"""

import argparse
import hashlib
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
# Some fixture drivers load this script with runpy from outside bench/.
sys.path.insert(0, str(HERE))
try:
    import resource_summary as summary
finally:
    sys.path.pop(0)

STATE = "/var/lib/litek8s"
WORKLOAD_SECONDS = 24
KERNEL = "6.8.0-147-generic"
CRUN = "1.14.1-1"
JOIN_TOKEN = re.compile(rb"K10[0-9a-f]{64}::[A-Za-z0-9+/_=-]+")


def save_json(path, data):
    path.write_text(json.dumps(data, indent=2) + "\n")


class Trial:
    def __init__(self, topology, node, port, binary, output, **timing):
        self.output = output
        self.timing = dict(summary.trial_timing(**timing), peak_s=WORKLOAD_SECONDS)
        self.resident_pids = {}
        self.topology = topology
        self.nodes = [node] if topology == "single" else [f"lk{i}" for i in range(1, 7)]
        self.ports = {name: port + i for i, name in enumerate(self.nodes)}
        self.ips = {name: f"192.168.77.{11 + i}" for i, name in enumerate(self.nodes)}
        self.units = {name: "litek8s-agent" if i >= 3 else "litek8s-apiserver"
                      for i, name in enumerate(self.nodes)}
        self.profile = os.environ.get("BENCH_TRAIN_PROFILES")
        self.hpa = os.environ.get("BENCH_VERIFY_HPA") == "1"
        self.cache = Path(os.environ.setdefault("BENCH_WORK", str(HERE / ".work"))) / "resource-images.tar.gz"
        self.packages = self.cache.with_name("runtime-debs.tar.gz")
        self.expected_sha = os.environ.get("BENCH_EXPECTED_BINARY_SHA256")
        self.expected_shim_sha = os.environ.get("BENCH_EXPECTED_SHIM_SHA256")
        self.shim_sha = None
        self.expected_image = os.environ.get("BENCH_EXPECTED_WORKLOAD_IMAGE")
        matrix_receipt = os.environ.get("BENCH_RESOURCE_BUILD_RECEIPT")
        retail_receipt = os.environ.get("BENCH_RETAIL_PGO_RECEIPT")
        measurement = os.environ.get("BENCH_RESOURCE_MEASUREMENT") == "1"
        if matrix_receipt:
            receipt_path = Path(matrix_receipt)
            build = json.loads(receipt_path.read_text())
            summary.check_approval(receipt_path.parent, build)
            if build["revision"] != os.environ.get("LITEK8S_COMMIT"):
                raise RuntimeError("build receipt revision does not match the requested revision")
            self.sha = hashlib.sha256(binary.read_bytes()).hexdigest()
            self.expected_sha = build["binary_sha256"]
            if build.get("shim_sha256") is not None:
                if self.expected_shim_sha not in (None, build["shim_sha256"]):
                    raise RuntimeError("build receipt does not match BENCH_EXPECTED_SHIM_SHA256")
                self.expected_shim_sha = build["shim_sha256"]
        elif retail_receipt is not None or measurement or not (self.profile or self.hpa):
            checker = [sys.executable, HERE / "verify_retail.py", binary]
            self.sha = subprocess.check_output(checker, text=True).strip()
            self.expected_sha = self.expected_sha or self.sha
            if retail_receipt:
                shim_sha = summary.read(Path(retail_receipt)).get("shim_sha256")
                if shim_sha is not None:
                    if self.expected_shim_sha not in (None, shim_sha):
                        raise RuntimeError("retail receipt does not match BENCH_EXPECTED_SHIM_SHA256")
                    self.expected_shim_sha = shim_sha
        else:
            self.sha = hashlib.sha256(binary.read_bytes()).hexdigest()
        if self.expected_sha and self.sha != self.expected_sha:
            raise RuntimeError("host executable does not match the approved SHA-256")
        stock = os.environ.get("BENCH_TRAIN_LEADER_STOCK")
        self.training_leader = None
        self.binaries = dict.fromkeys(self.nodes, (binary, self.sha))
        if stock:
            if topology != "six" or not self.profile or measurement or self.hpa or not self.expected_sha:
                raise RuntimeError("leader-only training requires the six-node profiling fixture and an instrumented SHA")
            stock = Path(stock)
            stock_sha = hashlib.sha256(stock.read_bytes()).hexdigest()
            if stock_sha == self.sha or stock_sha != os.environ.get("BENCH_TRAIN_LEADER_STOCK_SHA256"):
                raise RuntimeError("training peers must use the approved stock executable")
            self.training_leader = self.nodes[0]
            self.binaries.update(dict.fromkeys(self.nodes[1:], (stock, stock_sha)))
        # pgo-build.sh writes train.shim, optimize.shim, etc. Remember a
        # discovered sibling so its disappearance cannot turn a pair into a baseline.
        self.shims = {}
        for node, (path, _) in self.binaries.items():
            paired = path.with_name(path.name + ".shim")
            sibling = paired if os.path.lexists(paired) else path.with_name("litek8s-shim")
            if os.path.lexists(sibling):
                self.shims[node] = sibling
        if os.environ.get("BENCH_RESOURCE_MEASUREMENT") and not self.cache.is_file():
            raise RuntimeError("measurement requires the pinned, preseeded image cache")

    def vm(self, *args, **kwargs):
        return subprocess.run([HERE / "vm.sh", *args], check=True, **kwargs)

    def ssh(self, node, script, **kwargs):
        return self.vm("ssh", node, script, **kwargs)

    def per_node(self, function):
        with ThreadPoolExecutor(max_workers=len(self.nodes)) as pool:
            return list(pool.map(function, self.nodes))

    def provision(self, node):
        binary, sha = self.binaries[node]
        override = os.environ.get("LITEK8S_SHIM")
        shim = Path(override) if override else self.shims.get(node, binary.with_name("litek8s-shim"))
        require_pin = self.expected_shim_sha is not None or any(
            os.environ.get(key) == "1" for key in ("BENCH_VOLUME_RECOVERY", "BENCH_ROLLOUT_HEALTH")
        )
        legacy = os.environ.get("BENCH_LEGACY_SINGLE_BINARY") == "1"
        required = require_pin or override or os.environ.get("BENCH_REQUIRE_SHIM") == "1"
        if legacy and required:
            raise RuntimeError("legacy single-binary mode conflicts with a requested standalone shim")
        shim_sha = None
        if not legacy and (required or node in self.shims or os.path.lexists(shim)):
            if not shim.is_file():
                raise FileNotFoundError(f"missing or invalid standalone litek8s-shim: {shim}")
            shim_sha = hashlib.sha256(shim.read_bytes()).hexdigest()
            if require_pin and shim_sha != self.expected_shim_sha:
                raise RuntimeError("litek8s-shim requires a matching BENCH_EXPECTED_SHIM_SHA256")
        args = [node, str(self.ports[node]), "512", "1"]
        if self.topology == "six":
            args.append(self.ips[node])
        with (self.output / f"{node}-provision.log").open("wb") as log:
            self.vm("up", *args, stdout=log, stderr=log,
                    env={**os.environ, "BENCH_DISK": "8G", "BENCH_DATA_DISK": "8G"})
            if self.packages.is_file():
                self.vm("scp", node, self.packages, "/tmp/runtime-debs.tar.gz")
            self.ssh(node, f"""set -e
                test "$(uname -r)" = {KERNEL}
                test "$(uname -m)" = aarch64
                test "$(nproc)" = 1
                test "$(stat -fc %T /sys/fs/cgroup)" = cgroup2fs
                if test -f /tmp/runtime-debs.tar.gz; then
                    mkdir -p /tmp/runtime-debs
                    tar -xzf /tmp/runtime-debs.tar.gz -C /tmp/runtime-debs
                    sudo dpkg -i /tmp/runtime-debs/*.deb
                else
                    sudo apt-get update -qq
                    sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq crun={CRUN} iptables
                fi
                test "$(dpkg-query -W -f='${{Version}}' crun)" = {CRUN}
                crun --version
                uname -a
                dpkg-query -W crun iptables
                lsblk -b
                free -m
                printf '%s  %s\n' 2ac674525a9b20b1e0c97989c254c1054924f1e208da108aebe44d1e67b43689 /usr/bin/crun | sha256sum -c
            """, stdout=log, stderr=log)
        self.vm("scp", node, binary, "/tmp/litek8s")
        if shim_sha is not None:
            self.vm("scp", node, shim, "/tmp/litek8s-shim")
            self.ssh(node, f"echo '{shim_sha}  /tmp/litek8s-shim' | sha256sum -c && "
                     "sudo install /tmp/litek8s-shim /usr/local/bin/litek8s-shim && "
                     f"echo '{shim_sha}  /usr/local/bin/litek8s-shim' | sha256sum -c")
            (self.output / f"{node}-shim.sha256").write_text(shim_sha + "\n")
            # Leader-only training can install a separate stock build on the peers.
            if node == self.nodes[0]:
                self.shim_sha = shim_sha
        for local, remote in [("probe.py", "probe.py"),
                              ("resource-sample.py", "resource-sample.py"),
                              ("resource-workload.py", "resource-workload.py")]:
            self.vm("scp", node, HERE / "node" / local, f"/tmp/{remote}")
        if self.cache.exists():
            self.vm("scp", node, self.cache, "/tmp/resource-images.tar.gz")
        self.ssh(node, f"""set -e
            if ! getent -s files hosts {node} >/dev/null; then
                printf '127.0.1.1 %s\n' {node} | sudo tee -a /etc/hosts >/dev/null
            fi
            printf '%s  %s\n' {sha} /tmp/litek8s | sha256sum -c
            sudo install /tmp/litek8s /usr/local/bin/litek8s
            LITEK8S_HOME={STATE}/home /usr/local/bin/litek8s --version
            sudo mkdir -p {STATE}/node/crun/images {STATE}/home {STATE}/resource-pgo
            if test -f /tmp/resource-images.tar.gz; then
                sudo tar -xzf /tmp/resource-images.tar.gz -C {STATE}/node/crun/images
            fi
            if systemctl is-active --quiet systemd-resolved; then
                sudo install -d /etc/systemd/resolved.conf.d
                printf '[Resolve]\nDNSStubListener=no\n' | sudo tee /etc/systemd/resolved.conf.d/bench.conf >/dev/null
                if test "$(readlink -f /etc/resolv.conf)" = /run/systemd/resolve/stub-resolv.conf; then
                    sudo ln -sfn /run/systemd/resolve/resolv.conf /etc/resolv.conf
                fi
                sudo systemctl restart systemd-resolved
            fi
        """)
        if self.expected_sha:
            self.verify_binary(node, "installed")
        if (self.output / f"{node}-provision.log").stat().st_size == 0:
            raise RuntimeError(f"{node} provision did not record fixture information")

    def start(self, node, token=None):
        unit = self.units[node]
        addr = "127.0.0.1" if self.topology == "single" else self.ips[node]
        first = self.nodes[0]
        if unit == "litek8s-agent":
            args = f"agent --join=https://{self.ips[first]}:6443"
        else:
            args = (f"apiserver --listen={addr if self.topology == 'single' else '0.0.0.0'}:6443 "
                    f"--data-dir={STATE}/api --kubeconfig=/root/litek8s.kubeconfig")
            if self.topology == "six":
                args += " --cluster-init" if node == first else f" --server=https://{self.ips[first]}:6443"
        if os.environ.get("BENCH_ROLLOUT_HEALTH") == "1":
            args += " --enable-rollout-policy"
        token_file = ""
        if token is not None:
            if not token.startswith("K10"):
                raise RuntimeError(f"unexpected token format for {node}")
            self.ssh(node, "sudo install -m 0600 /dev/null /run/bench-join.env && sudo tee /run/bench-join.env >/dev/null",
                     input=f"LITEK8S_TOKEN={token}\n", text=True)
            token_file = "EnvironmentFile=/run/bench-join.env"
        profile = ""
        if self.profile and self.training_leader in (None, node):
            profile = f"Environment=LLVM_PROFILE_FILE={STATE}/resource-pgo/%%p-%%m.profraw"
        service = f"""[Service]
Environment=LITEK8S_HOME={STATE}/home
{token_file}
{profile}
ExecStart=/usr/local/bin/litek8s {args} --runtime=crun --node-name={node} --node-dir={STATE}/node --node-ip={addr}
Delegate=yes
KillMode=process
Restart=on-failure
"""
        if os.environ.get("BENCH_UPGRADE_FROM"):
            command = next(line for line in service.splitlines() if line.startswith("ExecStart="))
            self.ssh(node, f"sudo tee /run/systemd/system/{unit}.service.d/previous.conf >/dev/null",
                     input="[Service]\nExecStart=\n" + command.replace("/usr/local/bin/", "/opt/previous/") + "\n",
                     text=True)
        self.ssh(node, f"sudo tee /etc/systemd/system/{unit}.service >/dev/null && "
                 f"sudo systemctl daemon-reload && sudo systemctl start {unit}",
                 input=service, text=True)
        if unit == "litek8s-apiserver":
            self.ssh(node, """for _ in $(seq 1 90); do
                if sudo test -s /root/litek8s.kubeconfig &&
                    sudo python3 /tmp/probe.py kube-health https://127.0.0.1:6443 >/dev/null 2>&1; then exit 0; fi
                sleep 1
            done
            exit 1""")

    def workload(self, name, *args):
        outfile = self.output / f"{name}.json"
        with outfile.open("wb") as stream:
            remote = shlex.join(["sudo", "python3", "/tmp/resource-workload.py", name, ",".join(self.nodes), *map(str, args)])
            self.ssh(self.nodes[0], remote, stdout=stream)
        return json.loads(outfile.read_bytes())

    def delete_load(self):
        # The training cleanup also deletes residents. kube-delete waits
        # for just the named Deployment's Pods to disappear.
        self.ssh(self.nodes[0], "sudo python3 /tmp/probe.py kube-delete https://127.0.0.1:6443 load",
                 stdout=subprocess.DEVNULL)

    def verify_binary(self, node, stage):
        installed = "/usr/local/bin/litek8s"
        files = installed
        pid_command = "pid=0"
        if stage != "installed":
            pid_command = f'pid=$(systemctl show {self.units[node]} -p MainPID --value); test "$pid" -gt 1'
            files += " /proc/$pid/exe"
        result = self.ssh(node, f'set -e; {pid_command}; printf "%s\\n" "$pid"; sudo sha256sum {files}',
                          capture_output=True, text=True)
        pid, *checksums = result.stdout.splitlines()
        hashes = [line.split()[0] for line in checksums]
        save_json(self.output / f"{node}-{stage}-identity.json", {
            "node": node, "pid": int(pid), "installed_sha256": hashes[0],
            "running_sha256": hashes[1] if len(hashes) == 2 else None,
        })
        if hashes != [self.binaries[node][1]] * (1 if stage == "installed" else 2):
            raise RuntimeError(f"{node} {stage} executable does not match the approved SHA-256")

    def roles(self, snapshot):
        if self.topology == "single":
            return {self.nodes[0]: "single"}
        if len(snapshot["raft"]) != 3:
            raise RuntimeError("missing Raft role observations")
        return {**{r["name"]: "leader" if r["leader"] else "follower" for r in snapshot["raft"]},
                **dict.fromkeys(self.nodes[3:], "worker")}

    def sample(self, phase, roles, seconds):
        starts = time.time_ns() + 5_000_000_000
        if phase.startswith("peak"):
            first = self.nodes[0]
            client = "resource-client-" + phase
            result = "/tmp/" + summary.exercise_file(phase)
            command = shlex.join(["/usr/bin/python3", "/tmp/resource-workload.py",
                                  "exercise", ",".join(self.nodes), str(starts + 100_000_000), str(seconds)])
            self.ssh(first, f"sudo systemd-run --quiet --no-block --unit={client} "
                     f"--property=StandardOutput=file:{result} {command}",
                     stdin=subprocess.DEVNULL)

        def collect(node):
            filename = self.output / f"{node}-{phase}.jsonl"
            with filename.open("wb") as stream:
                command = ["sudo", "python3", "/tmp/resource-sample.py", self.units[node], node,
                           roles[node], phase, str(seconds), str(starts)]
                if node in self.resident_pids:
                    command.extend(["--resident-pid", str(self.resident_pids[node])])
                else:
                    command.append("--require-resident-shim")
                if summary.has_checkpoints(self.timing, phase):
                    command.extend(["--checkpoint-seconds", str(self.timing["checkpoint_s"])])
                self.ssh(node, shlex.join(command), stdin=subprocess.DEVNULL, stdout=stream)

        self.per_node(collect)
        if phase.startswith("peak"):
            exercise = self.output / summary.exercise_file(phase)
            with exercise.open("wb") as stream:
                self.ssh(first, "for _ in $(seq 1 10); do "
                         f"if test -s {result}; then cat {result}; exit; fi; "
                         f"sleep 1; done; sudo journalctl -u {client} --no-pager >&2; exit 1",
                         stdout=stream)
            summary.check_exercise(exercise, summary.read(exercise), len(self.nodes), seconds)

    def save_evidence(self, node):
        if not (Path(os.environ["BENCH_WORK"]) / "vms" / node / "port").is_file():
            return
        unit = self.units[node]
        result = self.ssh(node, f"sudo journalctl -b -u {unit} --no-pager; sudo journalctl -b -k --no-pager; "
                          f"systemctl show {unit} -p ExecStart -p MainPID -p NRestarts -p Result", capture_output=True)
        (self.output / f"{node}-journal.log").write_bytes(JOIN_TOKEN.sub(b"[join token redacted]", result.stdout))

    def attempt(self):
        if self.profile and os.environ.get("BENCH_RESOURCE_MEASUREMENT"):
            raise RuntimeError("instrumented binaries are for training only")
        if self.profile:
            if not Path(self.profile).is_dir():
                raise NotADirectoryError(self.profile)
            profiled_nodes = [self.training_leader] if self.training_leader else self.nodes
            for node in profiled_nodes:
                dest = self.profile_path(node)
                if os.path.lexists(dest):
                    raise FileExistsError(dest)
        self.provisioning_started = True
        self.vm("key", stdout=subprocess.DEVNULL)
        if self.topology == "six":
            self.vm("lanhub-start")
        self.per_node(self.provision)
        first = self.nodes[0]
        volume = os.environ.get("BENCH_VOLUME_RECOVERY") == "1"
        rollout = os.environ.get("BENCH_ROLLOUT_HEALTH") == "1"
        previous = os.environ.get("BENCH_UPGRADE_FROM")
        if previous and not volume:
            raise RuntimeError("BENCH_UPGRADE_FROM requires a volume trial")
        fleet = os.environ.get("BENCH_FLEET_PREVIEW") == "1"
        if fleet and not rollout:
            raise RuntimeError("the fleet preview phase requires the two-app fixture")
        if volume and rollout:
            raise RuntimeError("choose one fixture per guest")
        if volume:
            if self.nodes != ["kubecrun"] or not self.cache.exists() or self.profile or self.hpa:
                raise RuntimeError("recovery needs a fresh, preloaded, single-node fixture")
            if previous:
                # Run only the initial unit with the previous pair, never change the installed files.
                self.ssh(first, "sudo install -d /opt/previous /run/systemd/system/litek8s-apiserver.service.d")
                for file, suffix in [("litek8s", "BINARY"), ("litek8s-shim", "SHIM")]:
                    binary = Path(previous) / file
                    sha = hashlib.sha256(binary.read_bytes()).hexdigest()
                    if sha != os.environ[f"BENCH_PREVIOUS_{suffix}_SHA256"] or sha == self.sha:
                        raise RuntimeError("need a distinct, verified previous build")
                    self.vm("scp", first, binary, f"/tmp/previous-{file}")
                    self.ssh(first, f"sudo install /tmp/previous-{file} /opt/previous/{file} && "
                             f"echo '{sha}  /opt/previous/{file}' | sha256sum -c")
        self.start(first)
        if volume:
            if previous:
                self.ssh(first, "set -e; pid=$(systemctl show litek8s-apiserver -p MainPID --value); "
                         f"echo '{os.environ['BENCH_PREVIOUS_BINARY_SHA256']}  /proc/'$pid'/exe' | sudo sha256sum -c")
            self.vm("scp", first, HERE / "node" / "volume-recovery.py", "/tmp/volume-recovery.py")
            with (self.output / "volume-recovery.json").open("wb") as stream:
                self.ssh(first, "sudo LITEK8S_DISPOSABLE_VOLUME_TRIAL=1 python3 /tmp/volume-recovery.py", stdout=stream)
            evidence = json.loads((self.output / "volume-recovery.json").read_bytes())
            if (evidence["upgrade"] != bool(previous) or evidence["recovered"] != 1
                    or evidence["adopted"]["binary"] != self.sha or evidence["restored"]["binary"] != self.sha
                    or evidence["before"]["binary"] != (os.environ["BENCH_PREVIOUS_BINARY_SHA256"] if previous else self.sha)):
                raise RuntimeError("invalid volume drill evidence")
            self.verify_binary(first, "after-recovery")
            return
        if rollout:
            if self.topology != "single" or not self.cache.exists() or self.hpa:
                raise RuntimeError("rollout health requires one node and a preloaded image")
            self.verify_binary(first, "before-rollout")
            self.vm("scp", first, HERE / "node" / "rollout-health.py", "/tmp/rollout-health.py")
            with (self.output / "rollout-health.json").open("wb") as stream:
                self.ssh(first, f"sudo BENCH_FLEET_PREVIEW={int(fleet)} python3 /tmp/rollout-health.py", stdout=stream)
            json.loads((self.output / "rollout-health.json").read_bytes())
            self.verify_binary(first, "after-rollout")
            if self.profile:
                self.capture_profile(first, "rollout")
            return
        if self.topology == "six":
            server_token = self.token(first, "join-token")
            for node in self.nodes[1:3]:
                self.start(node, server_token)
            worker_token = self.token(first, "agent-token")
            with ThreadPoolExecutor(max_workers=3) as pool:
                list(pool.map(lambda node: self.start(node, worker_token), self.nodes[3:]))
        prepare = self.workload("prepare", "Never" if self.cache.exists() else "IfNotPresent")
        if not self.cache.exists():
            pending = self.cache.with_suffix(".partial")
            with pending.open("wb") as stream:
                self.ssh(self.nodes[0], f"sudo tar -czf - -C {STATE}/node/crun/images .", stdout=stream)
            pending.replace(self.cache)
        if self.hpa:
            self.workload("hpa")
            return

        self.measure(prepare)
        if self.profile:
            if not self.timing["recovery_s"]:
                self.workload("cleanup")
            for node in profiled_nodes:
                self.capture_profile(node, "sampling")

    def measure(self, prepare):
        time.sleep(self.timing["settle_s"])
        roles = self.roles(prepare)
        if self.training_leader and roles[self.training_leader] != "leader":
            raise RuntimeError("the instrumented node did not become the elected leader")
        if self.expected_sha:
            self.per_node(lambda node: self.verify_binary(node, "before-sampling"))
        identities = {}
        for phase, seconds in summary.phase_windows(self.timing):
            if phase.startswith("recovery"):
                self.delete_load()
            self.sample(phase, roles, seconds)
            snapshot = self.workload("snapshot")
            (self.output / "snapshot.json").replace(self.output / f"{phase}-end.json")
            if self.roles(snapshot) != roles or snapshot["raft_term"] != prepare["raft_term"]:
                raise RuntimeError("Raft roles or term changed during the measurement")
            if os.environ.get("BENCH_RESOURCE_MEASUREMENT") and any(
                event.get("reason") == "Pulling" for event in snapshot["events"]
            ):
                raise RuntimeError("unexpected image pull in the benchmark fixture")
            if self.timing["recovery_s"]:
                expected = len(self.nodes) * (2 if phase.startswith("peak") else 1)
                residents = summary.resident_ids(snapshot)
                if (len(snapshot["pods"]) != expected or len(residents) != len(self.nodes)
                        or residents != summary.resident_ids(prepare)):
                    raise RuntimeError(f"resident Pods changed or wrong Pod count after {phase}")

            for node in self.nodes:
                with (self.output / f"{node}-{phase}.jsonl").open() as stream:
                    rows = [json.loads(line) for line in stream]
                summary.check_samples(rows, self.timing, node, phase, seconds)
                for key in ("process", "shim"):
                    identity = identities.setdefault((node, key), (rows[0][key]["pid"], rows[0][key]["start_ticks"]))
                    if any((row[key]["pid"], row[key]["start_ticks"]) != identity for row in rows):
                        raise RuntimeError(f"{node} {key} restarted during measurement")
                if self.timing["recovery_s"]:
                    self.resident_pids[node] = identities[node, "shim"][0]
        if self.expected_sha:
            self.per_node(lambda node: self.verify_binary(node, "after-sampling"))
            for node in self.nodes:
                for stage in ("before-sampling", "after-sampling"):
                    receipt = summary.read(self.output / f"{node}-{stage}-identity.json")
                    if receipt["pid"] != identities[node, "process"][0]:
                        raise RuntimeError(f"{node} sampled PID differs from the verified executable PID")
            if self.expected_image:
                summary.check_workload(self.output, dict(self.timing, nodes=self.nodes),
                                       summary.read(self.output / "exercise.json"), self.expected_image)

    def profile_path(self, node):
        return Path(self.profile) / f"{self.topology}-{node}.tar.gz"

    def capture_profile(self, node, phase):
        members = "."
        if self.training_leader or phase == "rollout":
            def pid(stage):
                receipt = self.output / f"{node}-{stage}-{phase}-identity.json"
                return int(json.loads(receipt.read_bytes())["pid"])

            main = pid("after")
            if main <= 1 or main != pid("before"):
                raise RuntimeError("training server changed during the workload")
            self.ssh(node, f'test "$(systemctl show {self.units[node]} -p MainPID --value)" = {main}')
            members = f"{main}-*.profraw"
        self.ssh(node, f"sudo systemctl stop {self.units[node]}")
        dest = self.profile_path(node)
        with tempfile.NamedTemporaryFile(dir=self.profile) as stream:
            self.ssh(node, f"cd {STATE}/resource-pgo && sudo tar -czf - {members}", stdout=stream)
            stream.flush()
            # Publish atomically without overwriting a concurrent capture.
            os.link(stream.name, dest)

    def token(self, node, filename):
        return self.ssh(node, f"sudo cat {STATE}/api/{filename}", stdin=subprocess.DEVNULL,
                        capture_output=True, text=True).stdout.strip()

    def run(self):
        start = time.time_ns()
        load_at_start = os.getloadavg()
        status = "failed"
        teardown = "failed"
        measurements_passed = False
        self.provisioning_started = False
        try:
            self.attempt()
            measurements_passed = True
        finally:
            def dispose(node):
                serial = Path(os.environ["BENCH_WORK"]) / "vms" / node / "serial.log"
                pidfile = serial.with_name("qemu.pid")
                pid = int(pidfile.read_text()) if pidfile.is_file() else None
                try:
                    try:
                        self.save_evidence(node)
                    except subprocess.CalledProcessError as error:
                        print(error, flush=True)
                    if serial.is_file() and not measurements_passed:
                        (self.output / f"{node}-serial.log").write_bytes(
                            JOIN_TOKEN.sub(b"[join token redacted]", serial.read_bytes()))
                finally:
                    self.vm("down", node)
                if self.expected_sha and pid is not None:
                    try:
                        os.kill(pid, 0)
                    except ProcessLookupError:
                        return
                    raise RuntimeError(f"{node} VM process {pid} survived teardown")

            try:
                if self.provisioning_started:
                    try:
                        self.per_node(dispose)
                    finally:
                        if self.topology == "six" and self.expected_sha:
                            self.vm("lanhub-stop")
                teardown = "completed"
                if measurements_passed:
                    status = "completed"
            finally:
                save_json(self.output / "attempt.json", {
                    "training": bool(self.profile),
                    "fleet_preview": os.environ.get("BENCH_FLEET_PREVIEW") == "1",
                    "volume_recovery": os.environ.get("BENCH_VOLUME_RECOVERY") == "1",
                    "previous_sha256": os.environ.get("BENCH_PREVIOUS_BINARY_SHA256"),
                    "rollout_health": os.environ.get("BENCH_ROLLOUT_HEALTH") == "1",
                    "status": status, "teardown": teardown, "start_utc_ns": start, "end_utc_ns": time.time_ns(),
                    "topology": self.topology, "nodes": self.nodes, "binary_sha256": self.sha,
                    "expected_binary_sha256": self.expected_sha,
                    "shim_sha256": self.shim_sha, "expected_shim_sha256": self.expected_shim_sha,
                    "image_cache_policy": "preseeded" if os.environ.get("BENCH_RESOURCE_MEASUREMENT") else "setup",
                    **self.timing,
                    "interval_s": 1,
                    "host_load_at_start": load_at_start, "host_load_at_end": os.getloadavg(),
                })


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("topology", choices=["single", "six"])
    parser.add_argument("node")
    parser.add_argument("port", type=int)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    summary.add_timing_options(parser)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    Trial(**vars(args)).run()
