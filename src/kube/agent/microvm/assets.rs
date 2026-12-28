//! Verify the packaged guest and host VMM before they can own a sandbox.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::wire::VERSION;

const MAX_MANIFEST: u64 = 16 * 1024;
const MANIFEST_VERSION: u32 = 1;
pub(crate) const HELPER_REVISION: &str = "f9cbda4d235b345340bf461e4aaba8c89e841d8d";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct AssetIdentity {
    pub(crate) release: String,
    pub(crate) kernel_release: String,
    pub(crate) guest_protocol_version: u32,
    pub(crate) fingerprint: String,
}

#[derive(Clone, Debug)]
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) struct Assets {
    pub(crate) directory: PathBuf,
    pub(crate) helper: PathBuf,
    pub(crate) identity: AssetIdentity,
    files: Vec<(PathBuf, Metadata)>,
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
impl Assets {
    pub(super) fn health(&self) -> Result<()> {
        self.verify_current()?;
        linux::check_devices()
    }

    /// A node agent uses one verified installation for new launches. An
    /// administrator replacing those paths must run a fresh preflight.
    pub(super) fn verify_current(&self) -> Result<()> {
        trusted_directory(&self.directory)?;
        trusted_directory(
            self.helper
                .parent()
                .context("locate the VMM helper directory")?,
        )?;
        verify_stamps(&self.files, 0)
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) fn install_paths(bin: &Path) -> Result<(PathBuf, PathBuf)> {
    let prefix = bin.parent().context("locate litek8s installation prefix")?;
    Ok((prefix.join("share/litek8s/microvm"), bin.join("litek8s-microvm-vmm")))
}

/// A populated parent includes VMs with no active Pod, such as a warm
/// shared guest. Its original agent and package must remain available.
pub(crate) fn require_drained(cgroup: &Path) -> Result<()> {
    if !cgroup.try_exists()? {
        return Ok(());
    }
    let events = fs::read_to_string(cgroup.join("cgroup.events")).context("verify microVM drain before replacing assets")?;
    ensure!(events.lines().find(|line| line.starts_with("populated ")) == Some("populated 0"),
        "drain microVM Pods and wait for idle guests to exit before replacing their release assets");
    Ok(())
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) fn stage_package(source: &Path, source_helper: &Path, directory: &Path, helper: &Path) -> Result<bool> {
    use std::io;
    use std::os::unix::fs::PermissionsExt;

    let parent = directory.parent().context("locate microVM assets installation directory")?;
    fs::create_dir_all(parent)?;
    trusted_directory(parent)?;
    let bin = helper.parent().context("locate microVM helper installation directory")?;
    fs::create_dir_all(bin)?;
    trusted_directory(bin)?;

    let stage = tempfile::Builder::new().prefix(".microvm-").tempdir_in(parent)?;
    let mut same_assets = true;
    for name in ["manifest.json", "vmlinux", "initrd.gz", "root.img", "PACKAGES.txt"] {
        let entry = source.join(name);
        let mut input = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&entry)
            .with_context(|| format!("open packaged microVM asset {}", entry.display()))?;
        ensure!(input.metadata()?.is_file(), "packaged microVM asset {name} must be a regular file");
        let mut output = File::create_new(stage.path().join(name))?;
        io::copy(&mut input, &mut output)?;
        output.set_permissions(fs::Permissions::from_mode(0o644))?;
        output.sync_all()?;
        if same_assets {
            same_assets = match open_asset(&directory.join(name), 0, false) {
                Ok(file) => hash(file)? == hash(File::open(stage.path().join(name))?)?,
                Err(_) => false,
            };
        }
    }
    let running = hash(File::open("/proc/self/exe")?)?;
    verify_guest(stage.path(), 0, crate::config::VERSION, &running)?;
    fs::set_permissions(stage.path(), fs::Permissions::from_mode(0o755))?;

    let mut helper_stage = tempfile::NamedTempFile::new_in(bin)?;
    let mut source_helper = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(source_helper)?;
    ensure!(source_helper.metadata()?.is_file(), "packaged VMM helper must be a regular file");
    io::copy(&mut source_helper, helper_stage.as_file_mut())?;
    helper_stage.as_file().set_permissions(fs::Permissions::from_mode(0o755))?;
    helper_stage.as_file().sync_all()?;
    let same_helper = match open_asset(helper, 0, true) {
        Ok(file) => hash(file)? == hash(helper_stage.reopen()?)?,
        Err(_) => false,
    };
    if !same_assets || !same_helper {
        require_drained(Path::new("/sys/fs/cgroup/litek8s/microvms"))?;
    }
    if !same_assets {
        if directory.try_exists()? {
            trusted_directory(directory)?;
            let old = std::ffi::CString::new(stage.path().as_os_str().as_encoded_bytes())?;
            let new = std::ffi::CString::new(directory.as_os_str().as_encoded_bytes())?;
            // SAFETY: both paths name administrator-owned directories and are NUL-terminated.
            if unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, old.as_ptr(), libc::AT_FDCWD, new.as_ptr(), libc::RENAME_EXCHANGE) } != 0 {
                return Err(io::Error::last_os_error()).context("replace the installed microVM guest assets");
            }
        } else {
            fs::rename(stage.path(), directory)?;
        }
    }
    if !same_helper {
        helper_stage.persist(helper)?;
    }
    File::open(parent)?.sync_all()?;
    File::open(bin)?.sync_all()?;
    Ok(!same_assets || !same_helper)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    guest_protocol_version: u32,
    os: String,
    architecture: String,
    release: String,
    kernel_release: String,
    litek8s_sha256: String,
    sha256: GuestDigests,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GuestDigests {
    vmlinux: String,
    #[serde(rename = "root.img")]
    root_image: String,
    #[serde(rename = "initrd.gz")]
    initrd: String,
    #[serde(rename = "PACKAGES.txt")]
    packages: String,
}

