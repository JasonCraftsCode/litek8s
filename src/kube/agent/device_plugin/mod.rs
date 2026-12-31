//! Kubelet v1beta1 device plugins. The watch owns inventory; the checkpoint
//! owns registered resource names and container assignments, including the
//! plugin's runtime edits.

mod registration;
pub(super) use registration::registration_owned;
pub(super) mod registration_io;
#[cfg(test)]
mod tests;

mod api {
    include!(concat!(env!("OUT_DIR"), "/v1beta1.rs"));
}

use super::cdi;
use super::runtime::{ContainerSpec, DeviceMapping, MountSource, MountSpec, Propagation};
use crate::kube::grpc::{GrpcClient, GrpcStream};
use anyhow::{Context, Result, bail, ensure};
use prost::Message;
pub(super) use registration::Registration;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub(super) const FEATURE: &str = "device-plugins";
pub(super) const SOCKET_DIR: &str = "/var/lib/kubelet/device-plugins";
const RPC_TIMEOUT: Duration = Duration::from_secs(10);
const PRE_START_TIMEOUT: Duration = Duration::from_secs(30);
const DISCONNECT_GRACE: Duration = Duration::from_secs(300);

pub(super) type Resources = BTreeMap<String, Resource>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resource {
    pub capacity: usize,
    pub allocatable: usize,
}

pub(super) fn is_extended_resource(name: &str) -> bool {
    name.contains('/') && !name.contains("kubernetes.io/") && !name.starts_with("requests.")
}

pub(super) fn valid_resource(name: &str) -> bool {
    is_extended_resource(name)
        && crate::kube::cel::lib::is_qualified_name(name).is_empty()
        && crate::kube::cel::lib::is_qualified_name(&format!("requests.{name}")).is_empty()
}

type Allocations = BTreeMap<String, BTreeMap<String, BTreeMap<String, Allocation>>>;

#[derive(Default, Serialize, Deserialize)]
struct Checkpoint {
    #[serde(default)]
    allocations: Allocations,
    /// Plugin resource names, recorded at registration even when no container
    /// has been allocated yet. After a restart they stay owned until the
    /// plugin returns, instead of being skipped.
    #[serde(default)]
    resources: BTreeSet<String>,
}

fn checkpoint(root: &Path) -> PathBuf {
    root.join("device-plugin-allocations.json")
}

fn read_checkpoint(path: &Path) -> Result<Checkpoint> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Checkpoint::default()),
        Err(err) => return Err(err).context("read device plugin allocation checkpoint"),
    };
    // An empty or truncated file is a decode error. Treating it as "no
    // owners" would let the next registration hand out a live device again.
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).context("decode device plugin allocation checkpoint")?;
    if let Some(object) = value.as_object()
        && object
            .get("allocations")
            .is_some_and(serde_json::Value::is_object)
        && object
            .get("resources")
            .is_some_and(serde_json::Value::is_array)
    {
        return serde_json::from_value(value).context("decode device plugin allocation checkpoint");
    }
    let allocations: Allocations =
        serde_json::from_value(value).context("decode device plugin allocation checkpoint")?;
    let mut resources = BTreeSet::new();
    for containers in allocations.values() {
        for kinds in containers.values() {
            resources.extend(kinds.keys().cloned());
        }
    }
    Ok(Checkpoint {
        allocations,
        resources,
    })
}

