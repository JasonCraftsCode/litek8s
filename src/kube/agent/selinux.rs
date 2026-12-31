//! Container policy defaults and Pod-lifetime MCS reservations.
//! The node owns one runtime store. Reserve before publishing any volumes,
//! and release with the UID directory only after runtime cleanup.
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::Path,
    sync::OnceLock,
};

#[cfg(any(test, target_os = "linux"))]
use std::collections::BTreeMap;

use anyhow::{Context, Result, bail, ensure};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Labels {
    pub process: String,
    pub file: String,
}

fn containers(pod: &Value) -> impl Iterator<Item = &Value> {
    ["initContainers", "containers", "ephemeralContainers"]
        .into_iter()
        .flat_map(|field| pod["spec"][field].as_array().into_iter().flatten())
}

fn options<'a>(pod: &'a Value, container: &'a Value) -> &'a Value {
    container
        .pointer("/securityContext/seLinuxOptions")
        .filter(|v| !v.is_null())
        .unwrap_or(&pod["spec"]["securityContext"]["seLinuxOptions"])
}

fn fields(options: &Value) -> Result<[&str; 4]> {
    ensure!(
        options.is_null() || options.is_object(),
        "invalid seLinuxOptions"
    );
    let mut fields = [""; 4];
    for (i, key) in ["user", "role", "type", "level"].iter().enumerate() {
        if options[key].is_null() {
            continue;
        }
        let value = options[key]
            .as_str()
            .context("SELinux context fields must be strings")?;
        // These values also enter a quoted mount option. Never allow an
        // extra context field, quote, escape, or option to be injected.
        ensure!(
            value.bytes().all(|c| c.is_ascii_alphanumeric()
                || c == b'_'
                || (i == 3 && b":,.-".contains(&c))),
            "invalid SELinux {key}"
        );
        fields[i] = value;
    }
    Ok(fields)
}

impl Labels {
    fn defaults(text: &str) -> Result<Self> {
        let read = |key: &str| -> Result<String> {
            let label = text
                .lines()
                .filter_map(|line| line.split_once('='))
                .find(|(name, _)| name.trim() == key)
                .context("missing container SELinux policy label")?
                .1
                .trim()
                .trim_matches('"');
            ensure!(
                label.splitn(4, ':').filter(|s| !s.is_empty()).count() == 4,
                "invalid SELinux container policy"
            );
            Ok(label.into())
        };
        Ok(Self {
            process: read("process")?,
            file: read("file")?,
        })
    }

    fn resolve(&self, opts: &Value, level: &str) -> Result<Self> {
        let [user, role, ty, requested] = fields(opts)?;
        let level = if requested.is_empty() {
            level
        } else {
            requested
        };
        let replace = |default: &str, overrides: [&str; 4]| {
            default
                .splitn(4, ':')
                .zip(overrides)
                .map(|(d, v)| if v.is_empty() { d } else { v })
                .collect::<Vec<_>>()
                .join(":")
        };
        // OpenContainers InitLabels changes only user and level on files.
        Ok(Self {
            process: replace(&self.process, [user, role, ty, level]),
            file: replace(&self.file, [user, "", "", level]),
        })
    }

    fn check(&mut self) -> Result<()> {
        self.process = canonical(&self.process)?;
        self.file = canonical(&self.file)?;
        Ok(())
    }
}

// selinuxfs returns the policy's canonical context on the same descriptor.
// For example, c1,c0 and c0.c1 both name the pair c0,c1. Compare and
// reserve the same representation as security.selinux on the mounted inode.
fn canonical(label: &str) -> Result<String> {
    let mut context = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/sys/fs/selinux/context")?;
    context
        .write_all(label.as_bytes())
        .with_context(|| format!("SELinux policy rejected {label:?}"))?;
    let mut checked = String::new();
    context.read_to_string(&mut checked)?;
    let checked = checked.trim_end_matches('\0');
    ensure!(
        checked.splitn(4, ':').count() == 4,
        "invalid response from SELinux policy"
    );
    Ok(checked.into())
}

