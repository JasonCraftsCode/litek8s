//! Dedicated RWOP exports. Only a root-installed, per-PV registration can
//! authorize the worker to contact a server. Never run a recursive ownership
//! or label walk on remote data.
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::{crun, csi, registered, volume_group};
use crate::kube::controllers::local_volume::NfsExport;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Intent {
    pv_uid: String,
    export: NfsExport,
    read_only: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Publication {
    pub(super) target: PathBuf,
    pub(super) export: NfsExport,
    mount: u64,
}

fn open_root(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_PATH)
        .open(path)?)
}

impl Publication {
    pub(super) fn verify(&self, export: &NfsExport) -> Result<()> {
        ensure!(
            export == &self.export
                && volume_group::mount_id(&open_root(&self.target)?)? == self.mount,
            "NFS publication changed"
        );
        Ok(())
    }
}

impl Intent {
    fn source(&self) -> String {
        format!("{}:{}", self.export.server, self.export.path)
    }

    fn check_mount(&self, mounts: &str, id: u64) -> Result<()> {
        let prefix = format!("{id} ");
        let line = mounts
            .lines()
            .find(|l| l.starts_with(&prefix))
            .context("NFS mount is gone")?;
        let (left, right) = line.split_once(" - ").context("invalid NFS mountinfo")?;
        let mut fields = left.split_ascii_whitespace();
        ensure!(fields.nth(3) == Some("/"), "unexpected NFS subtree");
        let flags = fields.nth(1).context("missing NFS mount flags")?;
        let has = |v| flags.split(',').any(|f| f == v);
        ensure!(
            has("nosuid") && has("nodev") && has(if self.read_only { "ro" } else { "rw" }),
            "unsafe NFS mount flags"
        );
        let mut fields = right.split_ascii_whitespace();
        let version = &self.export.version;
        ensure!(
            fields.next() == Some(if version == "3" { "nfs" } else { "nfs4" })
                && fields.next() == Some(self.source().as_str()),
            "NFS source changed"
        );
        let options = fields.next().context("missing NFS options")?;
        ensure!(
            !options.split(',').any(|v| v.starts_with("context="))
                && options.split(',').any(|v| v == format!("vers={version}"))
                && options.split(',').any(|v| v == "proto=tcp"),
            "unexpected NFS protocol"
        );
        Ok(())
    }

    fn mount(&self, target: &Path) -> Result<()> {
        csi::ensure_unmounted_tree(target)?;
        ensure!(
            target.read_dir()?.next().is_none(),
            "NFS mount target occupied"
        );
        let source = self.source();
        let table = fs::read("/proc/thread-self/mountinfo")?;
        ensure!(
            !String::from_utf8_lossy(&table).lines().any(|l| l
                .split_once(" - ")
                .is_some_and(|(_, r)| r.split_ascii_whitespace().nth(1) == Some(source.as_str()))),
            "exclusive NFS export already mounted"
        );
        let mode = if self.read_only { "ro" } else { "rw" };
        // Kubernetes' NFS plugin sets neither a context option nor
        // SELinuxRelabel. Access is governed by the server and node policy.
        let options = format!(
            "{mode},vers={},proto=tcp,nosuid,nodev,retry=0",
            self.export.version
        );
        // Use the distribution mount helper for protocol negotiation and
        // rpc.statd. The helper gets neither shell syntax nor arbitrary flags.
        let status = Command::new("/sbin/mount.nfs")
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .arg(source)
            .arg(target)
            .arg("-o")
            .arg(options)
            .status()
            .context("run mount.nfs")?;
        ensure!(status.success(), "mount.nfs failed: {status}");
        Ok(())
    }
}

pub(super) fn publish(
    pod: &Path,
    name: &str,
    pv_uid: &str,
    export: NfsExport,
    read_only: bool,
) -> Result<Publication> {
    let (_lock, allowed): (_, NfsExport) = registered::load(pod, "nfs-exports", name, pv_uid)?;
    ensure!(
        allowed == export,
        "NFS export is not registered for this PV"
    );
    let intent = Intent {
        pv_uid: pv_uid.into(),
        export,
        read_only,
    };
    let target = registered::record(pod, "nfs-volumes", name, &intent)?;
    if !crun::sys::is_mount_point(&target) {
        intent.mount(&target)?;
    }
    let root = open_root(&target)?;
    let mount = volume_group::mount_id(&root)?;
    intent.check_mount(
        &String::from_utf8_lossy(&fs::read("/proc/thread-self/mountinfo")?),
        mount,
    )?;

    Ok(Publication {
        target,
        export: intent.export,
        mount,
    })
}

pub(super) fn unpublish(pod: &Path) -> Result<()> {
    let base = pod.join("nfs-volumes");
    ensure!(
        pod.symlink_metadata()?.is_dir() && base.symlink_metadata()?.is_dir(),
        "invalid NFS publication directory"
    );
    for entry in base.read_dir()? {
        let entry = entry?;
        ensure!(entry.file_type()?.is_dir(), "invalid NFS volume entry");
        let dir = entry.path();
        let target = dir.join("mount");
        if crun::sys::is_mount_point(&target) {
            let intent: Intent = serde_json::from_slice(&fs::read(dir.join("intent.json"))?)?;
            let root = open_root(&target)?;
            intent.check_mount(
                &String::from_utf8_lossy(&fs::read("/proc/thread-self/mountinfo")?),
                volume_group::mount_id(&root)?,
            )?;
            drop(root);
            crun::sys::unmount_image_volume(&target)?;
        }
    }
    csi::ensure_unmounted_tree(&base)
}

#[test]
fn nfs_recovery_matches_export_protocol_mount_flags_and_identity() -> Result<()> {
    let intent = Intent {
        pv_uid: "uid".into(),
        export: NfsExport {
            server: "10.0.0.2".parse()?,
            path: "/export/one".into(),
            version: "4.0".into(),
            read_only: false,
        },
        read_only: false,
    };
    let table = "72 1 0:76 / /mnt rw,nodev,nosuid shared:12 - nfs4 10.0.0.2:/export/one rw,vers=4.0,proto=tcp";
    intent.check_mount(table, 72)?;
    assert!(intent.check_mount(table, 7).is_err());
    for (from, to) in [
        ("nodev", "dev"),
        ("nosuid", "suid"),
        ("rw,", "ro,"),
        ("one", "two"),
        ("4.0", "4.1"),
        ("tcp", "udp"),
        ("tcp", "tcp,context=other"),
        (" / ", " /subtree "),
    ] {
        assert!(
            intent.check_mount(&table.replace(from, to), 72).is_err(),
            "{from}"
        );
    }
    Ok(())
}
