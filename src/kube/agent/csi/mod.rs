//! Register CSI drivers and journal publications before driver calls,
//! so cleanup can repeat idempotent operations after a restart.

mod block;
pub(super) mod expansion;
mod inline;
pub(super) mod selinux;
mod stats;
pub(super) mod server;
#[cfg(target_os = "linux")]
mod subpath;
#[cfg(target_os = "linux")]
pub(super) use subpath::prepare_with as pin_subpath;
#[cfg(test)]
mod block_tests;
mod wire;
pub(super) mod registry;

use std::collections::{BTreeMap, HashSet};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::kube::controllers::csi::stage;
use crate::kube::grpc::{GrpcClient, GrpcStatus};

use super::protocol::Message;


pub(super) const ATTACHMENT_EXHAUSTED: &str = "csi-attachment-exhausted";
pub(crate) const FEATURE: &str = "csi-node-v1";
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_DRIVERS: usize = 32;
const SERVICE_ACCOUNT_TOKENS: &str = "csi.storage.k8s.io/serviceAccount.tokens";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverReport {
    pub name: String,
    pub node_id: String,
    pub max_volumes: i64,
    pub topology: BTreeMap<String, String>,
}

struct Driver {
    client: GrpcClient,
    report: DriverReport,
    stage: bool,
    stats: bool,
    expand: bool,
    single_node_modes: bool,
    volume_mount_group: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Mount {
    pod: String,
    driver: String,
    id: String,
    staging: String,
    target: String,
    unpublished: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    block_pv: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pv_uid: Option<String>,
    // Persist before requesting handoff. Even a lost response requires
    // matching the PV and acknowledging release before forgetting it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    deferred_pv: Option<String>,
    #[serde(default)]
    inline: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mount_label: Option<String>,
    // Distinguish a driver without context support from a capable driver
    // whose current consumer asked for no context (e.g. privileged).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    mount_capable: bool,
    // Potential context when only RWOP is enabled. Never applied as a mount flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    warning_label: Option<String>,
}

impl Mount {
    fn check_republish(&self, journal: &[Mount], target: &Path) -> Result<()> {
        ensure!(
            Path::new(&self.target) == target && journal.iter().any(|old| {
                old.target == self.target && !old.unpublished && old.pv_uid == self.pv_uid
                    && old.same_publication(self)
            }),
            "CSI publication changed before refresh"
        );
        #[cfg(target_os = "linux")]
        subpath::ensure_published(target)?;
        Ok(())
    }

    fn same_publication(&self, other: &Self) -> bool {
        self.pod == other.pod
            && self.driver == other.driver
            && self.id == other.id
            && self.staging == other.staging
            && self.inline == other.inline
            && self.mount_label == other.mount_label
            && self.warning_label == other.warning_label
            && self.block_pv == other.block_pv
    }
}

pub(super) fn ensure_unmounted_tree(path: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    subpath::ensure_unmounted_tree(path)?;
    #[cfg(not(target_os = "linux"))]
    let _ = path;
    Ok(())
}

pub(super) struct NodeVolumes {
    kubelet: PathBuf,
    journal: PathBuf,
    pub(super) selinux_counts: Mutex<BTreeMap<crate::obs::tsdb::Labels, u64>>,
    drivers: tokio::sync::RwLock<BTreeMap<String, Arc<Driver>>>,
    operations: Arc<tokio::sync::Mutex<()>>,
    /// Successful publications by target. The cleanup journal also contains pending intents.
    published: Mutex<BTreeMap<PathBuf, Arc<stats::Publication>>>,
    /// Waiting RWOP targets with a proven live stage. On agent restart,
    /// retain the cleanup reference but retry the idempotent NodeStage.
    stage_waiters: Mutex<HashSet<String>>,
    /// Mounts whose last NodeExpandVolume returned FailedPrecondition.
    expansion_blocked: Mutex<BTreeMap<String, HashSet<String>>>,
    enabled_by_server: AtomicBool,
    pub(super) refresh_limits: tokio::sync::Notify,
}

/// Registrations finish in arbitrary order. Never choose a storage driver
/// by response timing when two registrars advertise the same name.
fn unique_drivers(drivers: Vec<Arc<Driver>>) -> BTreeMap<String, Arc<Driver>> {
    let mut registered = BTreeMap::new();
    let mut duplicates = HashSet::new();
    for driver in drivers {
        let name = driver.report.name.clone();
        if registered.insert(name.clone(), driver).is_some() {
            duplicates.insert(name);
        }
    }
    for name in duplicates {
        registered.remove(&name);
    }
    registered
}

impl NodeVolumes {
    pub fn new(agent_dir: &Path) -> Self {
        Self {
            kubelet: "/var/lib/kubelet".into(),
            selinux_counts: Default::default(),
            journal: agent_dir.join("csi-mounts.json"),
            drivers: Default::default(),
            operations: Default::default(),
            published: Default::default(),
            stage_waiters: Default::default(),
            expansion_blocked: Default::default(),
            enabled_by_server: Default::default(),
            refresh_limits: Default::default(),
        }
    }

