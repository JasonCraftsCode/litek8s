//! Hold the published block device open across agent restarts. A read-only
//! loop device keeps the backing device's kernel reference while the runtime
//! grants access to the original device's major and minor numbers.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use tokio::process::Command;

pub(super) async fn pin(target: &Path) -> Result<()> {
    let sys_block = Path::new("/sys/block");
    if locks(sys_block, target)?.is_empty() {
        losetup("--find", Some("--read-only"), target).await?;
        ensure!(
            !locks(sys_block, target)?.is_empty(),
            "CSI block device pin is not visible in sysfs"
        );
    }
    Ok(())
}

pub(super) async fn unpin(target: &Path) -> Result<()> {
    // A publish RPC may fail before the pin is created. There is no
    // /sys/block on the non-Linux hosts that run the mock CSI tests.
    if cfg!(target_os = "linux") {
        for device in locks(Path::new("/sys/block"), target)? {
            losetup("--detach", None, &device).await?;
        }
    }
    Ok(())
}

fn locks(sys_block: &Path, target: &Path) -> Result<Vec<PathBuf>> {
    let mut devices = Vec::new();
    for entry in std::fs::read_dir(sys_block).context("list CSI block device pins")? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(number) = name.to_str().and_then(|name| name.strip_prefix("loop")) else {
            continue;
        };
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        match std::fs::read(entry.path().join("loop/backing_file")) {
            Ok(backing) => {
                let path = backing.strip_suffix(b"\n").unwrap_or(&backing);
                let path = path.strip_suffix(b" (deleted)").unwrap_or(path);
                if target.as_os_str().as_encoded_bytes() == path {
                    devices.push(Path::new("/dev").join(name));
                }
            }
            Err(error)
                if error.kind() == ErrorKind::NotFound
                    || error.raw_os_error() == Some(libc::ENXIO) => {}
            Err(error) => return Err(error).context("read CSI block device pin"),
        }
    }
    Ok(devices)
}

async fn losetup(action: &str, option: Option<&str>, path: &Path) -> Result<()> {
    let mut command = Command::new("losetup");
    command
        .args([action])
        .args(option)
        .arg("--")
        .arg(path)
        .kill_on_drop(true);
    let output = tokio::time::timeout(super::TIMEOUT, command.output())
        .await
        .context("losetup timed out")?
        .context("run losetup for CSI block device")?;
    ensure!(
        output.status.success(),
        "losetup {action} failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csi_block_pins_are_recovered_by_exact_publish_path() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let target = Path::new("/var/lib/kubelet/publish/disk/pod");
        for (name, backing) in [
            ("loop2", "/var/lib/kubelet/publish/disk/pod\n"),
            ("loop3", "/var/lib/kubelet/publish/disk/pod-other\n"),
            ("loop4", "/var/lib/kubelet/publish/disk/pod (deleted)\n"),
        ] {
            let path = dir.path().join(name).join("loop");
            std::fs::create_dir_all(&path)?;
            std::fs::write(path.join("backing_file"), backing)?;
        }
        let mut found = locks(dir.path(), target)?;
        found.sort();
        assert_eq!(
            found,
            [PathBuf::from("/dev/loop2"), PathBuf::from("/dev/loop4")]
        );
        Ok(())
    }
}
