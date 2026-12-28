//! A Docker Engine API on litek8s's crun node runtime, so the real `docker`
//! CLI, `docker compose`, Dev Containers and Testcontainers work against
//! litek8s (`DOCKER_HOST=unix://$HOME/.litek8s/docker.sock`).
//!
//! It runs inside the dev cluster (`litek8s dev`): the Linux sandbox or the
//! macOS VM, next to the API server and the pod node agent, and shares the
//! node's image store with pods. See docs/docker.md.

#[cfg(feature = "docker")]
pub(crate) mod api;
#[cfg(any(target_os = "linux", feature = "docker", test))]
pub(crate) mod attach;
pub mod budget;
#[cfg(feature = "docker")]
pub(crate) mod build;
#[cfg(feature = "docker")]
pub(crate) mod engine;
#[cfg(feature = "docker")]
pub(crate) mod error;
#[cfg(feature = "docker")]
pub(crate) mod exec;
#[cfg(feature = "docker")]
pub(crate) mod filters;
#[cfg(feature = "docker")]
pub mod fs;
#[cfg(feature = "docker")]
pub(crate) mod images;
#[cfg(feature = "docker")]
pub(crate) mod model;
#[cfg(feature = "docker")]
pub mod network;

use std::path::PathBuf;
#[cfg(feature = "docker")]
use std::sync::Arc;

#[cfg(feature = "docker")]
use anyhow::{Context, Result};

#[cfg(feature = "docker")]
pub(crate) use engine::{Engine, EngineOptions};
#[cfg(feature = "docker")]
pub use network::Publisher;

/// The Docker socket on the developer's machine: `$LITEK8S_DOCKER_SOCKET`,
/// else `~/.litek8s/docker.sock` (`$LITEK8S_HOME/docker.sock`).
pub fn host_socket_path() -> PathBuf {
    crate::config::paths().docker_socket
}

/// Where the engine also listens on the node (inside the sandbox/VM for dev
/// clusters): what containers get when they mount the Docker socket. It is
/// alone in its directory so that pods mount the directory (hostPath): a
/// restart replaces the socket file, and a mount of the file itself keeps
/// the old, dead one until the pod restarts.
pub const INTERNAL_SOCKET_DIR: &str = "/run/litek8s/docker-api";
pub const INTERNAL_SOCKET: &str = "/run/litek8s/docker-api/docker.sock";

/// The socket's former path, still served for pods that mount it as a file
/// (they lose it when the server restarts).
pub const LEGACY_SOCKET: &str = "/run/litek8s/docker.sock";

/// TCP port of the API on the VM's loopback (the Mac forwards its socket
/// there over vsock).
pub const GUEST_PORT: u16 = 2375;

/// How the engine is reached and publishes ports.
#[cfg(feature = "docker")]
pub struct Settings {
    /// Data directory (containers, networks, volumes).
    pub root: PathBuf,
    /// An already bound listener for clients (the dev supervisor binds the
    /// host socket before the sandbox starts).
    pub listener: Option<std::os::unix::net::UnixListener>,
    /// Private or group-only access to container summaries.
    pub read_only_listener: Option<std::os::unix::net::UnixListener>,
    /// Also serve on this TCP address (the VM).
    pub tcp: Option<std::net::SocketAddr>,
    pub publisher: Publisher,
    /// Paths that mean "the Docker socket" in bind mounts.
    pub socket_aliases: Vec<String>,
}

/// Bind inside an owner-only staging directory, then publish the socket
/// once its inode has the selected owner and mode.
#[cfg(feature = "docker")]
pub(crate) fn bind_private_socket(path: &std::path::Path, group: Option<&str>) -> Result<std::os::unix::net::UnixListener> {
    use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
    use std::path::Path;
    let gid = group.map(group_id).transpose()?;
    let parent = path.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        let mut missing: Vec<_> = parent.ancestors().take_while(|dir| !dir.as_os_str().is_empty() && !dir.exists()).collect();
        while let Some(dir) = missing.pop() {
            std::fs::DirBuilder::new().mode(0o700).create(dir)?;
            if let Some(gid) = gid {
                std::os::unix::fs::chown(dir, None, Some(gid))?;
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o750))?;
            }
        }
    }
    let parent = parent.canonicalize()?;
    let metadata = std::fs::metadata(&parent)?;
    // SAFETY: geteuid has no side effects and takes no arguments.
    let uid = unsafe { libc::geteuid() };
    anyhow::ensure!(metadata.is_dir() && metadata.uid() == uid,
        "Docker socket directory {} must be owned by this process's user", parent.display());
    let mode = metadata.mode();
    let system_runtime_dir = cfg!(target_os = "linux") && uid == 0 && parent == Path::new("/run")
        && mode & 0o022 == 0;
    let private = if let Some(gid) = gid {
        metadata.gid() == gid && mode & 0o027 == 0 && mode & 0o010 != 0
    } else {
        mode & 0o077 == 0 || system_runtime_dir
    };
    anyhow::ensure!(private, "Docker socket directory {} must use mode 0700 or the selected group with mode 0750", parent.display());
    let target = parent.join(path.file_name().context("Docker socket path has no filename")?);
    match std::fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.file_type().is_socket() => {
            anyhow::ensure!(std::os::unix::net::UnixStream::connect(&target).is_err(),
                "Docker socket {} is already in use", target.display());
        }
        Ok(_) => anyhow::bail!("{} is not a Docker socket", target.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let stage = tempfile::Builder::new().prefix(".s").rand_bytes(4).tempdir_in(&parent)?;
    let staged = stage.path().join("s");
    let listener = std::os::unix::net::UnixListener::bind(&staged)
        .with_context(|| format!("bind Docker socket {}", target.display()))?;
    if let Some(gid) = gid {
        std::os::unix::fs::chown(&staged, None, Some(gid))?;
    }
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(if gid.is_some() { 0o660 } else { 0o600 }))?;
    std::fs::rename(&staged, &target).with_context(|| format!("publish Docker socket {}", target.display()))?;
    Ok(listener)
}