#[cfg(target_os = "linux")]
pub(super) fn verify_mount_context(root: &fs::File, id: u64, label: &str) -> Result<()> {
    use std::os::fd::AsRawFd;
    let data = std::fs::read("/proc/thread-self/mountinfo")?;
    let mounts = String::from_utf8_lossy(&data);
    let prefix = format!("{id} ");
    let entry = mounts
        .lines()
        .find(|line| line.starts_with(&prefix))
        .context("missing volume mount")?;
    ensure!(
        entry.split_once(" - ").is_some_and(|(_, opts)| opts
            .split_ascii_whitespace()
            .nth(2)
            .is_some_and(|flags| flags.split(',').any(|f| f.starts_with("context=")))),
        "volume does not have an SELinux mount context"
    );
    let mut bytes = [0u8; 4096];
    // SAFETY: the descriptor and writable byte buffer remain live for the call.
    let n = unsafe {
        libc::fgetxattr(
            root.as_raw_fd(),
            c"security.selinux".as_ptr(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
        )
    };
    if n < 0 {
        return Err(std::io::Error::last_os_error()).context("read volume mount label");
    }
    ensure!(
        bytes[..n as usize]
            .strip_suffix(&[0])
            .unwrap_or(&bytes[..n as usize])
            == label.as_bytes(),
        "filesystem has the wrong SELinux context"
    );
    Ok(())
}

pub(super) fn enabled() -> bool {
    static ACTIVE: OnceLock<bool> = OnceLock::new();
    *ACTIVE
        .get_or_init(|| cfg!(target_os = "linux") && Path::new("/sys/fs/selinux/enforce").exists())
}

fn policy() -> Result<&'static Labels> {
    static POLICY: OnceLock<Labels> = OnceLock::new();
    ensure!(
        enabled() && fs::read_to_string("/sys/fs/selinux/enforce")?.trim() == "1",
        "SELinux is not enforcing"
    );
    if let Some(policy) = POLICY.get() {
        return Ok(policy);
    }
    let config = fs::read_to_string("/etc/selinux/config")?;
    let name = config
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == "SELINUXTYPE")
        .context("missing SELINUXTYPE")?
        .1
        .trim();
    ensure!(
        name.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
        "invalid SELINUXTYPE"
    );
    let path = format!("/etc/selinux/{name}/contexts/lxc_contexts");
    let source = [
        "/etc/containers/selinux/contexts",
        "/usr/share/containers/selinux/contexts",
        &path,
    ]
    .into_iter()
    .find(|p| Path::new(p).is_file())
    .context("install container-selinux policy")?;
    let mut labels = Labels::defaults(&fs::read_to_string(source)?)?;
    labels.check()?;
    Ok(POLICY.get_or_init(|| labels))
}

