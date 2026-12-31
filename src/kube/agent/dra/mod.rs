//! Register Linux DRA drivers and keep a durable write-ahead record of each
//! claim that a driver might have prepared.

mod wire;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, ensure};

use prost::Message;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex, RwLock};

#[cfg(test)]
use super::Agent;
use crate::kube::grpc::GrpcClient;

pub(super) const FEATURE: &str = "dra-node-v1beta1";
// Kubelet plugin registration uses the short service identifier. The
// protobuf RPC service name includes the package.
const SERVICES: [&str; 2] = ["v1.DRAPlugin", "v1beta1.DRAPlugin"];
pub(super) const JOURNAL: &str = "dra-claims.json";
const TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const MAX_SOCKETS: usize = 128;

#[derive(Deserialize)]
pub(super) struct ClaimContext {
    alias: String,
    #[serde(flatten)]
    claim: wire::Claim,
    drivers: BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    claim: wire::Claim,
    pods: BTreeSet<String>,
    #[serde(default)]
    unpreparing: bool,
    /// None records a driver that may have seen Prepare before a crash or
    /// timeout. Unprepare also covers these entries.
    drivers: BTreeMap<String, Option<Vec<wire::Device>>>,
    /// Part of the claim's driver set, but no outstanding RPC obligation.
    /// Older journals conservatively treat all drivers as attempted.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    inactive: BTreeSet<String>,
}

type Journal = BTreeMap<String, Entry>;

#[derive(Debug)]
pub(super) struct PreviousClaim(wire::Claim);

impl std::fmt::Display for PreviousClaim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "old ResourceClaim with same name {} and different UID {} still exists",
            self.0.name, self.0.uid
        )
    }
}

#[derive(Default)]
pub(super) struct Prepared(BTreeMap<String, PreparedClaim>);

struct PreparedClaim {
    claim: wire::Claim,
    devices: Vec<(String, wire::Device)>,
}

