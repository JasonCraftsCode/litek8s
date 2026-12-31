//! Pod volumes on the node.
//!
//! - `emptyDir`, bundled PVs, and legacy local PVs with a runtime backing
//!   are runtime volumes (they live where
//!   the containers run, keep ownership semantics, and work the same on a
//!   Linux host and on a VM-backed Docker). A microVM's `medium: Memory`
//!   emptyDir is a guest-local tmpfs shared by the Pod's containers.
//! - `configMap`, `secret`, `downwardAPI` and `projected` (which carries the
//!   service account token, pod certificates and trust bundles, see
//!   `podcert.rs`) are files written under the agent's directory and
//!   bind-mounted read-only.
//! - `hostPath` and static local persistent volumes are bind mounts.
//! - `image` mounts a read-only image filesystem prepared by the runtime.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::Value;
use tokio::time::{Duration, Instant};

use super::{Agent, ImagePullPolicy, pull_secrets};
use super::runtime::{BlockDeviceSpec, LABEL_POD_UID, MountSpec, PodRuntime};
use crate::kube::controllers::local_volume::{self, Backing};
use crate::kube::controllers::{csi, scheduler, util};
use crate::kube::quantity;

pub(super) mod env_file;

#[derive(Debug, Clone)]
pub(crate) enum Prepared {
    /// Files on the node, bind-mounted.
    Dir(PathBuf),
    Image(PathBuf, Option<super::image_trust::Approved>),
    /// A runtime volume; `fresh` when just created (needs `chmod 0777`).
    /// `read_only` is the inline CSI source flag kept for a legacy scratch
    /// volume. The container mount honors it; the sandbox mount stays
    /// writable so the directory can still be prepared.
    Named { volume: String, fresh: bool, claim: Option<ClaimMount>, read_only: bool },
    GuestMemory { size_limit: Option<u64>, fs_group: Option<u32> },
    HostPath(String),
    #[cfg(target_os = "linux")]
    Nfs { publication: super::nfs::Publication, claim: Option<ClaimMount> },
    #[cfg(target_os = "linux")]
    Media { publication: super::local_media::filesystem::Publication, claim: Option<ClaimMount> },
    #[cfg(target_os = "linux")]
    Device { publication: super::local_device::Publication, claim: ClaimMount },
    Static {
        path: String,
        host_path_type: Option<String>,
        claim: ClaimMount,
        #[cfg(target_os = "linux")]
        lease: Option<std::sync::Arc<super::volume_group::Lease>>,
    },
    Csi {
        path: PathBuf,
        read_only: bool,
        claim: Option<ClaimMount>,
        republish_at: Option<Instant>,
    },
    #[cfg(target_os = "linux")]
    LocalBlock { raw: super::local_media::Raw, claim: ClaimMount },
    CsiBlock {
        path: PathBuf,
        read_only: bool,
        claim: Option<ClaimMount>,
    },
}

fn next_republish(inputs: &Value) -> Option<Instant> {
    (inputs["requiresRepublish"] == true).then(|| Instant::now() + Duration::from_secs(60))
}

pub(super) fn block_devices(
    container: &Value,
    volumes: Option<&HashMap<String, Prepared>>,
    mounts: &[MountSpec],
) -> Result<Vec<BlockDeviceSpec>, String> {
    use std::path::Component;

    let mut devices: Vec<BlockDeviceSpec> = Vec::new();
    for device in container
        .get("volumeDevices")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = s(device, "/name");
        let path = Path::new(s(device, "/devicePath"));
        if !path.is_absolute()
            || path.file_name().is_none()
            || path.components().any(|part| part == Component::ParentDir)
            || path.as_os_str().as_encoded_bytes().contains(&0)
        {
            return Err(format!(
                "volumeDevice {name:?} requires an absolute file path without '..'"
            ));
        }
        let target: PathBuf = path.components().collect();
        if devices.iter().any(|d| Path::new(&d.target) == target)
            || mounts.iter().any(|m| Path::new(&m.target) == target)
        {
            return Err(format!("duplicate volume device path {}", target.display()));
        }
        let prepared = volumes.and_then(|v| v.get(name));
        let (source, read_only) = match prepared {
            Some(Prepared::CsiBlock { path, read_only, .. }) => (path.clone(), *read_only),
            #[cfg(target_os = "linux")]
            Some(Prepared::LocalBlock { raw, claim }) => (raw.identity().0.to_owned(), claim.read_only),
            _ => return Err(format!("volumeDevice {name:?} requires a block volume")),
        };
        devices.push(BlockDeviceSpec {
            #[cfg(target_os = "linux")]
            pinned: match prepared {
                Some(Prepared::LocalBlock { raw, .. }) => Some(raw.file.clone()),
                _ => None,
            },
            source, read_only,
            target: target.to_string_lossy().into_owned(),
        });
    }
    Ok(devices)
}

#[derive(Debug, Clone)]
pub(crate) struct ClaimMount {
    pub(super) name: String,
    pub(super) claim_uid: String,
    pub(super) pv_uid: String,
    pub(crate) read_only: bool,
    pub(super) supplemental_gid: Option<u32>,
    csi_source: Option<(String, String)>,
}

impl Prepared {
    pub(crate) fn claim(&self) -> Option<&ClaimMount> {
        match self {
            Self::Named { claim, .. } | Self::Csi { claim, .. } | Self::CsiBlock { claim, .. } => claim.as_ref(),
            #[cfg(target_os = "linux")]
            Self::Device { claim, .. } | Self::LocalBlock { claim, .. } => Some(claim),
            #[cfg(target_os = "linux")]
            Self::Nfs { claim, .. } | Self::Media { claim, .. } => claim.as_ref(),
            Self::Static { claim, .. } => Some(claim),
            _ => None,
        }
    }
}

// Kubelet adds a mounted PV's group to each container in the Pod. This
// grants process membership only. Never chown files on the shared export.
fn nfs_supplemental_gid(pv: &Value) -> Option<u32> {
    pv.pointer("/spec/nfs")?.as_object()?;
    s(pv, "/metadata/annotations/pv.beta.kubernetes.io~1gid")
        .parse().ok().filter(|&gid| gid != u32::MAX)
}

pub(crate) fn pv_volume_name(pv: &str) -> String {
    format!("litek8s-pv-{pv}")
}

pub(crate) fn empty_dir_volume(uid: &str, name: &str) -> String {
    format!("litek8s-ed-{}-{name}", &uid[..8.min(uid.len())])
}

pub(super) fn checked_dir(root: &Path, path: &Path) -> anyhow::Result<()> {
    use anyhow::{Context, bail, ensure};
    use std::path::Component;
    let rel = path
        .strip_prefix(root)
        .context("volume path is outside the volume root")?;
    std::fs::create_dir_all(root)?;
    ensure!(
        std::fs::symlink_metadata(root)?.is_dir(),
        "volume root is not a directory"
    );
    let mut current = root.to_path_buf();
    for component in rel.components() {
        let Component::Normal(component) = component else {
            bail!("invalid volume path component")
        };
        current.push(component);
        match std::fs::create_dir(&current) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => ensure!(
                std::fs::symlink_metadata(&current)?.is_dir(),
                "volume path traverses a symlink or non-directory"
            ),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

// Keep the runtime's existing store and ownership metadata. Publish a
// bind at the kubelet path for node tools and same-node hostPath users.
#[cfg(target_os = "linux")]
pub(super) fn empty_dir_publication(dir: &Path, uid: &str, volume: &str, remove: bool) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    use super::crun::sys;
    let Some(name) = volume.strip_prefix(&empty_dir_volume(uid, "")) else { return Ok(()) };
    anyhow::ensure!([uid, name].iter().all(|part| !part.is_empty() && *part != "." && *part != ".." && !part.contains('/')),
        "invalid emptyDir identity");
    let root = Path::new("/var/lib/kubelet");
    let target = root.join("pods").join(uid).join("volumes/kubernetes.io~empty-dir").join(name);
    if remove && !target.try_exists()? {
        return Ok(());
    }
    checked_dir(root, &target)?;
    let source = dir.symlink_metadata()?;
    anyhow::ensure!(source.is_dir(), "invalid emptyDir source");
    let current = target.symlink_metadata()?;
    if (source.dev(), source.ino()) == (current.dev(), current.ino()) {
        if remove {
            sys::unmount_image_volume(&target)?;
        }
    } else {
        super::mount_slot::ensure_unmounted_tree(&target)?;
        anyhow::ensure!(target.read_dir()?.next().is_none(), "occupied emptyDir path");
        if !remove {
            sys::bind(dir, &target)?;
        }
    }
    if remove {
        std::fs::remove_dir(&target)?;
        for parent in target.ancestors().skip(1).take(3) {
            let _ = std::fs::remove_dir(parent);
        }
    }
    Ok(())
}

fn empty_dir_labels(labels: &mut HashMap<String, String>, source: &Value, group: Option<u32>) -> Result<(), String> {
    use super::runtime::{LABEL_EMPTY_DIR_GROUP, LABEL_TMPFS, LABEL_TMPFS_BYTES};
    if let Some(group) = group {
        labels.insert(LABEL_EMPTY_DIR_GROUP.into(), group.to_string());
    }
    if s(source, "/medium") == "Memory" {
        labels.insert(LABEL_TMPFS.into(), "true".into());
        if let Some(limit) = source.get("sizeLimit").filter(|v| !v.is_null()) {
            let milli = quantity::milli_of(limit).filter(|m| *m >= 0).ok_or("invalid memory emptyDir sizeLimit")?;
            if milli > 0 {
                let bytes = u64::try_from(1 + (milli - 1) / 1000).map_err(|_| "memory emptyDir sizeLimit too large")?;
                labels.insert(LABEL_TMPFS_BYTES.into(), bytes.to_string());
            }
        }
    }
    Ok(())
}

pub(super) fn microvm_empty_dir_volume(uid: &str, name: &str) -> String {
    // A separate prefix keeps even a process Pod with a crafted volume
    // name from selecting a VM's backing directory.
    format!("litek8s-vm-ed-{uid}-{name}")
}

pub(super) fn retain_scratch<'a>(volume: &str, mut owners: impl Iterator<Item = &'a String>) -> bool {
    if volume.starts_with("litek8s-vm-ed-") {
        owners.any(|uid| volume.starts_with(&microvm_empty_dir_volume(uid, "")))
    } else if volume.starts_with("litek8s-ed-") {
        owners.any(|uid| volume.starts_with(&empty_dir_volume(uid, "")))
    } else {
        true
    }
}

#[test]
fn scratch_collection_checks_live_and_new_owners() {
    let live = ["12345678-older".to_string()];
    let new = ["12345678-newer".to_string()];
    let owners = || live.iter().chain(new.iter());
    assert!(retain_scratch("litek8s-vm-ed-12345678-newer-data", owners()));
    assert!(retain_scratch("litek8s-vm-ed-12345678-older-data", owners()));
    assert!(!retain_scratch("litek8s-vm-ed-12345678-gone-data", owners()));
    assert!(retain_scratch("litek8s-ed-12345678-data", owners()));
    assert!(retain_scratch("unrelated", owners()));
}

/// Unsupported sources must never fall through to process-runtime scratch storage.
pub(super) fn validate_microvm_volume(index: usize, volume: &Value) -> anyhow::Result<()> {
    use anyhow::{Context, ensure};

    let path = format!("spec.volumes[{index}]");
    let fields = volume.as_object().with_context(|| format!("invalid microVM {path}"))?;
    let mut sources = 0;
    for (key, value) in fields {
        if key == "name" || value.is_null() {
            continue;
        }
        ensure!(matches!(key.as_str(), "emptyDir" | "persistentVolumeClaim" | "configMap" | "secret" | "downwardAPI" | "projected"),
            "microVM runtime does not support {path}.{key}");
        ensure!(value.is_object(), "invalid microVM {path}.{key}");
        sources += 1;
    }
    ensure!(sources == 1, "microVM runtime requires exactly one volume source at {path}");
    let name = s(volume, "/name");
    ensure!(!name.is_empty() && name.len() <= 63 && !name.starts_with('-') && !name.ends_with('-')
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
        "invalid microVM {path}.name");
    let medium = &volume["emptyDir"]["medium"];
    ensure!(medium.is_null() || matches!(medium.as_str(), Some("" | "Memory")),
        "microVM runtime does not support {path}.emptyDir.medium={medium}");
    Ok(())
}

fn memory_empty_dir_limit(pod_spec: &Value, empty_dir: &Value) -> Result<Option<u64>, String> {
    use crate::kube::resources::{limit_nanos, nanos_of, units};

    let size_limit = empty_dir.get("sizeLimit").filter(|v| !v.is_null()).map(|value| {
        nanos_of(value).ok_or_else(|| format!("invalid memory emptyDir sizeLimit {value}"))
    }).transpose()?.unwrap_or_default();
    Ok([size_limit, limit_nanos(pod_spec, "memory")].into_iter()
        .filter(|limit| *limit > 0)
        .map(|limit| u64::try_from(units(limit)).unwrap_or(u64::MAX))
        .min())
}

fn volume_uses(pod: &Value) -> impl Iterator<Item = (&str, &'static str)> {
    ["/spec/initContainers", "/spec/containers", "/spec/ephemeralContainers"]
        .into_iter()
        .flat_map(|path| pod.pointer(path).and_then(Value::as_array).into_iter().flatten())
        .flat_map(|container| ["volumeMounts", "volumeDevices"].into_iter().flat_map(move |field| {
            container[field].as_array().into_iter().flatten()
                .filter_map(move |entry| entry["name"].as_str().filter(|n| !n.is_empty()).map(|n| (n, field)))
        }))
}

/// Filesystems and block devices requested by init, app, or ephemeral containers.
pub(crate) fn mounted_volume_names(pod: &Value) -> BTreeSet<String> {
    volume_uses(pod).map(|(name, _)| name.to_owned()).collect()
}

pub(super) fn check_volume_mode(pod: &Value, name: &str, mode: &str) -> Result<(), String> {
    for (used, field) in volume_uses(pod) {
        if used == name && (field == "volumeDevices") != (mode == "Block") {
            return Err(format!("volume {name} has volumeMode {mode}, but is specified in {field}"));
        }
    }
    Ok(())
}

pub(super) fn image_volumes(pod: &Value) -> impl Iterator<Item = (&str, &Value)> {
    pod.pointer("/spec/volumes").and_then(Value::as_array).into_iter().flatten().filter_map(|volume| {
        let source = volume.get("image").filter(|source| !source.is_null())?;
        Some((s(volume, "/name"), source))
    })
}

fn s<'a>(v: &'a Value, ptr: &str) -> &'a str {
    v.pointer(ptr).and_then(Value::as_str).unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn local_block_source<'a>(pv: &'a Value, pvc: &Value, node: &Value) -> Result<&'a Path, String> {
    if !local_volume::publishable_block(pv, pvc)
        || !scheduler::volume_fits_node(pv, node)
    {
        return Err("local block binding or node identity changed".into());
    }
    Ok(Path::new(s(pv, "/spec/local/path")))
}

#[cfg(target_os = "linux")]
fn iscsi_binding(pv: &Value, pvc: &Value, node: &Value) -> Result<local_volume::IscsiTarget, String> {
    if !local_volume::bound_to(pv, pvc) || !scheduler::volume_fits_node(pv, node)
        || local_volume::recorded_volume_uid(pvc).is_empty()
        || util::is_deleting(pv) || util::is_deleting(pvc)
    {
        return Err("iSCSI requires a live matching binding on this node".into());
    }
    local_volume::iscsi_target(pv).ok_or_else(|| "unsupported iSCSI source or volume mode".into())
}