    pub(super) fn published_counts(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for publication in self.published.lock().unwrap().values() {
            *counts.entry(publication.driver.clone()).or_default() += 1;
        }
        counts
    }

    pub fn welcomed(&self, enabled: bool) {
        self.enabled_by_server.store(enabled, Ordering::Release);
    }

    pub(super) fn verify_disabled(agent_dir: &Path) -> Result<()> {
        ensure!(
            Self::new(agent_dir).load()?.is_empty(),
            "node data still holds CSI mounts; drain the node before disabling CSI"
        );
        Ok(())
    }

    async fn connect_driver(&self, info: &wire::PluginInfo) -> Result<Driver> {
        ensure!(
            safe_component(&info.name) && info.versions.iter().any(|v| v.starts_with("1.")),
            "unsupported CSI registration"
        );
        let path =
            std::fs::canonicalize(&info.endpoint).context("CSI driver socket is unavailable")?;
        let plugins = std::fs::canonicalize(self.kubelet.join("plugins"))?;
        ensure!(
            path.starts_with(&plugins) && std::fs::metadata(&path)?.file_type().is_socket(),
            "CSI socket must be under the kubelet plugins directory"
        );
        let client = GrpcClient::unix(path);
        let id: wire::DriverInfo =
            rpc(&client, "/csi.v1.Identity/GetPluginInfo", wire::Empty {}).await?;
        ensure!(
            id.name == info.name,
            "CSI driver name differs from registrar"
        );
        let node: wire::NodeInfo = rpc(&client, "/csi.v1.Node/NodeGetInfo", wire::Empty {}).await?;
        ensure!(
            !node.id.is_empty() && node.id.len() <= 256 && node.max_volumes >= 0,
            "invalid CSI node identity"
        );
        let caps: wire::Capabilities =
            rpc(&client, "/csi.v1.Node/NodeGetCapabilities", wire::Empty {}).await?;
        let supports = |kind| {
            caps.capabilities
                .iter()
                .any(|c| c.rpc.as_ref().is_some_and(|rpc| rpc.kind == kind))
        };
        Ok(Driver {
            client,
            stage: supports(1),
            stats: supports(2),
            expand: supports(3),
            single_node_modes: supports(5),
            volume_mount_group: supports(6),
            report: DriverReport {
                name: info.name.clone(),
                node_id: node.id,
                max_volumes: node.max_volumes,
                topology: node.topology.map(|t| t.segments).unwrap_or_default(),
            },
        })
    }

    pub async fn publish(
        &self,
        pod: &Value,
        pv: &Value,
        inputs: &Value,
        readonly: bool,
    ) -> Result<PathBuf> {
        self.publish_persistent(pod, pv, inputs, readonly, None).await
    }