struct VerifiedGuest {
    manifest: Manifest,
    digest: [u8; 32],
    files: Vec<(PathBuf, Metadata)>,
}

/// An absolute path with no symlink or user-writable ancestor. File digests
/// rely on administrative ownership of the manifest as well as its payloads.
fn trusted_directory(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute(),
        "microVM installation paths must be absolute"
    );
    let mut location = PathBuf::new();
    for component in path.components() {
        ensure!(
            matches!(component, Component::RootDir | Component::Normal(_)),
            "invalid microVM installation path"
        );
        location.push(component.as_os_str());
        let entry = fs::symlink_metadata(&location)
            .with_context(|| format!("inspect microVM directory {}", location.display()))?;
        ensure!(
            entry.is_dir() && entry.uid() == 0 && entry.mode() & 0o022 == 0,
            "microVM directory {} must be a root-owned directory without group or other write permissions",
            location.display()
        );
    }
    Ok(())
}

fn open_asset(path: &Path, owner: u32, executable: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .with_context(|| format!("open microVM file {}", path.display()))?;
    let entry = file.metadata().context("inspect opened microVM file")?;
    ensure!(
        entry.is_file() && entry.len() != 0 && entry.uid() == owner && entry.mode() & 0o022 == 0,
        "microVM file {} must be nonempty, regular and owned by the trusted installer without group or other write permissions",
        path.display()
    );
    ensure!(
        !executable || entry.mode() & 0o111 != 0,
        "microVM VMM helper must be executable"
    );
    Ok(file)
}

fn verify_stamps(files: &[(PathBuf, Metadata)], owner: u32) -> Result<()> {
    for (path, expected) in files {
        let current = open_asset(path, owner, expected.mode() & 0o111 != 0)?.metadata()?;
        ensure!(
            current.dev() == expected.dev()
                && current.ino() == expected.ino()
                && current.len() == expected.len()
                && current.ctime() == expected.ctime()
                && current.ctime_nsec() == expected.ctime_nsec(),
            "the verified microVM installation changed; run preflight again"
        );
    }
    Ok(())
}

fn hash(mut file: impl Read) -> Result<[u8; 32]> {
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .context("read microVM content for SHA-256 verification")?;
        if read == 0 {
            return Ok(digest.finalize().into());
        }
        digest.update(&buffer[..read]);
    }
}