fn local_mount_source<'a>(pv: &'a Value, pvc: &Value, node: &Value) -> Result<Backing<'a>, String> {
    let name = s(pv, "/metadata/name");
    let source = local_volume::backing(pv).ok_or_else(|| format!("persistentvolume {name:?} has unsupported backing"))?;
    if !local_volume::mountable(pv, pvc) {
        return Err(format!("persistentvolume {name:?} does not match the bound claim"));
    }
    if source == Backing::UnselectedLocal {
        return Err(format!("persistentvolume {name:?} needs an explicit {} choice (legacy-runtime or declared-path)", local_volume::LOCAL_BACKING));
    }
    if !source.fits_node(pv, node) {
        return Err(format!("persistentvolume {name:?} cannot be mounted on this node"));
    }
    Ok(source)
}

fn static_mount_path(path: &str, ty: &str) -> Result<(), String> {
    let path = Path::new(path);
    host_path_type(path, ty)?;
    let metadata = std::fs::metadata(path).map_err(|e| format!("cannot access {}: {e}", path.display()))?;
    if (metadata.is_dir() || metadata.is_file()) && path.canonicalize().is_ok_and(|path| path.parent().is_some()) {
        Ok(())
    } else {
        Err(format!("{} must refer to a directory or regular file below the host root", path.display()))
    }
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn filesystem_group(pod: &Value, read_only: bool) -> Result<Option<super::runtime::FilesystemGroup>, String> {
    let security = &pod["spec"]["securityContext"];
    if read_only || security["fsGroup"].is_null() {
        return Ok(None);
    }
    let gid = security["fsGroup"].as_u64().and_then(|gid| u32::try_from(gid).ok())
        .filter(|gid| *gid != u32::MAX).ok_or("invalid volume fsGroup")?;
    Ok(Some(super::runtime::FilesystemGroup {
        gid, only_on_mismatch: security["fsGroupChangePolicy"] == "OnRootMismatch",
    }))
}

fn static_host_path_type<'a>(pv: &Value, ty: &'a str) -> Option<&'a str> {
    pv.pointer("/spec/hostPath/path").and_then(Value::as_str).map(|_| ty)
}

fn prepare_static_mount(runtime: &str, path: &str, host_path_type: Option<&str>) -> Result<(), String> {
    match runtime {
        "crun" | "containerd" => static_mount_path(path, host_path_type.unwrap_or("Directory")),
        // Docker resolves hostPath against the daemon's filesystem.
        "docker" if host_path_type.is_some() => Ok(()),
        _ => Err("static local persistent volumes require crun or containerd on the node".into()),
    }
}

/// A downward API `fieldRef` value.
pub(crate) fn field_ref(pod: &Value, path: &str, pod_ips: &[&str], host_ips: &[&str]) -> Option<String> {
    let map_lines = |ptr: &str| {
        let mut lines: Vec<String> = pod
            .pointer(ptr)
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .map(|(k, v)| format!("{k}=\"{}\"", v.as_str().unwrap_or_default().replace('"', "\\\"")))
                    .collect()
            })
            .unwrap_or_default();
        lines.sort();
        lines.join("\n")
    };
    let keyed = |prefix: &str, ptr: &str| {
        let key = path.strip_prefix(prefix)?.strip_suffix("']")?;
        Some(
            pod.pointer(ptr)
                .and_then(|m| m.get(key))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        )
    };
    Some(match path {
        "metadata.name" => s(pod, "/metadata/name").to_string(),
        "metadata.namespace" => s(pod, "/metadata/namespace").to_string(),
        "metadata.uid" => s(pod, "/metadata/uid").to_string(),
        "metadata.labels" => map_lines("/metadata/labels"),
        "metadata.annotations" => map_lines("/metadata/annotations"),
        "spec.nodeName" => s(pod, "/spec/nodeName").to_string(),
        "spec.serviceAccountName" => s(pod, "/spec/serviceAccountName").to_string(),
        "status.podIP" => pod_ips.first().copied().unwrap_or_default().to_string(),
        "status.hostIP" => host_ips.first().copied().unwrap_or_default().to_string(),
        "status.podIPs" => pod_ips.join(","),
        "status.hostIPs" => host_ips.join(","),
        p if p.starts_with("metadata.labels['") => keyed("metadata.labels['", "/metadata/labels")?,
        p if p.starts_with("metadata.annotations['") => keyed("metadata.annotations['", "/metadata/annotations")?,
        _ => return None,
    })
}

/// The kubelet defaults environment limits from Pod resources, but
/// downward API files use the node's allocatable directly.
pub(crate) fn env_resource_ref(pod: &Value, container_name: &str, resource: &str, divisor: Option<&Value>, node: &Value) -> String {
    resource_ref(pod, container_name, resource, divisor, node, &pod["spec"]["resources"]["limits"])
}

fn resource_ref(pod: &Value, container_name: &str, resource: &str, divisor: Option<&Value>, node: &Value, pod_limits: &Value) -> String {
    let container = ["/spec/containers", "/spec/initContainers"]
        .iter()
        .filter_map(|p| pod.pointer(p).and_then(Value::as_array))
        .flatten()
        .find(|c| c.get("name").and_then(Value::as_str) == Some(container_name).filter(|n| !n.is_empty()))
        .or_else(|| pod.pointer("/spec/containers/0"));
    let (kind, res) = resource.split_once('.').unwrap_or(("limits", resource));
    let value = container
        .and_then(|c| c.pointer(&format!("/resources/{kind}/{res}")))
        .and_then(quantity::milli_of)
        .filter(|v| *v != 0 || kind != "limits")
        .or_else(|| {
            let allocatable = quantity::milli_of(&node["status"]["allocatable"][res])?;
            if kind == "limits" && matches!(res, "cpu" | "memory")
                && let Some(limit) = quantity::milli_of(&pod_limits[res]).filter(|v| *v > 0)
            {
                return Some(limit);
            }
            Some(allocatable)
        })
        .unwrap_or(0);
    let divisor = divisor.and_then(quantity::milli_of).filter(|d| *d > 0).unwrap_or(1000);
    // Round up, as the kubelet does.
    ((value + divisor - 1) / divisor).to_string()
}

/// Kubelet's FsUserFrom sets a credential owner only when every container has
/// the same explicit effective UID. An image's default user is not enough.
fn credential_owner(pod: &Value) -> Option<u32> {
    let pod_user = pod.pointer("/spec/securityContext/runAsUser").and_then(Value::as_u64);
    let mut owner = None;
    for container in ["/spec/containers", "/spec/initContainers", "/spec/ephemeralContainers"]
        .into_iter().filter_map(|key| pod.pointer(key)?.as_array()).flatten()
    {
        let uid = container.pointer("/securityContext/runAsUser").and_then(Value::as_u64).or(pod_user)?;
        if owner.is_some_and(|previous| previous != uid) {
            return None;
        }
        owner = Some(uid);
    }
    owner.and_then(|uid| uid.try_into().ok())
}

fn write_credential(dir: &Path, path: &str, data: &[u8], mode: u32, pod: &Value) -> Result<(), String> {
    let uid = credential_owner(pod);
    let gid = pod.pointer("/spec/securityContext/fsGroup").and_then(Value::as_u64).map(|g| g as u32);
    if uid.is_none() && gid.is_none() {
        return write_file(dir, path, data, mode);
    }
    // publish() adds group read for fsGroup. Require ownership before
    // publication so a failed chown cannot expose credentials to other users.
    write_file(dir, path, data, 0o600)?;
    let file = dir.join(path.trim_start_matches('/'));
    std::os::unix::fs::chown(&file, uid, gid).map_err(|e| format!("setting projected credential owner: {e}"))
}

fn write_file(dir: &Path, rel: &str, data: &[u8], mode: u32) -> Result<(), String> {
    let rel = rel.trim_start_matches('/');
    if rel.split('/').any(|seg| seg == "..") {
        return Err(format!("invalid volume item path {rel}"));
    }
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600)
        .open(&path).map_err(|e| format!("failed to open {}: {e}", path.display()))?;
    file.set_permissions(std::fs::Permissions::from_mode(mode & 0o777)).map_err(|e| e.to_string())?;
    file.write_all(data).map_err(|e| format!("failed to write {}: {e}", path.display()))
}

/// The key → bytes of a ConfigMap or Secret.
fn object_data(obj: &Value, secret: bool) -> BTreeMap<String, Vec<u8>> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let mut out = BTreeMap::new();
    if let Some(data) = obj.get("data").and_then(Value::as_object) {
        for (k, v) in data {
            let raw = v.as_str().unwrap_or_default();
            let bytes = if secret { b64.decode(raw).unwrap_or_else(|_| raw.as_bytes().to_vec()) } else { raw.as_bytes().to_vec() };
            out.insert(k.clone(), bytes);
        }
    }
    if let Some(data) = obj.get("binaryData").and_then(Value::as_object) {
        for (k, v) in data {
            if let Ok(bytes) = b64.decode(v.as_str().unwrap_or_default()) {
                out.insert(k.clone(), bytes);
            }
        }
    }
    out
}

/// Write a ConfigMap/Secret projection (all keys, or `items`).
fn project(dir: &Path, data: &BTreeMap<String, Vec<u8>>, items: Option<&Value>, mode: u32, optional: bool, what: &str) -> Result<(), String> {
    match items.and_then(Value::as_array) {
        Some(items) => {
            for item in items {
                let key = s(item, "/key");
                let path = item.get("path").and_then(Value::as_str).unwrap_or(key);
                let item_mode = item.get("mode").and_then(Value::as_u64).map(|m| m as u32).unwrap_or(mode);
                match data.get(key) {
                    Some(bytes) => write_file(dir, path, bytes, item_mode)?,
                    None if optional => {}
                    None => return Err(format!("couldn't find key {key} in {what}")),
                }
            }
        }
        None => {
            for (key, bytes) in data {
                write_file(dir, key, bytes, mode)?;
            }
        }
    }
    Ok(())
}

impl<R: PodRuntime> Agent<R> {
    pub(super) async fn prepare_image_volumes(&self, pod: &Value, names: &[String]) -> Result<HashMap<String, Prepared>, String> {
        let uid = s(pod, "/metadata/uid");
        let mut secrets = None;
        let mut prepared = HashMap::new();
        for (name, source) in image_volumes(pod).filter(|(name, _)| names.iter().any(|n| n == name)) {
            let image = s(source, "/reference");
            let policy = match s(source, "/pullPolicy") {
                "Always" => ImagePullPolicy::Always,
                "Never" => ImagePullPolicy::Never,
                "IfNotPresent" => ImagePullPolicy::IfNotPresent,
                "" if crate::kube::defaults::image_volume_pull_policy(image) == "Always" => ImagePullPolicy::Always,
                "" => ImagePullPolicy::IfNotPresent,
                other => return Err(format!("image volume {name:?} has an invalid pull policy {other:?}")),
            };
            let auth = if policy == ImagePullPolicy::Never {
                None
            } else {
                if secrets.is_none() {
                    secrets = Some(self.read_pod_pull_secrets(pod).await);
                }
                pull_secrets::credentials_for(image, secrets.as_deref().unwrap_or_default())
            };
            let grant = self.approve_image(pod, image, policy, &auth).await.map_err(|e| e.to_string())?;
            let image = grant.as_ref().map_or(image, |g| &g.image);
            let path = self.runtime().prepare_image_volume(uid, name, image, policy, auth).await
                .map_err(|error| if grant.is_some() {
                    format!("could not prepare approved image volume {name:?}")
                } else {
                    format!("image volume {name:?}: {error:#}")
                })?;
            prepared.insert(name.to_owned(), Prepared::Image(path, grant));
        }
        Ok(prepared)
    }

    async fn lookup(&self, resource: &str, ns: &str, name: &str) -> Result<Option<Value>, String> {
        let link = self.link().ok_or("not connected to the API server")?;
        link.get(resource, ns, name).await.map_err(|e| format!("{e:#}"))
    }

    async fn lookup_for_pod(&self, pod: &Value, resource: &str, ns: &str, name: &str) -> Result<Option<Value>, String> {
        let link = self.link().ok_or("not connected to the API server")?;
        link.get_for_pod(pod, resource, ns, name).await.map_err(|e| format!("{e:#}"))
    }

    /// An object a pod needs, or `None` when it is missing or cannot be read now.
    pub(crate) async fn lookup_object(&self, pod: &Value, resource: &str, ns: &str, name: &str) -> Option<Value> {
        self.lookup_for_pod(pod, resource, ns, name).await.ok().flatten()
    }

    async fn claim_volume(&self, pod: &Value, claim: &str) -> Result<(Value, Value), String> {
        let ns = s(pod, "/metadata/namespace");
        let pvc = self.lookup_for_pod(pod, "persistentvolumeclaims", ns, claim).await?
            .ok_or_else(|| format!("persistentvolumeclaim {claim:?} not found"))?;
        if !crate::kube::controllers::ephemeral_volume::allows(pod, &pvc) {
            return Err(format!("ephemeral claim {claim:?} is not controlled by this Pod"));
        }
        let pv = s(&pvc, "/spec/volumeName");
        if pv.is_empty() {
            return Err(format!("persistentvolumeclaim {claim:?} is not bound"));
        }
        let volume = self.lookup_for_pod(pod, "persistentvolumes", "", pv).await?
            .ok_or_else(|| format!("persistentvolume {pv:?} does not match the bound claim, or is absent"))?;
        Ok((pvc, volume))
    }

    async fn current_volume_node(&self) -> Result<Value, String> {
        let name = &self.config().node_name;
        self.lookup("nodes", "", name).await?
            .filter(|node| s(node, "/metadata/name") == name.as_str()
                && !crate::kube::controllers::util::is_deleting(node))
            .ok_or_else(|| format!("could not read the current Node {name:?} for volume affinity"))
    }

    async fn existing_legacy_volume(&self, pv: &str, volume: &str) -> Result<Option<PathBuf>, String> {
        let data = self.runtime().volume_path(volume);
        let exists = if let Some(path) = &data {
            path.is_dir()
        } else {
            self.runtime().list_volumes(&format!("litek8s.pv={pv}")).await
                .map_err(|e| format!("cannot look up legacy runtime volume {volume:?}: {e:#}"))?
                .iter().any(|name| name == volume)
        };
        if !exists {
            return Err(format!("legacy runtime volume {volume:?} is missing on this node"));
        }
        Ok(data)
    }