    pub(super) async fn publish_persistent(
        &self,
        pod: &Value,
        pv: &Value,
        inputs: &Value,
        readonly: bool,
        refresh: Option<&Path>,
    ) -> Result<PathBuf> {
        ensure!(
            self.enabled_by_server.load(Ordering::Acquire),
            "CSI is disabled on the API server"
        );
        ensure!(s(inputs, "/error").is_empty(), "{}", s(inputs, "/error"));
        let block = crate::kube::controllers::csi::volume_mode(pv) == "Block";
        let uid = s(pod, "/metadata/uid");
        let pv_name = s(pv, "/metadata/name");
        let pv_uid = s(pv, "/metadata/uid");
        let driver_name = s(pv, "/spec/csi/driver");
        let id = s(pv, "/spec/csi/volumeHandle").to_owned();
        ensure!(
            [uid, pv_name, pv_uid, driver_name]
                .iter()
                .all(|part| safe_component(part))
                && !id.is_empty(),
            "invalid CSI mount identity"
        );
        let driver = self
            .drivers
            .read()
            .await
            .get(driver_name)
            .cloned()
            .context("CSI driver is not registered on this node")?;
        let label = if block { selinux::Label::default() } else { selinux::Label::new(inputs, pod, true) };
        let mut capability = driver.volume_capability(pv, inputs["readWriteOncePod"] == true);
        if let Some(wire::AccessType::Mount(mount)) = &mut capability.access_type {
            mount.volume_mount_group = driver.mount_group(pod)?;
            label.apply(&mut mount.flags)?;
        }
        let _operation = self.operations.clone().lock_owned().await;

        let [standard, alternate, legacy_alternate] =
            self.persistent_targets(uid, pv_name, Some(pv_uid), driver_name, &id, block);
        let mut journal = self.load()?;
        let staging = self.staging_path(driver_name, &id, block);
        let mut intent = Mount {
            pod: uid.into(),
            driver: driver_name.into(),
            id,
            staging: if driver.stage {
                path_str(&staging)?.into()
            } else {
                String::new()
            },
            target: String::new(),
            unpublished: false,
            block_pv: block.then(|| pv_name.to_owned()),
            pv_uid: Some(pv_uid.to_owned()),
            deferred_pv: None,
            mount_label: label.mount.clone(),
            mount_capable: !block && inputs["seLinuxMount"] == true,
            warning_label: label.warning.clone(),
            inline: false,
        };
        let admitted = !block && self.check_context(&journal, &intent, pv)?;
        // A live publication proves the shared stage succeeded. A journal
        // intent alone cannot establish that after an interrupted RPC.
        let mut reuse_stage = label.mount.is_some() && journal.iter().any(|m| {
            !m.unpublished && !m.inline && m.pv_uid == intent.pv_uid
                && m.driver == intent.driver && m.id == intent.id && m.staging == intent.staging
                && self.published.lock().unwrap().contains_key(Path::new(&m.target))
        });
        // A UID-bearing record takes precedence over any ambiguous legacy entry.
        // Keep a recorded alternate even after the standard path becomes free.
        let recorded = [&alternate, &legacy_alternate, &standard]
            .into_iter()
            .find(|path| {
                journal.iter().any(|mount| {
                    Path::new(&mount.target) == *path
                        && mount.pv_uid == intent.pv_uid
                        && mount.driver == intent.driver
                        && mount.id == intent.id
                })
            });
        ensure!(refresh.is_none() || (!block && recorded.is_some()), "CSI refresh requires an existing filesystem");
        let target = if let Some(path) = recorded {
            path.clone()
        } else if let Some(legacy) = journal
            .iter_mut()
            .filter(|mount| {
                let path = Path::new(&mount.target);
                (path == legacy_alternate || path == standard)
                    && !mount.unpublished
                    && mount.pv_uid.is_none()
                    && mount.same_publication(&intent)
            })
            // The old publisher preferred its recorded alternate too.
            .min_by_key(|mount| Path::new(&mount.target) == standard)
        {
            // The legacy tuple identifies the publication, but cannot prove
            // which PV incarnation created it. Preserve the path for live users.
            legacy.pv_uid.clone_from(&intent.pv_uid);
            PathBuf::from(&legacy.target)
        } else if journal.iter().any(|mount| Path::new(&mount.target) == standard) {
            alternate
        } else {
            standard
        };
        intent.target = path_str(&target)?.into();
        let fresh = if let Some(path) = refresh {
            intent.check_republish(&journal, path)?;
            false
        } else {
            if !block {
                checked_dir(&self.kubelet, &target)?;
            }
            if driver.stage {
                checked_dir(&self.kubelet, &staging)?;
            }
            let fresh = self.record_mount(journal, &intent)?;
            reuse_stage |= self.stage_waiters.lock().unwrap().remove(&intent.target);
            fresh
        };

        if admitted {
            self.admitted(pv);
        }
        if block {
            self.check_block_target(&target)?;
        }
        let mut context = string_map(pv.pointer("/spec/csi/volumeAttributes"));
        context.remove(SERVICE_ACCOUNT_TOKENS);
        let publish_context = string_map(inputs.pointer("/publishContext"));
        if driver.stage && refresh.is_none() && !reuse_stage {
            let staged = rpc::<wire::Empty>(
                &driver.client,
                "/csi.v1.Node/NodeStageVolume",
                wire::Stage {
                    id: intent.id.clone(),
                    publish_context: publish_context.clone(),
                    staging: intent.staging.clone(),
                    capability: Some(capability.clone()),
                    secrets: string_map(inputs.pointer("/stageSecrets")),
                    context: context.clone(),
                },
            )
            .await;
            if let Err(error) = staged {
                // A failed retry says nothing about a previous attempt. Keep
                // its journal entry for recovery, including after a restart.
                if fresh && stage_failed_definitively(&error) {
                    self.discard_rejected_stage(&intent)?;
                }
                return Err(error);
            }
        }
        add_pod_context(&mut context, pod, inputs, "false");
        publish_mount(
            &driver,
            inputs,
            wire::Publish {
                id: intent.id.clone(),
                publish_context,
                staging: intent.staging,
                target: intent.target,
                capability: Some(capability),
                read_only: readonly,
                secrets: string_map(inputs.pointer("/publishSecrets")),
                context,
            },
        )
        .await?;
        if block {
            super::runtime::block_device_metadata(&target)?;
            block::pin(&target).await?;
        } else if refresh.is_some() {
            #[cfg(target_os = "linux")]
            subpath::finish_publish(&target, None, label, _operation).await?;
        } else {
            // Verify the opened root in the calling thread's mount namespace.
            #[cfg(target_os = "linux")]
            subpath::finish_publish(&target, driver.filesystem_group(pod, inputs, readonly)?, label, _operation).await?;
        }
        self.record_publication(&target, driver_name, (!block).then_some(intent.id));
        Ok(target)
    }

