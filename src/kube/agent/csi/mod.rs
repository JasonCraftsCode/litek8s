//! Register CSI drivers and journal publications before driver calls,
//! so cleanup can repeat idempotent operations after a restart.

mod block;
pub(super) mod expansion;
mod inline;
pub(super) mod server;
#[cfg(target_os = "linux")]
mod subpath;
#[cfg(test)]
mod block_tests;
mod wire;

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

use crate::kube::grpc::{GrpcClient, GrpcStatus};

use super::protocol::Message;
use super::{Agent, PodRuntime};

pub(crate) const FEATURE: &str = "csi-node-v1";
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_DRIVERS: usize = 32;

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
    expand: bool,
    single_node_modes: bool,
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
    #[serde(default)]
    inline: bool,
}

impl Mount {
    fn same_publication(&self, other: &Self) -> bool {
        self.pod == other.pod
            && self.driver == other.driver
            && self.id == other.id
            && self.staging == other.staging
            && self.inline == other.inline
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
    drivers: tokio::sync::RwLock<BTreeMap<String, Arc<Driver>>>,
    operations: tokio::sync::Mutex<()>,
    /// Mounts whose last NodeExpandVolume returned FailedPrecondition.
    expansion_blocked: Mutex<BTreeMap<String, HashSet<String>>>,
    enabled_by_server: AtomicBool,
}

/// Registrations finish in arbitrary order. Never choose a storage driver
/// by response timing when two registrars advertise the same name.
fn unique_drivers(drivers: Vec<Driver>) -> BTreeMap<String, Arc<Driver>> {
    let mut registered = BTreeMap::new();
    let mut duplicates = HashSet::new();
    for driver in drivers {
        let name = driver.report.name.clone();
        if registered.insert(name.clone(), Arc::new(driver)).is_some() {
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
            journal: agent_dir.join("csi-mounts.json"),
            drivers: Default::default(),
            operations: Default::default(),
            expansion_blocked: Default::default(),
            enabled_by_server: Default::default(),
        }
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

    async fn discover(&self) -> Result<Vec<DriverReport>> {
        use futures_util::StreamExt;

        let registry = self.kubelet.join("plugins_registry");
        checked_dir(&self.kubelet, &registry)?;
        checked_dir(&self.kubelet, &self.kubelet.join("plugins"))?;
        let sockets: Vec<_> = std::fs::read_dir(&registry)?
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_socket()))
            .take(MAX_DRIVERS)
            .map(|entry| entry.path())
            .collect();
        let drivers = futures_util::stream::iter(sockets)
            .map(|path| async move {
                tokio::time::timeout(TIMEOUT, self.register(path))
                    .await
                    .ok()
                    .and_then(Result::ok)
            })
            .buffer_unordered(8)
            .filter_map(|driver| async { driver })
            .collect::<Vec<_>>()
            .await;
        let drivers = unique_drivers(drivers);
        let reports = drivers.values().map(|d| d.report.clone()).collect();
        *self.drivers.write().await = drivers;
        Ok(reports)
    }

    async fn register(&self, socket: PathBuf) -> Result<Driver> {
        let registrar = GrpcClient::unix(socket);
        let info: wire::PluginInfo = rpc(
            &registrar,
            "/pluginregistration.Registration/GetInfo",
            wire::Empty {},
        )
        .await?;
        ensure!(info.kind == "CSIPlugin", "registrar does not provide CSI");
        let driver = self.connect_driver(&info).await;
        let status = wire::Registration {
            registered: driver.is_ok(),
            error: driver
                .as_ref()
                .err()
                .map(ToString::to_string)
                .unwrap_or_default(),
        };
        let _: wire::Empty = rpc(
            &registrar,
            "/pluginregistration.Registration/NotifyRegistrationStatus",
            status,
        )
        .await?;
        driver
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
            expand: supports(3),
            single_node_modes: supports(5),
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
        let _operation = self.operations.lock().await;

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
            inline: false,
        };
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
        if !block {
            checked_dir(&self.kubelet, &target)?;
        }
        if driver.stage {
            checked_dir(&self.kubelet, &staging)?;
        }
        self.record_mount(journal, &intent)?;