    /// A container restart can reuse a prepared volume. Check the live binding
    /// before mounting it again, including after a forced deletion or rebind.
    async fn verify_claim_mount(&self, prepared: &Prepared, pod: &Value) -> Result<(), String> {
        let Some(claim) = prepared.claim() else { return Ok(()) };
        let (pvc, pv) = self.claim_volume(pod, &claim.name).await?;
        if claim.claim_uid != s(&pvc, "/metadata/uid") || claim.pv_uid != s(&pv, "/metadata/uid") {
            return Err(format!("persistentvolumeclaim {:?} has a different binding", claim.name));
        }
        if let Some((driver, handle)) = &claim.csi_source {
            if !csi::has_csi_source(&pv) || driver != s(&pv, "/spec/csi/driver") || handle != s(&pv, "/spec/csi/volumeHandle")
                || (csi::volume_mode(&pv) == "Block") != matches!(prepared, Prepared::CsiBlock { .. })
                || (claim.read_only || pv.pointer("/spec/csi/readOnly").and_then(Value::as_bool) == Some(true))
                    != matches!(prepared, Prepared::Csi { read_only: true, .. } | Prepared::CsiBlock { read_only: true, .. })
            {
                return Err(format!("persistentvolumeclaim {:?} has a different backing", claim.name));
            }
            return self.validate_csi_binding(s(pod, "/metadata/namespace"), &claim.name, &pvc, &pv).await;
        }
        let node = self.current_volume_node().await?;
        #[cfg(target_os = "linux")]
        if let Prepared::LocalBlock { raw, .. } = prepared {
            if let Some(lease) = raw.iscsi() {
                let target = iscsi_binding(&pv, &pvc, &node)?;
                if !lease.matches(&target, claim.read_only) {
                    return Err("iSCSI block source changed".into());
                }
                let dir = self.config().root_dir.join("pods").join(util::uid(pod));
                return raw.verify(&dir, &claim.pv_uid, raw.identity().0).map_err(|e| format!("{e:#}"));
            }
            let path = local_block_source(&pv, &pvc, &node)?;
            let dir = self.config().root_dir.join("pods").join(util::uid(pod));
            return raw.verify(&dir, &claim.pv_uid, path).map_err(|e| format!("{e:#}"));
        }
        let source = local_mount_source(&pv, &pvc, &node)?;
        match (prepared, source) {
            #[cfg(target_os = "linux")]
            (Prepared::Media { publication, .. }, Backing::Iscsi(target))
                if publication.iscsi().is_some_and(|lease| lease.matches(&target, claim.read_only)) =>
                publication.verify(publication.identity().0).map_err(|e| format!("{e:#}")),
            #[cfg(target_os = "linux")]
            (Prepared::Media { publication, .. }, Backing::Path { path, .. }) if pv["spec"]["local"].is_object() && publication.iscsi().is_none() =>
                publication.verify(Path::new(path)).map_err(|e| format!("{e:#}")),
            #[cfg(target_os = "linux")]
            (Prepared::Device { publication, .. }, Backing::Iscsi(target)) if publication.iscsi.as_ref()==Some(&target) =>
                publication.verify(&publication.source).map_err(|e| e.to_string()),
            #[cfg(target_os = "linux")]
            (Prepared::Nfs { publication, .. }, Backing::Nfs(export)) =>
                publication.verify(&export).map_err(|e| e.to_string()),
            #[cfg(target_os = "linux")]
            (Prepared::Device { publication, .. }, Backing::Path { path, .. }) if pv["spec"]["local"].is_object() && publication.iscsi.is_none() =>
                publication.verify(Path::new(path)).map_err(|e| e.to_string()),
            (Prepared::Named { .. }, Backing::Managed(_)) => Ok(()),
            (Prepared::Named { volume, .. }, Backing::LegacyRuntime) => {
                self.existing_legacy_volume(s(&pv, "/metadata/name"), volume).await.map(|_| ())
            }
            (Prepared::Static { path, host_path_type, .. }, Backing::Path { path: current, host_path_type: ty })
                if path == current && host_path_type.as_deref() == static_host_path_type(&pv, ty) =>
            {
                #[cfg(target_os = "linux")]
                if let Prepared::Static { lease: Some(lease), .. } = prepared
                    && !lease.matches(Path::new(current))
                {
                    return Err("static local volume directory changed".into());
                }
                prepare_static_mount(self.runtime().scheme(), current, host_path_type.as_deref())
            }
            _ => Err(format!("persistentvolumeclaim {:?} has a different backing", claim.name)),
        }
    }

    /// Refresh only the affected claim. Keep the old preparation if lookup
    /// or setup fails, and let pod teardown retire any previous CSI mounts.
    pub(super) async fn refresh_claim_mount(&self, pod: &Value, name: &str, prepared: &mut Prepared, microvm: bool) -> Result<(), String> {
        if prepared.claim().is_some() {
            let mode = match prepared {
                Prepared::CsiBlock { .. } => "Block",
                #[cfg(target_os = "linux")]
                Prepared::LocalBlock { .. } => "Block",
                _ => "Filesystem",
            };
            check_volume_mode(pod, name, mode)?;
        }
        if microvm && prepared.claim().is_some() && !matches!(prepared, Prepared::Named { .. }) {
            return Err(format!("microVM volume {name:?} requires a managed local filesystem PVC"));
        }
        if self.verify_claim_mount(prepared, pod).await.is_err() {
            let volume = pod["spec"]["volumes"].as_array().into_iter().flatten()
                .find(|volume| s(volume, "/name") == name).ok_or_else(|| format!("volume {name:?} not found"))?;
            let claim = csi::claim_name(pod, volume).ok_or("missing claim reference")?;
            *prepared = self.prepare_claim_volume(pod, volume, &claim, microvm).await?;
        }
        Ok(())
    }

    async fn validate_csi_binding(&self, ns: &str, claim: &str, pvc: &Value, pv: &Value) -> Result<(), String> {
        let name = s(pv, "/metadata/name");
        if csi::volume_mode(pvc) != csi::volume_mode(pv) {
            return Err(format!("claim {ns}/{claim} and volume {name:?} have different volume modes"));
        }
        if !util::claim_bound_to_volume(pvc, pv) {
            return Err(format!("persistentvolume {name:?} is not bound to claim {ns}/{claim}"));
        }
        if scheduler::volume_node_selector(pv).is_some()
            && !scheduler::volume_fits_node(pv, &self.current_volume_node().await?)
        {
            let node_name = &self.config().node_name;
            return Err(format!("persistentvolume {name:?} node affinity conflicts with node {node_name:?}"));
        }
        Ok(())
    }

    async fn csi_inputs(&self, pod: &Value, name: &str, claim: Option<&ClaimMount>) -> Result<Value, String> {
        let mut request = serde_json::json!({"pod": s(pod, "/metadata/name"), "uid": util::uid(pod)});
        let resource = if let Some(binding) = claim {
            let (driver, handle) = binding.csi_source.as_ref().ok_or("missing CSI identity")?;
            request["claim"] = Value::String(binding.name.clone());
            request["claimUid"] = Value::String(binding.claim_uid.clone());
            request["volumeUid"] = Value::String(binding.pv_uid.clone());
            request["driver"] = Value::String(driver.clone());
            request["volumeHandle"] = Value::String(handle.clone());
            "csi-volume-context"
        } else {
            request["volume"] = Value::String(name.to_owned());
            "csi-inline-volume-context"
        };
        let mut inputs = self.lookup(resource, s(pod, "/metadata/namespace"), &request.to_string()).await?
            .ok_or("CSI volume is unavailable for this Pod")?;
        if let Some(error) = inputs["error"].as_str() {
            return Err(error.to_owned());
        }
        if super::selinux::enabled() && matches!(self.runtime().scheme(), "crun" | "containerd") {
            let dir = self.config().root_dir.join("pods").join(util::uid(pod));
            let file = super::selinux::volume_label(pod, &dir, name, false).map_err(|e| format!("{e:#}"))?;
            let explicit = super::selinux::volume_label(pod, &dir, name, true).map_err(|e| format!("{e:#}"))?;
            inputs["fileLabel"] = serde_json::json!(file);
            inputs["explicitLabel"] = Value::Bool(explicit.is_some());
        }
        Ok(inputs)
    }

    // Renew only the existing publication. Never adopt a replacement PVC
    // or re-run volume setup for unrelated mounts in a running container.
    pub(super) async fn republish_csi(
        &self, pod: &Value, name: &str, prepared: &Prepared,
    ) -> Result<Option<Instant>, String> {
        let Prepared::Csi { path, claim, read_only, .. } = prepared else { return Ok(None) };
        let node = self.csi.as_ref().ok_or("CSI is disabled on this node")?;
        let inputs = self.csi_inputs(pod, name, claim.as_ref()).await?;
        let Some(next) = next_republish(&inputs) else { return Ok(None) };
        if let Some(binding) = claim {
            let (pvc, pv) = self.claim_volume(pod, &binding.name).await?;
            self.validate_csi_binding(s(pod, "/metadata/namespace"), &binding.name, &pvc, &pv).await?;
            if binding.claim_uid != util::uid(&pvc) || binding.pv_uid != util::uid(&pv)
                || (binding.read_only || pv["spec"]["csi"]["readOnly"] == true) != *read_only
            {
                return Err("CSI volume changed before refresh".into());
            }
            node.publish_persistent(pod, &pv, &inputs, *read_only, Some(path)).await.map_err(|e| e.to_string())?;
        } else {
            let source = pod["spec"]["volumes"].as_array().into_iter().flatten()
                .find(|v| s(v, "/name") == name).and_then(|v| v.get("csi"))
                .ok_or("missing inline CSI source")?;
            node.publish_inline_at(pod, name, source, &inputs, Some(path)).await.map_err(|e| e.to_string())?;
        }
        Ok(Some(next))
    }

    #[cfg(target_os = "linux")]
    async fn publish_nfs(&self, pod: &Value, name: &str, auth: super::nfs::Authorization<'_>,
        export: local_volume::NfsExport, read_only: bool) -> Result<super::nfs::Publication, String>
    {
        if !matches!(self.runtime().scheme(), "crun" | "containerd") {
            return Err(format!("nfs volume {name:?} requires crun or containerd"));
        }
        if self.runtime().scheme() == "containerd"
            && export.options.iter().any(|opt| matches!(opt.as_str(), "noexec" | "nosuid" | "nodev"))
        {
            return Err("CRI cannot enforce explicit NFS noexec, nosuid or nodev bind options".into());
        }
        let uid = s(pod, "/metadata/uid");
        if !super::registered::component(uid) {
            return Err("invalid NFS Pod identity".into());
        }
        let cancel = self.workers.lock().unwrap().get_mut(uid)
            .map(|worker| worker.cancel_boot.get_or_insert_with(|| tokio::sync::watch::channel(false).0).subscribe())
            .ok_or("NFS Pod worker is gone")?;
        let dir = self.config().root_dir.join("pods").join(uid);
        super::nfs::publish(&dir, name, auth, export, read_only, cancel).await
            .map_err(|e| format!("nfs volume {name:?}: {e:#}"))
    }

    #[cfg(target_os = "linux")]
    async fn publish_iscsi(&self, pod: &Value, name: &str, target: local_volume::IscsiTarget,
        claim: Option<ClaimMount>, block: bool) -> Result<Prepared, String>
    {
        let uid = s(pod, "/metadata/uid");
        if !super::iscsi::supports(self.runtime().scheme(), block) || !super::registered::component(uid)
            || !super::registered::component(name) || util::is_deleting(pod)
        {
            return Err(format!("iscsi volume {name:?} requires a live crun Pod or a containerd filesystem Pod"));
        }
        let dir = self.config().root_dir.join("pods").join(uid);
        let read_only = target.read_only || claim.as_ref().is_some_and(|c| c.read_only);
        let group = if block { None } else { filesystem_group(pod, read_only)? };
        let context = if !block && super::selinux::enabled() {
            if pod["spec"]["securityContext"]["seLinuxChangePolicy"] == "Recursive" {
                return Err("iSCSI requires SELinux mount labeling".into());
            }
            super::selinux::volume_label(pod, &dir, name, false).map_err(|e| e.to_string())?
        } else { None };
        let cancel = self.workers.lock().unwrap().get_mut(uid)
            .map(|worker| worker.cancel_boot.get_or_insert_with(|| tokio::sync::watch::channel(false).0).subscribe())
            .ok_or("iSCSI Pod worker is gone")?;
        let reservation = super::iscsi::reserve(&dir).map_err(|e| format!("{e:#}"))?;
        let request = super::iscsi::Request { pod: dir, name: name.into(),
            namespace: s(pod, "/metadata/namespace").into(), claim, target, block, group, context, cancel };
        tokio::task::spawn_blocking(move || request.publish(reservation))
            .await.map_err(|e| e.to_string())?.map_err(|e| format!("iscsi volume {name:?}: {e:#}"))
    }

