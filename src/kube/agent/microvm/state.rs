//! The sandbox record precedes external allocations. Its ID is also the
//! IPAM owner, cgroup name and private run directory's name.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Write;
use std::net::Ipv4Addr;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::super::crun::spec::ImageConfig;
use super::super::runtime::{
    ContainerSpec, FilesystemGroup, LABEL_ATTEMPT, LABEL_CONTAINER, LABEL_HASH, LABEL_POD_UID,
    LABEL_ROLE, LABEL_RUNTIME_HANDLER, MountSource, MountSpec, SharedVmSpec, VmBudget,
};

const VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Phase {
    Preparing,
    Ready,
    Deleting,
    Stopped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Attempt {
    pub labels: HashMap<String, String>,
    pub launch: Option<Launch>,
    #[serde(default)]
    pub retiring: bool,
}

/// The reclaim guard only protects backing volumes journaled at sandbox creation.
/// A PVC may have rebound while the worker was pulling the image.
pub(super) fn check_reserved_mounts(volumes: &BTreeMap<String, String>, mounts: &[MountSpec]) -> Result<()> {
    for mount in mounts {
        if let MountSource::Volume { name, .. } = &mount.source {
            ensure!(volumes.values().any(|volume| volume == name),
                "microVM volume backing for {} changed after sandbox creation", mount.target);
        }
    }
    Ok(())
}

/// An unacknowledged launch and its replacement have the same attempt
/// number. Retire the old guest ID before publishing any new storage.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum LaunchPlan {
    Retire(String),
    Replay(String),
    New,
}