fn verify_guest(
    directory: &Path,
    owner: u32,
    release: &str,
    executable_digest: &[u8; 32],
) -> Result<VerifiedGuest> {
    let mut manifest_data = Vec::new();
    let path = directory.join("manifest.json");
    let file = open_asset(&path, owner, false)?;
    let mut files = vec![(path, file.metadata()?)];
    file.take(MAX_MANIFEST + 1)
        .read_to_end(&mut manifest_data)
        .context("read microVM asset manifest")?;
    ensure!(
        manifest_data.len() as u64 <= MAX_MANIFEST,
        "microVM asset manifest exceeds the size limit"
    );
    let manifest: Manifest = serde_json::from_slice(&manifest_data)
        .map_err(|_| anyhow::anyhow!("invalid microVM asset manifest"))?;
    ensure!(
        manifest.schema_version == MANIFEST_VERSION,
        "unsupported microVM asset manifest version"
    );
    ensure!(
        manifest.os == "linux" && manifest.architecture == "amd64",
        "microVM assets must target Linux amd64"
    );
    ensure!(
        manifest.guest_protocol_version == VERSION,
        "microVM assets use an incompatible guest protocol"
    );
    ensure!(
        manifest.release == release,
        "microVM assets do not match the running litek8s release"
    );
    ensure!(
        !manifest.kernel_release.is_empty()
            && manifest.kernel_release.len() <= 128
            && manifest
                .kernel_release
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._+-".contains(&byte)),
        "invalid guest kernel release in microVM asset manifest"
    );
    ensure!(
        manifest.litek8s_sha256 == hex::encode(executable_digest),
        "microVM assets do not match the running litek8s binary"
    );
    for (name, expected) in [
        ("vmlinux", &manifest.sha256.vmlinux),
        ("root.img", &manifest.sha256.root_image),
        ("initrd.gz", &manifest.sha256.initrd),
        ("PACKAGES.txt", &manifest.sha256.packages),
    ] {
        ensure!(
            expected.len() == 64
                && expected
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
            "invalid SHA-256 digest for microVM asset {name}"
        );
        let path = directory.join(name);
        let file = open_asset(&path, owner, false)?;
        files.push((path, file.metadata()?));
        let digest = hash(file)?;
        ensure!(
            *expected == hex::encode(digest),
            "SHA-256 mismatch for microVM asset {name}"
        );
    }
    Ok(VerifiedGuest {
        manifest,
        digest: Sha256::digest(manifest_data).into(),
        files,
    })
}

fn asset_identity(
    manifest: Manifest,
    manifest_digest: [u8; 32],
    helper_digest: [u8; 32],
) -> AssetIdentity {
    let mut digest = Sha256::new();
    digest.update(b"litek8s.microvm.assets.v1\0");
    digest.update(manifest_digest);
    digest.update(helper_digest);
    AssetIdentity {
        release: manifest.release,
        kernel_release: manifest.kernel_release,
        guest_protocol_version: manifest.guest_protocol_version,
        fingerprint: hex::encode(digest.finalize()),
    }
}