impl Prepared {
    // Both OCI edits and the read-only PodResources view must apply the
    // same request/subrequest selection to the same prepared claim UID.
    fn selected<'a>(&'a self, container: &'a Value) -> impl Iterator<Item = (&'a wire::Claim, &'a String, &'a wire::Device)> {
        container.pointer("/resources/claims").and_then(Value::as_array).into_iter().flatten()
            .filter_map(|c| Some((self.0.get(c["name"].as_str()?)?, c["request"].as_str().unwrap_or_default())))
            .flat_map(|(prepared, request)| prepared.devices.iter()
                .filter(move |(_, d)| request.is_empty() || d.request_names.is_empty()
                    || d.request_names.iter().any(|r| r.split('/').next() == Some(request)))
                .map(move |(driver, d)| (&prepared.claim, driver, d)))
    }

    pub fn cdi_devices(&self, container: &Value) -> Vec<String> {
        self.selected(container).flat_map(|(_, _, d)| d.cdi_devices.iter().cloned())
            .collect::<BTreeSet<_>>().into_iter().collect()
    }

    pub(super) fn resources(&self, container: &Value) -> Vec<super::node_rpc::api::DynamicResource> {
        use super::node_rpc::api::{DynamicResource, ClaimResource, CdiDevice};
        let mut claims = BTreeMap::new();
        for (claim, driver, d) in self.selected(container) {
            let resource = claims.entry(&claim.uid).or_insert_with(|| DynamicResource {
                claim_name: claim.name.clone(), claim_namespace: claim.namespace.clone(), ..Default::default()
            });
            let item = ClaimResource {
                driver_name: driver.clone(), pool_name: d.pool_name.clone(), device_name: d.device_name.clone(),
                cdi_devices: d.cdi_devices.iter().map(|name| CdiDevice { name: name.clone() }).collect(),
                share_id: None,
            };
            if !resource.claim_resources.contains(&item) {
                resource.claim_resources.push(item);
            }
        }
        claims.into_values().collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct SocketId {
    dev: u64,
    inode: u64,
    ctime: (i64, i64),
}

impl SocketId {
    pub(super) fn of(path: &Path) -> Result<Self> {
        let meta = std::fs::symlink_metadata(path)?;
        ensure!(
            meta.file_type().is_socket(),
            "{} is not a Unix socket",
            path.display()
        );
        Ok(Self {
            dev: meta.dev(),
            inode: meta.ino(),
            ctime: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

pub(super) struct Plugin {
    pub(super) name: String,
    service: &'static str,
    endpoint: PathBuf,
    endpoint_id: SocketId,
    client: GrpcClient,
}

pub(super) struct NodeResources {
    kubelet: PathBuf,
    journal: PathBuf,
    operations: Mutex<()>,
    pub(super) registered: RwLock<BTreeMap<String, Arc<Plugin>>>,
    pub(super) enabled: AtomicBool,
}

impl NodeResources {
    pub fn new(root: &Path) -> Self {
        Self {
            kubelet: "/var/lib/kubelet".into(),
            journal: root.join(JOURNAL),
            operations: Mutex::new(()),
            registered: RwLock::new(BTreeMap::new()),
            enabled: AtomicBool::new(false),
        }
    }

    pub fn welcomed(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
    }

    #[cfg(test)]
    pub(super) fn at_test_root(root: &Path) -> Self {
        Self { kubelet: root.to_owned(), ..Self::new(root) }
    }

    pub fn verify_disabled(root: &Path) -> Result<()> {
        ensure!(
            Self::new(root).load()?.is_empty(),
            "node data still holds DRA claims; release them before disabling DRA"
        );
        Ok(())
    }

    fn load(&self) -> Result<Journal> {
        match std::fs::read(&self.journal) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("invalid DRA claim journal"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(e.into()),
        }
    }

    pub(super) fn has_claims(&self, pod: &str) -> bool {
        self.load()
            .map_or(true, |journal| journal.values().any(|entry| entry.pods.contains(pod)))
    }

    fn save(&self, journal: &Journal) -> Result<()> {
        let tmp = self.journal.with_extension("json.tmp");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        serde_json::to_writer(&mut file, journal)?;
        file.flush()?;
        file.sync_all()?;
        std::fs::rename(tmp, &self.journal)?;
        std::fs::File::open(self.journal.parent().context("DRA journal has no parent")?)?
            .sync_all()?;
        Ok(())
    }

    async fn plugin(&self, name: &str) -> Result<Arc<Plugin>> {
        let drivers = self.registered.read().await;
        let plugin = drivers
            .get(name)
            .with_context(|| format!("DRA driver {name:?} is not registered"))?;
        ensure!(
            SocketId::of(&plugin.endpoint).ok() == Some(plugin.endpoint_id),
            "DRA driver {name:?} has disconnected"
        );
        Ok(plugin.clone())
    }

    pub async fn prepare(&self, pod: &str, contexts: Vec<ClaimContext>) -> Result<Prepared> {
        ensure!(
            self.enabled.load(Ordering::Acquire),
            "DRA is disabled on the API server"
        );
        ensure!(!contexts.is_empty(), "Pod has no resolved DRA claims");
        let _guard = self.operations.lock().await;
        let mut journal = self.load()?;
        let mut changed = false;
        for ctx in &contexts {
            // The API can reuse a name while this node still owes the
            // driver an unprepare for a previous incarnation of the claim.
            if let Some(old) = journal.values().find(|entry| {
                entry.claim.namespace == ctx.claim.namespace
                    && entry.claim.name == ctx.claim.name
                    && entry.claim.uid != ctx.claim.uid
            }) {
                return Err(anyhow::Error::msg(PreviousClaim(old.claim.clone())));
            }
            let entry = journal
                .entry(ctx.claim.uid.clone())
                .or_insert_with(|| Entry {
                    claim: ctx.claim.clone(),
                    pods: BTreeSet::new(),
                    unpreparing: false,
                    drivers: BTreeMap::new(),
                    inactive: ctx.drivers.clone(),
                });
            ensure!(
                entry.claim == ctx.claim
                    && entry.drivers.len() + entry.inactive.len() == ctx.drivers.len()
                    && ctx.drivers.iter().all(|d| entry.drivers.contains_key(d) || entry.inactive.contains(d)),
                "DRA claim identity or drivers changed"
            );
            changed |= entry.pods.insert(pod.into());
            if entry.unpreparing {
                // An interrupted unprepare invalidates any cached CDI IDs.
                entry
                    .drivers
                    .values_mut()
                    .for_each(|devices| *devices = None);
                entry.unpreparing = false;
                changed = true;
            }
        }
        if changed || contexts.iter().any(|ctx| !journal[&ctx.claim.uid].inactive.is_empty()) {
            // Resolve every uncached driver before creating a durable
            // obligation. No Prepare can have run for this request yet.
            // A lookup failure leaves earlier claims and uncertain RPCs
            // intact on disk. Recheck the socket at dispatch below.
            for ctx in &contexts {
                for name in &ctx.drivers {
                    if journal[&ctx.claim.uid].drivers.get(name).is_none_or(Option::is_none) {
                        self.plugin(name).await?;
                    }
                }
            }
        }
        let mut prepared = Prepared::default();
        for context in contexts {
            let uid = &context.claim.uid;
            let mut devices = Vec::new();
            for name in context.drivers {
                if let Some(Some(cached)) = journal[uid].drivers.get(&name) {
                    devices.extend(cached.iter().cloned().map(|d| (name.clone(), d)));
                    continue;
                }
                let plugin = self.plugin(&name).await?;
                // Record intent before dispatch, but never wait for cleanup
                // from a later driver if an earlier RPC fails.
                let entry = journal.get_mut(uid).unwrap();
                if entry.inactive.remove(&name) {
                    entry.drivers.insert(name.clone(), None);
                    changed = true;
                }
                if changed {
                    self.save(&journal)?;
                    changed = false;
                }
                let response: wire::PrepareResponse = rpc(
                    &plugin.client,
                    &format!("/k8s.io.kubelet.pkg.apis.dra.{}/NodePrepareResources", plugin.service),
                    wire::Claims {
                        claims: vec![context.claim.clone()],
                    },
                )
                .await
                .with_context(|| format!("DRA driver {name:?} NodePrepareResources"))?;
                let result = claim_result(response.claims, uid)?;
                ensure!(
                    result.error.is_empty(),
                    "DRA driver {name:?}: {}",
                    result.error
                );
                ensure!(
                    result.devices.iter().all(|device| {
                        !device.pool_name.is_empty()
                            && !device.device_name.is_empty()
                            && device.cdi_devices.iter().all(|id| {
                                id.split_once('=').is_some_and(|(kind, name)| {
                                    kind.split_once('/').is_some_and(|(vendor, class)| {
                                        !vendor.is_empty() && !class.is_empty()
                                    }) && !name.is_empty()
                                })
                            })
                    }),
                    "DRA driver {name:?} returned invalid device data"
                );
                devices.extend(result.devices.iter().cloned().map(|d| (name.clone(), d)));
                journal
                    .get_mut(uid)
                    .unwrap()
                    .drivers
                    .insert(name, Some(result.devices));
                self.save(&journal)?;
            }
            prepared.0.insert(context.alias, PreparedClaim { claim: context.claim, devices });
        }
        if changed {
            // All devices were cached, but a new consumer still needs a reference.
            self.save(&journal)?;
        }
        Ok(prepared)
    }

    async fn unprepare(&self, name: &str, claim: &wire::Claim) -> Result<()> {
        let plugin = self.plugin(name).await?;
        let response: wire::UnprepareResponse = rpc(
            &plugin.client,
            &format!("/k8s.io.kubelet.pkg.apis.dra.{}/NodeUnprepareResources", plugin.service),
            wire::Claims { claims: vec![claim.clone()] },
        )
        .await
        .with_context(|| format!("DRA driver {name:?} NodeUnprepareResources"))?;
        let result = claim_result(response.claims, &claim.uid)?;
        ensure!(result.error.is_empty(), "DRA driver {name:?}: {}", result.error);
        Ok(())
    }

    pub async fn cleanup(&self, pod: &str, still_live: impl FnOnce() -> bool) -> Result<()> {
        let _guard = self.operations.lock().await;
        if still_live() {
            return Ok(());
        }
        let mut journal = self.load()?;
        let claims: Vec<_> = journal
            .iter()
            .filter(|(_, entry)| entry.pods.contains(pod))
            .map(|(uid, _)| uid.clone())
            .collect();
        let mut first_error = None;
        for uid in claims {
            if journal[&uid].pods.len() > 1 {
                journal.get_mut(&uid).unwrap().pods.remove(pod);
                self.save(&journal)?;
                continue;
            }
            if !journal[&uid].unpreparing {
                journal.get_mut(&uid).unwrap().unpreparing = true;
                self.save(&journal)?;
            }
            // A missing or failing plugin cannot release this claim, but
            // other plugins and claims can still make progress. Journal
            // failures remain fatal. An interrupted RPC is safe to retry.
            let drivers: Vec<_> = journal[&uid].drivers.keys().cloned().collect();
            for name in drivers {
                if let Err(error) = self.unprepare(&name, &journal[&uid].claim).await {
                    first_error.get_or_insert(error);
                    continue;
                }
                let entry = journal.get_mut(&uid).unwrap();
                entry.drivers.remove(&name);
                entry.inactive.insert(name);
                if !entry.drivers.is_empty() {
                    self.save(&journal)?;
                }
            }
            if journal[&uid].drivers.is_empty() {
                journal.remove(&uid);
                self.save(&journal)?;
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    pub async fn orphans(&self, live: &HashSet<String>, worker_exists: impl Fn(&str) -> bool) {
        let journal = {
            let _guard = self.operations.lock().await;
            self.load()
        };
        let journal = match journal {
            Ok(journal) => journal,
            Err(error) => {
                eprintln!("node-agent: read DRA journal: {error:#}");
                return;
            }
        };
        let pods: BTreeSet<_> = journal.into_values().flat_map(|entry| entry.pods).collect();
        for pod in pods.iter().filter(|pod| !live.contains(*pod)) {
            if let Err(error) = self.cleanup(pod, || worker_exists(pod)).await {
                eprintln!("node-agent: cleanup orphaned DRA claims for {pod}: {error:#}");
            }
        }
    }

    pub(super) fn connect(&self, name: String, endpoint: String, services: Vec<String>) -> Result<Plugin> {
        self.connect_driver(wire::PluginInfo { kind: "DRAPlugin".into(), name, endpoint, services })
    }

    fn connect_driver(&self, info: wire::PluginInfo) -> Result<Plugin> {
        ensure!(!info.name.is_empty(), "DRA registrar has no driver name");
        // Negotiate once per registration. A failed prepare may already
        // have changed the device, so never retry it on another service.
        let service = SERVICES.into_iter()
            .find(|version| info.services.iter().any(|service| service == version))
            .context("DRA registrar advertises no supported service")?;
        let root = self.kubelet.join("plugins").canonicalize()?;
        let endpoint = PathBuf::from(info.endpoint)
            .canonicalize()
            .context("DRA endpoint is unavailable")?;
        ensure!(
            endpoint.starts_with(root),
            "DRA endpoint must be under the kubelet plugins directory"
        );
        let endpoint_id = SocketId::of(&endpoint)?;
        let client = GrpcClient::unix(endpoint.clone());
        Ok(Plugin {
            name: info.name,
            service,
            endpoint,
            endpoint_id,
            client,
        })
    }
}

fn claim_result<T>(mut claims: BTreeMap<String, T>, uid: &str) -> Result<T> {
    let result = claims
        .remove(uid)
        .context("DRA response omitted the requested claim")?;
    ensure!(
        claims.is_empty(),
        "DRA response contains an unknown claim UID"
    );
    Ok(result)
}

async fn rpc<T: Message + Default>(
    client: &GrpcClient,
    path: &str,
    msg: impl Message,
) -> Result<T> {
    let response = client.unary(path, msg.encode_to_vec(), TIMEOUT).await?;
    Ok(T::decode(response)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::{BodyExt, Full};
    use hyper::{Response, body::Bytes, service::service_fn};
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use serde_json::json;
    use std::convert::Infallible;
    use std::sync::atomic::AtomicUsize;

    fn context(alias: &str) -> ClaimContext {
        serde_json::from_value(json!({
            "alias": alias, "name": "claim", "namespace": "default", "uid": "claim-uid",
            "drivers": ["gpu.example.com"],
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn dra_reused_claim_name_waits_for_old_uid_cleanup_after_restart() -> Result<()> {
        let root = tempfile::tempdir()?;
        let old = context("gpu").claim;
        let restarted = NodeResources::new(root.path());
        restarted.welcomed(true);
        for (unpreparing, cached) in [(false, None), (false, Some(vec![])), (true, None)] {
            NodeResources::new(root.path()).save(&BTreeMap::from([(
                old.uid.clone(),
                Entry {
                    claim: old.clone(),
                    pods: BTreeSet::from(["old-pod".into()]),
                    unpreparing,
                    drivers: BTreeMap::from([("gpu.example.com".into(), cached)]),
                    inactive: BTreeSet::new(),
                },
            )]))?;
            let mut replacement = context("gpu");
            replacement.claim.uid = "new-uid".into();
            let err = restarted.prepare("new-pod", vec![replacement]).await.err().unwrap();
            let warning = err.downcast_ref::<PreviousClaim>().expect("expected claim conflict");
            assert_eq!(
                warning.to_string(),
                "old ResourceClaim with same name claim and different UID claim-uid still exists"
            );
            assert!(restarted.has_claims("old-pod"));
            assert!(!restarted.has_claims("new-pod"));
            assert_eq!(restarted.load()?[&old.uid].unpreparing, unpreparing);
        }

        // Other namespaces and reuse after cleanup reach driver lookup.
        for namespace in ["other", "default"] {
            if namespace == "default" {
                restarted.save(&Journal::new())?;
            }
            let mut replacement = context("gpu");
            replacement.claim.namespace = namespace.into();
            replacement.claim.uid = "new-uid".into();
            let err = restarted.prepare("new-pod", vec![replacement]).await.err().unwrap();
            assert!(err.to_string().contains("is not registered"), "{err}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn terminal_pod_releases_dra_after_runtime_stops_despite_csi_failure() {
        assert_terminal_pod_releases_dra(CleanupCase::Terminal).await;
    }

    #[tokio::test]
    async fn deleting_terminal_pod_releases_dra_despite_csi_failure() {
        assert_terminal_pod_releases_dra(CleanupCase::Deleting).await;
    }

    #[tokio::test]
    async fn deleting_terminal_pod_reports_dra_release_after_reconnect_despite_csi_failure() {
        assert_terminal_pod_releases_dra(CleanupCase::Reconnect).await;
    }

    #[tokio::test]
    async fn deleting_pod_finishes_unprepare_after_dra_finalizer_removal() {
        assert_terminal_pod_releases_dra(CleanupCase::FinalizerRemoved).await;
    }

    #[tokio::test]
    async fn deleting_pod_releases_both_resources_with_a_full_session_queue() {
        assert_terminal_pod_releases_dra(CleanupCase::DeletingFullQueue).await;
    }

    #[tokio::test]
    async fn terminal_pod_releases_both_resources_with_a_full_session_queue() {
        assert_terminal_pod_releases_dra(CleanupCase::TerminalFullQueue).await;
    }

    #[tokio::test]
    async fn terminal_status_precedes_release_when_the_queue_drains_during_cleanup() {
        assert_terminal_pod_releases_dra(CleanupCase::TerminalQueueDrains).await;
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum CleanupCase {
        Terminal,
        Deleting,
        Reconnect,
        FinalizerRemoved,
        DeletingFullQueue,
        TerminalFullQueue,
        TerminalQueueDrains,
    }

    async fn assert_terminal_pod_releases_dra(case: CleanupCase) {
        use crate::kube::agent::protocol::{Frame, Message};
        use crate::kube::agent::runtime::{
            ContainerSpec, LABEL_CONTAINER, LABEL_HASH, LABEL_POD_UID, LABEL_ROLE, RuntimeContainer, RuntimeContainerState,
        };
        use crate::kube::agent::{AgentConfig, AgentHub, Link, pod::PodMsg, podcert_e2e::FakeRuntime};
        use crate::kube::controllers::{csi, dra, util::hash_of};
        use crate::kube::{server::ApiState, store::ObjectKey};
        use tokio::sync::{mpsc, oneshot};

        let queue_drains = case == CleanupCase::TerminalQueueDrains;
        let running = case == CleanupCase::TerminalFullQueue || queue_drains;
        let deleting = case != CleanupCase::Terminal && !running;
        let reconnect = case == CleanupCase::Reconnect;
        let remove_finalizer = case == CleanupCase::FinalizerRemoved;
        let full_queue = case == CleanupCase::DeletingFullQueue || running;
        let root = tempfile::tempdir().unwrap();
        let pod_uid = "test-terminal-csi-dra";
        let app = json!({"name": "app", "image": "cached:test"});
        let devices = if deleting {
            let allocation = json!({"allocations": { (pod_uid): {
                "app": {"devices.example.com/fpga": {"ids": ["device-1"], "edits": {
                    "envs": {}, "mounts": [], "devices": [], "annotations": {}, "cdi_devices": []
                }}}
            }}, "resources": ["devices.example.com/fpga"]});
            std::fs::write(root.path().join("device-plugin-allocations.json"), allocation.to_string()).unwrap();
            let registration = crate::kube::agent::device_plugin::Registration::start(
                root.path().join("device-plugins"), root.path(), Default::default(),
            ).await.unwrap();
            assert!(registration.manager.has_allocations(pod_uid));
            Some(registration)
        } else {
            None
        };
        let agent = Agent::with_overlay(
            FakeRuntime::default(),
            AgentConfig {
                node_name: "worker".into(),
                root_dir: root.path().to_owned(),
                node: json!({"metadata": {"name": "worker"}}),
                node_ip: "10.0.0.1".into(),
                devices: Default::default(),
                enable_csi: true,
                enable_dra: true,
                service_dataplane: Default::default(),
            },
            None,
            devices,
        );
        let rt = agent.runtime();
        if running {
            // Hold new starts during the simulated Service sync. The worker
            // can still adopt the running container and observe its exit.
            agent.services.hold_for_snapshot();
            rt.listed.lock().unwrap().extend([
                RuntimeContainer {
                    id: "sandbox".into(),
                    state: RuntimeContainerState::Running,
                    labels: [(LABEL_POD_UID.into(), pod_uid.into()), (LABEL_ROLE.into(), "sandbox".into())].into(),
                },
                RuntimeContainer {
                    id: "app".into(),
                    state: RuntimeContainerState::Running,
                    labels: [
                        (LABEL_POD_UID.into(), pod_uid.into()),
                        (LABEL_CONTAINER.into(), "app".into()),
                        (LABEL_HASH.into(), hash_of(&app)),
                    ].into(),
                },
            ]);
        }
        if case == CleanupCase::Terminal || reconnect || remove_finalizer {
            rt.state_unknown.store(!deleting, Ordering::Relaxed);
            rt.containers.lock().unwrap().insert(
                "app".into(),
                ContainerSpec {
                    labels: [(LABEL_POD_UID.into(), pod_uid.into())].into(),
                    ..Default::default()
                },
            );
        }
        let (tx, mut messages) = mpsc::channel(if full_queue { 1 } else { 8 });
        if full_queue && !running {
            assert!(tx.try_send(Frame::Control(Message::Heartbeat)).is_ok());
        }
        if !reconnect {
            agent.link.send_replace(Some(Arc::new(Link::new(tx.clone()))));
        }

        // For the queue test CSI can report immediately, while DRA has to
        // finish the unprepare RPC. The outage cases retain a CSI publication.
        if !full_queue {
            let mount = json!([{"pod": pod_uid, "driver": "missing.csi.example.com", "id": "volume",
                "staging": "", "target": format!("/var/lib/kubelet/pods/{pod_uid}/volume"), "unpublished": false}]);
            std::fs::write(root.path().join("csi-mounts.json"), mount.to_string()).unwrap();
        }
        let resources = agent.dra.as_ref().unwrap();
        let claim = context("gpu").claim;
        resources
            .save(&BTreeMap::from([(
                claim.uid.clone(),
                Entry {
                    claim: claim.clone(),
                    pods: BTreeSet::from([pod_uid.into()]),
                    unpreparing: false,
                    drivers: BTreeMap::from([("gpu.example.com".into(), Some(vec![]))]),
                    inactive: BTreeSet::new(),
                },
            )]))
            .unwrap();
        let path = root.path().join("gpu.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let plugin = Plugin {
            name: "gpu.example.com".into(),
            service: "v1beta1.DRAPlugin",
            endpoint_id: SocketId::of(&path).unwrap(),
            client: GrpcClient::unix(path.clone()),
            endpoint: path,
        };
        resources
            .registered
            .write()
            .await
            .insert(plugin.name.clone(), Arc::new(plugin));
        let unprepare = Arc::new(AtomicUsize::new(0));
        let rpc_calls = unprepare.clone();
        let (unprepare_started, started) = oneshot::channel();
        let (resume, unprepare_resume) = oneshot::channel();
        let pause = Arc::new(Mutex::new(
            (reconnect || remove_finalizer || queue_drains).then_some((unprepare_started, unprepare_resume)),
        ));
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let service = service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                let claim = claim.clone();
                let rpc_calls = rpc_calls.clone();
                let pause = pause.clone();
                async move {
                    assert_eq!(
                        request.uri().path(),
                        "/k8s.io.kubelet.pkg.apis.dra.v1beta1.DRAPlugin/NodeUnprepareResources"
                    );
                    let bytes = request.into_body().collect().await.unwrap().to_bytes();
                    let claims = wire::Claims::decode(bytes.slice(5..)).unwrap();
                    assert_eq!(claims.claims, std::slice::from_ref(&claim));
                    rpc_calls.fetch_add(1, Ordering::Relaxed);
                    let pause = pause.lock().await.take();
                    if let Some((started, resume)) = pause {
                        started.send(()).unwrap();
                        resume.await.unwrap();
                    }
                    let response = wire::UnprepareResponse {
                        claims: BTreeMap::from([(
                            claim.uid,
                            wire::UnpreparedClaim {
                                error: String::new(),
                            },
                        )]),
                    }
                    .encode_to_vec();
                    let mut record = vec![0];
                    record.extend_from_slice(&(response.len() as u32).to_be_bytes());
                    record.extend(response);
                    let mut trailers = hyper::HeaderMap::new();
                    trailers.insert("grpc-status", "0".parse().unwrap());
                    Ok::<_, Infallible>(
                        Response::builder()
                            .header("content-type", "application/grpc")
                            .body(
                                Full::new(Bytes::from(record))
                                    .with_trailers(async { Some(Ok(trailers)) }),
                            )
                            .unwrap(),
                    )
                }
            });
            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(socket), service)
                .await;
        });
        let mut pod = json!({
            "metadata": {"name": "test", "namespace": "default", "uid": pod_uid,
                "finalizers": [csi::POD_PROTECTION, dra::POD_PROTECTION]},
            "spec": {"nodeName": "worker", "restartPolicy": "Never", "containers": [app],
                "resourceClaims": [{"name": "gpu", "resourceClaimName": "claim"}]},
            "status": {"phase": if running { "Running" } else { "Succeeded" }},
        });
        if deleting {
            pod["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:01Z");
        }
        let timeout = Duration::from_secs(5);
        let wait_for_unprepare = || async {
            tokio::time::timeout(timeout, async {
                while !resources.load().unwrap().is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.expect("DRA unprepare did not clear the journal");
        };
        if reconnect {
            let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
            api.test_enable_csi();
            api.enable_dra_for_test();
            let api = Arc::new(api);
            let key = ObjectKey::new("", "pods", "default", "test");
            api.store().create(key.clone(), pod).unwrap();
            let connect = || {
                let (agent_io, mut relay_agent) = tokio::io::duplex(1 << 16);
                let (server_io, mut relay_server) = tokio::io::duplex(1 << 16);
                let relay = tokio::spawn(async move {
                    tokio::io::copy_bidirectional(&mut relay_agent, &mut relay_server).await
                });
                let (agent, api) = (agent.clone(), api.clone());
                let session = tokio::spawn(async move {
                    let (agent, server) = tokio::join!(
                        agent.session(agent_io),
                        AgentHub::serve_agent(api, server_io, "127.0.0.1".into(), 0, None),
                    );
                    agent.unwrap();
                    server.unwrap();
                });
                (relay, session)
            };

            let (relay, session) = connect();
            tokio::time::timeout(timeout, started).await.unwrap().unwrap();
            assert!(rt.containers.lock().unwrap().is_empty());
            let checkpoint = std::fs::read(root.path().join("device-plugin-allocations.json")).unwrap();
            let checkpoint: serde_json::Value = serde_json::from_slice(&checkpoint).unwrap();
            assert!(checkpoint["allocations"].get(pod_uid).is_none());

            // Let the driver finish with the agent link down, then replay the
            // still-protected Pod over a new connection.
            relay.abort();
            tokio::time::timeout(timeout, session).await.unwrap().unwrap();
            assert!(agent.link().is_none());
            resume.send(()).unwrap();
            wait_for_unprepare().await;
            assert!(dra::pod_protected(&api.store().get(&key).unwrap()));

            let (relay, session) = connect();
            let pod = tokio::time::timeout(timeout, async {
                loop {
                    let pod = api.store().get(&key).expect("CSI must keep the Pod present");
                    if !dra::pod_protected(&pod) {
                        break pod;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.expect("DRA protection did not clear after reconnect");
            assert!(csi::pod_protected(&pod));
            relay.abort();
            tokio::time::timeout(timeout, session).await.unwrap().unwrap();
        } else if remove_finalizer {
            let (tx, rx) = mpsc::unbounded_channel();
            let worker = crate::kube::agent::pod::run(agent.clone(), pod.clone(), tx.clone(), rx);
            tokio::pin!(worker);
            tokio::select! {
                () = &mut worker => panic!("worker exited before NodeUnprepare"),
                result = tokio::time::timeout(timeout, started) => result.unwrap().unwrap(),
            }
            assert!(resources.load().unwrap()["claim-uid"].unpreparing);
            assert!(rt.containers.lock().unwrap().is_empty());
            assert!(!agent.device_plugins.as_ref().unwrap().manager.has_allocations(pod_uid));

            pod["metadata"]["finalizers"] = json!([csi::POD_PROTECTION]);
            assert!(tx.send(PodMsg::Update(pod)).is_ok());
            // Drive the worker through the update before the driver replies.
            assert!(futures_util::poll!(&mut worker).is_pending());
            resume.send(()).unwrap();
            tokio::select! {
                () = &mut worker => panic!("worker exited during the CSI outage"),
                () = wait_for_unprepare() => {}
            }
            assert!(matches!(messages.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
        } else if full_queue {
            agent.upsert(pod.clone());
            if running {
                tokio::time::timeout(timeout, async {
                    loop {
                        if let Frame::Control(Message::PodStatus { status, .. }) =
                            messages.recv().await.expect("worker disconnected before reporting Running")
                            && status["phase"] == "Running"
                        {
                            break;
                        }
                    }
                }).await.expect("worker did not adopt the Running container");
                assert!(tx.try_send(Frame::Control(Message::Heartbeat)).is_ok());
                rt.listed.lock().unwrap()[1].state = RuntimeContainerState::Exited;
                rt.force_exited.store(true, Ordering::Relaxed);
                agent.tell(pod_uid, PodMsg::Died("app".into()));
            }
            if queue_drains {
                tokio::time::timeout(timeout, started).await.unwrap().unwrap();
                assert!(matches!(messages.try_recv(), Ok(Frame::Control(Message::Heartbeat))));
                resume.send(()).unwrap();
            }
            wait_for_unprepare().await;
            if running {
                assert!(rt.stopped.lock().unwrap().iter().any(|id| id == "sandbox"));
            }
            if !queue_drains {
                // Keep the queue full until local cleanup completes.
                assert!(matches!(messages.try_recv(), Ok(Frame::Control(Message::Heartbeat))));
            }
            if running {
                agent.tell(pod_uid, PodMsg::Wake);
            }
            tokio::time::timeout(Duration::from_secs(10), async {
                let mut csi_reported = false;
                let mut dra_reported = false;
                let mut terminal_reported = !running;
                while !(csi_reported && dra_reported && terminal_reported) {
                    match messages.recv().await.expect("worker disconnected before reporting cleanup") {
                        Frame::Control(Message::PodStatus { status, .. }) => {
                            terminal_reported |= status["phase"] == "Failed";
                            agent.tell(pod_uid, PodMsg::Wake);
                        }
                        Frame::Control(Message::PodTerminated { uid, csi_released, dra_released, .. }) => {
                            assert!(terminal_reported, "cleanup report overtook the terminal status");
                            assert_eq!(uid, pod_uid);
                            csi_reported |= csi_released;
                            dra_reported |= dra_released;
                            if csi_reported != dra_reported {
                                // The API acknowledges the first release so only
                                // the remaining notice needs another queue slot.
                                let remaining = if csi_reported { dra::POD_PROTECTION } else { csi::POD_PROTECTION };
                                pod["metadata"]["finalizers"] = json!([remaining]);
                                agent.upsert(pod.clone());
                            }
                        }
                        _ => {}
                    }
                }
            }).await.expect("worker did not report status and both releases after the queue drained");
        } else {
            agent.upsert(pod);
            if !deleting {
                tokio::time::timeout(timeout, async {
                    while rt.stop_attempts.load(Ordering::Relaxed) == 0 {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("worker did not check that the Pod stopped");
                assert!(!resources.load().unwrap()["claim-uid"].unpreparing);
                assert_eq!(unprepare.load(Ordering::Relaxed), 0);

                rt.containers.lock().unwrap().clear();
                rt.state_unknown.store(false, Ordering::Relaxed);
                agent.tell(pod_uid, PodMsg::Wake);
            }
            tokio::time::timeout(timeout, async {
                while let Some(message) = messages.recv().await {
                    if let Frame::Control(Message::PodTerminated {
                        uid,
                        csi_released,
                        dra_released,
                        ..
                    }) = message
                    {
                        assert_eq!(uid, pod_uid);
                        assert!(!csi_released, "CSI unpublish did not complete");
                        if dra_released {
                            return;
                        }
                    }
                }
                panic!("worker disconnected before reporting DRA release");
            })
            .await
            .expect("worker did not report DRA release while CSI cleanup was failing");
        }
        assert_eq!(unprepare.load(Ordering::Relaxed), 1);
        assert!(resources.load().unwrap().is_empty());
        assert_eq!(agent.csi.as_ref().unwrap().has_mounts(pod_uid), !full_queue);
        if deleting {
            assert!(!agent.device_plugins.as_ref().unwrap().manager.has_allocations(pod_uid));
        }
        server.abort();
    }

    #[tokio::test]
    async fn missing_dra_driver_leaves_no_unattempted_prepare_to_clean_up() {
        let root = tempfile::tempdir().unwrap();
        let manager = NodeResources::new(root.path());
        manager.welcomed(true);
        let error = manager.prepare("pod-a", vec![context("gpu")]).await.err().unwrap();
        assert!(error.to_string().contains("is not registered"));
        assert!(!manager.has_claims("pod-a"));
        assert!(!manager.journal.exists());

        // The first driver is available, but the second is not. No
        // preparation should start until the whole request is possible.
        let path = root.path().join("gpu.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let plugin = Plugin {
            name: "gpu.example.com".into(),
            service: "v1beta1.DRAPlugin",
            endpoint_id: SocketId::of(&path).unwrap(),
            client: GrpcClient::unix(path.clone()),
            endpoint: path,
        };
        manager.registered.write().await.insert(plugin.name.clone(), Arc::new(plugin));
        let mut mixed = context("gpu");
        mixed.drivers.insert("missing.example.com".into());
        let error = manager.prepare("pod-b", vec![mixed]).await.err().unwrap();
        assert!(error.to_string().contains("missing.example.com"));
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert!(!manager.has_claims("pod-b"));
        manager.cleanup("pod-b", || false).await.unwrap();
        NodeResources::verify_disabled(root.path()).unwrap();
    }

    #[tokio::test]
    async fn dra_prepare_and_unprepare_resume_with_shared_claim_and_request_scoped_cdi() {
        exercise_driver(&["v1beta1.DRAPlugin"], "v1beta1").await;
    }

    #[tokio::test]
    async fn dra_uses_stable_service_when_advertised() {
        exercise_driver(&["v1.DRAPlugin"], "v1").await;
        exercise_driver(&["v1beta1.DRAPlugin", "v1.DRAPlugin"], "v1").await;
    }

    async fn driver_manager(root: &Path, services: &[&str]) -> NodeResources {
        let manager = NodeResources::at_test_root(root);
        let path = root.join("plugins/gpu.sock");
        manager.welcomed(true);
        let plugin = manager
            .connect_driver(wire::PluginInfo {
                kind: "DRAPlugin".into(),
                name: "gpu.example.com".into(),
                endpoint: path.to_str().unwrap().into(),
                services: services.iter().copied().map(str::to_string).collect(),
            })
            .unwrap();
        manager
            .registered
            .write()
            .await
            .insert(plugin.name.clone(), Arc::new(plugin));
        manager
    }

    async fn start_driver(root: &Path, expected_version: &'static str) -> (
        tokio::task::JoinHandle<()>, Arc<AtomicUsize>, Arc<AtomicUsize>,
    ) {
        let plugins = root.join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        let path = plugins.join("gpu.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let prepare = Arc::new(AtomicUsize::new(0));
        let unprepare = Arc::new(AtomicUsize::new(0));
        let server = {
            let prepare = prepare.clone();
            let unprepare = unprepare.clone();
            tokio::spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    let prepare = prepare.clone();
                    let unprepare = unprepare.clone();
                    tokio::spawn(async move {
                        let service = service_fn(
                            move |request: hyper::Request<hyper::body::Incoming>| {
                                let prepare = prepare.clone();
                                let unprepare = unprepare.clone();
                                async move {
                                    let path = request.uri().path().to_string();
                                    let body =
                                        request.into_body().collect().await.unwrap().to_bytes();
                                    let claims = wire::Claims::decode(body.slice(5..)).unwrap();
                                    assert_eq!(claims.claims, [context("gpu").claim]);
                                    let uid = claims.claims[0].uid.clone();
                                    let prefix = format!("/k8s.io.kubelet.pkg.apis.dra.{expected_version}.DRAPlugin/");
                                    let message = match path.strip_prefix(&prefix).expect("unexpected DRA service") {
                                        "NodePrepareResources" =>
                                        {
                                            let attempt = prepare.fetch_add(1, Ordering::Relaxed);
                                            let result = if attempt == 0 {
                                                wire::PreparedClaim {
                                                    error: "interrupted".into(),
                                                    devices: vec![],
                                                }
                                            } else {
                                                wire::PreparedClaim {
                                                    error: String::new(),
                                                    devices: vec![wire::Device {
                                                        request_names: vec!["selected".into()],
                                                        pool_name: "node".into(),
                                                        device_name: "gpu-0".into(),
                                                        cdi_devices: vec![
                                                            "gpu.example.com/gpu=gpu-0".into(),
                                                        ],
                                                    }],
                                                }
                                            };
                                            wire::PrepareResponse {
                                                claims: BTreeMap::from([(uid, result)]),
                                            }
                                            .encode_to_vec()
                                        }
                                        "NodeUnprepareResources" =>
                                        {
                                            let attempt = unprepare.fetch_add(1, Ordering::Relaxed);
                                            let error = if attempt == 0 {
                                                "interrupted".into()
                                            } else {
                                                String::new()
                                            };
                                            wire::UnprepareResponse {
                                                claims: BTreeMap::from([(
                                                    uid,
                                                    wire::UnpreparedClaim { error },
                                                )]),
                                            }
                                            .encode_to_vec()
                                        }
                                        _ => panic!("unexpected RPC {path}"),
                                    };
                                    let mut record = vec![0];
                                    record.extend_from_slice(&(message.len() as u32).to_be_bytes());
                                    record.extend(message);
                                    let mut trailers = hyper::HeaderMap::new();
                                    trailers.insert("grpc-status", "0".parse().unwrap());
                                    let body = Full::new(Bytes::from(record))
                                        .with_trailers(async { Some(Ok(trailers)) });
                                    Ok::<_, Infallible>(
                                        Response::builder()
                                            .header("content-type", "application/grpc")
                                            .body(body)
                                            .unwrap(),
                                    )
                                }
                            },
                        );
                        hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                            .serve_connection(TokioIo::new(socket), service)
                            .await
                            .unwrap();
                    });
                }
            })
        };

        (server, prepare, unprepare)
    }

    #[tokio::test]
    async fn dra_failed_prepare_does_not_require_cleanup_from_an_uncalled_driver() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (server, prepare, unprepare) = start_driver(root.path(), "v1").await;
        let first = driver_manager(root.path(), &["v1.DRAPlugin"]).await;
        let mut mixed = context("gpu");
        mixed.drivers.insert("later.example.com".into());
        // Both registrations are live during preflight. The first RPC
        // fails before the second driver can possibly receive a request.
        let plugin = first.plugin("gpu.example.com").await?;
        first.registered.write().await.insert("later.example.com".into(), plugin);
        let error = first.prepare("pod-a", vec![mixed]).await.err().unwrap();
        assert!(error.to_string().contains("interrupted"));
        assert_eq!(prepare.load(Ordering::Relaxed), 1);
        drop(first);

        let restarted = driver_manager(root.path(), &["v1.DRAPlugin"]).await;
        // The uncertain first driver still owes cleanup. It fails once.
        assert!(restarted.cleanup("pod-a", || false).await.is_err());
        assert!(restarted.has_claims("pod-a"));
        restarted.cleanup("pod-a", || false).await?;
        assert_eq!(unprepare.load(Ordering::Relaxed), 2);
        NodeResources::verify_disabled(root.path())?;
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn dra_cleanup_progress_survives_an_unavailable_first_driver() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (server, _, unprepare) = start_driver(root.path(), "v1").await;
        let manager = driver_manager(root.path(), &["v1.DRAPlugin"]).await;
        // Simulate an old journal with uncertain RPCs. The unavailable
        // plugin must not block the next driver or a separate shared claim.
        std::fs::write(&manager.journal, json!({
            "claim-uid": {
                "claim": context("gpu").claim, "pods": ["a"],
                "drivers": {"absent.example.com": null, "gpu.example.com": null}
            },
            "shared": {
                "claim": {"name": "shared", "namespace": "default", "uid": "shared"},
                "pods": ["a", "b"], "drivers": {"gpu.example.com": []}
            }
        }).to_string())?;
        for attempt in 1..=2 {
            let error = manager.cleanup("a", || false).await.unwrap_err();
            assert!(error.to_string().contains("absent.example.com"));
            assert_eq!(unprepare.load(Ordering::Relaxed), attempt);
            let journal = manager.load()?;
            assert!(journal["claim-uid"].unpreparing);
            assert_eq!(journal["shared"].pods, BTreeSet::from(["b".to_string()]));
        }
        drop(manager);
        let restarted = driver_manager(root.path(), &["v1.DRAPlugin"]).await;
        assert!(restarted.cleanup("a", || false).await.is_err());
        assert_eq!(unprepare.load(Ordering::Relaxed), 2);
        let journal = restarted.load()?;
        assert_eq!(journal["claim-uid"].drivers, BTreeMap::from([("absent.example.com".into(), None)]));
        assert!(restarted.has_claims("a"));
        let plugin = restarted.plugin("gpu.example.com").await?;
        restarted.registered.write().await.insert("absent.example.com".into(), plugin);
        restarted.cleanup("a", || false).await?;
        assert_eq!(unprepare.load(Ordering::Relaxed), 3);
        assert!(!restarted.has_claims("a"));
        assert!(restarted.has_claims("b"));
        server.abort();
        Ok(())
    }

    async fn exercise_driver(services: &[&str], expected_version: &'static str) {
        let root = tempfile::tempdir().unwrap();
        let (server, prepare, unprepare) = start_driver(root.path(), expected_version).await;
        let open = || driver_manager(root.path(), services);
        let first = open().await;
        assert!(first.prepare("pod-a", vec![context("gpu")]).await.is_err());
        assert!(first.load().unwrap()["claim-uid"].drivers["gpu.example.com"].is_none());
        drop(first);

        // A failed RPC may already have changed the device. Losing
        // registration cannot erase that obligation, even after a restart.
        let offline = NodeResources::new(root.path());
        offline.welcomed(true);
        assert!(offline.prepare("pod-a", vec![context("gpu")]).await.is_err());
        assert!(offline.cleanup("pod-a", || false).await.is_err());
        assert!(offline.has_claims("pod-a"));
        assert!(offline.load().unwrap()["claim-uid"].unpreparing);

        let restarted = open().await;
        let result = restarted
            .prepare("pod-a", vec![context("gpu")])
            .await
            .unwrap();
        assert_eq!(
            result.cdi_devices(
                &json!({"resources": {"claims": [{"name":"gpu","request":"selected"}]}})
            ),
            ["gpu.example.com/gpu=gpu-0"]
        );
        assert!(
            result
                .cdi_devices(&json!({"resources": {"claims": [{"name":"gpu","request":"other"}]}}))
                .is_empty()
        );
        assert!(result.cdi_devices(&json!({})).is_empty());
        let request = |name: &str| json!({"resources": {"claims": [{"name":"gpu","request":name}]}});
        assert!(result.resources(&request("other")).is_empty());
        let reported = result.resources(&request("selected"));
        assert_eq!(reported.len(), 1);
        assert_eq!(reported[0].claim_namespace, "default");
        assert_eq!(reported[0].claim_name, "claim");
        let device = &reported[0].claim_resources[0];
        assert_eq!(device.driver_name, "gpu.example.com");
        assert_eq!(device.pool_name, "node");
        assert_eq!(device.device_name, "gpu-0");
        assert_eq!(device.cdi_devices[0].name, "gpu.example.com/gpu=gpu-0");
        restarted
            .prepare("pod-b", vec![context("also-gpu")])
            .await
            .unwrap();
        assert_eq!(prepare.load(Ordering::Relaxed), 2);
        restarted.cleanup("pod-a", || false).await.unwrap();
        assert_eq!(unprepare.load(Ordering::Relaxed), 0);
        assert!(restarted.cleanup("pod-b", || false).await.is_err());
        assert!(restarted.load().unwrap()["claim-uid"].unpreparing);
        drop(restarted);

        let restarted = open().await;
        restarted.cleanup("pod-b", || false).await.unwrap();
        assert_eq!(unprepare.load(Ordering::Relaxed), 2);
        assert!(restarted.load().unwrap().is_empty());
        server.abort();
    }
}
