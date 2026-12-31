//! Lock and remember the inode so a restart can reclaim only our stale socket.
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, Write},
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    time::Duration,
};
use tokio::net::{UnixListener, UnixStream};

pub(super) struct Bound {
    path: PathBuf,
    record: String,
    _lock: File,
}
impl Bound {
    pub(super) fn name(&self) -> &str {
        self.path.file_name().unwrap().to_str().unwrap()
    }
}
fn identity(m: &fs::Metadata) -> String {
    format!("litek8s-node-rpc-v1 {} {}", m.dev(), m.ino())
}
impl Drop for Bound {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.file_type().is_socket() && identity(&m) == self.record)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}
pub(super) async fn bind(path: PathBuf) -> Result<(Bound, UnixListener)> {
    let owner = unsafe { libc::geteuid() };
    let dir = path.parent().context("socket directory")?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("socket filename")?;
    ensure!(
        path.is_absolute() && dir.canonicalize()? == dir && name.ends_with(".sock"),
        "use a canonical absolute .sock path"
    );
    let m = fs::symlink_metadata(dir)?;
    ensure!(
        m.is_dir() && m.uid() == owner && m.mode() & 0o077 == 0,
        "socket directory must be private and owned by the worker"
    );
    let mut lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(format!(".{name}.owner")))?;
    let m = lock.metadata()?;
    ensure!(
        m.is_file() && m.nlink() == 1 && m.uid() == owner && m.len() < 128 && m.mode() & 0o077 == 0,
        "invalid socket owner record"
    );
    lock.try_lock().context("worker socket already in use")?;
    let mut old = String::new();
    lock.read_to_string(&mut old)?;
    ensure!(
        old.is_empty() || old.starts_with("litek8s-node-rpc-v1 "),
        "unknown owner record"
    );
    if let Ok(m) = fs::symlink_metadata(&path) {
        ensure!(
            m.file_type().is_socket() && m.uid() == owner && identity(&m) == old,
            "refusing foreign socket"
        );
        let probe =
            tokio::time::timeout(Duration::from_secs(1), UnixStream::connect(&path)).await?;
        ensure!(
            probe.is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused)
                && identity(&fs::symlink_metadata(&path)?) == old,
            "socket may be active"
        );
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    let record = identity(&fs::symlink_metadata(&path)?);
    let mut guard = Bound {
        path,
        record,
        _lock: lock,
    };
    fs::set_permissions(&guard.path, fs::Permissions::from_mode(0o600))?;
    guard._lock.rewind()?;
    guard._lock.set_len(0)?;
    guard._lock.write_all(guard.record.as_bytes())?;
    guard._lock.sync_all()?;
    Ok((guard, listener))
}

#[tokio::test]
async fn node_rpc_restart_reclaims_only_an_owned_dead_listener() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().canonicalize()?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    let path = dir.join("restart.sock");
    let listener = UnixListener::bind(&path)?;
    let record = dir.join(".restart.sock.owner");
    fs::write(&record, identity(&fs::symlink_metadata(&path)?))?;
    fs::set_permissions(&record, fs::Permissions::from_mode(0o600))?;
    assert!(bind(path.clone()).await.is_err());
    drop(listener);
    let (guard, listener) = bind(path.clone()).await?;
    assert!(path.exists());
    drop(listener);
    drop(guard);
    assert!(!path.exists());
    Ok(())
}