    /// Under the operations lock, persist the intent before calling the
    /// driver. Return true only if there was no previous cleanup obligation.
    fn record_mount(&self, mut journal: Vec<Mount>, intent: &Mount) -> Result<bool> {
        let fresh = if let Some(old) = journal.iter_mut().find(|m| m.target == intent.target) {
            ensure!(
                old.same_publication(intent) && old.pv_uid == intent.pv_uid,
                "CSI mount path belongs to a different volume"
            );
            ensure!(old.deferred_pv.is_none(), "CSI publication is awaiting stage cleanup");
            old.unpublished = false;
            false
        } else {
            journal.push(intent.clone());
            true
        };
        self.save(&journal)?;
        Ok(fresh)
    }

    /// The driver rejected the first stage before publish. Retain the
    /// intent if a mount is visible despite the error or cannot be checked.
    fn discard_rejected_stage(&self, intent: &Mount) -> Result<()> {
        let mut journal = self.load()?;
        journal.retain(|m| m.target != intent.target);
        let shared = journal.iter().any(|m| m.staging == intent.staging);
        let target = Path::new(&intent.target);
        let staging = Path::new(&intent.staging);
        if ensure_unmounted_tree(target).is_err()
            || (!shared && ensure_unmounted_tree(staging).is_err())
        {
            return Ok(());
        }
        self.save(&journal)?;
        if intent.block_pv.is_none() {
            let _ = std::fs::remove_dir(target);
        }
        if !shared {
            let _ = std::fs::remove_dir(staging);
        }
        Ok(())
    }

    fn persistent_targets(
        &self, uid: &str, pv: &str, pv_uid: Option<&str>, driver: &str, id: &str, block: bool,
    ) -> [PathBuf; 3] {
        let alternate = |pv_uid: Option<&str>| {
            let mut identity = Sha256::new();
            // Distinguish the UID-aware digest from the legacy digest.
            if let Some(pv_uid) = pv_uid {
                identity.update([0]);
                identity.update(pv_uid);
                identity.update([0]);
            }
            // PV and driver names cannot contain the separators.
            identity.update(pv);
            identity.update([0]);
            identity.update(driver);
            identity.update([0]);
            identity.update(id);
            format!("pv~{}", hex::encode(identity.finalize()))
        };
        let (root, leaf) = if block {
            (self.kubelet.join("plugins/kubernetes.io/csi/volumeDevices/publish"), uid)
        } else {
            (self.kubelet.join("pods").join(uid).join("volumes/kubernetes.io~csi"), "mount")
        };
        let legacy = alternate(None);
        let current = pv_uid.map(|uid| alternate(Some(uid)));
        [
            root.join(pv).join(leaf),
            root.join(current.as_deref().unwrap_or(&legacy)).join(leaf),
            root.join(legacy).join(leaf),
        ]
    }

    fn staging_path(&self, driver: &str, id: &str, block: bool) -> PathBuf {
        let root = self.kubelet.join("plugins/kubernetes.io/csi");
        let handle = hex::encode(Sha256::digest(id.as_bytes()));
        if block {
            root.join("volumeDevices/staging").join(driver).join(handle)
        } else {
            root.join(driver).join(handle).join("globalmount")
        }
    }

    fn check_block_target(&self, target: &Path) -> Result<()> {
        checked_dir(
            &self.kubelet,
            target.parent().context("missing CSI publish directory")?,
        )?;
        match std::fs::symlink_metadata(target) {
            Ok(meta) => ensure!(
                meta.is_file() || meta.file_type().is_block_device(),
                "CSI block publish path must be a file or block device"
            ),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
            Err(err) => return Err(err.into()),
        }
        Ok(())
    }

    #[cfg(test)]
    async fn cleanup_pod(&self, uid: &str) -> Result<()> {
        self.cleanup_with_link(uid, None, false).await
    }