    async fn prepare_claim_volume(&self, pod: &Value, volume: &Value, claim: &str, microvm: bool) -> Result<Prepared, String> {
        let ns = s(pod, "/metadata/namespace");
        let uid = s(pod, "/metadata/uid");
        let (pvc, pv_obj) = self.claim_volume(pod, claim).await?;
        // Reject mismatches before touching the backing path or publishing a CSI volume.
        if let Err(mismatch) = check_volume_mode(pod, s(volume, "/name"), csi::volume_mode(&pv_obj)) {
            // Report this local validation error without forwarding arbitrary
            // driver or volume lookup errors to namespace events.
            self.pod_event(ns, s(pod, "/metadata/name"), uid, "Warning", "FailedMount",
                format!("Unable to attach or mount volumes: {mismatch}")).await;
            return Err(mismatch);
        }
        let pv = s(&pvc, "/spec/volumeName");
        let has_csi = csi::has_csi_source(&pv_obj);
        if microvm && (has_csi || csi::volume_mode(&pvc) != "Filesystem"
            || !matches!(local_volume::backing(&pv_obj), Some(Backing::Managed(_) | Backing::LegacyRuntime)))
        {
            return Err(format!("microVM volume {:?} requires a managed local filesystem PVC; claim {claim:?} uses volume {pv:?}",
                s(volume, "/name")));
        }
        let capacity = pv_obj.pointer("/spec/capacity/storage").and_then(Value::as_str).and_then(crate::kube::quantity::parse_units);
        let read_only = volume.pointer("/persistentVolumeClaim/readOnly").and_then(Value::as_bool) == Some(true);
        let block = csi::volume_mode(&pv_obj) == "Block";
        let mut binding = ClaimMount {
            name: claim.to_string(), claim_uid: s(&pvc, "/metadata/uid").to_string(),
            pv_uid: s(&pv_obj, "/metadata/uid").to_string(), read_only, csi_source: None,
            supplemental_gid: nfs_supplemental_gid(&pv_obj),
        };
        if has_csi {
            self.validate_csi_binding(ns, claim, &pvc, &pv_obj).await?;
            binding.csi_source = Some((s(&pv_obj, "/spec/csi/driver").into(), s(&pv_obj, "/spec/csi/volumeHandle").into()));
            let csi = self.csi.as_ref().ok_or("CSI is disabled on this node")?;
            let read_only = read_only || pv_obj.pointer("/spec/csi/readOnly").and_then(Value::as_bool) == Some(true);
            let owner = csi::exclusive_consumer(&pv_obj);
            if !block && super::selinux::enabled() && !owner.is_empty() && owner != uid
                && (csi::read_write_once_pod(&pv_obj) || csi::read_write_once_pod(&pvc))
            {
                let dir = self.config().root_dir.join("pods").join(uid);
                let requested = if pod["spec"]["securityContext"]["seLinuxChangePolicy"] == "Recursive" {
                    None
                } else {
                    super::selinux::volume_label(pod, &dir, s(volume, "/name"), true).map_err(|e| e.to_string())?
                };
                let message = csi.exclusive_error(&pv_obj, owner, uid, requested.as_deref()).await.map_err(|e| e.to_string())?;
                self.pod_event(ns, s(pod, "/metadata/name"), uid, "Warning", "FailedMount", message.clone()).await;
                return Err(message);
            }
            let inputs = self.csi_inputs(pod, s(volume, "/name"), Some(&binding)).await?;
            let path = match csi.publish(pod, &pv_obj, &inputs, read_only).await {
                Err(error) if error.is::<super::csi::selinux::Conflict>() => {
                    let message = format!("{error} {pv}");
                    self.pod_event(ns, s(pod, "/metadata/name"), uid, "Warning", "FailedMount", message.clone()).await;
                    return Err(message);
                }
                result => result.map_err(|e| e.to_string())?,
            };
            self.track_claim(uid, crate::obs::node::ClaimRef {
                namespace: ns.to_string(), claim: claim.to_string(), path: path.clone(),
                capacity: capacity.map(|c| c as u64), usage: None, block,
            });
            let prepared = if block {
                Prepared::CsiBlock { path, read_only, claim: Some(binding) }
            } else {
                Prepared::Csi { path, read_only, claim: Some(binding), republish_at: next_republish(&inputs) }
            };
            return Ok(prepared);
        }
        // Keep the administrator-attached SELinux RWOP backend distinct.
        #[cfg(target_os = "linux")]
        if pv_obj["spec"]["iscsi"].is_object() && !csi::read_write_once_pod(&pvc) {
            let target = iscsi_binding(&pv_obj, &pvc, &self.current_volume_node().await?)?;
            return self.publish_iscsi(pod, s(volume, "/name"), target, Some(binding), block).await;
        }
        if block || csi::volume_mode(&pvc) == "Block" {
            #[cfg(target_os = "linux")]
            if self.runtime().scheme() == "crun" && pv_obj["spec"]["local"].is_object() {
                let path = local_block_source(&pv_obj, &pvc, &self.current_volume_node().await?)?.to_owned();
                let dir = self.config().root_dir.join("pods").join(uid);
                let pv_uid = binding.pv_uid.clone();
                let reservation = super::local_media::block::reserve(&dir).map_err(|e| format!("{e:#}"))?;
                let raw = tokio::task::spawn_blocking(move || super::local_media::Raw::open(&dir, &pv_uid, &path, reservation))
                    .await.map_err(|e| e.to_string())?.map_err(|e| format!("{e:#}"))?;
                return Ok(Prepared::LocalBlock { raw, claim: binding });
            }
            self.pod_event(ns, s(pod, "/metadata/name"), uid, "Warning", "FailedMount",
                "Unable to attach or mount volumes: raw block volumes require a registered crun device or CSI".into()).await;
            return Err(format!("raw block volume {pv:?} requires a CSI driver or a registered local crun device"));
        }
        let volume_node = self.current_volume_node().await?;
        let backing = local_mount_source(&pv_obj, &pvc, &volume_node)?;
        #[cfg(target_os = "linux")]
        if let Backing::Path { path, .. } = &backing
            && pv_obj["spec"]["local"].is_object()
            && std::fs::symlink_metadata(path).is_ok_and(|m| std::os::unix::fs::FileTypeExt::is_block_device(&m.file_type()))
            && (!super::selinux::enabled() || super::local_media::has_record(&self.config().root_dir, path)
                .map_err(|e| e.to_string())?)
        {
            if self.runtime().scheme() != "crun" || local_volume::recorded_volume_uid(&pvc) != binding.pv_uid
                || !super::registered::component(uid) || util::is_deleting(&pv_obj) || util::is_deleting(&pvc) {
                return Err("local filesystem requires a live crun binding".into());
            }
            let cancel = self.workers.lock().unwrap().get_mut(uid)
                .map(|worker| worker.cancel_boot.get_or_insert_with(|| tokio::sync::watch::channel(false).0).subscribe())
                .ok_or("local volume Pod worker is gone")?;
            let dir = self.config().root_dir.join("pods").join(uid);
            let name = s(volume, "/name").to_owned();
            let path = PathBuf::from(path);
            let group = filesystem_group(pod, read_only)?;
            let pv_uid = binding.pv_uid.clone();
            let context = if super::selinux::enabled() {
                if pod["spec"]["securityContext"]["seLinuxChangePolicy"] == "Recursive" {
                    return Err("registered devices require SELinux mount labeling".into());
                }
                super::selinux::volume_label(pod, &dir, &name, false).map_err(|e| e.to_string())?
            } else {
                None
            };
            let publication = tokio::task::spawn_blocking(move ||
                super::local_media::filesystem::publish(&dir, &name, &pv_uid, &path, read_only, group, context, cancel))
                .await.map_err(|e| e.to_string())?.map_err(|e| format!("{e:#}"))?;
            self.track_claim(uid, crate::obs::node::ClaimRef { namespace: ns.to_string(), claim: claim.to_string(),
                path: publication.target.clone(), capacity: capacity.map(|c| c as u64), usage: None, block: false });
            return Ok(Prepared::Media { publication, claim: Some(binding) });
        }
        if pv_obj["spec"]["local"]["fsType"] == "ext4" {
            return Err("explicit ext4 requires an assigned local block device".into());
        }
        #[cfg(target_os = "linux")]
        if matches!(self.runtime().scheme(), "crun" | "containerd") && super::selinux::enabled() {
            let device = match &backing {
                Backing::Iscsi(target) if csi::read_write_once_pod(&pvc) => {
                    binding.read_only |= target.read_only;
                    Some(super::local_device::Source::Iscsi(target.clone()))
                }
                Backing::Path { path, .. } if pv_obj["spec"]["local"].is_object()
                    && std::fs::symlink_metadata(path).is_ok_and(|m| std::os::unix::fs::FileTypeExt::is_block_device(&m.file_type())) =>
                    Some(super::local_device::Source::Local(PathBuf::from(path))),
                _ => None,
            };
            if let Some(device) = device {
                let name = s(volume, "/name").to_owned();
                let dir = self.config().root_dir.join("pods").join(uid);
                let label = super::selinux::volume_label(pod, &dir, &name, false)
                    .map_err(|e| e.to_string())?.ok_or("registered device requires a container file label")?;
                if pod["spec"]["securityContext"]["seLinuxChangePolicy"] == "Recursive" {
                    return Err("registered devices require SELinux mount labeling".into());
                }
                let read_only = binding.read_only;
                let group = filesystem_group(pod, read_only)?;
                let pv_uid = binding.pv_uid.clone();
                let publication = tokio::task::spawn_blocking(move ||
                    super::local_device::publish(&dir, &name, &pv_uid, device, label, read_only, group))
                    .await.map_err(|e| e.to_string())?.map_err(|e| format!("{e:#}"))?;
                self.track_claim(uid, crate::obs::node::ClaimRef { namespace: ns.to_string(), claim: claim.to_string(),
                    path: publication.target.clone(), capacity: capacity.map(|c| c as u64), usage: None, block: false });
                return Ok(Prepared::Device { publication, claim: binding });
            }
        }
        let (prepared, data) = match backing {
            Backing::Iscsi(_) => return Err("registered iSCSI requires a dedicated RWOP device on an SELinux worker".into()),
            Backing::Managed(_) => {
                let v = pv_volume_name(pv);
                let fresh = self.runtime().ensure_volume(&v, HashMap::from([("litek8s.pv".to_string(), pv.to_string())]))
                    .await.map_err(|e| format!("{e:#}"))?;
                let data = self.runtime().volume_path(&v);
                (Prepared::Named { volume: v, fresh, claim: Some(binding), read_only: false }, data)
            }
            Backing::LegacyRuntime => {
                let v = pv_volume_name(pv);
                let data = self.existing_legacy_volume(pv, &v).await?;
                (Prepared::Named { volume: v, fresh: false, claim: Some(binding), read_only: false }, data)
            }
            #[cfg(not(target_os = "linux"))]
            Backing::Nfs(_) => return Err("registered NFS exports require Linux".into()),
            #[cfg(target_os = "linux")]
            Backing::Nfs(export) => {
                let auth = super::nfs::Authorization::Claim {
                    uid: &binding.pv_uid, exclusive: csi::read_write_once_pod(&pvc),
                };
                let publication = self.publish_nfs(pod, s(volume, "/name"), auth, export, read_only).await?;
                binding.read_only = publication.read_only;
                // The local usage collector must never walk or stat a remote export.
                (Prepared::Nfs { publication, claim: Some(binding) }, None)
            }
            Backing::UnselectedLocal => unreachable!("local_mount_source rejects unselected backing"),
            Backing::Path { path, host_path_type } => {
                let host_path_type = static_host_path_type(&pv_obj, host_path_type);
                let runtime = self.runtime().scheme();
                prepare_static_mount(runtime, path, host_path_type)?;
                let data = (runtime != "docker").then(|| PathBuf::from(path));
                #[cfg(target_os = "linux")]
                let lease = if host_path_type.is_none() && mounted_volume_names(pod).contains(s(volume, "/name")) {
                    let group = filesystem_group(pod, read_only)?;
                    let mounts = self.local_mounts.clone();
                    let directory = PathBuf::from(path);
                    Some(tokio::task::spawn_blocking(move || mounts.prepare(&directory, group)).await
                        .map_err(|e| format!("prepare local volume: {e}"))?
                        .map_err(|e| format!("prepare local volume {pv:?}: {e:#}"))?)
                } else {
                    None
                };
                let prepared = Prepared::Static {
                    #[cfg(target_os = "linux")]
                    lease,
                    path: path.to_string(),
                    host_path_type: host_path_type.map(str::to_string),
                    claim: binding,
                };
                (prepared, data)
            }
        };
        if let Some(path) = data {
            self.track_claim(uid, crate::obs::node::ClaimRef { namespace: ns.to_string(), claim: claim.to_string(), path, capacity: capacity.map(|c| c as u64), usage: None, block });
        }
        Ok(prepared)
    }