        if block {
            self.check_block_target(&target)?;
        }
        let capability = driver.volume_capability(pv, inputs["readWriteOncePod"] == true);
        let mut context = string_map(pv.pointer("/spec/csi/volumeAttributes"));
        let publish_context = string_map(inputs.pointer("/publishContext"));
        if driver.stage {
            let _: wire::Empty = rpc(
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
            .await?;
        }
        add_pod_context(&mut context, pod, inputs, "false");
        publish_mount(
            &driver,
            wire::Publish {
                id: intent.id,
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
        } else {
            // Verify the opened root in the calling thread's mount namespace.
            #[cfg(target_os = "linux")]
            subpath::ensure_published(&target)?;
        }
        Ok(target)
    }

    /// Called under the operations lock, before making requests to the driver.
    fn record_mount(&self, mut journal: Vec<Mount>, intent: &Mount) -> Result<()> {
        if let Some(old) = journal.iter_mut().find(|m| m.target == intent.target) {
            ensure!(
                old.same_publication(intent) && old.pv_uid == intent.pv_uid,
                "CSI mount path belongs to a different volume"
            );
            old.unpublished = false;
        } else {
            journal.push(intent.clone());
        }
        self.save(&journal)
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

    pub async fn cleanup_pod(&self, uid: &str) -> Result<()> {
        let _operation = self.operations.lock().await;
        self.unpublish(uid).await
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

    async fn unpublish(&self, uid: &str) -> Result<()> {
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
        for target in targets {
            let index = journal
                .iter()
                .position(|m| m.target == target)
                .context("CSI journal changed during cleanup")?;
            let mount = journal[index].clone();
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
                let _: wire::Empty = rpc(
                    &driver.client,
                    "/csi.v1.Node/NodeUnstageVolume",
                    wire::Unmount {
                        id: mount.id,
                        path: mount.staging.clone(),
                    },
                )
                .await?;
                ensure_unmounted_tree(Path::new(&mount.staging))?;
                if block {
                    remove_block_path(Path::new(&mount.staging), std::fs::remove_dir)?;
                } else {
                    let _ = std::fs::remove_dir(&mount.staging);
                }
            }
            journal.remove(index);
            self.save(&journal)?;
        }
        Ok(())
    }

    pub async fn orphans(&self, known: &HashSet<String>, active: impl Fn(&str) -> bool + Send) {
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
            if let Err(error) = self.unpublish(&uid).await {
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
            })
        };
        wire::VolumeCapability {
            access_type: Some(access_type),
            access: Some(wire::Capability { kind: mode }),
        }
    }
}

pub(super) async fn run<R: PodRuntime>(agent: Arc<Agent<R>>) {
    let Some(csi) = &agent.csi else { return };
    let mut last = None;
    let mut interval = tokio::time::interval(Duration::from_secs(5));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        if !csi.enabled_by_server.load(Ordering::Acquire) {
            continue;
        }
        let Some(link) = agent.link() else { continue };
        let reports = match csi.discover().await {
            Ok(reports) => reports,
            Err(error) => {
                eprintln!("node-agent: CSI driver discovery: {error:#}");
                continue;
            }
        };
        if last
            .as_ref()
            .is_none_or(|(previous, old, sent): &(_, _, tokio::time::Instant)| {
                !Arc::ptr_eq(previous, &link)
                    || old != &reports
                    || sent.elapsed() >= Duration::from_secs(30)
            })
            && link
                .send(Message::CsiNode {
                    drivers: reports.clone(),
                })
                .await
        {
            last = Some((link, reports, tokio::time::Instant::now()));
        }
    }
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

async fn publish_mount(driver: &Driver, request: wire::Publish) -> Result<()> {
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

fn checked_dir(root: &Path, path: &Path) -> Result<()> {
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
            expand: false,
            single_node_modes: false,
        };
        let drivers = unique_drivers(vec![driver("a"), driver("b"), driver("a"), driver("a")]);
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