/// Verify the opted-in built-in profile and digest each installed component.
/// Opening an empty KVM VM descriptor does not allocate vCPUs or start a VM.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) async fn preflight(
    runtime: crate::kube::agent::RuntimeChoice,
    integrations: &crate::kube::agent::NodeIntegrationOptions,
    directory: Option<&Path>,
    helper: Option<&Path>,
) -> Result<Assets> {
    use crate::kube::agent::{PodNetworkMode, PolicyProvider, RuntimeChoice, crun};

    ensure!(
        matches!(runtime, RuntimeChoice::Auto | RuntimeChoice::Crun)
            && integrations.pod_network == PodNetworkMode::Builtin
            && integrations.policy_provider == PolicyProvider::Builtin
            && integrations.service_dataplane.is_builtin(),
        "bundled microVMs require crun and built-in Pod networking, NetworkPolicy and Service forwarding"
    );
    // SAFETY: geteuid has no preconditions.
    ensure!(
        unsafe { libc::geteuid() } == 0,
        "bundled microVMs require a privileged Linux node"
    );
    crun::available()
        .map_err(anyhow::Error::msg)
        .context("check the built-in crun profile for microVMs")?;
    let crun = crun::find_crun().context("crun is unavailable")?;
    let entry = fs::metadata(crun).context("inspect the node crun executable")?;
    ensure!(
        entry.is_file() && entry.mode() & 0o111 != 0,
        "the node crun executable is unavailable"
    );
    linux::check_host()?;

    let exe = std::env::current_exe().context("locate the running litek8s executable")?;
    let bin = exe.parent().context("locate the litek8s bin directory")?;
    let (default_directory, default_helper) = install_paths(bin)?;
    let directory = directory.map(Path::to_owned).unwrap_or(default_directory);
    let helper = helper.map(Path::to_owned).unwrap_or(default_helper);
    if std::env::var_os("LITEK8S_HOST_TRUST").is_some() {
        ensure!((directory.clone(), helper.clone()) == install_paths(bin)?, "host trust requires the verified bundled microVM assets");
    }
    trusted_directory(&directory)?;
    ensure!(
        helper.is_absolute(),
        "microVM VMM helper path must be absolute"
    );
    trusted_directory(
        helper
            .parent()
            .context("locate the microVM VMM helper directory")?,
    )?;

    let asset_dir = directory.clone();
    let helper_path = helper.clone();
    let (identity, files, helper_file) = tokio::task::spawn_blocking(move || {
        let running =
            hash(File::open("/proc/self/exe").context("open the running litek8s executable")?)?;
        let VerifiedGuest {
            manifest,
            digest,
            mut files,
        } = verify_guest(&asset_dir, 0, crate::config::VERSION, &running)?;
        let helper_file = open_asset(&helper_path, 0, true)?;
        files.push((helper_path, helper_file.metadata()?));
        let helper_digest = hash(&helper_file)?;
        Ok::<_, anyhow::Error>((
            asset_identity(manifest, digest, helper_digest),
            files,
            helper_file,
        ))
    })
    .await
    .context("verify the bundled microVM installation")??;
    linux::check_helper_revision(&helper_file).await?;
    let assets = Assets {
        directory,
        helper,
        identity,
        files,
    };
    assets.verify_current()?;
    Ok(assets)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod linux {
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::fs::FileTypeExt;
    use std::process::Stdio;
    use std::time::Duration;

    use tokio::io::AsyncReadExt;

    use super::*;

    const KVM_GET_API_VERSION: libc::Ioctl = 0xae00;
    const KVM_CREATE_VM: libc::Ioctl = 0xae01;
    const KVM_API_VERSION: libc::c_int = 12;
    const CAP_SYS_ADMIN: u64 = 1 << 21;

    pub(super) fn check_host() -> Result<()> {
        let kvm = open_kvm()?;
        check_setup(kvm)
    }

    fn open_kvm() -> Result<File> {
        let kvm = open_device("/dev/kvm")?;
        // SAFETY: the descriptor is open and the ioctl has no pointer argument.
        let api = checked_ioctl(unsafe {
            libc::ioctl(kvm.as_raw_fd(), KVM_GET_API_VERSION, 0 as libc::c_ulong)
        })
        .context("query the /dev/kvm API version")?;
        ensure!(api == KVM_API_VERSION, "unsupported /dev/kvm API version");
        Ok(kvm)
    }

    pub(super) fn check_devices() -> Result<()> {
        open_kvm()?;
        open_device("/dev/net/tun")?;
        Ok(())
    }

    fn check_setup(kvm: File) -> Result<()> {
        // SAFETY: request the default machine type (0) on the open KVM device.
        let vm = checked_ioctl(unsafe {
            libc::ioctl(kvm.as_raw_fd(), KVM_CREATE_VM, 0 as libc::c_ulong)
        })
        .context("create an empty KVM VM descriptor")?;
        // SAFETY: the successful ioctl returned a new VM descriptor.
        drop(unsafe { OwnedFd::from_raw_fd(vm) });

        let status = fs::read_to_string("/proc/self/status")
            .context("read effective microVM host capabilities")?;
        let capabilities = status
            .lines()
            .find_map(|line| line.strip_prefix("CapEff:"))
            .and_then(|caps| u64::from_str_radix(caps.trim(), 16).ok())
            .context("read effective Linux capabilities")?;
        ensure!(
            capabilities & CAP_SYS_ADMIN != 0,
            "the microVM node requires CAP_SYS_ADMIN for its VMM mount namespace"
        );

        let cgroup = File::open("/sys/fs/cgroup").context("open the microVM cgroup hierarchy")?;
        // SAFETY: fstatfs writes into the initialized structure on an open descriptor.
        let mut filesystem: libc::statfs = unsafe { std::mem::zeroed() };
        checked_ioctl(unsafe { libc::fstatfs(cgroup.as_raw_fd(), &mut filesystem) })
            .context("inspect the microVM cgroup hierarchy")?;
        ensure!(
            i128::from(filesystem.f_type) == i128::from(libc::CGROUP2_SUPER_MAGIC),
            "bundled microVMs require cgroup v2"
        );
        let controllers = fs::read_to_string("/sys/fs/cgroup/cgroup.controllers")
            .context("read the microVM cgroup v2 controllers")?;
        ensure!(
            ["cpu", "memory"].into_iter().all(|name| controllers
                .split_whitespace()
                .any(|controller| controller == name)),
            "bundled microVMs require cgroup v2 CPU and memory controllers"
        );
        OpenOptions::new()
            .write(true)
            .open("/sys/fs/cgroup/cgroup.subtree_control")
            .context("open the microVM cgroup v2 subtree controls for writing")?;

        // Probe actual TAP attachment permission. Closing this nonpersistent,
        // unconfigured TAP immediately releases it without touching the bridge.
        let tun = open_device("/dev/net/tun")?;
        // SAFETY: a zeroed ifreq is valid, with an empty name and flags.
        let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
        for (slot, &byte) in request.ifr_name.iter_mut().zip(b"lkvmprobe%d") {
            *slot = byte as libc::c_char;
        }
        request.ifr_ifru.ifru_flags =
            (libc::IFF_TAP | libc::IFF_NO_PI | libc::IFF_VNET_HDR) as libc::c_short;
        // SAFETY: the ioctl receives an initialized ifreq that lives until it returns.
        checked_ioctl(unsafe { libc::ioctl(tun.as_raw_fd(), libc::TUNSETIFF, &mut request) })
            .context("create a transient TAP on /dev/net/tun")?;
        Ok(())
    }

    fn open_device(path: &str) -> Result<File> {
        let device = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .with_context(|| format!("open the microVM host device {path}"))?;
        ensure!(
            device
                .metadata()
                .context("inspect the opened microVM device")?
                .file_type()
                .is_char_device(),
            "the microVM host device {path} must be a character device"
        );
        Ok(device)
    }

    fn checked_ioctl(result: libc::c_int) -> io::Result<libc::c_int> {
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(result)
        }
    }

    pub(super) async fn check_helper_revision(file: &File) -> Result<()> {
        // Check the ELF that was hashed, even if the pathname is replaced
        // while an administrator upgrades the installation.
        let mut child = tokio::process::Command::new(format!("/proc/self/fd/{}", file.as_raw_fd()))
            .arg("--version")
            .env_clear()
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("query the verified microVM VMM helper")?;
        let expected = format!("litek8s-microvm-vmm 1 {HELPER_REVISION}\n");
        let mut output = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), async {
            child
                .stdout
                .take()
                .context("read the VMM helper version")?
                .take(129)
                .read_to_end(&mut output)
                .await
                .context("read the VMM helper version")?;
            ensure!(
                output == expected.as_bytes(),
                "microVM VMM helper revision or protocol does not match this release"
            );
            ensure!(
                child
                    .wait()
                    .await
                    .context("wait for the microVM VMM helper version")?
                    .success(),
                "microVM VMM helper version check failed"
            );
            Ok::<_, anyhow::Error>(())
        })
        .await
        .context("microVM VMM helper version check timed out")?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn microvm_upgrade_requires_a_confirmed_drain_including_idle_guests() -> Result<()> {
        let node = tempfile::tempdir()?;
        let root = node.path().join("microvms");
        require_drained(&root)?;
        fs::create_dir(&root)?;
        assert!(require_drained(&root).is_err());
        for events in ["populated 1\nfrozen 0\n", "frozen 0\n", "populated unknown\n"] {
            fs::write(root.join("cgroup.events"), events)?;
            assert!(require_drained(&root).is_err());
        }
        fs::write(root.join("cgroup.events"), "populated 0\nfrozen 0\n")?;
        require_drained(&root)
    }

    fn fixture(directory: &Path) -> (Value, [u8; 32]) {
        let running = Sha256::digest(b"fixture release binary").into();
        let mut checksums = serde_json::Map::new();
        for name in ["vmlinux", "root.img", "initrd.gz", "PACKAGES.txt"] {
            fs::write(directory.join(name), name).unwrap();
            checksums.insert(
                name.into(),
                json!(hex::encode(Sha256::digest(name.as_bytes()))),
            );
        }
        (
            json!({"schemaVersion": 1, "guestProtocolVersion": VERSION, "os": "linux", "architecture": "amd64",
            "release": "fixture", "kernelRelease": "6.12.1-0-virt", "litek8sSha256": hex::encode(running), "sha256": checksums}),
            running,
        )
    }

    #[test]
    fn verified_microvm_identity_binds_the_manifest_and_vmm_helper() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let dir = temporary.path();
        let owner = dir.metadata()?.uid();
        let (manifest, running) = fixture(dir);
        fs::write(dir.join("manifest.json"), serde_json::to_vec(&manifest)?)?;
        let identity = |helper| -> Result<AssetIdentity> {
            let verified = verify_guest(dir, owner, "fixture", &running)?;
            Ok(asset_identity(verified.manifest, verified.digest, helper))
        };
        let original = identity([1; 32])?;
        assert_eq!(original, identity([1; 32])?);
        assert_ne!(original.fingerprint, identity([2; 32])?.fingerprint);
        assert_eq!(original.kernel_release, "6.12.1-0-virt");
        assert!(verify_guest(dir, owner, "another-release", &running).is_err());
        assert!(verify_guest(dir, owner, "fixture", &[0; 32]).is_err());
        let verified = verify_guest(dir, owner, "fixture", &running)?;
        verify_stamps(&verified.files, owner)?;
        fs::write(dir.join("root.img"), "tampered contents")?;
        assert!(verify_stamps(&verified.files, owner).is_err());
        assert!(verify_guest(dir, owner, "fixture", &running).is_err());
        Ok(())
    }

    #[test]
    fn rejects_untrusted_microvm_files_and_manifest_fields() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let dir = temporary.path();
        let owner = dir.metadata()?.uid();
        let (manifest, running) = fixture(dir);
        for (field, value) in [
            ("schemaVersion", json!(2)),
            ("guestProtocolVersion", json!(VERSION + 1)),
            ("architecture", json!("arm64")),
        ] {
            let mut invalid = manifest.clone();
            invalid[field] = value;
            fs::write(dir.join("manifest.json"), serde_json::to_vec(&invalid)?)?;
            assert!(verify_guest(dir, owner, "fixture", &running).is_err());
        }
        let mut invalid = manifest.clone();
        invalid["sha256"]["../../outside"] = json!("0".repeat(64));
        fs::write(dir.join("manifest.json"), serde_json::to_vec(&invalid)?)?;
        let error = verify_guest(dir, owner, "fixture", &running)
            .err()
            .context("manifest accepted an unrelated file")?;
        assert_eq!(error.to_string(), "invalid microVM asset manifest");
        fs::write(dir.join("manifest.json"), serde_json::to_vec(&manifest)?)?;
        let root = dir.join("root.img");
        fs::set_permissions(&root, fs::Permissions::from_mode(0o666))?;
        assert!(verify_guest(dir, owner, "fixture", &running).is_err());
        fs::remove_file(&root)?;
        symlink(dir.join("initrd.gz"), root)?;
        assert!(verify_guest(dir, owner, "fixture", &running).is_err());
        assert!(trusted_directory(Path::new("relative/path")).is_err());
        assert_eq!(HELPER_REVISION.len(), 40);
        Ok(())
    }
}