pub(super) fn verify_disabled(root: &Path) -> Result<()> {
    ensure!(
        read_checkpoint(&checkpoint(root))?.allocations.is_empty(),
        "device plugin allocations remain; drain the node before disabling device plugins"
    );
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
struct Allocation {
    ids: Vec<String>,
    edits: api::ContainerAllocateResponse,
}

struct Plugin {
    client: Arc<GrpcClient>,
    options: api::DevicePluginOptions,
    task: JoinHandle<()>,
    capacity: usize,
    healthy: BTreeSet<String>,
}

impl Drop for Plugin {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
struct State {
    plugins: BTreeMap<String, Plugin>,
    held: Allocations,
    resources: BTreeSet<String>,
}

pub(super) struct Manager {
    state: Mutex<State>,
    // Choose, allocate and checkpoint in order while allowing ListAndWatch,
    // registration and Pod teardown to access state during the RPC.
    allocate: tokio::sync::Mutex<()>,
    resources: watch::Sender<Resources>,
    checkpoint: PathBuf,
    bundled: Arc<cdi::Devices>,
}

#[derive(Clone, Copy)]
enum Preparation {
    Admission,
    Start,
    Resume,
}

impl Manager {
    fn new(root: &Path, bundled: Arc<cdi::Devices>) -> Result<Self> {
        let checkpoint = checkpoint(root);
        let restored = read_checkpoint(&checkpoint)?;
        let mut resources = restored.resources;
        for containers in restored.allocations.values() {
            for kinds in containers.values() {
                resources.extend(kinds.keys().cloned());
            }
        }
        for kind in &resources {
            ensure!(
                !bundled.provides(kind),
                "{kind} has checkpointed plugin state and is advertised by bundled CDI; drain the node before changing providers"
            );
        }
        Ok(Self {
            state: Mutex::new(State {
                held: restored.allocations,
                resources,
                ..State::default()
            }),
            allocate: Default::default(),
            resources: watch::channel(Resources::new()).0,
            checkpoint,
            bundled,
        })
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<Resources> {
        self.resources.subscribe()
    }

    fn publish(&self, state: &State) {
        let inventory: Resources = state
            .plugins
            .iter()
            .map(|(resource, plugin)| {
                (
                    resource.clone(),
                    Resource {
                        capacity: plugin.capacity,
                        allocatable: plugin.healthy.len(),
                    },
                )
            })
            .collect();
        self.resources.send_if_modified(|current| {
            if *current == inventory {
                return false;
            }
            *current = inventory;
            true
        });
    }

    async fn register(self: &Arc<Self>, dir: &Path, req: api::RegisterRequest) -> Result<()> {
        use std::os::unix::fs::FileTypeExt;

        let resource = req.resource_name;
        ensure!(
            req.version == "v1beta1",
            "unsupported device plugin version"
        );
        ensure!(
            valid_resource(&resource),
            "invalid device plugin resource name"
        );
        ensure!(
            !self.bundled.provides(&resource),
            "{resource} is already advertised by bundled CDI"
        );
        let endpoint = Path::new(&req.endpoint);
        ensure!(
            endpoint
                .file_name()
                .is_some_and(|name| name == endpoint.as_os_str())
                && req.endpoint != registration::SOCKET,
            "device plugin endpoint must be a socket basename"
        );
        let socket = dir.join(endpoint);
        ensure!(
            std::fs::symlink_metadata(&socket)?.file_type().is_socket(),
            "device plugin endpoint is not a Unix socket"
        );
        let metadata = std::fs::symlink_metadata(&socket)?;
        let client = Arc::new(GrpcClient::unix(socket.clone()));
        // Stock kubelet applies its ten-second limit to dialing and calls
        // GetDevicePluginOptions with a background context.
        client
            .establish(RPC_TIMEOUT)
            .await
            .context("dial device plugin")?;
        let options = rpc_deadline(
            &client,
            "/v1beta1.DevicePlugin/GetDevicePluginOptions",
            api::Empty {},
            None,
        )
        .await?;

        let mut state = self.state.lock().unwrap();
        registration::remember(self.checkpoint.parent().context("device plugin checkpoint directory")?, &socket, &metadata)?;
        let capacity = state
            .plugins
            .get(&resource)
            .map_or(0, |plugin| plugin.capacity);
        let task = tokio::spawn(Self::watch(
            Arc::downgrade(self),
            resource.clone(),
            client.clone(),
        ));
        state.plugins.insert(
            resource.clone(),
            Plugin {
                client,
                options,
                task,
                capacity,
                healthy: BTreeSet::new(),
            },
        );
        let inserted = state.resources.insert(resource.clone());
        if inserted && let Err(error) = self.save(&state) {
            state.resources.remove(&resource);
            state.plugins.remove(&resource);
            return Err(error);
        }
        self.publish(&state);
        Ok(())
    }

    async fn watch(manager: Weak<Self>, resource: String, client: Arc<GrpcClient>) {
        let result: Result<()> = async {
            let mut stream = client
                .server_stream("/v1beta1.DevicePlugin/ListAndWatch", Vec::new(), None, None)
                .await?;
            loop {
                let inventory = read_inventory(&mut stream).await?;
                let Some(manager) = manager.upgrade() else {
                    return Ok(());
                };
                if !manager.set_inventory(&resource, &client, Some(inventory)) {
                    return Ok(());
                }
            }
        }
        .await;
        if let Err(error) = result {
            eprintln!("node-agent: device plugin {resource}: {error:#}");
        }
        if manager
            .upgrade()
            .is_none_or(|manager| !manager.set_inventory(&resource, &client, None))
        {
            return;
        }
        tokio::time::sleep(DISCONNECT_GRACE).await;
        if let Some(manager) = manager.upgrade() {
            let mut state = manager.state.lock().unwrap();
            if state
                .plugins
                .get(&resource)
                .is_some_and(|plugin| Arc::ptr_eq(&client, &plugin.client))
            {
                state.plugins.remove(&resource);
                manager.publish(&state);
            }
        }
    }

    fn set_inventory(
        &self,
        resource: &str,
        client: &Arc<GrpcClient>,
        inventory: Option<Inventory>,
    ) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(plugin) = state
            .plugins
            .get_mut(resource)
            .filter(|plugin| Arc::ptr_eq(client, &plugin.client))
        else {
            return false;
        };
        if let Some(inventory) = inventory {
            plugin.capacity = inventory.capacity;
            plugin.healthy = inventory.healthy;
        } else {
            plugin.healthy.clear();
        }
        self.publish(&state);
        true
    }

    pub(super) fn allocatable_devices(&self) -> BTreeMap<String, Vec<String>> {
        self.state.lock().unwrap().plugins.iter()
            .map(|(name, p)| (name.clone(), p.healthy.iter().cloned().collect())).collect()
    }

    pub(super) fn assigned_devices(&self, uid: &str, container: &str) -> BTreeMap<String, Vec<String>> {
        let state = self.state.lock().unwrap();
        state.held.get(uid).and_then(|containers| containers.get(container)).into_iter()
            .flatten().map(|(resource, allocation)| (resource.clone(), allocation.ids.clone())).collect()
    }

    pub(super) fn has_allocations(&self, uid: &str) -> bool {
        self.state.lock().unwrap().held.contains_key(uid)
    }

    pub(super) fn prune(&self, keep: impl Fn(&str) -> bool) {
        let mut state = self.state.lock().unwrap();
        let expired: Vec<_> = state
            .held
            .keys()
            .filter(|uid| !keep(uid))
            .cloned()
            .collect();
        let removed: Vec<_> = expired
            .into_iter()
            .filter_map(|uid| state.held.remove_entry(&uid))
            .collect();
        if !removed.is_empty()
            && let Err(error) = self.save(&state)
        {
            state.held.extend(removed);
            eprintln!("node-agent: device plugin allocation cleanup: {error:#}");
        }
    }

    fn save(&self, state: &State) -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt;

        let tmp = self.checkpoint.with_extension("tmp");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        serde_json::to_writer(
            &mut file,
            &Checkpoint {
                allocations: state.held.clone(),
                resources: state.resources.clone(),
            },
        )
        .context("encode device plugin allocation checkpoint")?;
        file.flush()?;
        file.sync_all()?;
        std::fs::rename(&tmp, &self.checkpoint)
            .context("publish device plugin allocation checkpoint")?;
        std::fs::File::open(
            self.checkpoint
                .parent()
                .context("device plugin checkpoint has no parent directory")?,
        )?
        .sync_all()
        .context("sync device plugin checkpoint directory")?;
        Ok(())
    }

    pub(super) async fn prepare(
        &self,
        uid: &str,
        name: &str,
        container: &serde_json::Value,
        reusable_init: &[&str],
        spec: &mut ContainerSpec,
    ) -> Result<()> {
        if !self.requests_plugin_device(container) {
            return Ok(());
        }
        let _allocation = self.allocate.lock().await;
        self.prepare_locked(uid, name, container, reusable_init, spec, Preparation::Start)
            .await
    }

    /// A Created container already has the original allocation's edits in
    /// its runtime configuration. Verify those devices without allocating
    /// replacements, and run the plugin's pre-start hook before resuming it.
    pub(super) async fn resume(
        &self,
        uid: &str,
        name: &str,
        container: &serde_json::Value,
    ) -> Result<()> {
        if !self.requests_plugin_device(container) {
            return Ok(());
        }
        let _allocation = self.allocate.lock().await;
        self.prepare_locked(
            uid, name, container, &[], &mut ContainerSpec::default(), Preparation::Resume,
        ).await
    }

    /// Allocate every init and app container before any of them starts.
    /// A plain init lends its devices forward. A restartable init inherits
    /// that loan, then keeps the device from later containers because it is
    /// still running. `PreStartContainer` stays on the container start path.
    /// Pods that do not request a plugin device never take the allocation
    /// lock, so a stalled plugin RPC cannot block them.
    pub(super) async fn admit(
        &self,
        uid: &str,
        init: &[(&str, &serde_json::Value, bool)],
        app: &[(&str, &serde_json::Value)],
    ) -> Result<()> {
        if init
            .iter()
            .all(|(_, container, _)| !self.requests_plugin_device(container))
            && app
                .iter()
                .all(|(_, container)| !self.requests_plugin_device(container))
        {
            return Ok(());
        }
        let _allocation = self.allocate.lock().await;
        let mut reusable = Vec::new();
        for &(name, container, sidecar) in init {
            let prior = reusable.clone();
            let mut spec = ContainerSpec::default();
            self.prepare_locked(uid, name, container, &prior, &mut spec, Preparation::Admission)
                .await?;
            if !sidecar {
                reusable.push(name);
            }
        }
        for &(name, container) in app {
            let mut spec = ContainerSpec::default();
            self.prepare_locked(uid, name, container, &reusable, &mut spec, Preparation::Admission)
                .await?;
        }
        Ok(())
    }

    fn requests_plugin_device(&self, container: &serde_json::Value) -> bool {
        let requests = container
            .pointer("/resources/requests")
            .and_then(serde_json::Value::as_object);
        let limits = container
            .pointer("/resources/limits")
            .and_then(serde_json::Value::as_object);
        let mut names = limits
            .into_iter()
            .chain(requests)
            .flat_map(|values| values.keys())
            .filter(|kind| is_extended_resource(kind) && !self.bundled.provides(kind));
        let state = self.state.lock().unwrap();
        names.any(|kind| {
            state.plugins.contains_key(kind)
                || state.resources.contains(kind)
                || state
                    .held
                    .values()
                    .flat_map(|containers| containers.values())
                    .any(|resources| resources.contains_key(kind))
        })
    }

    async fn prepare_locked(
        &self,
        uid: &str,
        name: &str,
        container: &serde_json::Value,
        reusable_init: &[&str],
        spec: &mut ContainerSpec,
        preparation: Preparation,
    ) -> Result<()> {
        let requests = container
            .pointer("/resources/requests")
            .and_then(serde_json::Value::as_object);
        let limits = container
            .pointer("/resources/limits")
            .and_then(serde_json::Value::as_object);
        let names = limits
            .into_iter()
            .chain(requests)
            .flat_map(|values| values.keys())
            .filter(|kind| is_extended_resource(kind) && !self.bundled.provides(kind))
            .collect::<BTreeSet<_>>();
        if names.is_empty() {
            return Ok(());
        }
        let owned = {
            let state = self.state.lock().unwrap();
            names
                .into_iter()
                .filter(|kind| {
                    state.plugins.contains_key(*kind)
                        || state.resources.contains(*kind)
                        || state
                            .held
                            .values()
                            .flat_map(|containers| containers.values())
                            .any(|resources| resources.contains_key(*kind))
                })
                .collect::<Vec<_>>()
        };
        let mut wanted = Vec::new();
        for kind in owned {
            let milli = |values: Option<&serde_json::Map<String, serde_json::Value>>| {
                values
                    .and_then(|values| values.get(kind))
                    .and_then(crate::kube::quantity::milli_of)
            };
            let limit = milli(limits)
                .with_context(|| format!("device resource {kind} requires a limit"))?;
            ensure!(
                limit >= 0
                    && limit % 1000 == 0
                    && milli(requests).is_none_or(|request| request == limit),
                "device resource {kind} needs an integer limit and a matching request"
            );
            if limit > 0 {
                wanted.push((kind, usize::try_from(limit / 1000)?));
            }
        }
        if wanted.is_empty() {
            return Ok(());
        }
        for (kind, count) in wanted {
            let edits = self
                .allocate_container(uid, name, kind, count, reusable_init, preparation)
                .await
                .with_context(|| format!("device plugin allocation for {kind}"))?;
            apply_edits(spec, edits);
        }
        Ok(())
    }

    async fn allocate_container(
        &self,
        uid: &str,
        name: &str,
        kind: &str,
        count: usize,
        reusable_init: &[&str],
        preparation: Preparation,
    ) -> Result<api::ContainerAllocateResponse> {
        let (client, options, previous, preferred, free) = {
            let state = self.state.lock().unwrap();
            let plugin = state
                .plugins
                .get(kind)
                .context("resource has no registered device plugin")?;
            let previous = state
                .held
                .get(uid)
                .and_then(|containers| containers.get(name))
                .and_then(|resources| resources.get(kind))
                .cloned();
            if let Some(assigned) = &previous {
                ensure!(
                    assigned.ids.len() == count,
                    "container device request changed after allocation"
                );
                ensure!(
                    assigned.ids.iter().all(|id| plugin.healthy.contains(id)),
                    "previously allocated devices are unavailable or unhealthy"
                );
                (
                    plugin.client.clone(),
                    plugin.options,
                    previous,
                    Vec::new(),
                    Vec::new(),
                )
            } else {
                ensure!(
                    !matches!(preparation, Preparation::Resume),
                    "created container has no checkpointed device allocation"
                );
                let mut reuse = HashSet::new();
                let mut taken = HashSet::new();
                for (pod, containers) in &state.held {
                    for (container, resources) in containers {
                        if let Some(assignment) = resources.get(kind) {
                            let set = if pod == uid && reusable_init.contains(&container.as_str()) {
                                &mut reuse
                            } else {
                                &mut taken
                            };
                            set.extend(assignment.ids.iter());
                        }
                    }
                }
                let (preferred, free): (Vec<String>, Vec<String>) = plugin
                    .healthy
                    .iter()
                    .filter(|id| !taken.contains(id))
                    .cloned()
                    .partition(|id| reuse.contains(id));
                ensure!(
                    preferred.len() + free.len() >= count,
                    "insufficient healthy devices ({count} requested)"
                );
                (
                    plugin.client.clone(),
                    plugin.options,
                    previous,
                    preferred,
                    free,
                )
            }
        };

        let assignment = if let Some(assignment) = previous {
            assignment
        } else {
            let ids = choose_devices(
                &client,
                options.get_preferred_allocation_available,
                count,
                preferred,
                free,
            )
            .await?;
            // Check before Allocate as inventory can change during the preference RPC.
            verify_devices(&self.state.lock().unwrap(), kind, &client, &ids)?;
            let response: api::AllocateResponse = rpc_deadline(
                &client,
                "/v1beta1.DevicePlugin/Allocate",
                api::AllocateRequest {
                    container_requests: vec![api::ContainerAllocateRequest {
                        devices_ids: ids.clone(),
                    }],
                },
                None,
            )
            .await?;
            let [edits] = response
                .container_responses
                .try_into()
                .map_err(|_| anyhow::anyhow!("expected one container allocation response"))?;
            validate_edits(&edits)?;
            let assignment = Allocation { ids, edits };
            let mut state = self.state.lock().unwrap();
            verify_devices(&state, kind, &client, &assignment.ids)?;
            state
                .held
                .entry(uid.to_string())
                .or_default()
                .entry(name.to_string())
                .or_default()
                .insert(kind.to_string(), assignment.clone());
            if let Err(error) = self.save(&state) {
                let containers = state.held.get_mut(uid).unwrap();
                let resources = containers.get_mut(name).unwrap();
                resources.remove(kind);
                if resources.is_empty() {
                    containers.remove(name);
                }
                if containers.is_empty() {
                    state.held.remove(uid);
                }
                return Err(error);
            }
            assignment
        };

        if !matches!(preparation, Preparation::Admission) && options.pre_start_required {
            let _: api::PreStartContainerResponse = rpc(
                &client,
                "/v1beta1.DevicePlugin/PreStartContainer",
                api::PreStartContainerRequest {
                    devices_ids: assignment.ids.clone(),
                },
                PRE_START_TIMEOUT,
            )
            .await
            .context("device plugin PreStartContainer")?;
            verify_devices(&self.state.lock().unwrap(), kind, &client, &assignment.ids)?;
        }
        Ok(assignment.edits)
    }
}

async fn rpc<R: Message + Default>(
    client: &GrpcClient,
    path: &str,
    request: impl Message,
    timeout: Duration,
) -> Result<R> {
    rpc_deadline(client, path, request, Some(timeout)).await
}

async fn rpc_deadline<R: Message + Default>(
    client: &GrpcClient,
    path: &str,
    request: impl Message,
    timeout: Option<Duration>,
) -> Result<R> {
    R::decode(client.call(path, request.encode_to_vec(), timeout).await?)
        .context("decode device plugin response")
}

struct Inventory {
    capacity: usize,
    healthy: BTreeSet<String>,
}

async fn read_inventory(stream: &mut GrpcStream) -> Result<Inventory> {
    let bytes = stream.recv().await?.context("ListAndWatch ended")?;
    let response = api::ListAndWatchResponse::decode(bytes)?;
    let mut ids = HashSet::new();
    let mut healthy = BTreeSet::new();
    for device in response.devices {
        ensure!(
            !device.id.is_empty() && device.id.len() <= 63 && ids.insert(device.id.clone()),
            "invalid or duplicate device plugin ID"
        );
        if device.health == "Healthy" {
            healthy.insert(device.id);
        }
    }
    Ok(Inventory {
        capacity: ids.len(),
        healthy,
    })
}

fn verify_devices(
    state: &State,
    kind: &str,
    client: &Arc<GrpcClient>,
    ids: &[String],
) -> Result<()> {
    let Some(plugin) = state
        .plugins
        .get(kind)
        .filter(|plugin| Arc::ptr_eq(&plugin.client, client))
    else {
        bail!("device plugin disconnected or re-registered during allocation");
    };
    ensure!(
        ids.iter().all(|id| plugin.healthy.contains(id)),
        "devices became unavailable or unhealthy during allocation"
    );
    Ok(())
}

async fn choose_devices(
    client: &GrpcClient,
    ask_plugin: bool,
    count: usize,
    mut reuse: Vec<String>,
    free: Vec<String>,
) -> Result<Vec<String>> {
    reuse.truncate(count);
    let needed = count - reuse.len();
    if needed == 0 {
        return Ok(reuse);
    }
    if ask_plugin && free.len() > needed {
        let response: api::PreferredAllocationResponse = rpc_deadline(
            client,
            "/v1beta1.DevicePlugin/GetPreferredAllocation",
            api::PreferredAllocationRequest {
                container_requests: vec![api::ContainerPreferredAllocationRequest {
                    available_device_i_ds: reuse.iter().chain(&free).cloned().collect(),
                    must_include_device_i_ds: reuse.clone(),
                    allocation_size: i32::try_from(count)?,
                }],
            },
            None,
        )
        .await?;
        let ids = response
            .container_responses
            .into_iter()
            .next()
            .map(|preference| preference.device_i_ds);
        for id in ids.into_iter().flatten() {
            if reuse.len() == count {
                break;
            }
            if free.contains(&id) && !reuse.contains(&id) {
                reuse.push(id);
            }
        }
    }
    for id in free {
        if reuse.len() == count {
            break;
        }
        if !reuse.contains(&id) {
            reuse.push(id);
        }
    }
    Ok(reuse)
}

fn validate_edits(edits: &api::ContainerAllocateResponse) -> Result<()> {
    let absolute = |path: &str| Path::new(path).is_absolute() && !path.contains('\0');
    for device in &edits.devices {
        ensure!(
            absolute(&device.host_path) && absolute(&device.container_path),
            "device mapping requires absolute paths"
        );
        ensure!(
            !device.permissions.is_empty()
                && device
                    .permissions
                    .bytes()
                    .all(|p| matches!(p, b'r' | b'w' | b'm')),
            "invalid device mapping permissions"
        );
    }
    for mount in &edits.mounts {
        ensure!(
            absolute(&mount.host_path) && absolute(&mount.container_path),
            "device plugin mount requires absolute paths"
        );
    }
    for name in edits.envs.keys() {
        ensure!(
            !name.is_empty() && !name.contains(['=', '\0']),
            "invalid device plugin environment key"
        );
    }
    Ok(())
}

fn apply_edits(spec: &mut ContainerSpec, edits: api::ContainerAllocateResponse) {
    for (key, value) in edits.envs {
        spec.env
            .retain(|pair| pair.split_once('=').is_none_or(|(name, _)| name != key));
        spec.env.push(format!("{key}={value}"));
    }
    for mount in edits.mounts {
        spec.mounts
            .retain(|existing| existing.target != mount.container_path);
        spec.mounts.push(MountSpec {
            source: MountSource::ExistingBind(mount.host_path),
            target: mount.container_path,
            read_only: mount.read_only,
            propagation: Propagation::Private,
        });
    }
    for device in edits.devices {
        spec.devices
            .retain(|existing| existing.container_path != device.container_path);
        spec.devices.push(DeviceMapping {
            container_path: device.container_path,
            host_path: device.host_path,
            permissions: device.permissions,
        });
    }
    spec.annotations.extend(edits.annotations);
    for device in edits.cdi_devices {
        if !spec.cdi_devices.contains(&device.name) {
            spec.cdi_devices.push(device.name);
        }
    }
}
