//! Opt-in, single-consumer ext4 local PVs. A PV never authorizes formatting
//! or mounting a device by itself. The node administrator provisions a
//! dedicated filesystem and records its UUID and path against the PV UID.
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    os::{
        fd::AsRawFd,
        unix::fs::{FileExt, FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::{crun, csi, registered, runtime::FilesystemGroup, selinux, volume_group};
use crate::kube::controllers::local_volume::IscsiTarget;

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Device {
    path: PathBuf,
    uuid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    iscsi: Option<IscsiTarget>,
}

pub(super) fn check_ext4(file: &File, uuid: &str) -> Result<()> {
    // s_magic and s_uuid in the primary ext4 superblock. Mount with an
    // explicit filesystem type, never probe or format unrecognized media.
    let mut sb = [0; 120];
    file.read_exact_at(&mut sb, 1024)?;
    let id = &sb[104..120];
    ensure!(
        sb[56..58] == [0x53, 0xef]
            && id.iter().any(|v| *v != 0)
            && uuid
                == [0..4, 4..6, 6..8, 8..10, 10..16]
                    .map(|range| hex::encode(&id[range]))
                    .join("-"),
        "local device has no matching ext4 filesystem"
    );
    Ok(())
}

impl Device {
    fn open(&self, requested: &Path) -> Result<File> {
        ensure!(
            self.path == requested
                && requested.parent() == Some(Path::new("/dev"))
                && requested
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(registered::component),
            "PV does not name the registered local device"
        );
        let pinned = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
            .open(requested)?;
        ensure!(
            pinned.metadata()?.file_type().is_block_device(),
            "expected a block device"
        );
        let file = File::open(fd_path(&pinned))?;
        check_ext4(&file, &self.uuid)?;
        Ok(file)
    }
}

// Verify the kernel's active session and SCSI address, even when the same
// device node and filesystem UUID are reused by another target.
pub(super) fn verify_session(sys: &Path, rdev: u64, target: &IscsiTarget) -> Result<u32> {
    let dev = format!("{}:{}", libc::major(rdev), libc::minor(rdev));
    let scsi = sys
        .join("dev/block")
        .join(dev)
        .join("device")
        .canonicalize()?;
    let address = scsi
        .file_name()
        .and_then(|v| v.to_str())
        .context("invalid SCSI device")?;
    let fields: Vec<u32> = address
        .split(':')
        .map(str::parse)
        .collect::<Result<_, _>>()?;
    ensure!(
        fields.len() == 4 && fields[3] == u32::from(target.lun),
        "wrong iSCSI LUN"
    );
    let session = scsi
        .ancestors()
        .filter_map(|p| {
            p.file_name()?
                .to_str()?
                .strip_prefix("session")?
                .parse::<u32>()
                .ok()
        })
        .next()
        .context("device is not attached over iSCSI")?;
    let class = sys.join("class");
    let name =
        fs::read_to_string(class.join(format!("iscsi_session/session{session}/targetname")))?;
    let connection = class.join(format!("iscsi_connection/connection{session}:0"));
    let address = fs::read_to_string(connection.join("address"))?;
    let port = fs::read_to_string(connection.join("port"))?;
    ensure!(
        name.trim() == target.iqn
            && address.trim() == target.target_portal.ip().to_string()
            && port.trim().parse::<u16>()? == target.target_portal.port(),
        "unexpected iSCSI session"
    );
    Ok(session)
}

pub(super) enum Source {
    Local(PathBuf),
    Iscsi(IscsiTarget),
}

fn fd_path(file: &File) -> String {
    format!("/proc/self/fd/{}", file.as_raw_fd())
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct Intent {
    pv_uid: String,
    device: Device,
    rdev: u64,
    context: String,
    read_only: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Publication {
    pub(super) target: PathBuf,
    pub(super) source: PathBuf,
    mount: u64,
    rdev: u64,
    uuid: String,
    pub(super) iscsi: Option<IscsiTarget>,
}

impl Publication {
    pub(super) fn verify(&self, current: &Path) -> Result<()> {
        ensure!(
            self.source == current
                && current.symlink_metadata()?.file_type().is_block_device()
                && current.symlink_metadata()?.rdev() == self.rdev,
            "local device changed"
        );
        if let Some(target) = &self.iscsi {
            verify_session(Path::new("/sys"), self.rdev, target)?;
        }
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&self.target)?;
        ensure!(
            root.metadata()?.dev() == self.rdev && volume_group::mount_id(&root)? == self.mount,
            "local device publication changed"
        );
        Ok(())
    }

    pub(super) fn identity(&self) -> (&Path, &str) {
        (&self.source, &self.uuid)
    }
}

impl Intent {
    fn verify(&self, target: &Path) -> Result<(File, u64)> {
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(target)?;
        let meta = root.metadata()?;
        ensure!(
            meta.dev() == self.rdev && meta.ino() == 2,
            "unexpected local filesystem mount"
        );
        let id = volume_group::mount_id(&root)?;
        selinux::verify_mount_context(&root, id, &self.context)?;
        Ok((root, id))
    }

    fn mount(&self, file: &File, target: &Path) -> Result<()> {
        csi::ensure_unmounted_tree(target)?;
        ensure!(
            target.read_dir()?.next().is_none(),
            "local device target is occupied"
        );
        let dev = format!("{}:{}", libc::major(self.rdev), libc::minor(self.rdev));
        let mounts = fs::read("/proc/thread-self/mountinfo")?;
        ensure!(
            !String::from_utf8_lossy(&mounts)
                .lines()
                .any(|s| s.split_ascii_whitespace().nth(2) == Some(&dev)),
            "local device already mounted"
        );
        let from = CString::new(fd_path(file))?;
        let to = CString::new(target.as_os_str().as_encoded_bytes())?;
        let flags =
            libc::MS_NODEV | libc::MS_NOSUID | if self.read_only { libc::MS_RDONLY } else { 0 };
        let options = CString::new(format!("context=\"{}\"", self.context))?;
        // SAFETY: the block descriptor and terminated strings are live for mount.
        let result = unsafe {
            libc::mount(
                from.as_ptr(),
                to.as_ptr(),
                c"ext4".as_ptr(),
                flags,
                options.as_ptr().cast(),
            )
        };
        if result != 0 {
            return Err(std::io::Error::last_os_error()).context("mount registered ext4 PV");
        }
        Ok(())
    }
}

// The node directory and the Pod directory are agent-owned. Keep the
// intent outside the filesystem so a container cannot alter cleanup.
pub(super) fn publish(
    pod: &Path,
    name: &str,
    pv_uid: &str,
    source: Source,
    context: String,
    read_only: bool,
    group: Option<FilesystemGroup>,
) -> Result<Publication> {
    let (_lock, device): (_, Device) = registered::load(pod, "local-devices", name, pv_uid)?;
    let path = match &source {
        Source::Local(path) if device.iscsi.is_none() => path,
        Source::Iscsi(target) if device.iscsi.as_ref() == Some(target) => &device.path,
        _ => anyhow::bail!("PV does not match registered device transport"),
    };
    let file = device.open(path)?;
    let rdev = file.metadata()?.rdev();
    if let Some(target) = &device.iscsi {
        verify_session(Path::new("/sys"), rdev, target)?;
    }
    let intent = Intent {
        pv_uid: pv_uid.into(),
        device,
        rdev,
        context,
        read_only,
    };
    let target = registered::record(pod, "device-volumes", name, &intent)?;
    let dir = target.parent().unwrap();
    if !crun::sys::is_mount_point(&target) {
        intent.mount(&file, &target)?;
    }
    let (root, mount) = intent.verify(&target)?;
    // Revalidate a recovered mount before letting the runtime use it.
    // SAFETY: fstatvfs fills the supplied buffer for a live descriptor.
    let mut stat = std::mem::MaybeUninit::uninit();
    if unsafe { libc::fstatvfs(root.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error()).context("read local mount flags");
    }
    // SAFETY: fstatvfs succeeded.
    let flags = unsafe { stat.assume_init() }.f_flag;
    ensure!(
        flags & libc::ST_NODEV != 0
            && flags & libc::ST_NOSUID != 0
            && (flags & libc::ST_RDONLY != 0) == read_only,
        "unexpected local device mount flags"
    );
    // A restarted worker must not recursively change permissions again
    // while a recovered container is using the filesystem.
    let done = dir.join("group-applied");
    if let Some(group) = group
        && !done.try_exists()?
    {
        volume_group::apply_filesystem_group(&root, group)?;
        File::create_new(done)?.sync_all()?;
        File::open(&dir)?.sync_all()?;
    }
    Ok(Publication {
        source: intent.device.path,
        uuid: intent.device.uuid,
        iscsi: intent.device.iscsi,
        rdev,
        target,
        mount,
    })
}

pub(super) fn unpublish(pod: &Path) -> Result<()> {
    let base = pod.join("device-volumes");
    ensure!(
        pod.symlink_metadata()?.is_dir() && base.symlink_metadata()?.is_dir(),
        "invalid device publication directory"
    );
    for entry in base.read_dir()? {
        let entry = entry?;
        ensure!(entry.file_type()?.is_dir(), "invalid device volume entry");
        let dir = entry.path();
        let target = dir.join("mount");
        if crun::sys::is_mount_point(&target) {
            let intent: Intent = serde_json::from_slice(&fs::read(dir.join("intent.json"))?)?;
            intent.verify(&target)?;
            crun::sys::unmount_image_volume(&target)?;
        }
    }
    csi::ensure_unmounted_tree(&base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iscsi_recovery_checks_the_live_transport_and_lun() -> Result<()> {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir()?;
        let sys = tmp.path();
        let device = sys.join("dev/block/8:0");
        let scsi = sys.join("devices/session5/target7:0:0/7:0:0:1");
        let session = sys.join("class/iscsi_session/session5");
        let connection = sys.join("class/iscsi_connection/connection5:0");
        for dir in [&device, &scsi, &session, &connection] {
            fs::create_dir_all(dir)?;
        }
        symlink(&scsi, device.join("device"))?;
        fs::write(session.join("targetname"), "iqn.2026-01.example:disk\n")?;
        fs::write(connection.join("address"), "10.10.0.4\n")?;
        fs::write(connection.join("port"), "3260\n")?;
        let target = IscsiTarget {
            target_portal: "10.10.0.4:3260".parse()?,
            iqn: "iqn.2026-01.example:disk".into(),
            lun: 1,
            read_only: false,
        };
        let dev = libc::makedev(8, 0);
        verify_session(sys, dev, &target)?;
        assert!(
            verify_session(
                sys,
                dev,
                &IscsiTarget {
                    lun: 0,
                    ..target.clone()
                }
            )
            .is_err()
        );
        assert!(
            verify_session(
                sys,
                dev,
                &IscsiTarget {
                    iqn: "iqn.2026-01.example:other".into(),
                    ..target.clone()
                }
            )
            .is_err()
        );
        fs::write(connection.join("address"), "10.10.0.5")?;
        assert!(verify_session(sys, dev, &target).is_err());
        Ok(())
    }

    #[test]
    fn local_device_registration_checks_exact_superblock_identity() -> Result<()> {
        let file = tempfile::tempfile()?;
        let uuid = "11223344-5566-7788-99aa-bbccddeeff00";
        file.set_len(2048)?;
        assert!(check_ext4(&file, uuid).is_err());
        file.write_all_at(&[0x53, 0xef], 1080)?;
        assert!(check_ext4(&file, "00000000-0000-0000-0000-000000000000").is_err());
        file.write_all_at(&hex::decode(uuid.replace('-', ""))?, 1128)?;
        check_ext4(&file, uuid)?;
        assert!(check_ext4(&file, "11223344-5566-7788-99aa-bbccddeeff01").is_err());
        Ok(())
    }

    #[test]
    fn local_device_never_opens_an_unregistered_source_or_character_device() {
        let dev = Device {
            path: "/dev/null".into(),
            uuid: String::new(),
            iscsi: None,
        };
        assert!(
            dev.open(Path::new("/dev/other"))
                .unwrap_err()
                .to_string()
                .contains("registered")
        );
        assert!(
            dev.open(Path::new("/dev/null"))
                .unwrap_err()
                .to_string()
                .contains("block device")
        );
        for name in [".", "..", "a/b", ""] {
            assert!(!registered::component(name));
        }
    }
}