    /// Only retain a short-name scratch volume for its recorded full UID.
    async fn legacy_scratch(&self, uid: &str, volume: &str) -> Result<Option<String>, String> {
        let expected = empty_dir_volume(uid, volume);
        let names = match self.runtime().list_volumes(&format!("{LABEL_POD_UID}={uid}")).await {
            Ok(names) => names,
            Err(error) if error.chain().any(|cause| cause.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)) => Vec::new(),
            Err(error) => return Err(format!("{error:#}")),
        };
        Ok(names.into_iter().find(|name| name == &expected))
    }

    async fn scratch_volume(&self, uid: &str, name: &str, microvm: bool) -> Result<String, String> {
        if !microvm {
            return Ok(empty_dir_volume(uid, name));
        }
        // Avoid scanning every volume's labels on a node with no legacy entry.
        if let Some(old) = self.runtime().volume_path(&empty_dir_volume(uid, name))
            && !old.try_exists().map_err(|error| error.to_string())? {
            return Ok(microvm_empty_dir_volume(uid, name));
        }
        Ok(self.legacy_scratch(uid, name).await?.unwrap_or_else(|| microvm_empty_dir_volume(uid, name)))
    }

    /// Prepare volumes for `pod`; errors read like the kubelet's
    /// (they end up in the pod's waiting reason).
    pub(crate) async fn prepare_volumes(&self, pod: &Value, pod_dir: &Path, node: &Value, microvm: bool) -> Result<HashMap<String, Prepared>, String> {
        let ns = s(pod, "/metadata/namespace");
        let uid = s(pod, "/metadata/uid");
        let fs_group = pod.pointer("/spec/securityContext/fsGroup").and_then(Value::as_u64).map(|g| g as u32);
        let mounted = mounted_volume_names(pod);
        let defined = pod.pointer("/spec/volumes").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
        if let Some(name) = mounted.iter().find(|name| !defined.iter().any(|volume| s(volume, "/name") == name.as_str())) {
            return Err(format!("volume \"{name}\" not found"));
        }
        let mut out = HashMap::new();
        for volume in defined {
            let name = s(volume, "/name").to_string();
            if !volume["iscsi"].is_null() {
                if microvm || volume.as_object().is_none_or(|fields| fields.iter()
                    .any(|(k, v)| k != "name" && k != "iscsi" && !v.is_null())) {
                    return Err(format!("invalid iscsi volume {name:?}"));
                }
                if !mounted.contains(&name) { continue; }
                check_volume_mode(pod, &name, "Filesystem")?;
                #[cfg(not(target_os = "linux"))]
                return Err(format!("iscsi volume {name:?} requires Linux"));
                #[cfg(target_os = "linux")]
                {
                    let target = local_volume::IscsiTarget::source(&volume["iscsi"], false)
                        .ok_or_else(|| format!("invalid iscsi volume {name:?}: require one IPv4 portal, IQN, LUN 0–255, default interface, no CHAP or multipath and default or ext4 filesystem"))?;
                    let prepared = self.publish_iscsi(pod, &name, target, None, false).await?;
                    out.insert(name, prepared);
                    continue;
                }
            }
            // Registry I/O runs separately so Pod deletion can cancel setup.
            if volume.get("image").is_some_and(|source| !source.is_null()) {
                continue;
            }
            // A declaration alone must not publish a CSI volume or claim.
            // An ephemeral container can request it on a later preparation.
            if !mounted.contains(&name) && (!volume["csi"].is_null() || !volume["persistentVolumeClaim"].is_null() || !volume["ephemeral"].is_null()) {
                continue;
            }
            if !volume["nfs"].is_null() {
                if !mounted.contains(&name) {
                    continue;
                }
                check_volume_mode(pod, &name, "Filesystem")?;
                if microvm || volume.as_object().is_none_or(|fields| fields.iter()
                    .any(|(k, v)| k != "name" && k != "nfs" && !v.is_null())) {
                    return Err(format!("invalid nfs volume {name:?}"));
                }
                #[cfg(not(target_os = "linux"))]
                return Err(format!("nfs volume {name:?} requires Linux"));
                #[cfg(target_os = "linux")]
                {
                    let export = local_volume::NfsExport::source(&volume["nfs"])
                        .ok_or_else(|| format!("invalid nfs volume {name:?}"))?;
                    let auth = super::nfs::Authorization::Inline { namespace: ns };
                    let publication = self.publish_nfs(pod, &name, auth, export, false).await?;
                    out.insert(name, Prepared::Nfs { publication, claim: None });
                    continue;
                }
            }
            let dir = pod_dir.join("volumes").join(&name);
            let default_mode = |src: &Value| src.get("defaultMode").and_then(Value::as_u64).map(|m| m as u32).unwrap_or(0o644);
            let prepared = if let Some(ed) = volume.get("emptyDir").filter(|source| !source.is_null()) {
                if microvm && s(ed, "/medium") == "Memory" {
                    Prepared::GuestMemory { size_limit: memory_empty_dir_limit(&pod["spec"], ed)?, fs_group }
                } else {
                    let v = self.scratch_volume(uid, &name, microvm).await?;
                    let mut labels = HashMap::from([(LABEL_POD_UID.to_string(), uid.to_string()), (super::runtime::LABEL_NODE.to_string(), self.config().node_name.clone())]);
                    if !microvm {
                        empty_dir_labels(&mut labels, ed, fs_group)?;
                        if super::selinux::enabled() && matches!(self.runtime().scheme(), "crun" | "containerd") {
                            labels.insert(super::runtime::LABEL_EMPTY_DIR_PUBLISH.into(), "true".into());
                        }
                    }
                    let fresh = self
                        .runtime()
                        .ensure_volume(&v, labels)
                        .await
                        .map_err(|e| format!("{e:#}"))?;
                    Prepared::Named { volume: v, fresh, claim: None, read_only: false }
                }
            } else if let Some(claim) = csi::claim_name(pod, volume) {
                self.prepare_claim_volume(pod, volume, &claim, microvm).await
                    .map_err(|err| if volume["ephemeral"].is_null() { err } else { format!("ephemeral volume {name:?}: {err}") })?
            } else if let Some(source) = volume.get("csi").filter(|source| !source.is_null()) {
                // A Pod that already has the pre-publication scratch volume keeps
                // that one store until teardown. Publishing beside it would split
                // the same UID onto new storage at the next container start.
                // Drivers with VOLUME_MOUNT_GROUP receive fsGroup at publish.
                if let Some(volume) = self.legacy_scratch(uid, &name).await? {
                    // The lookup above is the Pod UID label plus the legacy
                    // name. Carry the source readOnly into the same store so
                    // a later container does not mount it writable.
                    let read_only = source.get("readOnly").and_then(Value::as_bool) == Some(true);
                    Prepared::Named { volume, fresh: false, claim: None, read_only }
                } else {
                    let csi = self.csi.as_ref().ok_or("CSI is disabled on this node")?;
                    let inputs = self.csi_inputs(pod, &name, None).await?;
                    let path = csi.publish_inline(pod, &name, source, &inputs).await.map_err(|e| e.to_string())?;
                    let read_only = source.get("readOnly").and_then(Value::as_bool) == Some(true);
                    Prepared::Csi { path, read_only, claim: None, republish_at: next_republish(&inputs) }
                }
            } else if let Some(path) = volume.pointer("/hostPath/path").and_then(Value::as_str) {
                // Where containers see this host's files (crun): the
                // kubelet's type checks, and DirectoryOrCreate/FileOrCreate.
                if matches!(self.runtime().scheme(), "crun" | "containerd") {
                    host_path_type(Path::new(path), s(volume, "/hostPath/type"))?;
                }
                Prepared::HostPath(path.to_string())
            } else if let Some(src) = volume.get("configMap").filter(|source| !source.is_null()) {
                let stage = begin_write(&dir)?;
                let cm_name = s(src, "/name");
                let optional = src.get("optional").and_then(Value::as_bool) == Some(true);
                match self.lookup_for_pod(pod, "configmaps", ns, cm_name).await? {
                    Some(cm) => project(stage.path(), &object_data(&cm, false), src.get("items"), default_mode(src), optional, &format!("configmap {cm_name}"))?,
                    None if optional => {}
                    None => return Err(format!("configmap \"{cm_name}\" not found")),
                }
                publish_projection(&dir, stage, fs_group, self.projection_label(pod, pod_dir, &name, microvm)?).await?;
                Prepared::Dir(dir)
            } else if let Some(src) = volume.get("secret").filter(|source| !source.is_null()) {
                let stage = begin_write(&dir)?;
                let secret_name = s(src, "/secretName");
                let optional = src.get("optional").and_then(Value::as_bool) == Some(true);
                match self.lookup_for_pod(pod, "secrets", ns, secret_name).await? {
                    Some(sec) => project(stage.path(), &object_data(&sec, true), src.get("items"), default_mode(src), optional, &format!("secret {secret_name}"))?,
                    None if optional => {}
                    None => return Err(format!("secret \"{secret_name}\" not found")),
                }
                publish_projection(&dir, stage, fs_group, self.projection_label(pod, pod_dir, &name, microvm)?).await?;
                Prepared::Dir(dir)
            } else if let Some(src) = volume.get("downwardAPI").filter(|source| !source.is_null()) {
                let stage = begin_write(&dir)?;
                self.write_downward(stage.path(), pod, src.get("items"), default_mode(src), node)?;
                publish_projection(&dir, stage, fs_group, self.projection_label(pod, pod_dir, &name, microvm)?).await?;
                Prepared::Dir(dir)
            } else if let Some(src) = volume.get("projected").filter(|source| !source.is_null()) {
                self.prepare_projected(pod, pod_dir, &name, src, node, fs_group, microvm).await?;
                Prepared::Dir(dir)
            } else {
                if microvm {
                    return Err(format!("microVM volume {name:?} requires a supported filesystem source"));
                }
                // Only a volume with no source defaults to emptyDir. Never let
                // a successful local write stand in for a requested backend.
                if let Some((source, _)) = volume.as_object().and_then(|fields| {
                    fields.iter().find(|(key, value)| key.as_str() != "name" && !value.is_null())
                }) {
                    if !mounted.contains(&name) {
                        continue;
                    }
                    return Err(format!("volume {name:?} has unsupported source {source:?}"));
                }
                let v = empty_dir_volume(uid, &name);
                let fresh = self
                    .runtime()
                    .ensure_volume(&v, HashMap::from([(LABEL_POD_UID.to_string(), uid.to_string()), (super::runtime::LABEL_NODE.to_string(), self.config().node_name.clone())]))
                    .await
                    .map_err(|e| format!("{e:#}"))?;
                Prepared::Named { volume: v, fresh, claim: None, read_only: false }
            };
            if !microvm && super::selinux::enabled() && matches!(self.runtime().scheme(), "crun" | "containerd") {
                let root = match &prepared {
                    Prepared::Named { volume, .. } => self.runtime().volume_path(volume),
                    #[cfg(target_os = "linux")]
                    Prepared::Static { path, host_path_type: None, lease: Some(_), .. } => Some(PathBuf::from(path)),
                    _ => None,
                };
                if let Some(root) = root && let Some(label) = super::selinux::volume_label(pod, pod_dir, &name, false)
                    .map_err(|e| format!("{e:#}"))? {
                    #[cfg(target_os = "linux")]
                    let local = match &prepared {
                        Prepared::Static { lease: Some(lease), .. } => Some((pod_dir.to_owned(), Some((lease.clone(), name.clone())))),
                        Prepared::Named { claim: Some(_), .. } => Some((pod_dir.to_owned(), None)),
                        _ => None,
                    };
                    tokio::task::spawn_blocking(move || {
                        #[cfg(target_os = "linux")]
                        if let Some((dir, lease)) = local {
                            use std::os::unix::fs::OpenOptionsExt;
                            let mut options = std::fs::OpenOptions::new();
                            let flags = libc::O_DIRECTORY | if lease.is_none() { libc::O_NOFOLLOW } else { 0 };
                            let file = options.read(true).custom_flags(flags).open(root)?;
                            if let Some((lease, name)) = lease {
                                anyhow::ensure!(lease.matches_file(&file), "local volume directory changed");
                                super::selinux::local_volume(&file, &dir, &label, false)?;
                                return super::selinux::publish_local(file, &dir, &name);
                            }
                            return super::selinux::local_volume(&file, &dir, &label, true);
                        }
                        super::selinux::relabel(&root, &label)
                    }).await
                        .map_err(|e| e.to_string())?.map_err(|e| format!("{e:#}"))?;
                }
            }
            out.insert(name, prepared);
        }
        Ok(out)
    }

    fn projection_label(&self, pod: &Value, pod_dir: &Path, name: &str, microvm: bool) -> Result<Option<String>, String> {
        if microvm || !super::selinux::enabled() || !matches!(self.runtime().scheme(), "crun" | "containerd") {
            return Ok(None);
        }
        super::selinux::volume_label(pod, pod_dir, name, false).map_err(|e| format!("{e:#}"))
    }

    #[allow(clippy::too_many_arguments)]
    async fn prepare_projected(
        &self, pod: &Value, pod_dir: &Path, name: &str, source: &Value, node: &Value, fs_group: Option<u32>, microvm: bool,
    ) -> Result<(), String> {
        let dir = pod_dir.join("volumes").join(name);
        let stage = begin_write(&dir)?;
        let mode = source.get("defaultMode").and_then(Value::as_u64).unwrap_or(0o644) as u32;
        let due = self.write_projected(stage.path(), pod, pod_dir, name, source, mode, node).await?;
        publish_projection(&dir, stage, fs_group, self.projection_label(pod, pod_dir, name, microvm)?).await?;
        if let Some(due) = due {
            let path = pod_dir.join("token-refresh");
            std::fs::create_dir_all(&path).map_err(|error| error.to_string())?;
            crate::kube::server::write_private(&path.join(name), due.to_string().as_bytes())
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    /// Reconcile only projected volumes with tokens due for renewal. Each
    /// volume remains on its last successfully published version on failure.
    pub(super) async fn refresh_tokens(&self, pod: &Value, pod_dir: &Path, node: &Value, now: i64, microvm: bool) -> Option<i64> {
        let mut next = None;
        let fs_group = pod.pointer("/spec/securityContext/fsGroup").and_then(Value::as_u64).map(|g| g as u32);
        for volume in pod.pointer("/spec/volumes").and_then(Value::as_array).into_iter().flatten() {
            let Some(projection) = volume.get("projected") else { continue };
            if !projection.get("sources").and_then(Value::as_array).into_iter().flatten()
                .any(|source| source.get("serviceAccountToken").is_some())
            {
                continue;
            }
            let name = s(volume, "/name");
            let path = pod_dir.join("token-refresh").join(name);
            let read_due = || std::fs::read_to_string(&path).ok().and_then(|text| text.parse::<i64>().ok());
            let mut due = read_due().unwrap_or(now);
            if due <= now {
                due = match self.prepare_projected(pod, pod_dir, name, projection, node, fs_group, microvm).await {
                    Ok(()) => read_due().filter(|due| *due > now).unwrap_or(now + 5),
                    Err(_) => now + 5,
                };
            }
            next = Some(next.map_or(due, |previous: i64| previous.min(due)));
        }
        next
    }

    /// The files of a `projected` volume, written to `stage`.
    #[allow(clippy::too_many_arguments)]
    async fn write_projected(&self, stage: &Path, pod: &Value, pod_dir: &Path, volume: &str, src: &Value, mode: u32, node: &Value) -> Result<Option<i64>, String> {
        let mut renew_at = None;
        let ns = s(pod, "/metadata/namespace");
        let stage = stage.to_path_buf();
        // The kubelet applies the same ownership and mode to tokens,
        // PodCertificate files and trust bundles, including during rotation.
        let credential = |path: &str, data: &[u8]| {
            if matches!(self.runtime().scheme(), "crun" | "containerd") {
                write_credential(&stage, path, data, mode, pod)
            } else {
                // Docker Desktop owns the mapping between host and VM users.
                write_file(&stage, path, data, mode)
            }
        };
        for (i, source) in src.get("sources").and_then(Value::as_array).into_iter().flatten().enumerate() {
            if let Some(cm) = source.get("configMap") {
                let cm_name = s(cm, "/name");
                let optional = cm.get("optional").and_then(Value::as_bool) == Some(true);
                match self.lookup_for_pod(pod, "configmaps", ns, cm_name).await? {
                    Some(obj) => project(&stage, &object_data(&obj, false), cm.get("items"), mode, optional, &format!("configmap {cm_name}"))?,
                    None if optional => {}
                    None => return Err(format!("configmap \"{cm_name}\" not found")),
                }
            } else if let Some(sec) = source.get("secret") {
                let sec_name = s(sec, "/name");
                let optional = sec.get("optional").and_then(Value::as_bool) == Some(true);
                match self.lookup_for_pod(pod, "secrets", ns, sec_name).await? {
                    Some(obj) => project(&stage, &object_data(&obj, true), sec.get("items"), mode, optional, &format!("secret {sec_name}"))?,
                    None if optional => {}
                    None => return Err(format!("secret \"{sec_name}\" not found")),
                }
            } else if let Some(da) = source.get("downwardAPI") {
                self.write_downward(&stage, pod, da.get("items"), mode, node)?;
            } else if let Some(tok) = source.get("serviceAccountToken") {
                let sa = s(pod, "/spec/serviceAccountName");
                let request = serde_json::json!({
                    "sa": if sa.is_empty() { "default" } else { sa },
                    "pod": s(pod, "/metadata/name"),
                    "audience": s(tok, "/audience"),
                    "expirationSeconds": tok.get("expirationSeconds").and_then(Value::as_i64),
                })
                .to_string();
                let token = self
                    .lookup_for_pod(pod, "token", ns, &request)
                    .await?
                    .and_then(|t| t.get("token").and_then(Value::as_str).map(str::to_string))
                    .ok_or("failed to get a service account token")?;
                let path = tok.get("path").and_then(Value::as_str).unwrap_or("token");
                credential(path, token.as_bytes())?;
                let due = projected_token_due(&token).unwrap_or_else(|| chrono::Utc::now().timestamp() + 300);
                renew_at = Some(renew_at.map_or(due, |previous: i64| previous.min(due)));

            } else if let Some(pc) = source.get("podCertificate") {
                let now = chrono::Utc::now().timestamp();
                let issued = super::podcert::ensure(&LinkPcrApi(self, pod), pod_dir, pod, &format!("{volume}-{i}"), pc, now).await?;
                let path = |field: &str| pc.get(field).and_then(Value::as_str).filter(|p| !p.is_empty());
                if let Some(p) = path("credentialBundlePath") {
                    credential(p, format!("{}{}", issued.key_pem, issued.chain_pem).as_bytes())?;
                }
                if let Some(p) = path("keyPath") {
                    credential(p, issued.key_pem.as_bytes())?;
                }
                if let Some(p) = path("certificateChainPath") {
                    credential(p, issued.chain_pem.as_bytes())?;
                }
            } else if let Some(ctb) = source.get("clusterTrustBundle") {
                let optional = ctb.get("optional").and_then(Value::as_bool) == Some(true);
                let reply = self
                    .lookup_for_pod(pod, "clustertrustbundles", "", &ctb.to_string())
                    .await?
                    .ok_or("the API server does not serve ClusterTrustBundles to this node (upgrade litek8s)")?;
                let bundles = reply.get("bundles").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
                let pem = super::podcert::merge_bundles(bundles);
                if pem.is_empty() && !optional {
                    return Err(match ctb.get("name").and_then(Value::as_str) {
                        Some(n) => format!("clustertrustbundle \"{n}\" not found"),
                        None => format!("no ClusterTrustBundle for signer \"{}\" matches the label selector", s(ctb, "/signerName")),
                    });
                }
                credential(s(ctb, "/path"), pem.as_bytes())?;
            }
        }
        Ok(renew_at)
    }

    /// Keep the primary address first for singular fieldRefs and Pod status.
    pub(super) fn host_ips(&self) -> Vec<&str> {
        let primary = self.config().node_ip.as_str();
        let addresses = self.config().node.pointer("/status/addresses")
            .and_then(Value::as_array).into_iter().flatten()
            .filter(|a| a["type"] == "InternalIP")
            .filter_map(|a| a["address"].as_str())
            .filter(|ip| !ip.is_empty() && *ip != primary);
        std::iter::once(primary).chain(addresses).collect()
    }

    fn write_downward(&self, dir: &Path, pod: &Value, items: Option<&Value>, mode: u32, node: &Value) -> Result<(), String> {
        let host_ips = self.host_ips();
        for item in items.and_then(Value::as_array).into_iter().flatten() {
            let path = s(item, "/path");
            let value = if let Some(f) = item.pointer("/fieldRef/fieldPath").and_then(Value::as_str) {
                field_ref(pod, f, &[], &host_ips).unwrap_or_default()
            } else if let Some(r) = item.get("resourceFieldRef") {
                resource_ref(pod, s(r, "/containerName"), s(r, "/resource"), r.get("divisor"), node, &Value::Null)
            } else {
                continue;
            };
            let item_mode = item.get("mode").and_then(Value::as_u64).map(|m| m as u32).unwrap_or(mode);
            write_file(dir, path, value.as_bytes(), item_mode)?;
        }
        Ok(())
    }
}

fn projected_token_due(token: &str) -> Option<i64> {
    let claims = crate::kube::token_auth::unverified_claims(token)?;
    let issued = claims["iat"].as_i64()?;
    let expires = claims["exp"].as_i64()?;
    let lifetime = expires.checked_sub(issued)?.max(1);
    let rotation = lifetime.saturating_mul(4) / 5;
    Some(issued.saturating_add(rotation.min(86_400)))
}

/// Start writing a new version of a projected volume: a fresh hidden
/// directory next to the current one (the kubelet's atomic writer layout).
fn begin_write(dir: &Path) -> Result<tempfile::TempDir, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("failed to create {}: {e}", dir.display()))?;
    let stamp = chrono::Utc::now().format("..%Y_%m_%d_%H_%M_%S.%f_").to_string();
    tempfile::Builder::new().prefix(&stamp).tempdir_in(dir)
        .map_err(|e| format!("failed to stage projection in {}: {e}", dir.display()))
}

// Include token refreshes, which run without the normal volume setup pass.
// The generic walker deliberately skips symlinks. Only the atomic writer
// knows which links it owns and can label them before publishing them.
async fn publish_projection(dir: &Path, stage: tempfile::TempDir, group: Option<u32>, label: Option<String>) -> Result<(), String> {
    if let Some(label) = label {
        let root = dir.to_owned();
        let label = tokio::task::spawn_blocking(move || {
            super::selinux::relabel(&root, &label).map(|()| label)
        }).await.map_err(|e| e.to_string())?.map_err(|e| format!("{e:#}"))?;
        publish(dir, stage, group, Some(&|link| super::selinux::label_projection_link(link, &label)))
    } else {
        publish(dir, stage, group, None)
    }
}

