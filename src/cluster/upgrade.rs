//! One durable operation per invocation. The cluster record doubles as a
//! compare-and-swap lock and a read-after-write probe of the stable endpoint.
use super::*;
use crate::compatibility::{FORMAT_VERSION, check_upgrade};
use crate::kube::controllers::{
    local_volume, scheduler,
    util::{self, s},
};
use crate::kube::ha::{ClusterStatus, ServerInfo, net::PREFIX};
use anyhow::ensure;

const PLANS: &str = "/api/v1/namespaces/kube-system/configmaps";
const RECORD: &str = "litek8s-maintenance";
const SERVER_CA: &str = "/api/v1/namespaces/kube-system/configmaps/kube-root-ca.crt";

#[derive(Debug, clap::Args)]
pub struct Options {
    /// Cluster file used to install this node.
    #[arg(short = 'f', long)]
    file: PathBuf,
    /// Name of one managed Node.
    #[arg(long)]
    node: String,
    /// Increasing operation number. Repeat the same number to resume.
    #[arg(long)]
    sequence: u64,
    /// Target release, e.g. v0.2.29.
    #[arg(long)]
    release: String,
    /// Use this operator-verified Linux release binary, pinned by SHA-256 across retries.
    #[arg(long, conflicts_with = "reboot")]
    binary: Option<PathBuf>,
    /// Drain a worker, then wait for an external host manager to reboot it.
    #[arg(long)]
    reboot: bool,
    /// Verified recovery set for HA maintenance.
    #[arg(long, requires = "key_file")]
    backup: Option<PathBuf>,
    /// Recovery key, kept separate from the backup.
    #[arg(long, requires = "backup")]
    key_file: Option<PathBuf>,
    #[arg(long, default_value = "24h", value_parser = crate::cli::parse_duration)]
    max_backup_age: Duration,
    #[arg(long, default_value = "3m", value_parser = crate::cli::parse_duration)]
    timeout: Duration,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Plan {
    sequence: u64,
    node: String,
    node_uid: String,
    machine: String,
    boot: String,
    runtime: String,
    source: String,
    target: String,
    target_sha256: Option<String>,
    server: bool,
    reboot: bool,
    was_cordoned: bool,
    containers: BTreeMap<String, String>,
    phase: Phase,
    generation: u64,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
enum Phase {
    Prepared,
    Draining,
    Evicting(Replacement),
    AwaitingReboot,
    Installing,
    Restoring,
    Complete,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Replacement {
    pod_uid: String,
    namespace: String,
    owner: String,
    previous: BTreeSet<String>,
    healthy: usize,
}

impl Replacement {
    fn new(pod: &Value, pods: &[Value]) -> Result<Self> {
        let owner = pod["metadata"]["ownerReferences"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|o| o["controller"] == true && matches!(o["kind"].as_str(), Some("ReplicaSet" | "ReplicationController" | "StatefulSet")))
            .and_then(|o| o["uid"].as_str())
            .filter(|uid| !uid.is_empty())
            .with_context(|| format!("{} has no supported replacement controller", util::name(pod)))?;
        let (namespace, _) = util::ns_name(pod);
        let peers = pods
            .iter()
            .filter(|p| p["metadata"]["namespace"] == namespace && util::controlled_by(p, owner));
        Ok(Self {
            pod_uid: util::uid(pod),
            owner: owner.into(),
            previous: peers.clone().map(util::uid).collect(),
            healthy: peers.filter(|p| util::is_ready(p)).count().max(1),
            namespace,
        })
    }

    fn ready(&self, node: &str, pods: &[Value]) -> bool {
        if pods.iter().any(|p| p["metadata"]["uid"] == self.pod_uid) {
            return false;
        }
        let ready = pods
            .iter()
            .filter(|p| p["metadata"]["namespace"] == self.namespace && util::controlled_by(p, &self.owner) && util::is_ready(p));
        ready.clone().count() >= self.healthy
            && ready.clone().any(|p| {
                let assigned = s(p, "/spec/nodeName");
                !assigned.is_empty() && assigned != node && !self.previous.contains(s(p, "/metadata/uid"))
            })
    }
}

async fn items(ep: &Endpoint, path: &str) -> Result<Vec<Value>> {
    let mut list = ep.json(Method::GET, path, None).await?;
    ensure!(s(&list, "/metadata/continue").is_empty(), "incomplete list for {path}");
    serde_json::from_value(list["items"].take()).with_context(|| format!("invalid list for {path}"))
}

async fn checkpoint(ep: &Endpoint, record: &mut Option<Value>, plan: &mut Plan, phase: Phase) -> Result<()> {
    plan.phase = phase;
    plan.generation += 1;
    let mut cm = record.clone().unwrap_or_else(|| {
        json!({
            "kind":"ConfigMap", "apiVersion":"v1", "metadata":{"name":RECORD, "namespace":"kube-system"}
        })
    });
    let path = format!("{PLANS}/{RECORD}");
    cm["data"]["plan"] = json!(serde_json::to_string(plan)?);
    let (method, url) = if record.is_some() {
        (Method::PUT, path.as_str())
    } else {
        (Method::POST, PLANS)
    };
    let saved = ep
        .json(method, url, Some(&cm))
        .await
        .context("could not persist plan, check for concurrent maintenance")?;
    let read = ep.json(Method::GET, &path, None).await?;
    ensure!(
        saved["metadata"]["resourceVersion"] == read["metadata"]["resourceVersion"] && read["data"]["plan"] == cm["data"]["plan"],
        "maintenance write probe failed or another operator advanced the plan"
    );
    *record = Some(read);
    eprintln!("maintenance {} on {}: {:?}", plan.sequence, plan.node, plan.phase);
    Ok(())
}

pub(super) async fn evict(ep: &Endpoint, pod: &Value) -> Result<()> {
    let (ns, name) = util::ns_name(pod);
    let uid = s(pod, "/metadata/uid");
    ensure!(
        !uid.is_empty() && valid_dns_label(&ns) && valid_dns_subdomain(&name),
        "invalid Pod identity"
    );
    let body = json!({"apiVersion":"policy/v1", "kind":"Eviction", "metadata":{"namespace":ns,"name":name},
        "deleteOptions":{"preconditions":{"uid":uid}}});
    let path = format!("/api/v1/namespaces/{ns}/pods/{name}/eviction");
    let request = ep.send(Method::POST, &path, Some("application/json"), serde_json::to_vec(&body)?);
    let response = tokio::time::timeout(Duration::from_secs(30), request).await??;
    let status = response.status();
    if !status.is_success() {
        use http_body_util::BodyExt;
        let bytes = http_body_util::Limited::new(response.into_body(), 64 * 1024)
            .collect()
            .await
            .map_err(|error| anyhow::anyhow!("eviction {status}: {error}"))?
            .to_bytes();
        crate::ui::client::check(status, &bytes)
            .with_context(|| format!("paused on eviction of {ns}/{name} ({status}), resolve the refusal and retry"))?;
    }
    Ok(())
}

// Validate every local writer before the first eviction. Recompute capacity
// after each replacement because the scheduler may choose a different node.
async fn preflight(ep: &Endpoint, node: &str, pods: &[Value]) -> Result<()> {
    let nodes = items(ep, "/api/v1/nodes").await?;
    let mut spare: Vec<_> = nodes
        .iter()
        .filter(|n| n["metadata"]["name"] != node)
        .map(|n| {
            let residents = pods.iter().filter(|p| {
                !util::is_terminal(p)
                    && (p["spec"]["nodeName"] == n["metadata"]["name"] || p["status"]["nominatedNodeName"] == n["metadata"]["name"])
            });
            (n, residents.collect::<Vec<_>>())
        })
        .collect();
    for pod in pods.iter().filter(|p| p["spec"]["nodeName"] == node && evictable(p)) {
        let (ns, name) = util::ns_name(pod);
        Replacement::new(pod, pods)?;
        let spec = &pod["spec"];
        ensure!(
            spec["affinity"]["podAffinity"].is_null()
                && spec["affinity"]["podAntiAffinity"].is_null()
                && spec["topologySpreadConstraints"].is_null()
                && spec["resourceClaims"].is_null()
                && !spec["containers"].as_array().into_iter().flatten().any(|c| c["ports"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|p| p["hostPort"].as_u64().unwrap_or(0) > 0)),
            "{ns}/{name} needs placement checks unsupported by this maintenance client"
        );
        let mut volumes = Vec::new();
        for v in spec["volumes"].as_array().into_iter().flatten() {
            ensure!(
                v["hostPath"].is_null() && v["emptyDir"].is_null() && v["ephemeral"].is_null() && v["csi"].is_null(),
                "{ns}/{name} uses local or ephemeral data, migrate it before reboot"
            );
            if let Some(claim) = v["persistentVolumeClaim"]["claimName"].as_str() {
                let pvc = ep
                    .json(
                        Method::GET,
                        &format!("/api/v1/namespaces/{ns}/persistentvolumeclaims/{claim}"),
                        None,
                    )
                    .await?;
                let volume = s(&pvc, "/spec/volumeName");
                ensure!(valid_dns_subdomain(volume), "{ns}/{claim} is not bound");
                let pv = ep.json(Method::GET, &format!("/api/v1/persistentvolumes/{volume}"), None).await?;
                ensure!(
                    util::claim_bound_to_volume(&pvc, &pv) && !local_volume::has_local_source(&pv),
                    "{ns}/{claim} has local or unverified storage, migrate it before reboot"
                );
                volumes.push(pv);
            }
        }
        let (_, residents) = spare
            .iter_mut()
            .find(|(n, residents)| {
                volumes.iter().all(|v| scheduler::volume_fits_node(v, n)) && scheduler::replacement_fits(pod, n, residents)
            })
            .with_context(|| format!("no spare placement for {ns}/{name}, add capacity and retry"))?;
        residents.push(pod);
    }
    Ok(())
}

fn container_ids(pods: &[Value]) -> Result<BTreeMap<String, String>> {
    let mut ids = BTreeMap::new();
    for pod in pods.iter().filter(|p| util::is_active(p)) {
        ensure!(util::is_ready(pod), "Pod {} is not ready", util::name(pod));
        for field in ["initContainerStatuses", "containerStatuses", "ephemeralContainerStatuses"] {
            for c in pod["status"][field]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["state"]["running"].is_object())
            {
                let id = s(c, "/containerID");
                ensure!(!id.is_empty(), "running container has no ID");
                ids.insert(format!("{}/{field}/{}", util::uid(pod), s(c, "/name")), id.to_owned());
            }
        }
        ensure!(
            pod["spec"]["containers"]
                .as_array()
                .is_some_and(|containers| containers.iter().all(|c| ids.contains_key(&format!(
                    "{}/containerStatuses/{}",
                    util::uid(pod),
                    s(c, "/name")
                )))),
            "incomplete container status for {}",
            util::name(pod)
        );
    }
    Ok(ids)
}

struct HostState {
    machine: String,
    boot: String,
    version: String,
    sha256: String,
}

async fn inspect(remote: &Remote, role: Role) -> Result<HostState> {
    let service = format!("litek8s-{}.service", role_name(role));
    let stdout = remote
        .root_capture(
            r#"
set -eu
systemctl is-active --quiet "$1"
pid=$(systemctl show --value -p MainPID "$1")
test "$pid" -gt 1
test "/proc/$pid/exe" -ef /usr/local/bin/litek8s
cat /etc/machine-id
cat /proc/sys/kernel/random/boot_id
"#,
            &[service],
        )
        .await
        .context("check systemd service and running executable")?;
    let mut lines = stdout.lines();
    let machine = lines.next().filter(|s| s.len() == 32).context("missing machine ID")?.to_owned();
    let boot = lines.next().filter(|s| s.len() == 36).context("missing boot ID")?.to_owned();
    let version = remote.probe.version.clone().context("missing release version")?;
    let machine = crate::kube::join::sha256_hex(&format!("litek8s-maintenance/{machine}"));
    let sha256 = remote.probe.sha256.clone().context("missing installed executable SHA-256")?;
    Ok(HostState {
        machine,
        boot,
        version,
        sha256,
    })
}

fn member_endpoint(ep: &Endpoint, server: &ServerInfo) -> Result<Endpoint> {
    let mut peer = ep.clone();
    let crate::ui::client::Transport::Tls { addr, .. } = &mut peer.transport else {
        bail!("verified TLS required")
    };
    // Keep the original cluster TLS identity, including tls-server-name.
    *addr = server.addr.clone();
    Ok(peer)
}

/// After a handoff or service restart the first status may still show a
/// lagging voter. Wait for one fixed barrier, even under a continuous stream
/// of writes. A changed membership, leadership or failed probe stops the roll.
async fn check_servers(ep: &Endpoint, node: &str, require_follower: bool, timeout: Duration) -> Result<ClusterStatus> {
    let check = async {
        let mut expected = None;
        let status = loop {
            let status: ClusterStatus = serde_json::from_value(ep.json(Method::GET, &format!("{PREFIX}/servers"), None).await?)?;
            let leader = status.servers.iter().find(|s| s.leader).context("no leader")?;
            let applied = status.applied.context("missing applied index")?;
            ensure!(
                status.raft == "ok"
                    && status.servers.len() >= 3
                    && status.servers.iter().all(|s| s.voter)
                    && status.servers.iter().any(|s| s.name == node),
                "need stable HA membership including {node}"
            );
            ensure!(
                !require_follower || leader.name != node,
                "unexpected leader change, stop the rollout"
            );
            let identity = (status.term, leader.id, status.servers.iter().map(|s| s.id).collect::<BTreeSet<_>>());
            let (original, barrier) = expected.get_or_insert_with(|| (identity.clone(), applied));
            ensure!(*original == identity, "HA membership or leader changed during catch-up");
            if status.servers.iter().all(|s| s.matched.is_some_and(|m| m >= *barrier)) {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        };
        for member in &status.servers {
            let peer = member_endpoint(ep, member)?;
            let response = tokio::time::timeout(Duration::from_secs(5), peer.send(Method::GET, "/readyz", None, vec![])).await??;
            ensure!(response.status().is_success(), "server {} is not ready", member.name);
        }
        Ok(status)
    };
    tokio::time::timeout(timeout, check)
        .await
        .context("HA peers did not catch up and pass readiness before timeout")?
}

async fn transfer_if_leader(ep: &Endpoint, node: &str, timeout: Duration) -> Result<()> {
    let status = check_servers(ep, node, false, timeout).await?;
    if let Some(leader) = status.servers.iter().find(|s| s.name == node && s.leader) {
        let target = status.servers.iter().find(|s| !s.leader).context("no successor")?;
        let transfer = json!({"term":status.term,"leader":leader.id,"target":target.id});
        let result = member_endpoint(ep, leader)?
            .json(Method::POST, &format!("{PREFIX}/handoff"), Some(&transfer))
            .await?;
        let new: ClusterStatus = serde_json::from_value(result)?;
        ensure!(
            new.term > status.term && new.servers.iter().any(|s| s.id == target.id && s.leader),
            "leadership transfer did not complete"
        );
    }
    Ok(())
}

async fn cordon(ep: &Endpoint, node: &Value, value: bool) -> Result<()> {
    let patch = json!({"metadata":{"resourceVersion":node["metadata"]["resourceVersion"], "uid":node["metadata"]["uid"]},
        "spec":{"unschedulable":value}});
    ep.json_typed(
        Method::PATCH,
        &format!("/api/v1/nodes/{}", util::name(node)),
        "application/merge-patch+json",
        Some(&patch),
    )
    .await?;
    Ok(())
}

async fn drain_worker(ep: &Endpoint, record: &mut Option<Value>, plan: &mut Plan, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        let pods = items(ep, "/api/v1/pods").await?;
        let node = ep.json(Method::GET, &format!("/api/v1/nodes/{}", plan.node), None).await?;
        ensure!(
            node["metadata"]["uid"] == plan.node_uid && node["spec"]["unschedulable"] == true,
            "node identity or cordon changed during drain"
        );
        match &plan.phase {
            Phase::Draining => {
                let Some(pod) = pods.iter().find(|p| p["spec"]["nodeName"] == plan.node && evictable(p)) else {
                    checkpoint(ep, record, plan, Phase::AwaitingReboot).await?;
                    return Ok(());
                };
                preflight(ep, &plan.node, &pods).await?;
                let replacement = Replacement::new(pod, &pods)?;
                checkpoint(ep, record, plan, Phase::Evicting(replacement)).await?;
                continue;
            }
            Phase::Evicting(pending) => {
                if pending.ready(&plan.node, &pods) {
                    checkpoint(ep, record, plan, Phase::Draining).await?;
                    continue;
                }
                if let Some(pod) = pods
                    .iter()
                    .find(|p| p["metadata"]["uid"] == pending.pod_uid && !util::is_deleting(p))
                {
                    ensure!(
                        pod["spec"]["nodeName"] == plan.node && util::controlled_by(pod, &pending.owner),
                        "Pod assignment changed during maintenance"
                    );
                    preflight(ep, &plan.node, &pods).await?;
                    evict(ep, pod).await?;
                }
            }
            _ => bail!("unexpected maintenance phase during drain"),
        }
        ensure!(
            Instant::now() < deadline,
            "paused waiting for healthy replacements, repeat to resume"
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

impl Plan {
    fn validate(&self, options: &Options, node: &Value, state: &HostState, server: bool) -> Result<()> {
        ensure!(
            self.sequence == options.sequence
                && self.node == options.node
                && self.server == server
                && self.target == options.release
                && self.reboot == options.reboot
                && self.node_uid == util::uid(node)
                && self.machine == state.machine,
            "stale maintenance request or changed host identity"
        );
        ensure!(
            state.version == self.source || state.version == self.target,
            "unexpected release during maintenance"
        );
        if !self.reboot || !matches!(self.phase, Phase::AwaitingReboot | Phase::Restoring | Phase::Complete) {
            ensure!(self.boot == state.boot, "unexpected reboot during maintenance");
        }
        Ok(())
    }
}

pub async fn run(mut options: Options) -> Result<()> {
    ensure!(
        options.sequence > 0 && valid_dns_subdomain(&options.node),
        "provide a positive sequence and valid node name"
    );
    options.release = options.release.strip_prefix('v').unwrap_or(&options.release).to_owned();
    let file = ClusterFile::load(&options.file)?;
    let cluster = &file.metadata.name;
    let ep = crate::ui::resolve_verified_kube(Some(cluster))?;
    let path = format!("/api/v1/nodes/{}", options.node);
    let node = ep
        .json(Method::GET, &path, None)
        .await
        .context("upgrade needs a managed Node, dedicated --no-node servers require separate maintenance")?;
    let current = NodeState::from_json(&node);
    ensure!(
        current.cluster() == Some(cluster) && !util::uid(&node).is_empty(),
        "node does not belong to the cluster file"
    );
    let host = file
        .hosts()
        .into_iter()
        .find(|h| current.ssh().is_some_and(|ssh| ssh.dest == h.ssh.dest && ssh.port == h.ssh.port) && current.role() == Some(h.role))
        .context("no matching managed host")?;
    let server = host.role == Role::Server;
    ensure!(
        !server || (!options.reboot && file.servers.len() >= 3 && file.api_address.is_some()),
        "server maintenance requires HA and a stable apiAddress, reboots are worker-only"
    );
    let remote = Remote::connect(&host.ssh, Some(label(&host)), true).await?;
    ensure!(
        host.spec.name.as_ref().unwrap_or(&remote.probe.hostname) == &options.node,
        "SSH host name does not match the Node"
    );
    let state = inspect(&remote, host.role).await?;
    check_upgrade(&state.version, &options.release, FORMAT_VERSION)?;
    ensure!(
        !options.reboot || options.release == env!("CARGO_PKG_VERSION"),
        "reboot verification requires a release reporting Node bootID"
    );
    let local = LocalBinary::detect(
        options.binary.clone(),
        options.binary.is_none().then(|| format!("v{}", options.release)),
    )?;
    if options.binary.is_some() {
        crate::remote::choose_binary(&local, &remote.probe, remote.probe.arch.clone().map_err(anyhow::Error::msg)?)?;
    }
    let mut record = items(&ep, &format!("{PLANS}?fieldSelector=metadata.name%3D{RECORD}"))
        .await?
        .into_iter()
        .find(|cm| cm["metadata"]["name"] == RECORD);
    let prior = record
        .as_ref()
        .map(|cm| serde_json::from_str::<Plan>(s(cm, "/data/plan")))
        .transpose()?;
    if let Some(active) = &prior {
        ensure!(
            active.sequence == options.sequence || (active.sequence < options.sequence && active.phase == Phase::Complete),
            "sequence {} is {:?}, cannot begin this operation",
            active.sequence,
            active.phase
        );
    }
    let mut plan = if let Some(existing) = prior.filter(|p| p.sequence == options.sequence) {
        existing.validate(&options, &node, &state, server)?;
        ensure!(
            existing.target_sha256 == local.path_sha256,
            "target binary changed, refusing to resume"
        );
        if existing.phase == Phase::Complete {
            println!("{}", serde_json::to_string(&existing)?);
            return Ok(());
        }
        existing
    } else {
        ensure!(current.ready && scheduler::pressure(&node).is_none(), "node is unhealthy");
        let runtime = s(&node, "/status/nodeInfo/containerRuntimeVersion");
        ensure!(!runtime.is_empty(), "runtime identity is missing");
        Plan {
            sequence: options.sequence,
            node: options.node.clone(),
            node_uid: util::uid(&node),
            machine: state.machine.clone(),
            boot: state.boot.clone(),
            runtime: runtime.into(),
            source: state.version.clone(),
            target: options.release.clone(),
            target_sha256: local.path_sha256.clone(),
            server,
            reboot: options.reboot,
            was_cordoned: current.unschedulable,
            phase: Phase::Prepared,
            generation: 0,
            containers: if options.reboot {
                BTreeMap::new()
            } else {
                container_ids(&pods_on(&ep, &options.node).await?)?
            },
        }
    };

    let args = file.service_args(&host, file.join_url.as_deref());
    if !options.reboot && (!server || host.index > 0) {
        ensure!(
            file.join_url.is_some(),
            "set joinUrl to the installed join endpoint before replacing the service"
        );
    }
    if server {
        ensure!(
            plan.target == env!("CARGO_PKG_VERSION"),
            "HA rollback requires a compatible recovery set and an isolated restore"
        );
        let set = options
            .backup
            .as_deref()
            .context("HA maintenance requires --backup and --key-file")?;
        let key = options.key_file.as_deref().context("missing --key-file")?;
        let ca = ep.json(Method::GET, SERVER_CA, None).await?;
        crate::kube::recovery::verify_for_upgrade(
            set,
            key,
            ca["data"]["ca.crt"].as_str().context("missing cluster CA")?,
            options.max_backup_age,
        )?;
        let directory = crate::remote::flag_value(&args, "--data-dir").unwrap_or(crate::install::DATA_DIR);
        let marker = remote
            .root_capture(
                r#"
set -eu
test -d "$1/raft"
if test -e "$1/compatibility.json"; then cat "$1/compatibility.json"; else echo null; fi
"#,
                &[directory.to_owned()],
            )
            .await?;
        let storage: Value = serde_json::from_str(&marker)?;
        if storage.is_null() {
            ensure!(state.version == "0.2.28", "unmarked HA storage");
        } else {
            ensure!(
                storage["storage"] == "raft" && storage["phase"] == "active" && storage["format"] == FORMAT_VERSION,
                "incompatible or unfinished HA storage conversion"
            );
        }
        let stable = crate::remote::api_url(file.api_address.as_deref(), &file.service_args(&file.hosts()[0], None), "");
        ensure!(ep.display == stable, "kubeconfig does not point to the declared stable apiAddress");
        let status = check_servers(&ep, &plan.node, false, options.timeout).await?;
        ensure!(
            status.servers.len() == file.servers.len() && !status.servers.iter().any(|s| s.addr == ep.host),
            "HA membership must match the file and use a separate stable endpoint"
        );
        for peer in file.hosts().into_iter().filter(|h| h.role == Role::Server && h.index != host.index) {
            let name = peer.spec.name.clone();
            let peer = Remote::connect(&peer.ssh, Some(label(&peer)), false).await?;
            ensure!(
                status
                    .servers
                    .iter()
                    .any(|s| &s.name == name.as_ref().unwrap_or(&peer.probe.hostname)),
                "unexpected HA peer"
            );
            ensure!(peer.probe.server_active, "server {} not running", peer.display());
            check_upgrade(
                peer.probe.version.as_deref().context("missing peer version")?,
                &plan.target,
                FORMAT_VERSION,
            )?;
        }
    }
    if plan.phase == Phase::Prepared {
        checkpoint(&ep, &mut record, &mut plan, Phase::Prepared).await?;
        if !current.unschedulable {
            cordon(&ep, &node, true).await?;
        }
        let next = if plan.reboot { Phase::Draining } else { Phase::Installing };
        checkpoint(&ep, &mut record, &mut plan, next).await?;
    } else if plan.phase != Phase::Restoring {
        ensure!(current.unschedulable, "cordon was removed during maintenance");
    }
    if matches!(plan.phase, Phase::Draining | Phase::Evicting(_)) {
        drain_worker(&ep, &mut record, &mut plan, options.timeout).await?;
    }
    if server && plan.phase == Phase::Installing {
        transfer_if_leader(&ep, &plan.node, options.timeout).await?;
        check_servers(&ep, &plan.node, true, options.timeout).await?;
    }
    let state = match plan.phase {
        Phase::AwaitingReboot => {
            ensure!(
                !pods_on(&ep, &plan.node).await?.iter().any(evictable),
                "new Pods landed during maintenance, do not reboot"
            );
            if state.boot == plan.boot {
                println!("{}", serde_json::to_string(&plan)?);
                bail!(
                    "worker drained, have the host manager reboot into {}, then repeat this command",
                    plan.target
                );
            }
            state
        }
        Phase::Installing if state.version != plan.target || plan.target_sha256.as_ref().is_some_and(|sha| sha != &state.sha256) => {
            let request = RemoteInstall {
                ssh: host.ssh.clone(),
                role: Some(host.role),
                release: Some(plan.target.clone()),
                args,
                timeout: Some(options.timeout),
                label: Some(label(&host)),
                registries: file.registries.as_deref().map(crate::registries::bundle).transpose()?,
                ..Default::default()
            };
            checkpoint(&ep, &mut record, &mut plan, Phase::Installing).await?;
            crate::remote::install_on(&remote, &request, &local).await?;
            let after = Remote::connect(&host.ssh, Some(label(&host)), true).await?;
            inspect(&after, host.role).await?
        }
        Phase::Installing | Phase::Restoring => state,
        _ => bail!("unexpected phase"),
    };
    let node = ep.json(Method::GET, &path, None).await?;
    plan.validate(&options, &node, &state, server)?;
    ensure!(
        state.version == plan.target
            && plan.target_sha256.as_ref().is_none_or(|sha| sha == &state.sha256)
            && util::condition_true(&node, "Ready")
            && scheduler::pressure(&node).is_none(),
        "release or node health check failed, pause and retry"
    );
    let runtime = s(&node, "/status/nodeInfo/containerRuntimeVersion");
    ensure!(
        !runtime.is_empty() && runtime.split("://").next() == plan.runtime.split("://").next(),
        "runtime changed"
    );
    if plan.reboot {
        ensure!(
            state.boot != plan.boot && s(&node, "/status/nodeInfo/bootID") == state.boot,
            "awaiting the new boot's Node status"
        );
    } else {
        let ids = container_ids(&pods_on(&ep, &plan.node).await?)?;
        ensure!(
            plan.containers.iter().all(|(key, id)| ids.get(key) == Some(id)),
            "a container was lost or replaced, investigate before resuming"
        );
    }
    if server {
        check_servers(&ep, &plan.node, true, options.timeout).await?;
    }
    checkpoint(&ep, &mut record, &mut plan, Phase::Restoring).await?;
    if NodeState::from_json(&node).unschedulable != plan.was_cordoned {
        cordon(&ep, &node, plan.was_cordoned).await?;
    }
    checkpoint(&ep, &mut record, &mut plan, Phase::Complete).await?;
    println!("{}", serde_json::to_string(&plan)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::{ApiState, store::ObjectKey};
    use std::sync::Arc;

    fn pod(uid: &str, node: &str) -> Value {
        json!({"apiVersion":"v1","kind":"Pod",
            "metadata":{"name":"app","namespace":"default","uid":uid,"ownerReferences":[
                {"kind":"StatefulSet","name":"web","apiVersion":"apps/v1","controller":true,"uid":"owner"}]},
            "spec":{"nodeName":node,"terminationGracePeriodSeconds":0,"containers":[
                {"name":"app","image":"fixture","resources":{"requests":{"cpu":"1"}}}]},
            "status":{"phase":"Running","conditions":[{"type":"Ready","status":"True"}],
                "containerStatuses":[{"name":"app","containerID":"crun://one","state":{"running":{}}}]}})
    }

    fn node(name: &str) -> Value {
        json!({"apiVersion":"v1","kind":"Node","metadata":{"name":name,"uid":name},
            "spec":{"unschedulable":name=="old"},"status":{"allocatable":{"cpu":"1","pods":"10","memory":"1Gi"},
                "conditions":[{"type":"Ready","status":"True"}]}})
    }

    fn plan() -> Plan {
        Plan {
            node: "old".into(),
            node_uid: "old".into(),
            source: "0.2.28".into(),
            target: "0.2.29".into(),
            target_sha256: None,
            sequence: 7,
            machine: "machine".into(),
            boot: "boot".into(),
            runtime: "crun://1".into(),
            was_cordoned: true,
            reboot: true,
            server: false,
            phase: Phase::Draining,
            generation: 0,
            containers: BTreeMap::new(),
        }
    }

    #[test]
    fn maintenance_rejects_stale_plans_and_unexpected_reboots() {
        let options = Options {
            file: "test".into(),
            binary: None,
            node: "old".into(),
            sequence: 7,
            release: "0.2.29".into(),
            reboot: true,
            backup: None,
            key_file: None,
            max_backup_age: Duration::from_secs(60),
            timeout: Duration::from_secs(1),
        };
        let mut state = HostState {
            machine: "machine".into(),
            boot: "boot".into(),
            version: "0.2.28".into(),
            sha256: "a".repeat(64),
        };
        let mut plan = plan();
        assert!(plan.validate(&options, &node("old"), &state, false).is_ok());
        assert!(plan.validate(&options, &node("recreated"), &state, false).is_err());
        state.boot = "next".into();
        assert!(plan.validate(&options, &node("old"), &state, false).is_err());
        plan.phase = Phase::AwaitingReboot;
        assert!(plan.validate(&options, &node("old"), &state, false).is_ok());
        state.machine = "other".into();
        assert!(plan.validate(&options, &node("old"), &state, false).is_err());
    }

    #[test]
    fn maintenance_rejects_lost_containers_and_overcommitted_capacity() {
        let original = pod("first", "old");
        let mut restarted = original.clone();
        restarted["status"]["containerStatuses"][0]["containerID"] = json!("crun://two");
        assert_ne!(
            container_ids(std::slice::from_ref(&original)).unwrap(),
            container_ids(&[restarted]).unwrap()
        );
        assert!(scheduler::replacement_fits(&original, &node("spare"), &[]));
        assert!(!scheduler::replacement_fits(&original, &node("old"), &[]));
        assert!(!scheduler::replacement_fits(&original, &node("spare"), &[&pod("another", "spare")]));
    }

    #[tokio::test]
    async fn maintenance_pauses_on_budget_and_resumes_pending_eviction() -> Result<()> {
        let mut state = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        state.set_authorization_mode(crate::kube::rbac::Mode::AlwaysAllow);
        let state = Arc::new(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let endpoint = Endpoint::parse_http(&format!("http://{}", listener.local_addr()?), None)?;
        let task = tokio::spawn(crate::kube::serve_listener(state.clone(), listener));
        let pod_key = ObjectKey::new("", "pods", "default", "app");
        let pdb_key = ObjectKey::new("policy", "poddisruptionbudgets", "default", "all");
        let store = state.store();
        store.create(ObjectKey::new("", "nodes", "", "old"), node("old")).unwrap();
        let original = store.create(pod_key.clone(), pod("first", "old")).unwrap();
        let mut record = None;
        let mut plan = plan();
        let resume = Duration::from_secs(3);
        let error = drain_worker(&endpoint, &mut record, &mut plan, resume).await.unwrap_err();
        assert!(error.to_string().contains("spare placement"), "{error:#}");
        store.create(ObjectKey::new("", "nodes", "", "spare"), node("spare")).unwrap();
        let mut local = original.clone();
        local["spec"]["volumes"] = json!([{"name":"writer","hostPath":{"path":"/srv"}}]);
        assert!(
            preflight(&endpoint, "old", &[local])
                .await
                .unwrap_err()
                .to_string()
                .contains("migrate")
        );
        let mut budget = store
            .create(
                pdb_key.clone(),
                json!({
                    "apiVersion":"policy/v1", "kind":"PodDisruptionBudget",
                    "metadata":{"name":"all","namespace":"default","generation":1,"uid":"budget"},
                    "spec":{"selector":{},"minAvailable":1},
                    "status":{"observedGeneration":1,"desiredHealthy":1,"currentHealthy":1,"disruptionsAllowed":0}
                }),
            )
            .unwrap();
        let error = drain_worker(&endpoint, &mut record, &mut plan, resume).await.unwrap_err();
        assert!(format!("{error:#}").contains("429"), "{error:#}");
        assert!(store.get(&pod_key).is_some(), "budget refusal cannot fall back to deletion");
        // Simulate losing the client, then an operator changing the budget.
        let mut loaded: Plan = serde_json::from_str(s(record.as_ref().unwrap(), "/data/plan"))?;
        assert!(matches!(loaded.phase, Phase::Evicting(_)) && loaded.was_cordoned);
        budget["status"]["disruptionsAllowed"] = json!(1);
        store.update(pdb_key.clone(), budget, None).unwrap();
        let replace = async {
            while store.get(&pod_key).is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            store.create(pod_key.clone(), pod("second", "spare")).unwrap();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
            tokio::join!(drain_worker(&endpoint, &mut record, &mut loaded, resume), replace)
        })
        .await?;
        result?;
        assert_eq!(loaded.phase, Phase::AwaitingReboot);
        let stale = evict(&endpoint, &original).await.unwrap_err();
        assert!(format!("{stale:#}").contains("409"), "{stale:#}");
        assert_eq!(store.get(&pod_key).unwrap()["metadata"]["uid"], "second");
        task.abort();
        Ok(())
    }
}