    pub(super) async fn cleanup_with_link(
        &self, uid: &str, link: Option<&super::Link>, can_defer: bool,
    ) -> Result<()> {
        let _operation = self.operations.lock().await;
        self.unpublish(uid, link, can_defer).await
    }

    pub async fn prepare_subpath(
        &self,
        uid: &str,
        source: (&Path, bool),
        volume: &str,
        container: &str,
        index: usize,
        relative: &Path,
    ) -> Result<PathBuf> {
        let (published, read_only) = source;
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (
                uid, published, volume, container, index, relative, read_only,
            );
            bail!("CSI subPath requires Linux");
        }
        #[cfg(target_os = "linux")]
        {
            ensure!(
                [uid, volume, container].into_iter().all(safe_component),
                "invalid CSI subPath mount identity"
            );
            let _operation = self.operations.lock().await;
            ensure!(
                self.load()?.iter().any(|mount| {
                    mount.pod == uid && Path::new(&mount.target) == published && !mount.unpublished
                }),
                "CSI subPath requires a published volume"
            );
            let parent = self.subpath_dir(uid).join(volume).join(container);
            checked_dir(&self.kubelet, &parent)?;
            let target = parent.join(index.to_string());
            subpath::prepare(published, relative, &target, read_only)?;
            Ok(target)
        }
    }

    #[cfg(target_os = "linux")]
    fn subpath_dir(&self, uid: &str) -> PathBuf {
        self.kubelet.join("pods").join(uid).join("volume-subpaths")
    }

    async fn stage_request(link: &super::Link, mount: &Mount, action: stage::Action) -> Result<Option<Value>> {
        let query = serde_json::to_string(&stage::Request {
            pod_uid: mount.pod.clone(),
            pv_uid: mount.pv_uid.clone().context("CSI stage is missing its PV UID")?,
            driver: mount.driver.clone(),
            handle: mount.id.clone(),
            action,
        })?;
        tokio::time::timeout(Duration::from_secs(5), link.get(stage::RESOURCE, "", &query)).await?
    }

    // Only transfer the last remaining obligation, after unpublish of
    // every volume and a failed NodeUnstageVolume. Keep retrying locally.
    async fn defer_unstage(&self, journal: &mut [Mount], uid: &str, link: &super::Link) -> Result<()> {
        let mut remaining = journal.iter().enumerate().filter(|(_, m)| m.pod == uid);
        let Some((i, mount)) = remaining.next() else { return Ok(()) };
        if remaining.next().is_some() || !mount.unpublished || mount.inline
            || mount.staging.is_empty() || mount.pv_uid.is_none()
        {
            return Ok(());
        }
        if mount.deferred_pv.is_none() {
            let Some(Value::String(name)) = Self::stage_request(link, mount, stage::Action::Probe).await?
            else { return Ok(()) };
            journal[i].deferred_pv = Some(name);
            self.save(journal)?;
        }
        if let Some(name) = &journal[i].deferred_pv {
            Self::stage_request(link, &journal[i], stage::Action::Hold(name.clone())).await?;
        }
        Ok(())
    }

