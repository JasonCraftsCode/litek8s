//! crictl initializes both services even for a runtime-only command.
//! Keep the image surface read-only and never pull an absent reference.
use super::super::{
    cri::api::*,
    crun::image::{ImageStore, Reference},
};
use super::{Error, Reply, decode};
use prost::Message;
use std::{collections::BTreeMap, path::Path, sync::Arc};

#[cfg(target_os = "linux")]
fn filesystem(root: &Path) -> Option<String> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let mounts = std::fs::read("/proc/self/mountinfo").ok()?;
    let root = root.canonicalize().ok()?;
    super::super::mount_slot::mount_points(&mounts)
        .filter(|(_, p)| root.starts_with(Path::new(OsStr::from_bytes(p))))
        .max_by_key(|(_, p)| p.len())
        .and_then(|(_, p)| String::from_utf8(p.into_owned()).ok())
}
#[cfg(not(target_os = "linux"))]
fn filesystem(_: &Path) -> Option<String> {
    None
}

async fn usage(store: &ImageStore) -> Reply {
    let root = store.root();
    let report = crate::dev::disk::cached(root.to_owned(), String::new()).await;
    if report.computed_unix_ms == 0 {
        return Err(Error::Unavailable);
    }
    let sample = FilesystemUsage {
        timestamp: (report.computed_unix_ms as i64).saturating_mul(1_000_000),
        fs_id: filesystem(root).map(|mountpoint| FilesystemIdentifier { mountpoint }),
        used_bytes: Some(UInt64Value {
            value: report.total(),
        }),
        inodes_used: None,
    };
    Ok(ImageFsInfoResponse {
        image_filesystems: vec![sample],
        ..Default::default()
    }
    .encode_to_vec())
}

fn list(store: &ImageStore, filter: Option<ImageSpec>) -> Vec<Image> {
    let mut images = BTreeMap::new();
    for (key, entry) in store.entries() {
        let image = images.entry(entry.config.clone()).or_insert_with(|| Image {
            id: entry.config.clone(),
            size: entry.layers.iter().map(|d| store.layer_size(d)).sum(),
            ..Default::default()
        });
        image.pinned |= entry.pinned;
        if key == entry.config {
            continue;
        }
        if let Ok(reference) = Reference::parse(&key) {
            if reference.tag.is_some() && reference.digest.is_none() {
                image.repo_tags.push(key);
            }
            let digest = if entry.top.is_empty() {
                entry.manifest
            } else {
                entry.top
            };
            let name = format!("{}/{}@{digest}", reference.registry, reference.repository);
            if !image.repo_digests.contains(&name) {
                image.repo_digests.push(name)
            }
        }
    }
    let wanted = filter.map(|f| f.image).unwrap_or_default();
    let canonical = Reference::parse(&wanted).ok().map(|r| r.canonical());
    images
        .into_values()
        .filter(|i| {
            wanted.is_empty()
                || i.id == wanted
                || canonical
                    .as_ref()
                    .is_some_and(|s| i.repo_tags.contains(s) || i.repo_digests.contains(s))
        })
        .collect()
}

pub(super) async fn call(store: Arc<ImageStore>, path: &str, data: &[u8]) -> Reply {
    let (filter, status) = match path {
        "/runtime.v1.ImageService/ImageFsInfo" => {
            decode::<ImageFsInfoRequest>(data)?;
            return usage(&store).await;
        }
        "/runtime.v1.ImageService/ListImages" => (
            decode::<ListImagesRequest>(data)?
                .filter
                .and_then(|f| f.image),
            false,
        ),
        "/runtime.v1.ImageService/ImageStatus" => {
            let spec = decode::<ImageStatusRequest>(data)?
                .image
                .filter(|s| !s.image.is_empty())
                .ok_or(Error::Invalid)?;
            (Some(spec), true)
        }
        _ => return Err(Error::Unsupported),
    };
    let mut images = tokio::task::spawn_blocking(move || list(&store, filter))
        .await
        .map_err(|_| Error::Unavailable)?;
    if status {
        Ok(ImageStatusResponse {
            image: images.pop(),
            ..Default::default()
        }
        .encode_to_vec())
    } else {
        Ok(ListImagesResponse { images }.encode_to_vec())
    }
}
