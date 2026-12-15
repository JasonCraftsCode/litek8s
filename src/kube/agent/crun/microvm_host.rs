//! Shared crun services used to prepare hardware-isolated Pod sandboxes.

use std::net::Ipv4Addr;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, ensure};

use super::{CrunPods, image, net};

impl CrunPods {
    /// Keep image layers available until the host launch record pins them.
    pub(crate) async fn vm_image_guard(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.inner.vm_image_lifecycle.clone().lock_owned().await
    }

    fn vm_ipam(&self) -> Result<&Mutex<net::Ipam>> {
        self.inner.ipam.as_ref().context("microVM Pods require the built-in Pod bridge and IPAM")
    }

    /// Roll forward an established lease after an interrupted sandbox setup.
    pub(crate) fn vm_reserve_ip(&self, owner: &str) -> Result<Ipv4Addr> {
        validate_owner(owner)?;
        let ipam = self.vm_ipam()?.lock().unwrap();
        match ipam.reservation(owner)? {
            Some(ip) => Ok(ip),
            None => ipam.allocate(owner),
        }
    }

    /// A recovery check must never allocate a replacement address.
    pub(crate) fn vm_reservation(&self, owner: &str) -> Result<Option<Ipv4Addr>> {
        validate_owner(owner)?;
        self.vm_ipam()?.lock().unwrap().reservation(owner)
    }

    /// The caller removes the TAP and routes before releasing the address.
    pub(crate) fn vm_release_ip(&self, owner: &str) -> Result<()> {
        validate_owner(owner)?;
        self.vm_ipam()?.lock().unwrap().release(owner)
    }

    pub(crate) fn vm_subnet(&self) -> Result<net::Subnet> {
        Ok(self.vm_ipam()?.lock().unwrap().subnet)
    }

    pub(crate) fn vm_mtu(&self) -> u32 {
        self.inner.mtu
    }

    /// Resolve a volume root owned by the built-in runtime.
    pub(crate) fn vm_volume_path(&self, name: &str) -> Result<PathBuf> {
        let supplied = Path::new(name);
        ensure!(
            matches!(supplied.components().next(), Some(Component::Normal(part)) if part == supplied.as_os_str()),
            "invalid microVM volume name {name:?}"
        );
        let volume = self.volume_dir(name);
        ensure!(volume.symlink_metadata()?.is_dir(), "microVM volume {name:?} is not a directory");
        Ok(volume)
    }

    /// Mount an OCI overlay at the scoped export. Scratch must be outside
    /// the entire export tree so the guest can see only the merged root.
    pub(crate) fn vm_prepare_rootfs(&self, image: &str, scratch: &Path, rootfs: &Path) -> Result<image::Image> {
        ensure!(!scratch.starts_with(rootfs), "microVM overlay scratch cannot be inside the exported rootfs");
        let image = self.node_image_store()?.get(image).context("image is no longer in the local store")?;
        Self::mount_rootfs(&image, scratch, rootfs)?;
        Ok(image)
    }
}

fn validate_owner(owner: &str) -> Result<()> {
    let id = owner.strip_prefix("microvm-").context("microVM IPAM owner must use the microvm- prefix")?;
    super::guest::validate_id(id)
}