    async fn unpublish(&self, uid: &str, link: Option<&super::Link>, can_defer: bool) -> Result<()> {
        let mut journal = self.load()?;
        let targets: Vec<_> = journal
            .iter()
            .filter(|m| m.pod == uid)
            .map(|m| m.target.clone())
            .collect();
        ensure!(safe_component(uid), "invalid CSI pod UID in journal");
        #[cfg(target_os = "linux")]
        if !targets.is_empty() {
            // The publish intent is durable before a subpath can be bound.
            // Sweep the pod's bind targets even after an interrupted start.
            subpath::cleanup(&self.subpath_dir(uid))?;
        }
        let mut unstage_error = None;
        for target in targets {
            let index = journal
                .iter()
                .position(|m| m.target == target)
                .context("CSI journal changed during cleanup")?;
            let mount = journal[index].clone();
            self.stage_waiters.lock().unwrap().remove(&mount.target);
            let block = if let Some(pv) = &mount.block_pv {
                ensure!(
                    [uid, pv, &mount.driver].into_iter().all(safe_component),
                    "invalid CSI block identity in journal"
                );
                let targets = self.persistent_targets(
                    uid, pv, mount.pv_uid.as_deref(), &mount.driver, &mount.id, true,
                );
                let staging = self.staging_path(&mount.driver, &mount.id, true);
                ensure!(
                    targets.iter().any(|target| target == Path::new(&mount.target))
                        && (mount.staging.is_empty()
                            || staging == Path::new(&mount.staging)),
                    "unexpected CSI block path in journal"
                );
                true
            } else {
                ensure!(
                    safe_component(uid)
                        && Path::new(&mount.target)
                            .starts_with(self.kubelet.join("pods").join(uid)),
                    "unexpected CSI publish path in journal"
                );
                false
            };
            let shared = journal.iter().enumerate().any(|(i, other)| i != index && other.staging == mount.staging);
            let pending_rpc = !mount.unpublished || (!mount.staging.is_empty() && !shared);
            let driver = if pending_rpc {
                Some(self.drivers.read().await.get(&mount.driver).cloned()
                    .context("CSI driver is not registered for cleanup")?)
            } else {
                None
            };
            if !mount.unpublished {
                if block {
                    self.check_block_target(Path::new(&mount.target))?;
                    block::unpin(Path::new(&mount.target)).await?;
                }
                let driver = driver.as_ref().context("CSI driver is not registered for cleanup")?;
                let result = rpc::<wire::Empty>(
                    &driver.client,
                    "/csi.v1.Node/NodeUnpublishVolume",
                    wire::Unmount {
                        id: mount.id.clone(),
                        path: mount.target.clone(),
                    },
                )
                .await;
                if let Err(error) = result
                    && !(mount.inline
                        && error
                            .downcast_ref::<GrpcStatus>()
                            .is_some_and(|s| s.code == 5))
                {
                    return Err(error);
                }
                ensure_unmounted_tree(Path::new(&mount.target))?;
                if block {
                    remove_block_path(Path::new(&mount.target), std::fs::remove_file)?;
                }
                self.published.lock().unwrap().remove(Path::new(&mount.target));
                journal[index].unpublished = true;
                self.save(&journal)?;
                self.clear_expansion_block(&mount, &journal);
                if !block && !mount.inline {
                    let _ = std::fs::remove_dir(&mount.target);
                }
            } else {
                ensure_unmounted_tree(Path::new(&mount.target))?;
            }
            if mount.inline {
                inline::remove_target(Path::new(&mount.target))?;
            }
            if !mount.staging.is_empty() && !shared {
                let driver = driver.as_ref().context("CSI driver is not registered for cleanup")?;
                if block {
                    checked_dir(&self.kubelet, Path::new(&mount.staging))?;
                } else {
                    ensure!(
                        Path::new(&mount.staging).starts_with(
                            self.kubelet
                                .join("plugins/kubernetes.io/csi")
                                .join(&mount.driver)
                        ),
                        "unexpected CSI stage path in journal"
                    );
                }
                if let Err(error) = rpc::<wire::Empty>(
                    &driver.client,
                    "/csi.v1.Node/NodeUnstageVolume",
                    wire::Unmount {
                        id: mount.id.clone(),
                        path: mount.staging.clone(),
                    },
                )
                .await
                {
                    // Unpublish is durable. Retain this stage for retry while
                    // allowing the Pod's other volumes to finish cleanup.
                    unstage_error.get_or_insert(error);
                    continue;
                }
                ensure_unmounted_tree(Path::new(&mount.staging))?;
                if block {
                    remove_block_path(Path::new(&mount.staging), std::fs::remove_dir)?;
                } else {
                    let _ = std::fs::remove_dir(&mount.staging);
                }
            }
            if let Some(name) = &mount.deferred_pv {
                // A new journaled consumer of this PV owns the shared stage.
                // Never transfer that responsibility to a different PV.
                ensure!(!shared || journal.iter().enumerate().any(|(i, other)| {
                    i != index && other.staging == mount.staging && other.pv_uid == mount.pv_uid
                }), "CSI stage is shared with another PV");
                let link = link.context("CSI stage release needs the API server")?;
                let ack = Self::stage_request(link, &mount, stage::Action::Release(name.clone())).await?;
                ensure!(ack == Some(Value::Bool(true)), "CSI stage release was not acknowledged");
            }
            journal.remove(index);
            self.save(&journal)?;
        }
        match unstage_error {
            Some(error) => {
                if can_defer && let Some(link) = link
                    && let Err(report) = self.defer_unstage(&mut journal, uid, link).await
                {
                    eprintln!("node-agent: CSI stage handoff {uid}: {report:#}");
                }
                Err(error)
            }
            None => Ok(()),
        }
    }

    pub async fn orphans(&self, known: &HashSet<String>, active: impl Fn(&str) -> bool + Send, link: Option<&super::Link>) {
        let Ok(journal) = self.load() else { return };
        let orphans: HashSet<_> = journal
            .into_iter()
            .map(|m| m.pod)
            .filter(|uid| !known.contains(uid))
            .collect();
        for uid in orphans {
            let _operation = self.operations.lock().await;
            // A worker can publish between the runtime relist and the
            // journal scan. Recheck its ownership while publish is locked.
            if active(&uid) {
                continue;
            }
            if let Err(error) = self.unpublish(&uid, link, false).await {
                eprintln!("node-agent: CSI orphan cleanup {uid}: {error:#}");
            }
        }
    }