pub(super) fn plan_launch(
    attempts: &BTreeMap<String, Attempt>, labels: &HashMap<String, String>, image_id: &str,
) -> Result<LaunchPlan> {
    let label = |key| labels.get(key).filter(|value| !value.is_empty())
        .with_context(|| format!("missing container attempt label {key}"));
    let name = label(LABEL_CONTAINER)?;
    let number = label(LABEL_ATTEMPT)?.parse::<u64>()?;
    label(LABEL_HASH)?;
    ensure!(!image_id.is_empty(), "missing resolved microVM image identity");
    let mut plan = LaunchPlan::New;
    for (id, attempt) in attempts {
        if attempt.labels.get(LABEL_CONTAINER) != Some(name) {
            continue;
        }
        let previous = attempt.labels.get(LABEL_ATTEMPT).context("missing recorded attempt number")?.parse::<u64>()?;
        ensure!(previous <= number, "stale microVM container attempt for {name}");
        if previous == number {
            // An unpublished attempt has never been sent to the guest.
            // Reuse its reservation only after preparing fresh storage.
            let conflict = attempt.launch.as_ref().is_some_and(|launch| {
                launch.image_id != image_id || &launch.spec.labels != labels
            });
            if attempt.retiring || &attempt.labels != labels || conflict {
                plan = LaunchPlan::Retire(id.clone());
            } else if plan == LaunchPlan::New {
                plan = LaunchPlan::Replay(id.clone());
            }
        }
    }
    Ok(plan)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Launch {
    pub spec: ContainerSpec,
    pub image: ImageConfig,
    pub image_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SharedMember {
    pub group: String,
    pub generation: String,
    pub cpu_milli: u64,
    pub memory_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct GroupVm {
    version: u32,
    pub id: String,
    pub generation: String,
    pub config: SharedVmSpec,
    pub phase: Phase,
    pub fingerprint: String,
    pub release: String,
    pub boot_id: Option<String>,
    pub budget: VmBudget,
    pub idle_since: Option<u64>,
}

impl GroupVm {
    pub(super) fn identity(config: &SharedVmSpec) -> String {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        digest.update((config.class_uid.len() as u64).to_be_bytes());
        digest.update(config.class_uid.as_bytes());
        digest.update(config.namespace_uid.as_bytes());
        format!("{:x}", digest.finalize())[..32].to_owned()
    }

    pub(super) fn pending(config: SharedVmSpec, generation: String, fingerprint: String, release: String, budget: VmBudget) -> Self {
        Self {
            version: VERSION,
            id: Self::identity(&config),
            generation, config, fingerprint, release, budget,
            phase: Phase::Preparing,
            boot_id: None,
            idle_since: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Sandbox {
    version: u32,
    pub id: String,
    pub pod_uid: String,
    pub labels: HashMap<String, String>,
    pub asset_fingerprint: String,
    pub release: String,
    pub budget: VmBudget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedMember>,
    pub phase: Phase,
    pub address: Option<Ipv4Addr>,
    pub boot_id: Option<String>,
    pub host_ports: Vec<(u16, u16, String)>,
    pub host_port_ips: Vec<String>,
    #[serde(default)]
    pub volumes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filesystem_group: Option<FilesystemGroup>,
    pub attempts: BTreeMap<String, Attempt>,
}

impl Sandbox {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(super) fn pending(id: String, pod_uid: String, spec: &super::super::runtime::SandboxSpec, asset_fingerprint: String, release: String, budget: VmBudget) -> Self {
        Self {
            version: VERSION,
            id, pod_uid, asset_fingerprint, release, budget,
            shared: None,
            labels: spec.labels.clone(),
            phase: Phase::Preparing,
            address: None,
            boot_id: None,
            host_ports: spec.host_ports.clone(),
            host_port_ips: spec.host_port_ips.clone(),
            volumes: spec.mounts.iter().filter_map(|mount| match &mount.source {
                MountSource::Volume { name, .. } => Some((mount.target.clone(), name.clone())),
                _ => None,
            }).collect(),
            filesystem_group: spec.filesystem_group,
            attempts: BTreeMap::new(),
        }
    }

    /// A crash after IPAM release but before Stopped can leave a stale
    /// address in a Deleting journal. Never flush a successor's neighbor.
    pub(super) fn owned_address(&self, reservation: Option<Ipv4Addr>) -> Result<Option<Ipv4Addr>> {
        if self.phase == Phase::Ready {
            ensure!(reservation.is_some(), "live microVM sandbox has no IPAM reservation");
        }
        if let Some(ip) = reservation {
            ensure!(self.address == Some(ip), "microVM address differs from its IPAM reservation");
        }
        Ok(reservation)
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(super) fn tap(&self) -> String {
        format!("lkv{}", &self.generation()[..12])
    }

    pub(super) fn generation(&self) -> &str {
        self.shared.as_ref().map_or(&self.id, |member| &member.generation)
    }

    pub(super) fn lease(&self) -> String {
        format!("microvm-{}", self.id)
    }
}

#[derive(Clone)]
pub(super) struct Journal {
    root: PathBuf,
}

impl Journal {
    fn path(node_dir: &Path) -> PathBuf {
        node_dir.join("microvm")
    }

    pub(super) fn open(node_dir: &Path) -> Result<Self> {
        let root = Self::path(node_dir);
        private_directory(&root)?;
        Ok(Self { root })
    }

    /// Retain leases for all unfinished records during crun's IPAM sweep.
    pub(super) fn ipam_owners(node_dir: &Path) -> Result<HashSet<String>> {
        let root = Self::path(node_dir);
        if !root.try_exists()? {
            return Ok(HashSet::new());
        }
        Ok(Self::open(node_dir)?.list()?.into_iter()
            .filter(|record| record.phase != Phase::Stopped)
            .map(|record| record.lease()).collect())
    }

    /// Each VM owns a single export tree. Stopped records have released
    /// their attempts. A shared group may still be warm with no members.
    pub(super) fn uninstall_exports(&self) -> Result<BTreeMap<String, Vec<PathBuf>>> {
        let mut exports: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for group in self.groups()? {
            exports.entry(group.generation).or_default();
        }
        for record in self.list()?.into_iter().filter(|s| s.phase != Phase::Stopped) {
            let attempts = exports.entry(record.generation().to_owned()).or_default();
            attempts.extend(record.attempts.keys().map(|id| Path::new(&record.id).join(id)));
        }
        Ok(exports)
    }

    /// The host holds its lifecycle lock from this check through deletion.
    /// A crashed guest can leave live exports until cleanup reaches Stopped.
    pub(super) fn check_volume_unused(&self, name: &str) -> Result<()> {
        ensure!(!self.list()?.iter().any(|record| record.phase != Phase::Stopped
            && record.volumes.values().any(|volume| volume == name)),
            "volume {name} is still in use by a microVM sandbox");
        Ok(())
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(super) fn lock(&self) -> Result<File> {
        use std::os::fd::AsRawFd;
        let file = OpenOptions::new().write(true).create(true).mode(0o600).custom_flags(libc::O_NOFOLLOW)
            .open(self.root.join("agent.lock")).context("open microVM journal lock")?;
        // SAFETY: file owns an open descriptor and locks are scoped to it.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(std::io::Error::last_os_error()).context("another node agent owns the microVM journal");
        }
        Ok(file)
    }

    fn record_path(&self, id: &str) -> Result<PathBuf> {
        ensure!(valid_id(id), "invalid microVM sandbox ID");
        Ok(self.root.join(format!("{id}.json")))
    }

    pub(super) fn read(&self, id: &str) -> Result<Option<Sandbox>> {
        let path = self.record_path(id)?;
        let file = match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).with_context(|| format!("open microVM sandbox record {}", path.display())),
        };
        ensure!(file.metadata()?.is_file(), "microVM sandbox record is not a regular file");
        let record: Sandbox = serde_json::from_reader(file)
            .with_context(|| format!("decode microVM sandbox record {}", path.display()))?;
        let handler = if record.shared.is_some() { "microvm-shared" } else { "microvm" };
        ensure!(record.version == VERSION && record.id == id && !record.pod_uid.is_empty()
            && record.pod_uid.len() <= 64 && record.pod_uid.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            && record.labels.get(LABEL_POD_UID) == Some(&record.pod_uid)
            && record.labels.get(LABEL_ROLE).is_some_and(|role| role == "sandbox")
            && record.labels.get(LABEL_RUNTIME_HANDLER).is_some_and(|label| label == handler)
            && !record.asset_fingerprint.is_empty() && !record.release.is_empty()
            && (record.phase != Phase::Ready || (record.address.is_some() && record.boot_id.as_ref().is_some_and(|id| !id.is_empty())))
            && record.shared.as_ref().is_none_or(|member| valid_id(&member.group) && valid_id(&member.generation) && member.generation != id)
            && record.attempts.iter().all(|(id, attempt)| valid_id(id)
                && attempt.labels.get(LABEL_POD_UID) == Some(&record.pod_uid)
                && attempt.launch.as_ref().is_none_or(|launch| launch.spec.labels.get(LABEL_POD_UID) == Some(&record.pod_uid))),
            "invalid microVM sandbox ownership record {id}");
        Ok(Some(record))
    }

    pub(super) fn list(&self) -> Result<Vec<Sandbox>> {
        let mut records = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".json")) else { continue };
            if let Some(record) = self.read(id)? {
                records.push(record);
            }
        }
        records.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        Ok(records)
    }

    /// Under the exclusive startup lock, check all owners before recovery
    /// can stop a generation or unmount its exports. Historical logs can
    /// outlive a shared group and are deliberately outside this check.
    pub(super) fn recovery_records(&self) -> Result<Vec<Sandbox>> {
        let records = self.list()?;
        let mut generations = HashSet::new();
        let mut groups = HashMap::new();
        for group in self.groups()? {
            ensure!(generations.insert(group.generation.clone()), "duplicate shared microVM generation");
            groups.insert(group.id.clone(), group);
        }
        let mut pods = HashSet::new();
        for record in records.iter().filter(|r| r.phase != Phase::Stopped) {
            ensure!(pods.insert(&record.pod_uid), "multiple active microVM sandboxes for one Pod");
            if let Some(member) = &record.shared {
                let group = groups.get(&member.group).context("microVM sandbox has no owning group")?;
                ensure!(group.generation == member.generation && group.fingerprint == record.asset_fingerprint
                    && group.release == record.release
                    && (record.boot_id.is_none() || group.boot_id == record.boot_id),
                    "microVM sandbox {} does not match its shared generation", record.id);
            } else {
                ensure!(generations.insert(record.id.clone()), "dedicated microVM overlaps a shared generation");
            }
        }
        Ok(records)
    }

    pub(super) fn save(&self, record: &Sandbox) -> Result<()> {
        let path = self.record_path(&record.id)?;
        let mut staged = tempfile::NamedTempFile::new_in(&self.root)?;
        staged.write_all(&serde_json::to_vec(record)?)?;
        staged.as_file().sync_all()?;
        staged.persist(path)?;
        File::open(&self.root)?.sync_all()?;
        Ok(())
    }

    pub(super) fn forget(&self, id: &str) -> Result<()> {
        match fs::remove_file(self.record_path(id)?) {
            Ok(()) => File::open(&self.root)?.sync_all()?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    fn group_path(&self, id: &str) -> Result<PathBuf> {
        ensure!(valid_id(id), "invalid shared microVM group ID");
        Ok(self.root.join("groups").join(format!("{id}.json")))
    }

    pub(super) fn group(&self, id: &str) -> Result<Option<GroupVm>> {
        let file = match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(self.group_path(id)?) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context("open the shared microVM group record"),
        };
        ensure!(file.metadata()?.is_file(), "shared microVM group record must be a regular file");
        let group: GroupVm = serde_json::from_reader(file).context("decode the shared microVM group")?;
        ensure!(group.version == VERSION && group.id == id && GroupVm::identity(&group.config) == id
            && valid_id(&group.generation) && !group.fingerprint.is_empty() && !group.release.is_empty()
            && (group.phase != Phase::Ready || group.boot_id.as_ref().is_some_and(|id| !id.is_empty())),
            "invalid shared microVM group ownership");
        Ok(Some(group))
    }

    pub(super) fn groups(&self) -> Result<Vec<GroupVm>> {
        let entries = match fs::read_dir(self.root.join("groups")) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error).context("list shared microVM group records"),
        };
        let mut groups = Vec::new();
        for entry in entries {
            let name = entry?.file_name();
            let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".json")) else { continue };
            if let Some(group) = self.group(id)? {
                groups.push(group);
            }
        }
        Ok(groups)
    }

    pub(super) fn save_group(&self, group: &GroupVm) -> Result<()> {
        let path = self.group_path(&group.id)?;
        let directory = path.parent().context("missing shared microVM journal directory")?;
        private_directory(directory)?;
        File::open(&self.root)?.sync_all()?;
        let mut staged = tempfile::NamedTempFile::new_in(directory)?;
        staged.write_all(&serde_json::to_vec(group)?)?;
        staged.as_file().sync_all()?;
        staged.persist(&path)?;
        File::open(directory)?.sync_all()?;
        Ok(())
    }

    pub(super) fn forget_group(&self, id: &str) -> Result<()> {
        let path = self.group_path(id)?;
        match fs::remove_file(&path) {
            Ok(()) => File::open(path.parent().context("missing shared microVM journal directory")?)?.sync_all()?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }
}

