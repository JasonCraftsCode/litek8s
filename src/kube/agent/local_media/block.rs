//! A reverse index survives loss of the worker's exclusive file descriptors.
//! Never authorize a disk from a publication or follow a Pod device link.
use super::*;
use crate::kube::agent::{mount_slot, volumes::checked_dir};
use std::{
    io::{ErrorKind, Write},
    os::unix::fs::symlink,
};

const INDEX: &str = "plugins/kubernetes.io/local-volume/volumeDevices";
const LINKS: &str = "volumeDevices/kubernetes.io~local-volume";

fn index(pod: &Path) -> Result<PathBuf> {
    let node = pod.ancestors().nth(2).context("missing node")?;
    let mut path = node.to_owned();
    for part in Path::new(INDEX) {
        path.push(part);
        match path.symlink_metadata() {
            Ok(meta) => ensure!(meta.is_dir(), "invalid block index directory"),
            Err(e) if e.kind() == ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(node.join(INDEX))
}

fn pod_id(pod: &Path) -> Result<&str> {
    pod.file_name()
        .and_then(|n| n.to_str())
        .filter(|n| registered::component(n))
        .context("invalid block Pod UID")
}

fn read(path: &Path) -> Result<Assignment> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= 4096,
        "invalid block publication"
    );
    Ok(serde_json::from_reader(file)?)
}

// Called under the device registration lock, including for Filesystem
// requests. A replacement assignment must wait for the old Pod's teardown.
pub(super) fn check(pod: &Path, disk: &Assignment) -> Result<()> {
    let dir = index(pod)?.join(&disk.device);
    match dir.symlink_metadata() {
        Ok(meta) => ensure!(meta.is_dir(), "invalid device index"),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    for entry in dir.read_dir()? {
        match read(&entry?.path()) {
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == ErrorKind::NotFound) =>
            {
                continue;
            }
            result => ensure!(
                result? == *disk,
                "device still published for another assignment"
            ),
        }
    }
    Ok(())
}

// Acquire before dispatching blocking work. Cancellation can drop the
// waiter while this descriptor still excludes Pod cleanup.
pub(in crate::kube::agent) fn reserve(pod: &Path) -> Result<File> {
    let links = pod.join(LINKS);
    checked_dir(pod, &links)?;
    let lock = File::open(&links)?;
    lock.try_lock().context("block publication busy")?;
    Ok(lock)
}

pub(super) fn publish(pod: &Path, disk: &Assignment) -> Result<()> {
    let root = index(pod)?;
    let dir = root.join(&disk.device);
    checked_dir(pod.ancestors().nth(2).unwrap(), &dir)?;
    let record = dir.join(pod_id(pod)?);
    if !record.try_exists()? {
        // Stage outside the device directory so an interrupted write
        // can never be mistaken for a consumer.
        let mut tmp = tempfile::NamedTempFile::new_in(&root)?;
        tmp.write_all(&serde_json::to_vec(disk)?)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(&record)?;
        File::open(&dir)?.sync_all()?;
    }
    let links = pod.join(LINKS);
    let link = links.join(&disk.pv_uid);
    match symlink(&disk.path, &link) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        result => result?,
    }
    File::open(links)?.sync_all()?;
    verify(pod, disk)
}

pub(super) fn verify(pod: &Path, disk: &Assignment) -> Result<()> {
    let record = index(pod)?.join(&disk.device).join(pod_id(pod)?);
    ensure!(
        read(&record)? == *disk && fs::read_link(pod.join(LINKS).join(&disk.pv_uid))? == disk.path,
        "local block mapping changed"
    );
    Ok(())
}

pub(in crate::kube::agent) fn unpublish(pod: &Path) -> Result<()> {
    let links = pod.join(LINKS);
    if !links.try_exists()? {
        return Ok(());
    }
    ensure!(
        pod.symlink_metadata()?.is_dir()
            && pod.join("volumeDevices").symlink_metadata()?.is_dir()
            && links.symlink_metadata()?.is_dir(),
        "invalid block mapping directory"
    );
    let lock = File::open(&links)?;
    lock.try_lock().context("block publication still running")?;
    mount_slot::ensure_unmounted_tree(&links)?;
    let root = index(pod)?;
    if root.try_exists()? {
        ensure!(root.symlink_metadata()?.is_dir(), "invalid device index");
        for entry in root.read_dir()? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let record = entry.path().join(pod_id(pod)?);
            if !record.try_exists()? {
                continue;
            }
            let disk = read(&record)?;
            ensure!(
                disk.mode == "Block"
                    && registered::component(&disk.pv_uid)
                    && entry.file_name() == disk.device.as_str(),
                "unexpected block record"
            );
            let link = links.join(&disk.pv_uid);
            match fs::read_link(&link) {
                Ok(path) => {
                    ensure!(path == disk.path, "foreign block link");
                    fs::remove_file(link)?;
                    lock.sync_all()?;
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            fs::remove_file(record)?;
            File::open(entry.path())?.sync_all()?;
        }
    }
    ensure!(links.read_dir()?.next().is_none(), "unknown block mapping");
    Ok(())
}

#[test]
fn interrupted_publication_recovers_without_following_or_replacing_links() -> Result<()> {
    let root = tempfile::tempdir()?;
    let pod = root.path().join("pods/first");
    let disk = Assignment {
        iscsi: None,
        pv_uid: "pv".into(),
        path: "/dev/example".into(),
        device: "7:1".into(),
        diskseq: 1,
        boot_id: "boot".into(),
        bytes: 4096,
        mode: "Block".into(),
        uuid: String::new(),
        format_blank: false,
        grow_to: None,
    };
    let guard = reserve(&pod)?;
    assert!(reserve(&pod).is_err());
    assert!(unpublish(&pod).is_err());
    publish(&pod, &disk)?;
    let link = pod.join(LINKS).join("pv");
    fs::remove_file(&link)?;
    assert!(verify(&pod, &disk).is_err());
    publish(&pod, &disk)?;
    check(&pod, &disk)?;
    let mut replacement = disk.clone();
    replacement.diskseq += 1;
    assert!(check(&pod, &replacement).is_err());
    drop(guard);
    fs::remove_file(&link)?;
    symlink("/dev/other", &link)?;
    assert!(unpublish(&pod).is_err());
    assert_eq!(fs::read_link(&link)?, Path::new("/dev/other"));
    fs::remove_file(&link)?;
    unpublish(&pod)?;
    unpublish(&pod)?;
    check(&pod, &replacement)
}