    pub fn has_mounts(&self, uid: &str) -> bool {
        self.load()
            .map_or(true, |journal| journal.iter().any(|m| m.pod == uid))
    }

    /// Pods that still have a mount journal entry. `None` means the journal
    /// could not be read and cleanup must not guess that it is empty.
    pub(super) fn journal_pods(&self) -> Option<HashSet<String>> {
        self.load()
            .ok()
            .map(|journal| journal.into_iter().map(|mount| mount.pod).collect())
    }

    fn load(&self) -> Result<Vec<Mount>> {
        match std::fs::read(&self.journal) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).context("invalid CSI mount journal")?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.into()),
        }
    }

    fn save(&self, journal: &[Mount]) -> Result<()> {
        use std::io::Write;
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
        std::fs::File::open(
            self.journal
                .parent()
                .context("CSI journal has no parent directory")?,
        )?
        .sync_all()?;
        Ok(())
    }
}

impl Driver {
    #[cfg(any(target_os = "linux", test))]
    fn filesystem_group(&self, pod: &Value, inputs: &Value, readonly: bool) -> Result<Option<super::runtime::FilesystemGroup>> {
        if self.volume_mount_group || inputs["applyFSGroup"] != true {
            return Ok(None);
        }
        super::volumes::filesystem_group(pod, readonly).map_err(anyhow::Error::msg)
    }

    // Only drivers advertising VOLUME_MOUNT_GROUP own fsGroup delegation.
    // An empty string omits the field on the wire. GID zero is explicit.
    fn mount_group(&self, pod: &Value) -> Result<String> {
        let group = &pod["spec"]["securityContext"]["fsGroup"];
        if !self.volume_mount_group || group.is_null() {
            return Ok(String::new());
        }
        let gid = group.as_u64().filter(|&gid| gid < u64::from(u32::MAX))
            .context("invalid CSI volume fsGroup")?;
        Ok(gid.to_string())
    }

    fn volume_capability(&self, pv: &Value, exclusive: bool) -> wire::VolumeCapability {
        let modes = pv.pointer("/spec/accessModes").and_then(Value::as_array);
        let mode = if exclusive {
            if self.single_node_modes { 6 } else { 1 }
        } else if modes.is_some_and(|m| m.iter().any(|v| v == "ReadWriteMany")) {
            5
        } else if modes.is_some_and(|m| m.iter().any(|v| v == "ReadOnlyMany")) {
            3
        } else {
            1
        };
        let access_type = if crate::kube::controllers::csi::volume_mode(pv) == "Block" {
            wire::AccessType::Block(wire::Empty {})
        } else {
            wire::AccessType::Mount(wire::Mount {
                fs_type: s(pv, "/spec/csi/fsType").into(),
                flags: strings(pv.pointer("/spec/mountOptions")),
                volume_mount_group: String::new(),
            })
        };
        wire::VolumeCapability {
            access_type: Some(access_type),
            access: Some(wire::Capability { kind: mode }),
        }
    }
}

fn stage_failed_definitively(error: &anyhow::Error) -> bool {
    // CSI may still be staging after cancellation, timeout, resource
    // exhaustion, abort or unavailability. Treat transport errors and
    // unrecognized status codes as uncertain too.
    error.downcast_ref::<GrpcStatus>().is_some_and(|status| {
        (1..=16).contains(&status.code) && !matches!(status.code, 1 | 4 | 8 | 10 | 14)
    })
}

async fn rpc<T: prost::Message + Default>(
    client: &GrpcClient,
    method: &str,
    request: impl prost::Message,
) -> Result<T> {
    let data = client
        .unary(method, request.encode_to_vec(), TIMEOUT)
        .await
        .map_err(|error| {
            // Driver errors can contain mount options or credentials.
            if let Some(status) = error.downcast_ref::<GrpcStatus>() {
                let status = GrpcStatus {
                    code: status.code,
                    message: String::new(),
                };
                let description =
                    format!("{method}: CSI driver returned gRPC status {}", status.code);
                anyhow::Error::new(status).context(description)
            } else {
                anyhow::anyhow!("{method}: CSI driver did not answer")
            }
        })?;
    Ok(T::decode(data)?)
}