pub(super) fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub(super) fn private_directory(path: &Path) -> Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error).with_context(|| format!("create {}", path.display())),
    }
    let meta = fs::symlink_metadata(path)?;
    ensure!(meta.is_dir() && meta.permissions().mode() & 0o077 == 0,
        "microVM directory must be private: {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn microvm_rejects_rebound_volume_outside_sandbox_reservations() -> Result<()> {
        let volumes = BTreeMap::from([("/.litek8s/volumes/storage".into(), "original-pv".into())]);
        let mount = |name: &str| MountSpec {
            source: MountSource::Volume { name: name.into(), subpath: Some("subdir".into()) },
            target: "/data".into(), read_only: true, propagation: Default::default(),
        };
        check_reserved_mounts(&volumes, &[mount("original-pv")])?;
        assert!(check_reserved_mounts(&volumes, &[mount("original-pv"), mount("replacement-pv")]).is_err());
        Ok(())
    }

    #[test]
    fn lost_launch_reply_allows_only_one_image_per_microvm_attempt() -> Result<()> {
        let labels = |name: &str, number: &str, hash: &str| HashMap::from([
            (LABEL_CONTAINER.into(), name.into()), (LABEL_ATTEMPT.into(), number.into()), (LABEL_HASH.into(), hash.into()),
        ]);
        let attempt = |labels| Attempt { labels, launch: None, retiring: false };
        let original = labels("app", "1", "old-image");
        let replacement = labels("app", "1", "new-image");
        let mut attempts = BTreeMap::from([
            ("previous".into(), attempt(labels("app", "0", "old-image"))),
            ("pending".into(), attempt(original.clone())),
            ("sidecar".into(), attempt(labels("sidecar", "2", "other"))),
        ]);
        let digest = "example.org/app@sha256:old";
        assert_eq!(plan_launch(&attempts, &original, digest)?, LaunchPlan::Replay("pending".into()));
        attempts.get_mut("pending").unwrap().launch = Some(Launch {
            spec: ContainerSpec { labels: original.clone(), ..Default::default() },
            image: ImageConfig::default(), image_id: digest.into(),
        });
        assert_eq!(plan_launch(&attempts, &original, digest)?, LaunchPlan::Replay("pending".into()));
        assert_eq!(plan_launch(&attempts, &original, "example.org/app@sha256:new")?, LaunchPlan::Retire("pending".into()));
        assert!(plan_launch(&attempts, &original, "").is_err());
        assert_eq!(plan_launch(&attempts, &replacement, digest)?, LaunchPlan::Retire("pending".into()));
        assert!(plan_launch(&attempts, &labels("app", "0", "old-image"), digest).is_err());

        // A lost Remove reply followed by rollback cannot replay a guest
        // tombstone, even across journal recovery.
        attempts.get_mut("pending").unwrap().retiring = true;
        let mut recovered = serde_json::from_slice(&serde_json::to_vec(&attempts)?)?;
        assert_eq!(plan_launch(&recovered, &original, digest)?, LaunchPlan::Retire("pending".into()));
        recovered.remove("pending");
        assert_eq!(plan_launch(&recovered, &replacement, digest)?, LaunchPlan::New);
        assert_eq!(plan_launch(&recovered, &original, digest)?, LaunchPlan::New);
        assert_eq!(recovered.len(), 2);
        Ok(())
    }

    #[test]
    fn unfinished_microvms_keep_their_ipam_owners_and_volume_reservations() -> Result<()> {
        let node = tempfile::tempdir()?;
        let journal = Journal::open(node.path())?;
        let id = "13fe21b81574460da3a21a2313eb020e";
        let root = Journal::path(node.path());
        let record_path = root.join(format!("{id}.json"));
        let record = json!({
            "version": VERSION, "id": id, "pod_uid": "pod",
            "labels": {(LABEL_POD_UID):"pod", (LABEL_ROLE):"sandbox", (LABEL_RUNTIME_HANDLER):"microvm"}, "asset_fingerprint": "digest", "release": "release",
            "budget": {"memory_mib": 128, "vcpus": 1, "host_memory_bytes": 201326592, "host_cpu_milli": 1000},
            "phase": "Preparing", "address": null, "boot_id": null,
            "host_ports": [], "host_port_ips": [], "attempts": {},
        });
        fs::write(record_path, serde_json::to_vec(&record)?)?;
        let mut current = journal.read(id)?.unwrap();
        let name = "litek8s-pv-data";
        current.volumes.insert("/.litek8s/volumes/storage".into(), name.into());
        let attempt = "d".repeat(32);
        let labels = HashMap::from([(LABEL_POD_UID.into(), current.pod_uid.clone())]);
        current.attempts.insert(attempt.clone(), Attempt { labels, launch: None, retiring: false });
        let ip = "10.1.0.2".parse()?;
        current.address = Some(ip);
        current.phase = Phase::Ready;
        journal.save(&current)?;
        assert!(journal.read(id).is_err(), "Ready without a boot ID");
        current.boot_id = Some("boot".into());
        assert!(current.owned_address(None).is_err());
        assert_eq!(current.owned_address(Some(ip))?, Some(ip));
        current.phase = Phase::Deleting;
        assert_eq!(current.owned_address(None)?, None);
        assert!(current.owned_address(Some("10.1.0.3".parse()?)).is_err());
        for key in [LABEL_RUNTIME_HANDLER, LABEL_POD_UID] {
            let mut wrong = current.clone();
            wrong.labels.insert(key.into(), "other".into());
            journal.save(&wrong)?;
            assert!(journal.read(id).is_err());
        }
        let mut wrong = current.clone();
        wrong.attempts.get_mut(&attempt).unwrap().labels.clear();
        journal.save(&wrong)?;
        assert!(journal.read(id).is_err());
        for shared in [None, Some(SharedMember {
            group: "a".repeat(32), generation: "b".repeat(32), cpu_milli: 50, memory_bytes: 16777216,
        })] {
            current.shared = shared;
            let handler = if current.shared.is_some() { "microvm-shared" } else { "microvm" };
            current.labels.insert(LABEL_RUNTIME_HANDLER.into(), handler.into());
            for phase in [Phase::Preparing, Phase::Ready, Phase::Deleting, Phase::Stopped] {
                current.phase = phase;
                journal.save(&current)?;
                let exports = journal.uninstall_exports()?;
                if phase == Phase::Stopped {
                    assert!(exports.is_empty());
                } else {
                    assert_eq!(exports, BTreeMap::from([(current.generation().to_owned(), vec![Path::new(id).join(&attempt)])]));
                }
                assert_eq!(Journal::ipam_owners(node.path())?.contains(&current.lease()), phase != Phase::Stopped);
                assert_eq!(journal.check_volume_unused(name).is_err(), phase != Phase::Stopped);
                journal.check_volume_unused("litek8s-pv-other")?;
            }
        }
        current.phase = Phase::Ready;
        current.attempts.insert("../foreign".into(), current.attempts[&attempt].clone());
        journal.save(&current)?;
        assert!(journal.uninstall_exports().is_err());
        journal.forget(id)?;
        journal.check_volume_unused(name)?;
        assert!(journal.list()?.is_empty());
        Ok(())
    }

    #[test]
    fn the_shared_generation_is_persistent_and_namespaced_by_class_and_namespace_uid() -> Result<()> {
        let node = tempfile::tempdir()?;
        let journal = Journal::open(node.path())?;
        let config = SharedVmSpec {
            class_uid: "runtime-class".into(), namespace_uid: "first-namespace".into(),
            cpu_milli: 500, memory_bytes: 256 * 1024 * 1024, idle_seconds: 120,
        };
        let generation = "f5f75caf60374c80a64e5e75628d96c4".to_string();
        let budget = VmBudget { memory_mib: 320, vcpus: 1, host_memory_bytes: 384 * 1024 * 1024, host_cpu_milli: 500 };
        let mut group = GroupVm::pending(config.clone(), generation.clone(), "fingerprint".into(), "release".into(), budget);
        journal.save_group(&group)?;
        group.phase = Phase::Ready;
        group.boot_id = Some("boot-id".into());
        journal.save_group(&group)?;
        let read = journal.group(&group.id)?.unwrap();
        assert_eq!(journal.uninstall_exports()?, BTreeMap::from([(generation.clone(), vec![])]));
        assert_eq!(read.generation, generation);
        assert_eq!(read.boot_id.as_deref(), Some("boot-id"));
        assert_eq!(read.config, config);
        let member: Sandbox = serde_json::from_value(json!({
            "version": VERSION, "id": "a".repeat(32), "pod_uid": "pod",
            "labels": {(LABEL_POD_UID):"pod", (LABEL_ROLE):"sandbox", (LABEL_RUNTIME_HANDLER):"microvm-shared"},
            "shared": {"group":group.id, "generation":generation, "cpu_milli":50, "memory_bytes":16777216},
            "asset_fingerprint":"fingerprint", "release":"release", "budget":budget,
            "phase":"Ready", "address":"10.1.0.2", "boot_id":"boot-id", "host_ports":[], "host_port_ips":[], "attempts":{}
        }))?;
        journal.save(&member)?;
        assert_eq!(journal.recovery_records()?.len(), 1);
        let mut stale = member.clone();
        stale.boot_id = Some("old-boot".into());
        journal.save(&stale)?;
        assert!(journal.recovery_records().is_err());
        let mut conflicting = member.clone();
        conflicting.shared = None;
        conflicting.id = generation.clone();
        conflicting.labels.insert(LABEL_RUNTIME_HANDLER.into(), "microvm".into());
        journal.forget(&member.id)?;
        journal.save(&conflicting)?;
        assert!(journal.recovery_records().is_err());
        journal.forget(&conflicting.id)?;
        journal.save(&member)?;
        let replacement = SharedVmSpec { namespace_uid: "new-namespace".into(), ..config };
        assert_ne!(GroupVm::identity(&replacement), group.id);
        assert_eq!(journal.groups()?.len(), 1);
        journal.forget_group(&group.id)?;
        assert!(journal.groups()?.is_empty());
        assert!(journal.recovery_records().is_err());
        journal.save(&Sandbox { phase: Phase::Stopped, ..member })?;
        assert_eq!(journal.recovery_records()?.len(), 1);
        Ok(())
    }
}
