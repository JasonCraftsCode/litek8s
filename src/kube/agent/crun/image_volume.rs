//! Pod-owned mounts of immutable images from the crun layer store.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::image::{ImageStore, IndexEntry, PullOptions, Reference};
use super::{sys, write_json};
use crate::kube::agent::ImagePullPolicy;

#[derive(Deserialize, Serialize)]
struct Pin {
    reference: String,
    image: IndexEntry,
}

const PIN: &str = "image.json";
const ROOTFS: &str = "rootfs";

fn is_component(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

fn read_pin(slot: &Path) -> Result<Option<Pin>> {
    let path = slot.join(PIN);
    optional(fs::read(&path))?.map(|bytes| serde_json::from_slice(&bytes))
        .transpose().with_context(|| format!("read image volume record {}", path.display()))
}

pub(super) fn pins(root: &Path) -> Result<Vec<IndexEntry>> {
    let mut pins = Vec::new();
    for pod in optional(fs::read_dir(root))?.into_iter().flatten() {
        let pod = pod?;
        for slot in optional(fs::read_dir(pod.path()))?.into_iter().flatten() {
            if let Some(pin) = read_pin(&slot?.path())? {
                pins.push(pin.image);
            }
        }
    }
    Ok(pins)
}

pub(super) async fn prepare(
    store: &Arc<ImageStore>,
    uid: &str,
    name: &str,
    image: &str,
    policy: ImagePullPolicy,
    auth: Option<(String, String)>,
) -> Result<PathBuf> {
    ensure!(is_component(uid) && is_component(name), "invalid Pod UID or image volume name");
    let reference = Reference::parse(image)?;
    let canonical = reference.canonical();
    let root = store.volume_dir();
    let pod_dir = root.join(uid);
    let slot = pod_dir.join(name);
    let target = slot.join(ROOTFS);
    if let Some(pin) = read_pin(&slot)? {
        ensure!(pin.reference == canonical, "image volume reference changed after setup");
        if sys::image_volume_ready(&target)? {
            return Ok(target);
        }
        let image = store.image_of(&reference, &pin.image).context("pinned volume image is incomplete")?;
        mount(&slot, &image.layers)?;
        return Ok(target);
    }

    // Hold off layer sweeping from lookup through the on-disk pin. Let a
    // registry pull finish independently if the Pod cancels setup, since the
    // image puller can have layer extraction running on a blocking thread.
    let busy = store.busy();
    let image = match policy {
        ImagePullPolicy::Always => None,
        _ => store.volume_image(&reference),
    };
    let (_busy, image) = match image {
        Some(image) => (busy, image),
        None if policy == ImagePullPolicy::Never => {
            anyhow::bail!("image {canonical:?} is not present with pull policy Never");
        }
        None => {
            let store = store.clone();
            let always = policy == ImagePullPolicy::Always;
            tokio::spawn(async move {
                let (arch, variant) = super::image::host_platform();
                let image = store.pull_with(&canonical, &PullOptions {
                    always,
                    check_registry: always,
                    platform: Some((arch.to_owned(), variant.map(str::to_owned))),
                    auth,
                    ..Default::default()
                }).await?;
                Ok::<_, anyhow::Error>((busy, image))
            }).await??
        }
    };
    let result = (|| {
        fs::create_dir_all(&slot)?;
        write_json(&slot.join(PIN), &Pin { reference: reference.canonical(), image: image.entry })?;
        // Persist the ancestors of the record before creating any mount.
        for parent in [&pod_dir, &root, root.parent().context("missing image store root")?] {
            fs::File::open(parent)?.sync_all()?;
        }
        mount(&slot, &image.layers)
    })();
    if let Err(error) = result {
        if let Err(cleanup) = remove_slot(&slot) {
            return Err(error.context(format!("image volume cleanup is pending: {cleanup:#}")));
        }
        return Err(error);
    }
    Ok(target)
}

fn mount(slot: &Path, layers: &[PathBuf]) -> Result<()> {
    let target = slot.join(ROOTFS);
    fs::create_dir_all(&target)?;
    // A crash between the bind and its read-only remount leaves an incomplete
    // mount. Detach it before retrying, with the image still pinned.
    sys::unmount_image_volume(&target)?;
    match layers {
        [] => {
            let empty = slot.join("empty");
            fs::create_dir_all(&empty)?;
            sys::mount_image_bind(&empty, &target)
        }
        [layer] => sys::mount_image_bind(layer, &target),
        [layer, rest @ ..] if rest.iter().all(|other| other == layer) => {
            sys::mount_image_bind(layer, &target)
        }
        _ => sys::mount_image_overlay(&target, layers),
    }
}

fn remove_slot(slot: &Path) -> Result<()> {
    let target = slot.join(ROOTFS);
    sys::unmount_image_volume(&target)?;
    // Only remove empty mountpoints. A failed unmount or unexpected contents
    // leave the record in place so the image remains protected.
    optional(fs::remove_dir(target))?;
    optional(fs::remove_dir(slot.join("empty")))?;
    for entry in optional(fs::read_dir(slot))?.into_iter().flatten() {
        let entry = entry?;
        // An interrupted atomic write may have left a NamedTempFile.
        if entry.file_name().as_encoded_bytes().starts_with(b".tmp") {
            optional(fs::remove_file(entry.path()))?;
        }
    }
    optional(fs::remove_file(slot.join(PIN)))?;
    optional(fs::remove_dir(slot))?;
    Ok(())
}

pub(super) fn remove_pod(root: &Path, uid: &str) -> Result<()> {
    ensure!(is_component(uid), "invalid Pod UID");
    let dir = root.join(uid);
    for slot in optional(fs::read_dir(&dir))?.into_iter().flatten() {
        remove_slot(&slot?.path())?;
    }
    optional(fs::remove_dir(dir))?;
    Ok(())
}

pub(super) fn prune_pods(root: &Path, keep: impl Fn(&str) -> bool) -> Result<()> {
    for entry in optional(fs::read_dir(root))?.into_iter().flatten() {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(uid) = name.to_str().filter(|uid| !keep(uid))
            && let Err(error) = remove_pod(root, uid)
        {
            eprintln!("node-agent: removing orphaned image volumes of Pod {uid}: {error:#}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const IMAGE: &str = "localhost:1/assets:v1";
    const UID: &str = "pod-1";
    const NAME: &str = "assets";

    fn seed(store: &ImageStore, files: &[(&str, &str)]) -> (Reference, IndexEntry) {
        let reference = Reference::parse(IMAGE).unwrap();
        let layers: Vec<_> = files.iter().enumerate().map(|(index, (name, contents))| {
            let diff_id = format!("sha256:{:016x}{:048x}", index + 1, 0);
            let path = store.layer_dir(&diff_id);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join(name), contents).unwrap();
            diff_id
        }).collect();
        let config = json!({
            "os": "linux",
            "architecture": super::super::image::host_platform().0,
            "rootfs": {"diff_ids": layers},
        });
        let entry = store.register(&[reference.canonical()], &serde_json::to_vec(&config).unwrap()).unwrap();
        (reference, entry)
    }

    #[test]
    fn image_volume_keeps_untagged_layers_across_restart_until_orphan_cleanup() {
        let temp = tempfile::tempdir().unwrap();
        let store = ImageStore::open(temp.path()).unwrap();
        let (reference, entry) = seed(&store, &[("file", "original")]);
        let layer = store.layer_dir(&entry.layers[0]);
        let root = store.volume_dir();
        let slot = root.join(UID).join(NAME);
        fs::create_dir_all(slot.join(ROOTFS)).unwrap();
        write_json(&slot.join(PIN), &Pin { reference: reference.canonical(), image: entry.clone() }).unwrap();
        let now = chrono::Utc::now().timestamp() + 1200;
        store.set_key(&reference.canonical(), None).unwrap();
        drop(store);

        let store = ImageStore::open(temp.path()).unwrap();
        store.sweep_at(now).unwrap();
        assert!(!store.entries().iter().any(|(key, _)| key == &reference.canonical()));
        assert!(store.volume_image_configs().unwrap().contains(&entry.config));
        assert_eq!(fs::read(layer.join("file")).unwrap(), b"original");
        assert!(store.image_of(&reference, &entry).is_some());
        prune_pods(&root, |uid| uid == UID).unwrap();
        assert!(slot.exists());

        let unrecognized = slot.join(ROOTFS).join("unexpected");
        fs::write(&unrecognized, "never remove recursively").unwrap();
        assert!(remove_pod(&root, UID).is_err());
        assert!(unrecognized.exists());
        assert!(slot.join(PIN).exists());
        fs::remove_file(unrecognized).unwrap();
        fs::write(slot.join(".tmpInterrupted"), "interrupted journal write").unwrap();
        prune_pods(&root, |_| false).unwrap();
        store.sweep_at(now).unwrap();
        assert!(!root.join(UID).exists());
        assert!(!layer.exists());
        assert!(store.config_blob(&entry.config).is_none());
        assert!(store.volume_image_configs().unwrap().is_empty());
    }

    #[tokio::test]
    async fn image_volume_never_and_failed_pull_leave_no_mount_or_pin() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(ImageStore::open(temp.path()).unwrap());
        let never = prepare(&store, UID, NAME, IMAGE, ImagePullPolicy::Never, None).await.unwrap_err();
        assert!(never.to_string().contains("pull policy Never"));
        assert!(!store.volume_dir().exists());

        let (reference, entry) = seed(&store, &[("file", "cached")]);
        let digest = format!("{}/{}@{}", reference.registry, reference.repository, entry.manifest);
        assert_eq!(
            store.volume_image(&Reference::parse(&digest).unwrap()).unwrap().entry.config,
            entry.config,
        );
        // The test registry deliberately has no listener. Always must try to
        // resolve the tag remotely even though the imported image is cached.
        let error = prepare(&store, UID, NAME, IMAGE, ImagePullPolicy::Always, None).await.unwrap_err();
        assert!(format!("{error:#}").contains("127.0.0.1:1") || format!("{error:#}").contains("localhost:1"));
        assert!(!store.volume_dir().exists());
        assert!(store.get(IMAGE).is_some());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires CAP_SYS_ADMIN in a private Linux mount namespace"]
    async fn image_volume_linux_mount_lifecycle() -> Result<()> {
        for files in [
            &[("data.json", "kitten.jpg")][..],
            &[("os-release", "Alpine Linux"), ("data.json", "kitten.jpg")][..],
        ] {
            // Exercise mountinfo path escaping as well as same-device binds.
            let temp = tempfile::Builder::new().prefix("image volumes ").tempdir()?;
            let store = Arc::new(ImageStore::open(temp.path())?);
            let (reference, entry) = seed(&store, files);
            let target = prepare(&store, UID, NAME, IMAGE, ImagePullPolicy::IfNotPresent, None).await?;
            for (name, contents) in files {
                assert_eq!(fs::read_to_string(target.join(name))?, *contents);
            }
            assert!(sys::image_volume_ready(&target)?);
            assert_eq!(fs::write(target.join("write"), "x").unwrap_err().raw_os_error(), Some(libc::EROFS));
            store.set_key(&reference.canonical(), None)?;
            let now = chrono::Utc::now().timestamp() + 1200;
            store.sweep_at(now)?;
            drop(store);

            let store = Arc::new(ImageStore::open(temp.path())?);
            assert_eq!(prepare(&store, UID, NAME, IMAGE, ImagePullPolicy::Always, None).await?, target);
            sys::unmount_image_volume(&target)?;
            // Simulate interruption after the bind and before the security
            // remount. Recovery rebuilds it from the pinned image even after
            // removing the last named reference.
            sys::bind(&store.layer_dir(&entry.layers[0]), &target)?;
            assert!(!sys::image_volume_ready(&target)?);
            assert_eq!(prepare(&store, UID, NAME, IMAGE, ImagePullPolicy::Never, None).await?, target);
            assert!(sys::image_volume_ready(&target)?);
            for (name, contents) in files {
                assert_eq!(fs::read_to_string(target.join(name))?, *contents);
            }
            remove_pod(&store.volume_dir(), UID)?;
            assert!(!target.exists());
            store.sweep_at(now)?;
            assert!(!store.layer_dir(&entry.layers[0]).exists());
        }
        Ok(())
    }
}