/// Switch the volume to `stage` atomically: `..data` points at it and every
/// top-level entry is a symlink through `..data`, as the kubelet lays it
/// out (some charts look for those symlinks). Containers keep the volume
/// directory bind-mounted, so they see the switch.
fn publish(
    dir: &Path, version: tempfile::TempDir, fs_group: Option<u32>,
    label_link: Option<&dyn Fn(&Path) -> anyhow::Result<()>>,
) -> Result<(), String> {
    use std::os::unix::fs::symlink;
    let stage = version.path();
    let io = |e: std::io::Error| format!("failed to update volume {}: {e}", dir.display());
    if let Some(gid) = fs_group {
        apply_fs_group(stage, gid);
    }
    let _ = std::fs::set_permissions(stage, std::fs::Permissions::from_mode(0o755));
    let stage_name = stage.file_name().unwrap_or_default().to_string_lossy().to_string();
    let entries: Vec<String> = std::fs::read_dir(stage)
        .map_err(io)?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    if entries.iter().any(|name| name.starts_with("..")) {
        return Err("reserved projection entry".into());
    }
    let tmp = dir.join("..data_tmp");
    let _ = std::fs::remove_file(&tmp);
    let install = |target: &str, link: &Path| -> Result<(), String> {
        symlink(target, &tmp).map_err(io)?;
        let result = label_link.map_or(Ok(()), |apply| apply(&tmp).map_err(|e| format!("{e:#}")))
            .and_then(|()| std::fs::rename(&tmp, link).map_err(io));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    };
    for name in &entries {
        let link = dir.join(name);
        match std::fs::symlink_metadata(&link) {
            Ok(m) if m.file_type().is_symlink() => {
                if label_link.is_none() { continue; }
                // Replace a link left by an older worker without touching its target.
            }
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(&link).map_err(io)?,
            Ok(_) => std::fs::remove_file(&link).map_err(io)?,
            Err(_) => {}
        }
        install(&format!("..data/{name}"), &link)?;
    }
    install(&stage_name, &dir.join("..data"))?;
    // Only a committed version survives an error or cancellation.
    let _ = version.keep();
    // Drop entries and versions that are no longer current.
    for entry in std::fs::read_dir(dir).map_err(io)?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        if name == "..data" || name == stage_name || entries.contains(&name) {
            continue;
        }
        if name.starts_with("..") && path.is_dir() && !path.is_symlink() {
            let _ = std::fs::remove_dir_all(&path);
        } else if path.is_symlink() || !name.starts_with("..") {
            let _ = std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir_all(&path));
        }
    }
    Ok(())
}