#[cfg(feature = "docker")]
fn group_id(name: &str) -> Result<u32> {
    let group = std::ffi::CString::new(name)?;
    let mut record = std::mem::MaybeUninit::<libc::group>::uninit();
    let mut result = std::ptr::null_mut();
    let mut bytes = vec![0u8; 64 * 1024];
    // SAFETY: the name is NUL terminated and all outputs have valid storage
    // for the duration of the reentrant lookup.
    let status = unsafe {
        libc::getgrnam_r(group.as_ptr(), record.as_mut_ptr(), bytes.as_mut_ptr().cast(), bytes.len(), &mut result)
    };
    if status != 0 {
        return Err(std::io::Error::from_raw_os_error(status)).context("resolve Docker socket group");
    }
    anyhow::ensure!(!result.is_null(), "unknown Docker socket group {name:?}");
    // SAFETY: a non-null result from getgrnam_r points at the initialized record.
    Ok(unsafe { (*result).gr_gid })
}

/// Start the engine and serve the API; returns once listening.
#[cfg(feature = "docker")]
pub(crate) async fn start(settings: Settings, images: Arc<crate::kube::agent::crun::image::ImageStore>) -> Result<Arc<Engine>> {
    let engine = Engine::start(EngineOptions {
        root: settings.root,
        images,
        publisher: settings.publisher,
        socket_aliases: settings.socket_aliases,
        internal_socket: PathBuf::from(INTERNAL_SOCKET),
    })
    .await?;
    if let Some(l) = settings.listener {
        l.set_nonblocking(true)?;
        let l = tokio::net::UnixListener::from_std(l)?;
        tokio::spawn(api::serve_unix(engine.clone(), l));
    }
    if let Some(listener) = settings.read_only_listener {
        listener.set_nonblocking(true)?;
        let listener = tokio::net::UnixListener::from_std(listener)?;
        tokio::spawn(api::serve_unix_read_only(engine.clone(), listener));
    }
    // Only the socket file is replaced: the directory (maybe created first
    // by a pod's DirectoryOrCreate hostPath) stays, so mounts of it see the
    // new socket.
    std::fs::create_dir_all(INTERNAL_SOCKET_DIR)?;
    for path in [INTERNAL_SOCKET, LEGACY_SOCKET] {
        let _ = std::fs::remove_file(path);
        let l = tokio::net::UnixListener::bind(path).with_context(|| format!("failed to listen on {path}"))?;
        tokio::spawn(api::serve_unix(engine.clone(), l));
    }
    if let Some(addr) = settings.tcp {
        let l = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("failed to listen on {addr}"))?;
        tokio::spawn(api::serve_tcp(engine.clone(), l));
    }
    Ok(engine)
}

#[cfg(test)]
#[cfg(feature = "docker")]
mod socket_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn explicit_socket_is_published_privately_and_can_be_restarted() -> Result<()> {
        let directory = tempfile::tempdir()?;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
        let path = directory.path().join("api.sock");
        let listener = bind_private_socket(&path, None)?;
        assert_eq!(std::fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        let client = std::os::unix::net::UnixStream::connect(&path)?;
        let (accepted, _) = listener.accept()?;
        assert!(bind_private_socket(&path, None).is_err());
        let (probe, _) = listener.accept()?;
        drop((probe, accepted, client, listener));
        let listener = bind_private_socket(&path, None)?;
        let _client = std::os::unix::net::UnixStream::connect(&path)?;
        let _ = listener.accept()?;
        Ok(())
    }
}
