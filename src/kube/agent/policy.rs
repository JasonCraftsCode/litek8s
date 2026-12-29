//! An omitted option follows the installation policy. Explicit enables are
//! requirements and never degrade to a best effort node.
use super::{NodeIntegrationOptions as Options, device_plugin};
use crate::kube::server::write_private;
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

const SERVER: &str = "server-plugin-defaults";
const NODE: &str = "node-plugin-defaults";
const V1: &[u8] = b"1\n";

fn policy(root: &Path, file: &str, legacy: &[&str]) -> Result<bool> {
    match fs::read(root.join(file)) {
        Ok(bytes) => {
            ensure!(bytes == V1, "unsupported {file} policy");
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            for name in legacy {
                if root.join(name).try_exists()? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn server_defaults(dir: Option<&Path>) -> Result<bool> {
    dir.map_or(Ok(true), |root| {
        policy(
            root,
            SERVER,
            &["objects.wal", "sa.key", "tls.json", "raft/id"],
        )
    })
}
pub(crate) fn record_server(dir: Option<&Path>, new: bool) -> Result<()> {
    if let Some(dir) = dir
        && new
        && !dir.join(SERVER).try_exists()?
    {
        write_private(&dir.join(SERVER), V1)?;
    }
    Ok(())
}

impl Options {
    pub(super) fn device_required(&self) -> bool {
        self.enable_device_plugins
            || self.device_plugin_dir.is_some()
            || !self.device_plugin_resources.is_empty()
    }
    pub(crate) fn check_modes(&self, no_node: bool) -> Result<()> {
        ensure!(
            !(self.enable_csi && self.disable_csi),
            "conflicting CSI flags"
        );
        ensure!(
            !(self.enable_dra && self.disable_dra),
            "conflicting DRA flags"
        );
        ensure!(
            !(self.device_required() && self.disable_device_plugins),
            "device plugin options conflict with --disable-device-plugins"
        );
        ensure!(
            !no_node || !(self.device_required() || self.disable_device_plugins),
            "device plugin options require a node, remove --no-node"
        );
        Ok(())
    }
    pub(crate) fn server_modes(&self, defaults: (bool, bool)) -> (bool, bool) {
        (
            self.enable_csi || defaults.0 && !self.disable_csi,
            self.enable_dra || defaults.1 && !self.disable_dra,
        )
    }
    fn resolve(&mut self, new: bool, supported: bool) {
        (self.enable_csi, self.enable_dra) =
            self.server_modes((new && supported, new && supported));
        self.enable_device_plugins =
            self.device_required() || new && supported && !self.disable_device_plugins;
    }

    pub(super) fn activate(
        &mut self,
        root: &Path,
        crun_or_cri: bool,
    ) -> Result<(Vec<File>, String, bool)> {
        let new = policy(
            root,
            NODE,
            &[
                "runtime-network-profile",
                "device-plugin-allocations.json",
                "csi-mounts.json",
                "dra-claims.json",
            ],
        )?;
        let require_csi = self.enable_csi;
        let required = (require_csi || self.enable_dra, self.device_required());
        let reason = if !new {
            "legacy opt-in policy"
        } else if !crun_or_cri {
            "Docker runtime"
        } else if !cfg!(target_os = "linux") {
            "Linux required"
        } else if rootless() {
            "privileged node required"
        } else if !Path::new("/sys/fs/cgroup/cgroup.controllers").is_file() {
            "cgroup v2 required"
        } else {
            ""
        };
        self.resolve(new, reason.is_empty());
        let mut reasons = Vec::new();
        if !reason.is_empty() {
            reasons.push(reason.to_owned());
        }
        let mut locks = vec![];
        let kubelet = Path::new("/var/lib/kubelet");
        if self.enable_csi || self.enable_dra {
            let result = claim_registry(root, kubelet, required.0);
            match result {
                Ok(owned) => locks.extend(owned),
                Err(e) if !required.0 => {
                    self.enable_csi = false;
                    self.enable_dra = false;
                    reasons.push(format!("CSI/DRA inactive: {e:#}"));
                }
                Err(e) => return Err(e.context("CSI/DRA require dedicated kubelet paths")),
            }
        }
        if self.enable_csi && let Err(error) = prepare_csi_pod_root(kubelet) {
            if require_csi {
                return Err(error.context("CSI requires a dedicated Pod directory"));
            }
            self.enable_csi = false;
            reasons.push(format!("CSI inactive: {error:#}"));
            if !self.enable_dra {
                locks.clear();
            }
        }
        if self.enable_device_plugins {
            let dir = self
                .device_plugin_dir
                .clone()
                .unwrap_or_else(|| PathBuf::from(device_plugin::SOCKET_DIR));
            let result = (|| {
                if dir.starts_with(kubelet) {
                    check_kubelet(kubelet)?;
                }
                own(root, "device-plugins", &dir, required.1)
            })();
            match result {
                Ok(lock) => locks.push(lock),
                Err(e) if !required.1 => {
                    self.enable_device_plugins = false;
                    reasons.push(format!("device plugins inactive: {e:#}"));
                }
                Err(e) => {
                    return Err(e.context("device plugins require a dedicated socket directory"));
                }
            }
        }
        Ok((locks, reasons.join(", "), new))
    }
}

pub(super) fn record_node(root: &Path, new: bool) -> Result<()> {
    if new && !root.join(NODE).try_exists()? {
        write_private(&root.join(NODE), V1)?;
    }
    Ok(())
}

pub(super) fn rootless() -> bool {
    (unsafe { libc::geteuid() != 0 })
        || std::env::var("LITEK8S_DEV_ROOTLESS").as_deref() == Ok("1")
        || fs::read_to_string("/proc/self/uid_map").is_ok_and(|map| {
            !map.lines()
                .any(|row| row.split_whitespace().take(2).eq(["0", "0"]))
        })
}

fn check_dir(dir: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(dir)?;
    ensure!(
        meta.is_dir() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o022 == 0,
        "unsafe owner, permissions or symlink at {}",
        dir.display()
    );
    Ok(())
}

fn check_kubelet(dir: &Path) -> Result<()> {
    if dir.try_exists()? {
        check_dir(dir)?;
        for path in [
            "kubelet.sock",
            "config.yaml",
            "kubeadm-flags.env",
            "cpu_manager_state",
            "pod-resources/kubelet.sock",
        ] {
            ensure!(
                !dir.join(path).try_exists()?,
                "existing kubelet state at {path}"
            );
        }
    }
    Ok(())
}

fn own(root: &Path, name: &str, dir: &Path, explicit: bool) -> Result<File> {
    ensure!(dir.is_absolute(), "plugin directory must be absolute");
    for part in dir.ancestors().skip(1) {
        if let Ok(meta) = fs::symlink_metadata(part) {
            ensure!(
                meta.is_dir(),
                "symlink or non-directory at {}",
                part.display()
            );
        }
    }
    let saved = root.join(format!("owned-{name}.json"));
    let created = match fs::DirBuilder::new().mode(0o750).create(dir) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(dir.parent().context("missing plugin directory parent")?)?;
            fs::DirBuilder::new().mode(0o750).create(dir)?;
            true
        }
        Err(e) => return Err(e.into()),
    };
    check_dir(dir)?;
    let lock = File::open(dir)?;
    lock.try_lock().context("plugin path already in use")?;
    let m = lock.metadata()?;
    let token = dir.join(".litek8s-owner");
    let fresh = created || (explicit && fs::read_dir(dir)?.next().is_none());
    let marker = if fresh {
        let id = crate::kube::server::random_uid();
        write_private(&token, id.as_bytes())?;
        id
    } else {
        ensure!(
            fs::symlink_metadata(&token).is_ok_and(|m| m.is_file() && m.len() <= 64),
            "unowned plugin directory {}",
            dir.display()
        );
        fs::read_to_string(&token)?
    };
    let owner = serde_json::to_vec(&(dir, m.dev(), m.ino(), marker))?;
    if !fresh {
        let owned = match fs::read(&saved) {
            Ok(previous) => previous == owner,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(e.into()),
        };
        ensure!(owned, "unowned plugin directory {}", dir.display());
        return Ok(lock);
    }
    write_private(&saved, &owner)?;
    Ok(lock)
}

fn claim_registry(root: &Path, kubelet: &Path, explicit: bool) -> Result<Vec<File>> {
    check_kubelet(kubelet)?;
    // Do not even create the registry on a host with another kubelet.
    let listener = kubelet.join("device-plugins/kubelet.sock");
    if listener.try_exists()? {
        ensure!(
            device_plugin::registration_owned(root, &listener)?,
            "foreign kubelet registration socket"
        );
    }
    let mut locks = vec![];
    for name in ["plugins_registry", "plugins"] {
        locks.push(own(root, name, &kubelet.join(name), explicit)?);
    }
    Ok(locks)
}

// Called only after claiming the registry. Drivers can require a Directory
// hostPath here before registration, long before the first publication.
fn prepare_csi_pod_root(kubelet: &Path) -> Result<()> {
    let pods = kubelet.join("pods");
    match fs::DirBuilder::new().mode(0o750).create(&pods) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    check_dir(&pods)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn feature_matrix_and_upgrade() -> Result<()> {
        for bits in 0..8 {
            let mut flags = Options {
                disable_csi: bits & 1 == 0,
                disable_dra: bits & 2 == 0,
                disable_device_plugins: bits & 4 == 0,
                ..Default::default()
            };
            flags.resolve(true, true);
            assert_eq!(
                (
                    flags.enable_csi,
                    flags.enable_dra,
                    flags.enable_device_plugins
                ),
                (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0)
            );
        }
        for (new, supported) in [(false, true), (true, false)] {
            let mut flags = Options::default();
            flags.resolve(new, supported);
            assert!(!flags.enable_csi && !flags.enable_dra && !flags.enable_device_plugins);
        }
        let tmp = tempfile::tempdir()?;
        let dir = Some(tmp.path());
        assert!(server_defaults(dir)?);
        fs::write(tmp.path().join("objects.wal"), "")?;
        assert!(!server_defaults(dir)?);
        record_server(dir, true)?;
        assert!(server_defaults(dir)?);
        fs::write(tmp.path().join(SERVER), "unknown")?;
        assert!(server_defaults(dir).is_err());
        Ok(())
    }
    #[test]
    fn csi_prepares_pod_root_before_driver_registration() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let node = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?.join("kubelet");
        let pods = dir.join("pods");
        let _locks = claim_registry(node.path(), &dir, false)?;
        // Registry ownership alone (DRA only) needs no CSI paths.
        assert!(!pods.exists());
        prepare_csi_pod_root(&dir)?;
        assert!(pods.is_dir());
        assert_eq!(fs::metadata(&pods)?.mode() & 0o027, 0);
        fs::create_dir(pods.join("existing"))?;
        prepare_csi_pod_root(&dir)?;
        assert!(pods.join("existing").is_dir());
        fs::rename(&pods, dir.join("old-pods"))?;
        std::os::unix::fs::symlink(dir.join("old-pods"), &pods)?;
        assert!(prepare_csi_pod_root(&dir).is_err());
        fs::remove_file(&pods)?;
        fs::write(&pods, "unrelated")?;
        assert!(prepare_csi_pod_root(&dir).is_err());
        assert_eq!(fs::read_to_string(&pods)?, "unrelated");
        Ok(())
    }

    #[test]
    fn reject_ambiguous_or_busy_paths() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let node = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?.join("kubelet");
        let locks = claim_registry(node.path(), &dir, false)?;
        assert!(claim_registry(node.path(), &dir, false).is_err());
        drop(locks);
        drop(claim_registry(node.path(), &dir, false)?);
        assert!(claim_registry(tmp.path(), &dir, false).is_err());
        let registry = dir.join("plugins_registry");
        fs::rename(&registry, dir.join("old"))?;
        std::os::unix::fs::symlink(dir.join("old"), &registry)?;
        assert!(claim_registry(node.path(), &dir, true).is_err());
        Ok(())
    }
}