pub(super) fn validate(pod: &Value, supported: bool) -> Result<()> {
    let policy = &pod["spec"]["securityContext"]["seLinuxChangePolicy"];
    ensure!(
        policy.is_null() || policy == "Recursive" || policy == "MountOption",
        "invalid seLinuxChangePolicy"
    );
    for c in std::iter::once(&Value::Null).chain(containers(pod)) {
        let opts = options(pod, c);
        if !opts.is_null() {
            ensure!(
                supported && enabled(),
                "seLinuxOptions requires an SELinux-enabled Linux runtime"
            );
            let [user, role, ty, _] = fields(opts)?;
            if c["securityContext"]["privileged"] == true {
                ensure!(
                    user.is_empty() && role.is_empty() && (ty.is_empty() || ty == "spc_t"),
                    "privileged containers cannot enforce a confined SELinux process domain"
                );
            }
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Reservation {
    level: String,
    explicit: BTreeSet<String>,
}

fn reserve(dir: &Path, pod: &Value) -> Result<String> {
    let mut explicit = BTreeSet::new();
    for c in std::iter::once(&Value::Null).chain(containers(pod)) {
        let opts = options(pod, c);
        if !fields(opts)?[3].is_empty() {
            let checked = canonical(&policy()?.resolve(opts, "")?.file)?;
            explicit.insert(
                checked
                    .splitn(4, ':')
                    .nth(3)
                    .context("missing MCS level")?
                    .to_owned(),
            );
        }
    }
    reserve_levels(dir, explicit)
}

fn reserve_levels(dir: &Path, explicit: BTreeSet<String>) -> Result<String> {
    const RECORD: &str = ".selinux.json";
    fs::create_dir_all(dir)?;
    let parent = dir.parent().context("missing Pod directory")?;
    let lock = fs::File::open(parent)?;
    lock.lock()?;
    let read = |path: &Path| -> Result<Option<Reservation>> {
        match fs::read(path.join(RECORD)) {
            Ok(data) => {
                let r: Reservation =
                    serde_json::from_slice(&data).context("invalid MCS reservation")?;
                let pair = r
                    .level
                    .strip_prefix("s0:c")
                    .and_then(|s| s.split_once(",c"))
                    .and_then(|(a, b)| Some((a.parse::<u16>().ok()?, b.parse::<u16>().ok()?)));
                ensure!(
                    pair.is_some_and(|(a, b)| a < b
                        && b < 1024
                        && r.level == format!("s0:c{a},c{b}")),
                    "invalid reserved MCS pair"
                );
                Ok(Some(r))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    };
    let previous = read(dir)?;
    if let Some(record) = &previous
        && record.explicit == explicit
    {
        return Ok(record.level.clone());
    }
    let mut used = explicit.clone();
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if entry.path() != dir
            && entry.file_type()?.is_dir()
            && let Some(other) = read(&entry.path())?
        {
            // Explicit levels may intentionally be shared. A runtime-assigned
            // pair, however, is private even if requested later by name.
            ensure!(
                !explicit.contains(&other.level),
                "requested MCS level is reserved by another Pod"
            );
            used.extend(other.explicit);
            used.insert(other.level);
        }
    }
    let level = match previous {
        Some(record) => record.level,
        None => allocate(&used)?,
    };
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(
        &mut tmp,
        &Reservation {
            level: level.clone(),
            explicit,
        },
    )?;
    tmp.as_file().sync_all()?;
    tmp.persist(dir.join(RECORD))?;
    fs::File::open(dir)?.sync_all()?;
    Ok(level)
}

fn allocate(used: &BTreeSet<String>) -> Result<String> {
    // The standard container policy reserves two distinct categories
    // from c0..c1023. Never reuse a live pair on random collision.
    for _ in 0..4096 {
        let a = OsRng.next_u32() % 1024;
        let b = OsRng.next_u32() % 1024;
        if a != b {
            let level = format!("s0:c{},c{}", a.min(b), a.max(b));
            if !used.contains(&level) {
                return Ok(level);
            }
        }
    }
    bail!("cannot allocate a free SELinux MCS category pair")
}

pub(super) fn labels(
    pod: &Value,
    container: &Value,
    dir: &Path,
    native: bool,
) -> Result<Option<Labels>> {
    if !native || !enabled() {
        return Ok(None);
    }
    let opts = options(pod, container);
    let privileged = container["securityContext"]["privileged"] == true;
    if privileged && opts.is_null() {
        return Ok(None);
    }
    let mut label = policy()?.resolve(opts, &reserve(dir, pod)?)?;
    if privileged {
        // Privileged containers run in the policy's super-privileged
        // domain. Keep the requested MCS level on the volume, even when
        // the CRI runtime substitutes its own privileged process context.
        label.process = format!(
            "system_u:system_r:spc_t:{}",
            label.process.splitn(4, ':').nth(3).unwrap()
        );
    }
    label.check()?;
    Ok(Some(label))
}

/// Pin a local PV's device and inode to one label for all concurrent
/// consumers, including aliases and consumers adopted after an agent restart.
/// Persist before changing any inode. Normal UID cleanup releases the claim.
#[cfg(any(test, target_os = "linux"))]
fn reserve_volume(dir: &Path, identity: &str, label: &str) -> Result<()> {
    const RECORD: &str = ".selinux-volumes.json";
    let pods = dir.parent().context("missing Pod directory")?;
    let lock = fs::File::open(pods)?;
    lock.lock()?;
    let mut ours = BTreeMap::new();
    for entry in fs::read_dir(pods)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let path = entry.path();
        let records: BTreeMap<String, String> = match fs::read(path.join(RECORD)) {
            Ok(data) => {
                serde_json::from_slice(&data).context("invalid local volume label record")?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        ensure!(
            records.get(identity).is_none_or(|v| v == label),
            "conflicting SELinux labels of volume {identity}"
        );
        if path == dir {
            ours = records;
        }
    }
    if ours.insert(identity.into(), label.into()).is_none() {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut tmp, &ours)?;
        tmp.as_file().sync_all()?;
        tmp.persist(dir.join(RECORD))?;
        fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn local_volume(root: &fs::File, dir: &Path, label: &str, managed: bool) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let meta = root.metadata()?;
    ensure!(meta.is_dir(), "local SELinux volume is not a directory");
    // Static local PVs can point anywhere. Require the administrator to
    // designate the tree as container data before changing its categories.
    if !managed {
        super::volume_group::check_file_type(root, label)?;
    }
    reserve_volume(dir, &format!("{}:{}", meta.dev(), meta.ino()), label)?;
    if managed {
        super::volume_group::relabel(root, label)
    } else {
        super::volume_group::relabel_local(root, label)
    }
}

#[cfg(target_os = "linux")]
pub(super) fn local_target(dir: &Path, name: &str) -> Result<std::path::PathBuf> {
    ensure!(
        !name.is_empty() && !matches!(name, "." | "..") && !name.contains('/'),
        "invalid local volume name"
    );
    Ok(dir.join("local-volumes").join(name))
}

/// Use the pinned inode as the runtime bind source even when the PV
/// names a symlink. A restarted agent adopts only the recorded identity.
#[cfg(target_os = "linux")]
pub(super) fn publish_local(root: fs::File, dir: &Path, name: &str) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let target = local_target(dir, name)?;
    super::csi::checked_dir(dir, &target)?;
    let source = root.metadata()?;
    let current = target.symlink_metadata()?;
    if (source.dev(), source.ino()) != (current.dev(), current.ino()) {
        super::csi::ensure_unmounted_tree(&target)?;
        ensure!(
            target.read_dir()?.next().is_none(),
            "occupied local volume target"
        );
        super::crun::sys::bind_fd(&root.into(), &target)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn unpublish_local(dir: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let base = dir.join("local-volumes");
    if !base.try_exists()? {
        return Ok(());
    }
    ensure!(
        dir.symlink_metadata()?.is_dir() && base.symlink_metadata()?.is_dir(),
        "invalid local volume root"
    );
    let owned: BTreeMap<String, String> =
        serde_json::from_slice(&fs::read(dir.join(".selinux-volumes.json"))?)?;
    for entry in fs::read_dir(&base)? {
        let path = entry?.path();
        let meta = path.symlink_metadata()?;
        ensure!(meta.is_dir(), "unexpected local publication");
        if owned.contains_key(&format!("{}:{}", meta.dev(), meta.ino())) {
            super::crun::sys::unmount_image_volume(&path)?;
        }
        super::csi::ensure_unmounted_tree(&path)?;
        fs::remove_dir(path)?;
    }
    fs::remove_dir(base)?;
    Ok(())
}

/// Only for a new link in the worker-owned atomic projection directory.
/// Never follow its destination or walk links in user-provided volumes.
pub(super) fn label_projection_link(path: &Path, label: &str) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = path.symlink_metadata()?;
        ensure!(meta.is_symlink() && meta.nlink() == 1, "invalid projection link");
        let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
        // SAFETY: path is NUL-terminated, label remains live for the call
        // and lsetxattr operates on the link inode itself.
        let rc = unsafe {
            libc::lsetxattr(
                path.as_ptr(),
                c"security.selinux".as_ptr(),
                label.as_ptr().cast(),
                label.len(),
                0,
            )
        };
        if rc != 0 {
            return Err(std::io::Error::last_os_error()).context("label projection link");
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    bail!("SELinux unavailable for {} ({label})", path.display())
}

/// Call only for runtime-owned roots, never a Pod-provided bind source.
pub(super) fn relabel(path: &Path, label: &str) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let root = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        super::volume_group::relabel(&root, label)
            .with_context(|| format!("label {}", path.display()))
    }
    #[cfg(not(target_os = "linux"))]
    bail!("SELinux unavailable for {} ({label})", path.display())
}

pub(super) fn volume_label(
    pod: &Value,
    dir: &Path,
    name: &str,
    explicit_only: bool,
) -> Result<Option<String>> {
    let mut files = BTreeSet::new();
    for c in containers(pod) {
        if c["volumeMounts"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|m| m["name"] == name)
            && (!explicit_only || fields(options(pod, c))?.iter().any(|v| !v.is_empty()))
            && let Some(label) = labels(pod, c, dir, true)?
        {
            files.insert(label.file);
        }
    }
    ensure!(
        files.len() <= 1,
        "multiple SELinux labels found for volume {name}"
    );
    Ok(files.pop_first())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selinux_policy_inherits_or_replaces_whole_context() -> Result<()> {
        let defaults = Labels::defaults(
            "process = \"system_u:system_r:container_t:s0\"\nfile=\"system_u:object_r:container_file_t:s0\"",
        )?;
        let pod = json!({"spec":{"securityContext":{"seLinuxOptions":{"user":"user_u","role":"r","type":"test_t","level":"s0:c1,c3"}},
            "containers":[{}],"initContainers":[{"securityContext":{"seLinuxOptions":{"type":"init_t"}}}],
            "ephemeralContainers":[{"securityContext":{"seLinuxOptions":{"level":"s0:c2,c4"}}}] }});
        let resolved = containers(&pod)
            .map(|c| defaults.resolve(options(&pod, c), "s0:c5,c6"))
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(resolved[0].process, "system_u:system_r:init_t:s0:c5,c6");
        assert_eq!(resolved[1].process, "user_u:r:test_t:s0:c1,c3");
        assert_eq!(
            resolved[1].file,
            "user_u:object_r:container_file_t:s0:c1,c3"
        );
        assert_eq!(
            resolved[2].file,
            "system_u:object_r:container_file_t:s0:c2,c4"
        );
        assert!(validate(&pod, false).is_err());
        for bad in [
            json!({"level":"s0\",rw"}),
            json!({"type":"t:s0"}),
            json!({"user":42}),
        ] {
            assert!(defaults.resolve(&bad, "s0").is_err());
        }
        Ok(())
    }

    #[test]
    fn selinux_local_pv_recovery_prevents_relabeling_a_live_alias() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (a, b) = (root.path().join("a"), root.path().join("b"));
        fs::create_dir(&a)?;
        fs::create_dir(&b)?;
        reserve_volume(&a, "1:8", "a")?;
        reserve_volume(&a, "1:9", "b")?;
        reserve_volume(&b, "1:8", "a")?;
        assert!(reserve_volume(&b, "1:9", "a").is_err());
        fs::remove_dir_all(&a)?;
        reserve_volume(&b, "1:9", "a")?;
        assert!(reserve_volume(&b, "1:8", "b").is_err());
        Ok(())
    }

    #[test]
    fn selinux_explicit_sharing_cannot_take_a_private_reservation() -> Result<()> {
        let root = tempfile::tempdir()?;
        let shared = BTreeSet::from(["s0:c0,c1".to_owned()]);
        let private = reserve_levels(&root.path().join("a"), shared.clone())?;
        let b = root.path().join("b");
        let another = reserve_levels(&b, shared.clone())?;
        assert_ne!(private, another);
        assert!(reserve_levels(&b, BTreeSet::from([private])).is_err());
        assert_eq!(reserve_levels(&b, shared)?, another);
        Ok(())
    }

    #[test]
    fn selinux_reservations_survive_reconstruction_and_reject_corruption() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pod = json!({"spec":{"containers":[{}]}});
        let a = root.path().join("a");
        let level = reserve(&a, &pod)?;
        assert_eq!(reserve(&a, &pod)?, level);
        assert_ne!(reserve(&root.path().join("b"), &pod)?, level);
        fs::write(a.join(".selinux.json"), r#"{"level":"s0","explicit":[]}"#)?;
        assert!(reserve(&a, &pod).is_err());
        fs::write(a.join(".selinux.json"), "broken")?;
        assert!(reserve(&root.path().join("c"), &pod).is_err());
        fs::remove_dir_all(a)?;
        reserve(&root.path().join("c"), &pod)?;
        Ok(())
    }
}