async fn publish_mount(driver: &Driver, inputs: &Value, mut request: wire::Publish) -> Result<()> {
    // Only the server can supply this reserved key. Never let attributes
    // or a referenced Secret put it in the other field.
    request.context.remove(SERVICE_ACCOUNT_TOKENS);
    request.secrets.remove(SERVICE_ACCOUNT_TOKENS);
    if let Some(tokens) = inputs.get("serviceAccountTokens").and_then(Value::as_str) {
        let dest = match inputs["tokensInSecrets"].as_bool() {
            Some(true) => &mut request.secrets,
            Some(false) => &mut request.context,
            None => bail!("missing CSI token delivery policy"),
        };
        dest.insert(SERVICE_ACCOUNT_TOKENS.into(), tokens.into());
    }
    rpc::<wire::Empty>(&driver.client, "/csi.v1.Node/NodePublishVolume", request).await?;
    Ok(())
}

fn add_pod_context(
    context: &mut BTreeMap<String, String>,
    pod: &Value,
    inputs: &Value,
    ephemeral: &str,
) {
    if inputs["podInfoOnMount"] == true {
        for (key, value) in [
            ("csi.storage.k8s.io/pod.name", s(pod, "/metadata/name")),
            (
                "csi.storage.k8s.io/pod.namespace",
                s(pod, "/metadata/namespace"),
            ),
            ("csi.storage.k8s.io/pod.uid", s(pod, "/metadata/uid")),
            (
                "csi.storage.k8s.io/serviceAccount.name",
                s(pod, "/spec/serviceAccountName"),
            ),
            ("csi.storage.k8s.io/ephemeral", ephemeral),
        ] {
            context.insert(key.into(), value.into());
        }
    }
}

fn safe_component(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value.len() <= 253
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub(super) fn checked_dir(root: &Path, path: &Path) -> Result<()> {
    let rel = path
        .strip_prefix(root)
        .context("CSI path is outside the kubelet root")?;
    std::fs::create_dir_all(root)?;
    ensure!(
        std::fs::symlink_metadata(root)?.is_dir(),
        "CSI kubelet root is not a directory"
    );
    let mut current = root.to_path_buf();
    for component in rel.components() {
        let Component::Normal(component) = component else {
            bail!("invalid CSI path component")
        };
        current.push(component);
        match std::fs::create_dir(&current) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => ensure!(
                std::fs::symlink_metadata(&current)?.is_dir(),
                "CSI path traverses a symlink or non-directory"
            ),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn path_str(path: &Path) -> Result<&str> {
    path.to_str().context("CSI paths must be UTF-8")
}

fn remove_block_path<'a>(
    path: &'a Path,
    remove: impl FnOnce(&'a Path) -> std::io::Result<()>,
) -> Result<()> {
    match remove(path) {
        Ok(()) => (),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
        Err(err) => return Err(err).with_context(|| format!("remove CSI path {}", path.display())),
    }
    if let Some(parent) = path.parent() {
        // Peer publications can still use this directory.
        let _ = std::fs::remove_dir(parent);
    }
    Ok(())
}

fn s<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn strings(array: Option<&Value>) -> Vec<String> {
    array
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn string_map(object: Option<&Value>) -> BTreeMap<String, String> {
    object
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn ambiguous_driver_registrations_are_excluded() {
        let driver = |name: &str| Driver {
            client: GrpcClient::unix(PathBuf::from("/unused")),
            report: DriverReport {
                name: name.into(),
                node_id: "node".into(),
                max_volumes: 0,
                topology: BTreeMap::new(),
            },
            stage: false,
            stats: false,
            expand: false,
            single_node_modes: false,
            volume_mount_group: false,
        };
        let drivers = unique_drivers(["a","b","a","a"].map(|name| Arc::new(driver(name))).into());
        assert_eq!(drivers.len(), 1);
        assert!(drivers.contains_key("b"));
    }

    #[test]
    fn journal_pods_keeps_pending_mounts_until_the_file_parses() {
        let dir = tempfile::tempdir().unwrap();
        let volumes = NodeVolumes::new(dir.path());
        assert_eq!(volumes.journal_pods(), Some(HashSet::new()));
        volumes
            .save(&[Mount {
                pod: "pod-1".into(),
                driver: "example.csi".into(),
                id: "vol-1".into(),
                staging: String::new(),
                target: "/var/lib/kubelet/pods/pod-1/volumes/kubernetes.io~csi/data/mount".into(),
                unpublished: false,
                block_pv: None,
                pv_uid: None,
                deferred_pv: None,
                mount_label: None,
                mount_capable: false,
                warning_label: None,
                inline: false,
            }])
            .unwrap();
        assert_eq!(
            volumes.journal_pods().unwrap(),
            HashSet::from(["pod-1".into()])
        );
        std::fs::write(dir.path().join("csi-mounts.json"), b"{").unwrap();
        assert!(volumes.journal_pods().is_none());
        assert!(dir.path().join("csi-mounts.json").is_file());
    }
}