/// Give the pod's `fsGroup` access the way the kubelet does for these
/// read-only volumes (`SetVolumeOwnership`): group ownership, plus read for
/// owner and group (`0440`; directories `2550`), so a `defaultMode: 0600`
/// file is readable by the pod's group. Where the agent may not change
/// ownership (not root), the group's permissions are granted to owner and
/// others as well.
fn apply_fs_group(dir: &Path, gid: u32) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        let mask = if meta.is_dir() { 0o2550 } else { 0o440 };
        let mode = (meta.permissions().mode() & 0o7777) | mask;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode));
        if std::os::unix::fs::MetadataExt::gid(&meta) != gid && std::os::unix::fs::chown(&path, None, Some(gid)).is_err() {
            // Owner too: VM-backed Docker shows bind-mounted files as
            // owned by whoever reads them (so there, owner bits suffice).
            let group = (mode >> 3) & 0o7;
            let widened = if cfg!(target_os = "linux") { mode | (group << 6) | group } else { mode | (group << 6) };
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(widened));
        }
        if meta.is_dir() {
            apply_fs_group(&path, gid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_empty_dir_uses_the_smaller_volume_or_effective_pod_limit() {
        use serde_json::json;

        const MIB: u64 = 1_048_576;
        let pod = json!({
            "initContainers": [
                {"restartPolicy": "Always", "resources": {"limits": {"memory": "8Mi"}}},
                {"resources": {"limits": {"memory": "40Mi"}}}
            ],
            "containers": [{"resources": {"limits": {"memory": "32Mi"}}}]
        });
        assert_eq!(memory_empty_dir_limit(&pod, &json!({"sizeLimit": "20Mi"})), Ok(Some(20 * MIB)));
        assert_eq!(memory_empty_dir_limit(&pod, &json!({"sizeLimit": "60Mi"})), Ok(Some(48 * MIB)));
        assert_eq!(memory_empty_dir_limit(&pod, &json!({"sizeLimit": "0"})), Ok(Some(48 * MIB)));
        assert_eq!(memory_empty_dir_limit(&json!({}), &json!({})), Ok(None));
        assert!(memory_empty_dir_limit(&pod, &json!({"sizeLimit": "-10Mi"})).is_err());
    }

    #[tokio::test]
    async fn memory_empty_dir_in_a_microvm_never_allocates_a_host_volume() -> anyhow::Result<()> {
        use serde_json::json;
        use crate::kube::agent::{AgentConfig, podcert_e2e::FakeRuntime};

        let dir = tempfile::tempdir()?;
        let node = json!({"metadata": {"name": "worker"}});
        let pod = json!({
            "metadata": {"uid": "pod-uid", "name": "app", "namespace": "default"},
            "spec": {
                "securityContext": {"fsGroup": 123},
                "volumes": [
                    {"name": "scratch", "emptyDir": {"medium": "Memory", "sizeLimit": "4Mi"}},
                    {"name": "disk", "emptyDir": {}}
                ]
            }
        });
        let agent = Agent::new(FakeRuntime::default(), AgentConfig {
            node_name: "worker".into(), root_dir: dir.path().to_owned(), node: node.clone(), node_ip: "10.0.0.5".into(),
            devices: Default::default(), enable_csi: false, enable_dra: false, service_dataplane: Default::default(),
        });
        let pod_dir = dir.path().join("pods/pod-uid");
        let prepared = agent.prepare_volumes(&pod, &pod_dir, &node, true).await.map_err(anyhow::Error::msg)?;
        assert!(matches!(prepared["scratch"], Prepared::GuestMemory { size_limit: Some(4_194_304), fs_group: Some(123) }));
        assert_eq!(*agent.runtime().ensured.lock().unwrap(), [microvm_empty_dir_volume("pod-uid", "disk")]);
        let prepared = agent.prepare_volumes(&pod, &pod_dir, &node, false).await.map_err(anyhow::Error::msg)?;
        assert!(matches!(prepared["scratch"], Prepared::Named { .. }));
        assert!(agent.runtime().ensured.lock().unwrap().contains(&empty_dir_volume("pod-uid", "scratch")));
        Ok(())
    }

    #[tokio::test]
    async fn microvm_disk_scratch_preserves_owned_legacy_volumes_and_separates_uid_prefixes() {
        let root = tempfile::tempdir().unwrap();
        let agent = agent_with(Default::default(), &root);
        let first = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
        let second = "81136c6b-0887-48f0-b46b-a924ade07df1";
        let pod = |uid: &str| json!({
            "metadata": {"uid": uid, "name": "app", "namespace": "demo"},
            "spec": {"volumes": [{"name": "data", "emptyDir": {}}]}
        });
        assert_eq!(empty_dir_volume(first, "data"), empty_dir_volume(second, "data"));
        for uid in [first, second] {
            let volumes = agent.prepare_volumes(&pod(uid), root.path(), &json!({}), true).await.unwrap();
            assert!(matches!(&volumes["data"], Prepared::Named { volume, fresh: true, .. } if *volume == microvm_empty_dir_volume(uid, "data")));
        }
        assert_ne!(microvm_empty_dir_volume(first, "data"), microvm_empty_dir_volume(second, "data"));

        let agent = agent_with(Default::default(), &root);
        let old = empty_dir_volume(first, "data");
        agent.runtime().volumes.lock().unwrap().push(old.clone());
        let volumes = agent.prepare_volumes(&pod(first), root.path(), &json!({}), true).await.unwrap();
        assert!(matches!(&volumes["data"], Prepared::Named { volume, fresh: false, .. } if *volume == old));
        assert_eq!(agent.runtime().volume_queries.lock().unwrap().as_slice(), [format!("{LABEL_POD_UID}={first}")]);
    }

    #[test]
    fn local_filesystem_group_respects_read_only_and_root_mismatch() {
        let mut pod = json!({"spec":{"securityContext":{"fsGroup":1234}}});
        assert!(filesystem_group(&pod, true).unwrap().is_none());
        assert!(filesystem_group(&json!({}), false).unwrap().is_none());
        let group = filesystem_group(&pod, false).unwrap().unwrap();
        assert_eq!(group.gid, 1234);
        assert!(!group.only_on_mismatch);
        pod["spec"]["securityContext"]["fsGroupChangePolicy"] = json!("OnRootMismatch");
        assert!(filesystem_group(&pod, false).unwrap().unwrap().only_on_mismatch);
        for invalid in [json!(-1), json!(u32::MAX), json!(u64::MAX)] {
            pod["spec"]["securityContext"]["fsGroup"] = invalid;
            assert!(filesystem_group(&pod, false).is_err());
        }
    }

    #[test]
    fn docker_checks_bound_hostpath_on_the_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("daemon-only");
        let path = missing.to_str().unwrap();
        assert!(prepare_static_mount("docker", path, Some("Directory")).is_ok());
        assert!(prepare_static_mount("docker", path, Some("DirectoryOrCreate")).is_ok());
        assert!(prepare_static_mount("docker", path, None).is_err());
        assert!(prepare_static_mount("crun", path, Some("Directory")).is_err());
        assert!(!missing.exists());
    }

    #[test]
    fn nfs_pv_gid_is_a_valid_numeric_group_on_the_volume_only() {
        let mut pv = json!({"spec":{"nfs":{"server":"10.0.0.1","path":"/data"}}});
        assert_eq!(nfs_supplemental_gid(&pv), None);
        for value in ["-1", "4294967295", "4294967296", "group", "1,2"] {
            pv["metadata"]["annotations"]["pv.beta.kubernetes.io/gid"] = json!(value);
            assert_eq!(nfs_supplemental_gid(&pv), None);
        }
        pv["metadata"]["annotations"]["pv.beta.kubernetes.io/gid"] = json!("777");
        assert_eq!(nfs_supplemental_gid(&pv), Some(777));
        pv["spec"] = json!({"hostPath":{"path":"/data"}});
        assert_eq!(nfs_supplemental_gid(&pv), None);
    }

    #[test]
    fn local_mount_requires_the_bound_claim_uid_and_the_declared_node() {
        let mut pv = serde_json::json!({
            "metadata": {"name": "volume", "uid": "pv-uid"}, "status": {"phase": "Bound"},
            "spec": {"local": {"path": "/var/lib/litek8s/volumes/volume"},
                "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                    {"key": "kubernetes.io/hostname", "operator": "In", "values": ["worker"]},
                ]}]}},
            },
        });
        let mut pvc = serde_json::json!({
            "metadata": {"name": "data", "namespace": "default", "uid": "claim-uid"},
            "spec": {"volumeName": "volume"}, "status": {"phase": "Bound"},
        });
        let node = serde_json::json!({"metadata": {"name": "worker"}});
        for reference in [Value::Null, serde_json::json!({"namespace": "default", "name": "data"}),
            serde_json::json!({"namespace": "default", "name": "data", "uid": "old-claim-uid"}),
            serde_json::json!({"namespace": "default", "uid": "claim-uid"}),
        ] {
            pv["spec"]["claimRef"] = reference;
            assert!(local_mount_source(&pv, &pvc, &node).is_err());
        }
        pv["spec"]["claimRef"] = serde_json::json!({"namespace": "default", "name": "data", "uid": "claim-uid"});
        assert!(local_mount_source(&pv, &pvc, &node).is_err());
        let mut node = node;
        node["metadata"]["labels"] = serde_json::json!({"kubernetes.io/hostname": "worker"});
        assert_eq!(local_mount_source(&pv, &pvc, &node).unwrap(), Backing::Managed("worker"));
        node["metadata"]["name"] = serde_json::json!("other");
        assert!(local_mount_source(&pv, &pvc, &node).is_err());
        node["metadata"]["name"] = serde_json::json!("worker");
        node["metadata"]["labels"]["kubernetes.io/hostname"] = serde_json::json!("new-label");
        assert!(local_mount_source(&pv, &pvc, &node).is_err());
        node["metadata"]["labels"]["kubernetes.io/hostname"] = serde_json::json!("worker");
        pvc["status"]["phase"] = serde_json::json!("Pending");
        assert!(local_mount_source(&pv, &pvc, &node).is_err());
    }

    #[test]
    fn static_pv_uses_the_declared_host_path_and_rejects_unsupported_backing() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().to_str().unwrap();
        let mut node = serde_json::json!({"metadata": {"name": "worker", "labels": {"kubernetes.io/hostname": "worker"}}});
        let pvc = serde_json::json!({
            "metadata": {"name": "data", "namespace": "default", "uid": "claim-uid"},
            "spec": {"volumeName": "volume"}, "status": {"phase": "Bound"},
        });
        let mut pv = serde_json::json!({
            "metadata": {"name": "volume", "uid": "pv-uid"}, "status": {"phase": "Bound"},
            "spec": {"local": {"path": path}, "claimRef": {"namespace": "default", "name": "data", "uid": "claim-uid"},
                "nodeAffinity": {"required": {"nodeSelectorTerms": [{
                    "matchFields": [{"key": "metadata.name", "operator": "In", "values": ["worker"]}],
                    "matchExpressions": [{"key": "storage.example.com/disk", "operator": "In", "values": ["ssd"]}],
                }]}},
            },
        });
        let mut legacy_node = node.clone();
        legacy_node["metadata"]["labels"]["storage.example.com/disk"] = serde_json::json!("ssd");
        assert!(local_mount_source(&pv, &pvc, &legacy_node).unwrap_err().contains(local_volume::LOCAL_BACKING));
        let mut legacy = pv.clone();
        legacy["metadata"]["annotations"] = serde_json::json!({(local_volume::LOCAL_BACKING): "legacy-runtime"});
        assert_eq!(local_mount_source(&legacy, &pvc, &legacy_node).unwrap(), Backing::LegacyRuntime);
        local_volume::default_backing(&mut pv);
        assert!(local_mount_source(&pv, &pvc, &node).is_err());
        node["metadata"]["labels"]["storage.example.com/disk"] = serde_json::json!("ssd");
        assert_eq!(local_mount_source(&pv, &pvc, &node).unwrap(), Backing::Path { path, host_path_type: "Directory" });
        let mut other = node.clone();
        other["metadata"]["name"] = serde_json::json!("other");
        assert!(local_mount_source(&pv, &pvc, &other).is_err());
        static_mount_path(path, "Directory").unwrap();
        let missing = temp.path().join("missing");
        assert!(static_mount_path(missing.to_str().unwrap(), "Directory").is_err());
        assert!(!missing.exists());
        let mut mixed = pv.clone();
        mixed["spec"]["nfs"] = serde_json::json!({"server": "server", "path": "/"});
        assert!(local_mount_source(&mixed, &pvc, &node).is_err());
        pv["spec"]["local"]["fsType"] = serde_json::json!("ext4");
        assert!(local_mount_source(&pv, &pvc, &node).is_err());
        pv["spec"]["local"] = Value::Null;
        pv["spec"]["hostPath"] = serde_json::json!({"path": missing, "type": "DirectoryOrCreate"});
        pv["metadata"]["annotations"][local_volume::PV_PROVISIONER] = serde_json::json!("rancher.io/local-path");
        let Backing::Path { path, host_path_type } = local_mount_source(&pv, &pvc, &node).unwrap() else {
            panic!("expected a host path");
        };
        static_mount_path(path, host_path_type).unwrap();
        assert!(missing.is_dir());
        pv["spec"]["hostPath"]["type"] = serde_json::json!("BlockDevice");
        assert!(local_mount_source(&pv, &pvc, &node).is_err());
    }

    #[test]
    fn csi_block_devices_are_container_scoped_and_require_a_block_source() {
        use serde_json::json;

        let path = PathBuf::from("/kubelet/publish/a/pod-uid");
        let volumes = HashMap::from([
            (
                "disk".into(),
                Prepared::CsiBlock {
                    path: path.clone(),
                    read_only: true,
                    claim: None,
                },
            ),
            (
                "files".into(),
                Prepared::Csi {
                    path: "/kubelet/mount".into(),
                    read_only: false,
                    claim: None,
                    republish_at: None,
                },
            ),
        ]);
        let devices = |container| block_devices(&container, Some(&volumes), &[]);
        let mapped =
            devices(json!({"volumeDevices": [{"name": "disk", "devicePath": "/dev/test"}]}))
                .unwrap();
        assert_eq!(mapped.len(), 1);
        assert_eq!(mapped[0].source, path);
        assert_eq!(mapped[0].target, "/dev/test");
        assert_eq!(mapped[0].permissions(), "r");
        assert!(devices(json!({})).unwrap().is_empty());
        assert!(
            devices(json!({"volumeDevices": [{"name": "files", "devicePath": "/dev/test"}]}))
                .is_err()
        );
        assert!(
            devices(json!({"volumeDevices": [{"name": "disk", "devicePath": "/dev/../test"}]}))
                .is_err()
        );
        assert!(
            devices(json!({"volumeDevices": [
                {"name": "disk", "devicePath": "/dev/test"},
                {"name": "disk", "devicePath": "/dev/./test"}
            ]}))
            .is_err()
        );
    }

    #[test]
    fn memory_empty_dir_carries_a_byte_limit_and_group() {
        use super::super::runtime::{LABEL_EMPTY_DIR_GROUP, LABEL_TMPFS, LABEL_TMPFS_BYTES};
        use serde_json::json;
        for (limit, expected) in [(json!("10Mi"), Some("10485760")), (json!("1.5"), Some("2")),
                                  (json!(10), Some("10")), (json!(0), None), (Value::Null, None)] {
            let mut labels = HashMap::new();
            empty_dir_labels(&mut labels, &json!({"medium":"Memory", "sizeLimit":limit}), Some(123)).unwrap();
            assert_eq!(labels[LABEL_TMPFS], "true");
            assert_eq!(labels[LABEL_EMPTY_DIR_GROUP], "123");
            assert_eq!(labels.get(LABEL_TMPFS_BYTES).map(String::as_str), expected);
        }
        let mut labels = HashMap::new();
        empty_dir_labels(&mut labels, &json!({"sizeLimit":"10Mi"}), None).unwrap();
        assert!(labels.is_empty());
        for value in ["-1", "10Mi,exec"] {
            assert!(empty_dir_labels(&mut labels, &json!({"medium":"Memory","sizeLimit":value}), None).is_err());
        }
    }

    #[test]
    fn token_owner_requires_a_single_effective_user_across_all_containers() {
        use serde_json::json;
        let app = json!({"securityContext":{"runAsUser":1000}});
        let mut pod = json!({"spec":{"containers":[app, {}]}});
        assert_eq!(credential_owner(&pod), None);
        pod["spec"]["securityContext"] = json!({"runAsUser":1000});
        assert_eq!(credential_owner(&pod), Some(1000));
        pod["spec"]["initContainers"] = json!([{"securityContext":{"runAsUser":0}}]);
        assert_eq!(credential_owner(&pod), None);
        pod["spec"]["initContainers"] = json!([app]);
        assert_eq!(credential_owner(&pod), Some(1000));
        pod["spec"]["ephemeralContainers"] = json!([{"securityContext":{"runAsUser":1001}}]);
        assert_eq!(credential_owner(&pod), None);
    }

    #[test]
    fn service_account_token_permissions_survive_reprojection() {
        use serde_json::json;
        use std::os::unix::fs::MetadataExt;
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let dir = tempfile::tempdir().unwrap();
        for (user, group, mode) in [
            (None, None, 0o644), (Some(uid), None, 0o600),
            (None, Some(gid), 0o640), (Some(uid), Some(gid), 0o640),
        ] {
            let pod = json!({"spec": {
                "securityContext": {"runAsUser": user, "fsGroup": group},
                "containers": [{"name": "app"}]
            }});
            let stage = begin_write(dir.path()).unwrap();
            write_credential(stage.path(), "sa/token", b"sample", 0o644, &pod).unwrap();
            write_file(stage.path(), "namespace", b"ns", 0o644).unwrap();
            publish(dir.path(), stage, group, None).unwrap();
            let file = std::fs::metadata(dir.path().join("sa/token")).unwrap();
            assert_eq!(file.mode() & 0o777, mode);
            assert_eq!(file.uid(), uid);
            if let Some(gid) = group {
                assert_eq!(file.gid(), gid);
            }
            assert_eq!(std::fs::metadata(dir.path().join("namespace")).unwrap().mode() & 0o777, 0o644);
        }
    }

    #[test]
    fn fs_group_can_read_private_files() {
        // The kubelet's SetVolumeOwnership: a 0600 file becomes 0640.
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("credential-bundle.pem");
        std::fs::write(&f, "x").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        // Our own group: chown succeeds without root.
        let gid = unsafe { libc::getegid() };
        apply_fs_group(dir.path(), gid);
        let meta = std::fs::metadata(&f).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o640);
        assert_eq!(std::os::unix::fs::MetadataExt::gid(&meta), gid);
    }

    #[test]
    fn host_path_types() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join("var/lib/ate");
        host_path_type(&d, "DirectoryOrCreate").unwrap();
        assert!(d.is_dir());
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o755);
        let f = dir.path().join("etc/srv/auth.yaml");
        host_path_type(&f, "FileOrCreate").unwrap();
        assert!(f.is_file());
        host_path_type(&f, "FileOrCreate").unwrap();
        host_path_type(&d, "Directory").unwrap();
        host_path_type(&f, "File").unwrap();
        assert!(host_path_type(&f, "Directory").unwrap_err().contains("is not a directory"));
        assert!(host_path_type(&d, "FileOrCreate").unwrap_err().contains("is not a file"));
        assert!(host_path_type(&dir.path().join("missing"), "Directory").is_err());
        assert!(host_path_type(&f, "Socket").is_err());
        host_path_type(&dir.path().join("untouched"), "").unwrap();
        assert!(!dir.path().join("untouched").exists());
    }
    use serde_json::json;

    #[tokio::test]
    async fn prebound_local_block_rejects_device_use_before_path_setup() -> anyhow::Result<()> {
        use super::super::{AgentConfig, podcert_e2e::FakeRuntime, run_local};
        use crate::kube::ApiState;
        use std::{sync::Arc, time::Duration};

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let root = tempfile::tempdir()?;
        let agent = Agent::new(FakeRuntime::default(), AgentConfig {
            node_name: "worker".into(), root_dir: root.path().to_owned(),
            node: json!({"metadata":{"name":"worker"}}), node_ip: "10.0.0.1".into(),
            devices: Default::default(), enable_csi: false, enable_dra: false,
            service_dataplane: Default::default(),
        });
        let session = tokio::spawn(run_local(api.clone(), agent.clone(), 6443));
        tokio::time::timeout(Duration::from_secs(5), async {
            while agent.link().is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;
        let path = root.path().join("unavailable");
        api.create_object("", "persistentvolumes", None, json!({"metadata":{"name":"disk"}, "spec":{
            "volumeMode":"Block", "storageClassName":"disks", "accessModes":["ReadWriteOnce"],
            "capacity":{"storage":"1Gi"}, "local":{"path":path},
            "nodeAffinity":{"required":{"nodeSelectorTerms":[{"matchExpressions":[
                {"key":"kubernetes.io/hostname","operator":"In","values":["worker"]}
            ]}]}}
        }}))?;
        api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata":{"name":"data"}, "spec":{"volumeMode":"Block","volumeName":"disk",
                "storageClassName":"disks","accessModes":["ReadWriteOnce"],"resources":{"requests":{"storage":"1Gi"}}}
        }))?;
        local_volume::reconcile_claim(&api, "default", "data")?;
        let pod = api.create_object("", "pods", Some("default"), json!({"metadata":{"name":"consumer"},
            "spec":{"nodeName":"worker","volumes":[{"name":"data","persistentVolumeClaim":{"claimName":"data"}}],
                "containers":[{"name":"app","image":"busybox","volumeDevices":[{"name":"data","devicePath":"/dev/data"}]}]}}))?;
        let err = agent.prepare_volumes(&pod, root.path(), &agent.config().node, false).await.unwrap_err();
        assert!(err.contains("raw block volume") && err.contains("requires a CSI driver"), "{err}");
        tokio::time::timeout(Duration::from_secs(5), async {
            while !api.store().any("", "events", Some("default"), |event| {
                event["reason"] == "FailedMount" && event["involvedObject"]["uid"] == pod["metadata"]["uid"]
                    && s(event, "/message").contains("Unable to attach or mount volumes")
            }) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;
        assert!(!path.exists());
        session.abort();
        Ok(())
    }

    #[tokio::test]
    async fn directly_assigned_pod_requires_bound_claim_identity_and_live_node_affinity() -> anyhow::Result<()> {
        use super::super::{AgentConfig, podcert_e2e::FakeRuntime, run_local};
        use crate::kube::ApiState;
        use std::{sync::Arc, time::Duration};

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let root = tempfile::tempdir()?;
        let agent = Agent::new(FakeRuntime::default(), AgentConfig {
            node_name: "worker".into(), root_dir: root.path().to_owned(),
            node: json!({"metadata": {"name": "worker"}}), node_ip: "10.0.0.1".into(),
            devices: Default::default(), enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        });
        let session = tokio::spawn(run_local(api.clone(), agent.clone(), 6443));
        tokio::time::timeout(Duration::from_secs(5), async {
            while agent.link().is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;

        let pod = json!({"metadata": {"namespace": "default", "name": "consumer", "uid": "pod-id"},
            "spec": {"nodeName": "worker", "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}],
                "containers": [{"name": "app", "image": "busybox", "volumeMounts": [{"name": "data", "mountPath": "/data"}]}]}});
        api.store().create(crate::kube::store::ObjectKey::new("", "pods", "default", "consumer"), pod.clone()).unwrap();
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata": {"name": "data", "annotations": {"pv.kubernetes.io/bind-completed": "yes"}},
            "spec": {"volumeName": "disk", "storageClassName": "", "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "1Gi"}}}
        }))?;
        let mut pv = api.create_object("", "persistentvolumes", None, json!({"metadata": {"name": "disk"}, "spec": {
            "hostPath": {"path": "/volume"}, "claimRef": {"namespace": "default", "name": "data", "uid": util::uid(&claim)},
            "nodeAffinity": {"required": {"nodeSelectorTerms": [
                {"matchExpressions": [{"key": "zone", "operator": "In", "values": ["west"]}]}
            ]}}
        }}))?;
        let prepare = || agent.prepare_volumes(&pod, root.path(), &agent.config().node, false);
        assert!(prepare().await.unwrap_err().contains("does not match the bound claim"));

        pv["spec"]["claimRef"].as_object_mut().unwrap().remove("uid");
        let mut pv = api.update_object("", "persistentvolumes", pv)?;
        util::write_status(&api, "", "persistentvolumeclaims", &claim, json!({"phase": "Bound"}))?;
        assert!(prepare().await.unwrap_err().contains("does not match the bound claim"));

        pv["spec"]["claimRef"]["uid"] = json!(util::uid(&claim));
        api.update_object("", "persistentvolumes", pv)?;
        assert!(prepare().await.unwrap_err().contains("cannot be mounted on this node"));
        let mut node = api.get_object("", "nodes", "", "worker").unwrap();
        node["metadata"]["labels"]["zone"] = json!("west");
        api.update_object("", "nodes", node)?;
        let volumes = prepare().await.map_err(anyhow::Error::msg)?;
        assert!(matches!(&volumes["data"], Prepared::Static { path, .. } if path == "/volume"));
        let mut mismatched = pod.clone();
        let app = &mut mismatched["spec"]["containers"][0];
        app.as_object_mut().unwrap().remove("volumeMounts");
        app["volumeDevices"] = json!([{"name": "data", "devicePath": "/dev/data"}]);
        let err = agent.prepare_volumes(&mismatched, root.path(), &agent.config().node, false).await.unwrap_err();
        assert!(err.contains("volume data has volumeMode Filesystem, but is specified in volumeDevices"), "{err}");
        session.abort();
        Ok(())
    }

    #[test]
    fn projection_labels_links_before_switch_and_retries_a_failed_rotation() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let write = |token| {
            let stage = begin_write(dir).unwrap();
            write_file(stage.path(), "token", token, 0o600).unwrap();
            stage
        };
        publish(dir, write(b"first"), None, None).unwrap();
        let stage = write(b"second");
        let seen = std::cell::RefCell::new(Vec::new());
        let label = |path: &Path| {
            let target = std::fs::read_link(path)?;
            seen.borrow_mut().push(target.clone());
            assert_eq!(std::fs::read(dir.join("token"))?, b"first");
            anyhow::ensure!(target == Path::new("..data/token"), "label denied");
            Ok(())
        };
        let failed = stage.path().to_owned();
        assert_eq!(publish(dir, stage, None, Some(&label)).unwrap_err(), "label denied");
        assert_eq!(*seen.borrow(), [PathBuf::from("..data/token"), PathBuf::from(failed.file_name().unwrap())]);
        assert!(!failed.exists());
        assert!(dir.join("..data_tmp").symlink_metadata().is_err());
        assert_eq!(std::fs::read(dir.join("token")).unwrap(), b"first");
        publish(dir, write(b"second"), None, Some(&|_| Ok(()))).unwrap();
        assert_eq!(std::fs::read(dir.join("token")).unwrap(), b"second");
    }

    #[test]
    fn publishes_like_the_kubelet_atomic_writer() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("vol");
        let stage = begin_write(&dir).unwrap();
        write_file(stage.path(), "a", b"1", 0o644).unwrap();
        write_file(stage.path(), "old", b"x", 0o644).unwrap();
        publish(&dir, stage, None, None).unwrap();
        assert!(std::fs::symlink_metadata(dir.join("a")).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(dir.join("a")).unwrap(), "1");
        let stage = begin_write(&dir).unwrap();
        write_file(stage.path(), "a", b"2", 0o644).unwrap();
        publish(&dir, stage, None, None).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a")).unwrap(), "2");
        assert!(!dir.join("old").exists() && std::fs::symlink_metadata(dir.join("old")).is_err());
        let versions = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.path().is_dir() && !e.path().is_symlink()).count();
        assert_eq!(versions, 1, "older versions are removed");
    }

    #[test]
    fn downward_fields() {
        let pod = json!({"metadata": {"name": "p", "namespace": "n", "labels": {"b": "2", "a": "1"}}, "spec": {"nodeName": "x"}});
        assert_eq!(field_ref(&pod, "metadata.name", &[], &[]).as_deref(), Some("p"));
        assert_eq!(field_ref(&pod, "metadata.labels", &[], &[]).as_deref(), Some("a=\"1\"\nb=\"2\""));
        assert_eq!(field_ref(&pod, "metadata.labels['b']", &[], &[]).as_deref(), Some("2"));
        assert_eq!(field_ref(&pod, "status.podIP", &["10.0.0.1"], &[]).as_deref(), Some("10.0.0.1"));
        assert_eq!(field_ref(&pod, "spec.bogus", &[], &[]), None);
    }

    #[test]
    fn resource_refs_default_env_limits_per_resource() {
        let mut pod = json!({"spec":{
            "resources":{"limits":{"cpu":"1250m","memory":"64Mi"}},
            "containers":[{"name":"app"},{"name":"sidecar","resources":{"limits":{"cpu":"400m","memory":"0"}}}]
        }});
        let node = json!({"status":{"allocatable":{"cpu":"1","memory":"512Mi"}}});
        assert_eq!(env_resource_ref(&pod, "app", "limits.cpu", None, &node), "2");
        assert_eq!(env_resource_ref(&pod, "app", "limits.memory", None, &node), "67108864");
        assert_eq!(env_resource_ref(&pod, "sidecar", "limits.cpu", Some(&json!("1m")), &node), "400");
        assert_eq!(env_resource_ref(&pod, "sidecar", "limits.memory", Some(&json!("1Mi")), &node), "64");
        assert_eq!(resource_ref(&pod, "app", "limits.cpu", None, &node, &Value::Null), "1");
        pod["spec"]["resources"]["limits"].as_object_mut().unwrap().remove("memory");
        assert_eq!(env_resource_ref(&pod, "app", "limits.memory", Some(&json!("1Mi")), &node), "512");
        pod["spec"]["resources"]["limits"]["cpu"] = json!("0");
        assert_eq!(env_resource_ref(&pod, "app", "limits.cpu", None, &node), "1");
    }

    #[test]
    fn resource_refs_round_up() {
        let pod = json!({"spec": {"containers": [{"name": "c", "resources": {"limits": {"cpu": "250m", "memory": "64Mi"}}}]}});
        let node = json!({"status": {"allocatable": {"cpu": "4", "memory": "8Gi"}}});
        assert_eq!(env_resource_ref(&pod, "c", "limits.cpu", None, &node), "1");
        assert_eq!(env_resource_ref(&pod, "c", "limits.memory", None, &node), (64 * 1024 * 1024).to_string());
        assert_eq!(env_resource_ref(&pod, "c", "limits.memory", Some(&json!("1Mi")), &node), "64");
        assert_eq!(env_resource_ref(&pod, "c", "requests.cpu", Some(&json!("1m")), &node), "4000");
    }

    #[test]
    fn volume_coverage_includes_filesystems_and_block_devices() {
        let pod = json!({"spec": {
            "initContainers": [{"volumeDevices": [{"name": "raw", "devicePath": "/dev/data"}]}],
            "containers": [{"volumeMounts": [{"name": "inline", "mountPath": "/data"}]}],
            "ephemeralContainers": [{"volumeMounts": [{"name": "debug", "mountPath": "/debug"}]}],
            "volumes": [{"name": "unused", "csi": {"driver": "inline.test.csi"}}],
        }});
        assert_eq!(mounted_volume_names(&pod), BTreeSet::from(["debug".into(), "inline".into(), "raw".into()]));
        assert!(check_volume_mode(&pod, "unused", "Block").is_ok());
        assert!(check_volume_mode(&pod, "raw", "Block").is_ok());
        assert!(check_volume_mode(&pod, "raw", "Filesystem").unwrap_err().contains("volumeDevices"));
        assert!(check_volume_mode(&pod, "debug", "Block").unwrap_err().contains("volumeMounts"));
    }

    #[tokio::test]
    async fn unsupported_volume_sources_never_substitute_scratch_storage() {
        let root = tempfile::tempdir().unwrap();
        let agent = agent_with(super::super::podcert_e2e::FakeRuntime::default(), &root);
        let mut pod = json!({
            "metadata": {"uid": "pod-uid", "name": "consumer", "namespace": "demo"},
            "spec": {"containers": [{"name": "app", "volumeMounts": [{"name": "data", "mountPath": "/data"}]}]}
        });
        for (source, spec) in [
            ("nfs", json!({"server": "storage", "path": "/share"})),
            ("iscsi", json!({"targetPortal": "storage", "iqn": "target", "lun": 0})),
            ("ephemeral", json!({"volumeClaimTemplate": {"spec": {"accessModes": ["ReadWriteOnce"]}}})),
            ("flexVolume", json!({"driver": "example.com/storage"})),
        ] {
            pod["spec"]["volumes"] = json!([{"name": "data", "emptyDir": null, (source): spec}]);
            let err = agent.prepare_volumes(&pod, root.path(), &json!({}), false).await.unwrap_err();
            assert!(err.contains("data") && err.contains(source), "{err}");
        }
        pod["spec"]["volumes"] = json!([{"name": "spare", "nfs": {"server": "storage", "path": "/share"}}]);
        pod["spec"]["containers"][0]["volumeMounts"] = json!([]);
        assert!(agent.prepare_volumes(&pod, root.path(), &json!({}), false).await.unwrap().is_empty());
        assert!(agent.runtime().ensured.lock().unwrap().is_empty());

        pod["spec"]["containers"][0]["volumeMounts"] = json!([{"name": "data", "mountPath": "/data"}]);
        for volume in [json!({"name": "data"}), json!({"name": "data", "emptyDir": {}})] {
            pod["spec"]["volumes"] = json!([volume]);
            let prepared = agent.prepare_volumes(&pod, root.path(), &json!({}), false).await.unwrap();
            assert!(matches!(prepared.get("data"), Some(Prepared::Named { claim: None, .. })));
        }
    }

    #[tokio::test]
    async fn unused_claim_needs_no_lookup_until_a_container_requests_it() {
        let root = tempfile::tempdir().unwrap();
        let agent = agent_with(super::super::podcert_e2e::FakeRuntime::default(), &root);
        let mut pod = json!({
            "metadata": {"namespace": "default", "name": "consumer", "uid": "pod-id"},
            "spec": {
                "containers": [{"name": "app", "image": "busybox"}],
                "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "disk"}}]
            }
        });
        // A disconnected agent proves the unused claim never reaches lookup or publication.
        let prepared = agent.prepare_volumes(&pod, root.path(), &json!({}), false).await.unwrap();
        assert!(prepared.is_empty());
        for (kind, request) in [("initContainers", "volumeMounts"), ("ephemeralContainers", "volumeDevices")] {
            pod["spec"][kind] = json!([{"name": "reader", (request): [{"name": "data"}]}]);
            let err = agent.prepare_volumes(&pod, root.path(), &json!({}), false).await.unwrap_err();
            assert_eq!(err, "not connected to the API server");
            pod["spec"][kind] = json!([]);
        }
    }

    #[tokio::test]
    async fn inline_csi_keeps_legacy_scratch_and_skips_unreferenced_volumes() {
        let uid = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
        let legacy = empty_dir_volume(uid, "data");
        let root = tempfile::tempdir().unwrap();
        let runtime = super::super::podcert_e2e::FakeRuntime::default();
        runtime.volumes.lock().unwrap().push(legacy.clone());
        let agent = agent_with(runtime, &root);
        let scratch = json!({
            "metadata": {"uid": uid, "name": "kept", "namespace": "demo"},
            "spec": {
                "initContainers": [{"name": "init", "image": "busybox"}],
                "containers": [{
                    "name": "app", "image": "busybox",
                    "volumeMounts": [{"name": "data", "mountPath": "/data"}],
                }],
                "ephemeralContainers": [{
                    "name": "debug", "image": "busybox",
                    "volumeMounts": [{"name": "notes", "mountPath": "/notes"}],
                }],
                "volumes": [
                    {"name": "data", "csi": {"driver": "inline.test.csi"}},
                    {"name": "notes", "emptyDir": {}},
                    {"name": "spare", "csi": {"driver": "inline.test.csi"}},
                ],
            },
        });
        let prepared = agent.prepare_volumes(&scratch, root.path(), &json!({}), false).await.unwrap();
        match prepared.get("data") {
            Some(Prepared::Named { volume, fresh: false, claim: None, read_only: false }) => assert_eq!(volume.as_str(), legacy),
            other => panic!("legacy scratch was replaced: {other:?}"),
        }
        assert!(prepared.contains_key("notes"));
        assert!(!prepared.contains_key("spare"), "an unmounted inline volume must not publish");
        assert!(!agent.runtime().ensured.lock().unwrap().iter().any(|name| name == &legacy), "keeping the scratch volume must not create another one");
        let queries = agent.runtime().volume_queries.lock().unwrap().clone();
        assert!(queries.iter().any(|query| query == &format!("{LABEL_POD_UID}={uid}")), "legacy lookup must use the full Pod UID, got {queries:?}");
        let again = agent.prepare_volumes(&scratch, root.path(), &json!({}), false).await.unwrap();
        assert!(matches!(again.get("data"), Some(Prepared::Named { volume, .. }) if volume.as_str() == legacy));

        let fresh = json!({
            "metadata": {"uid": "fd197ab1-3162-46be-96c5-2536c6103de0", "name": "new", "namespace": "demo"},
            "spec": {
                "containers": [{
                    "name": "app", "image": "busybox",
                    "volumeMounts": [{"name": "data", "mountPath": "/data"}],
                }],
                "volumes": [{"name": "data", "csi": {"driver": "inline.test.csi"}}],
            },
        });
        let error = agent.prepare_volumes(&fresh, root.path(), &json!({}), false).await.unwrap_err();
        assert!(error.contains("not connected"), "{error}");
        let created = empty_dir_volume("fd197ab1-3162-46be-96c5-2536c6103de0", "data");
        assert!(!agent.runtime().ensured.lock().unwrap().iter().any(|name| name == &created));

        for (field, container) in [("initContainers", "init"), ("ephemeralContainers", "debug")] {
            let pod = json!({
                "metadata": {"uid": format!("pod-{field}"), "name": "use", "namespace": "demo"},
                "spec": {
                    "containers": [{"name": "app", "image": "busybox"}],
                    field: [{
                        "name": container, "image": "busybox",
                        "volumeMounts": [{"name": "data", "mountPath": "/data"}],
                    }],
                    "volumes": [{"name": "data", "csi": {"driver": "inline.test.csi"}}],
                },
            });
            let error = agent.prepare_volumes(&pod, root.path(), &json!({}), false).await.unwrap_err();
            assert!(error.contains("not connected"), "{field}: {error}");
        }

        let readonly = json!({
            "metadata": {"uid": uid, "name": "kept", "namespace": "demo"},
            "spec": {
                "containers": [{
                    "name": "app", "image": "busybox",
                    "volumeMounts": [{"name": "data", "mountPath": "/data"}],
                }],
                "volumes": [{"name": "data", "csi": {"driver": "inline.test.csi", "readOnly": true}}],
            },
        });
        match agent.prepare_volumes(&readonly, root.path(), &json!({}), false).await.unwrap().get("data") {
            Some(Prepared::Named { volume, fresh: false, claim: None, read_only: true }) => assert_eq!(volume.as_str(), legacy),
            other => panic!("source readOnly was dropped: {other:?}"),
        }
        assert!(!agent.runtime().ensured.lock().unwrap().iter().any(|name| name == &legacy));
    }

    fn agent_with(runtime: super::super::podcert_e2e::FakeRuntime, root: &tempfile::TempDir) -> std::sync::Arc<super::Agent<super::super::podcert_e2e::FakeRuntime>> {
        super::Agent::new(runtime, super::super::AgentConfig {
            node_name: "worker".into(),
            root_dir: root.path().to_path_buf(),
            node: json!({"metadata": {"name": "worker"}}),
            node_ip: "10.0.0.1".into(),
            devices: Default::default(),
            enable_csi: true,
            enable_dra: false,
            service_dataplane: Default::default(),
        })
    }
}

/// A `hostPath` volume's `type`, as the kubelet applies it: create the
/// directory (0755) or empty file (0644) for the `...OrCreate` types, check
/// what is there for the others.
fn host_path_type(path: &Path, ty: &str) -> Result<(), String> {
    use std::os::unix::fs::FileTypeExt;
    let meta = std::fs::metadata(path);
    let fail = |what: &str| Err(format!("hostPath type check failed: {} is not {what}", path.display()));
    match ty {
        "" => Ok(()),
        "DirectoryOrCreate" => match meta {
            Ok(m) if m.is_dir() => Ok(()),
            Ok(_) => fail("a directory"),
            Err(_) => {
                std::fs::create_dir_all(path).map_err(|e| format!("failed to create hostPath {}: {e}", path.display()))?;
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
                Ok(())
            }
        },
        "FileOrCreate" => match meta {
            Ok(m) if m.is_file() => Ok(()),
            Ok(_) => fail("a file"),
            Err(_) => {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .map_err(|e| format!("failed to create hostPath {}: {e}", path.display()))?;
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644));
                Ok(())
            }
        },
        "Directory" => match meta {
            Ok(m) if m.is_dir() => Ok(()),
            _ => fail("a directory"),
        },
        "File" => match meta {
            Ok(m) if m.is_file() => Ok(()),
            _ => fail("a file"),
        },
        "Socket" => match meta {
            Ok(m) if m.file_type().is_socket() => Ok(()),
            _ => fail("a socket file"),
        },
        "CharDevice" => match meta {
            Ok(m) if m.file_type().is_char_device() => Ok(()),
            _ => fail("a character device"),
        },
        "BlockDevice" => match meta {
            Ok(m) if m.file_type().is_block_device() => Ok(()),
            _ => fail("a block device"),
        },
        other => Err(format!("hostPath type {other:?} is not supported")),
    }
}

/// The agent's connection as the API for pod certificates.
struct LinkPcrApi<'a, R: PodRuntime>(&'a Agent<R>, &'a Value);

impl<R: PodRuntime> super::podcert::PcrApi for LinkPcrApi<'_, R> {
    async fn create(&self, ns: &str, request: Value) -> Result<Value, String> {
        let reply = self
            .0
            .lookup_for_pod(self.1, "podcertificaterequests/create", ns, &request.to_string())
            .await?
            .ok_or("the API server does not take PodCertificateRequests from this node (upgrade litek8s)")?;
        match reply.get("error").and_then(Value::as_str) {
            Some(e) => Err(e.to_string()),
            None => Ok(reply),
        }
    }

    async fn get(&self, ns: &str, name: &str) -> Result<Option<Value>, String> {
        self.0.lookup_for_pod(self.1, "podcertificaterequests", ns, name).await
    }
}

/// Whether `pod` projects ClusterTrustBundles (any of them may have changed).
pub(crate) fn uses_trust_bundles(pod: &Value) -> bool {
    pod.pointer("/spec/volumes").and_then(Value::as_array).into_iter().flatten().any(|v| {
        v.pointer("/projected/sources").and_then(Value::as_array).is_some_and(|s| s.iter().any(|src| src.get("clusterTrustBundle").is_some()))
    })
}

/// Whether `pod` mounts a ConfigMap or Secret named `name` as files.
pub(crate) fn uses_object(pod: &Value, resource: &str, name: &str) -> bool {
    let (field, key) = match resource {
        "configmaps" => ("configMap", "name"),
        "secrets" => ("secret", "secretName"),
        _ => return false,
    };
    pod.pointer("/spec/volumes").and_then(Value::as_array).into_iter().flatten().any(|v| {
        v.get(field).and_then(|src| src.get(key)).and_then(Value::as_str) == Some(name)
            || v.pointer("/projected/sources").and_then(Value::as_array).is_some_and(|sources| {
                sources.iter().any(|src| src.get(field).and_then(|x| x.get("name")).and_then(Value::as_str) == Some(name))
            })
    })
}
