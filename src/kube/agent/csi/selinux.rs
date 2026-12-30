//! The CSI access mode selects one mount context for the entire volume.
//! The driver must install it on the filesystem, including a shared stage.
use super::*;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Label {
    pub mount: Option<String>,
    pub recursive: Option<String>,
    pub warning: Option<String>,
}

impl Label {
    pub(super) fn new(inputs: &Value, pod: &Value, persistent: bool) -> Self {
        let requested = inputs["fileLabel"].as_str().filter(|v| !v.is_empty());
        let candidate = persistent
            && inputs["seLinuxMount"] == true
            && inputs["explicitLabel"] == true
            && pod["spec"]["securityContext"]["seLinuxChangePolicy"] != "Recursive";
        let warn = candidate && inputs["selinuxMountRWOPOnly"] == true;
        if candidate && !warn {
            Self {
                mount: requested.map(str::to_owned),
                ..Default::default()
            }
        } else {
            Self {
                recursive: requested.map(str::to_owned),
                warning: requested.filter(|_| warn).map(str::to_owned),
                mount: None,
            }
        }
    }

    pub(super) fn apply(&self, flags: &mut Vec<String>) -> Result<()> {
        if self.mount.is_some() || self.recursive.is_some() {
            ensure!(
                !flags.iter().flat_map(|f| f.split(',')).any(|f| matches!(
                    f.trim().split('=').next(),
                    Some("context" | "fscontext" | "defcontext" | "rootcontext")
                )),
                "PV mount options conflict with SELinux labeling"
            );
        }
        if let Some(label) = &self.mount {
            flags.push(format!("context=\"{label}\""));
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub(super) fn finish(&self, root: &std::fs::File, id: u64) -> Result<()> {
        use std::os::fd::AsRawFd;
        let root = std::fs::File::open(format!("/proc/self/fd/{}", root.as_raw_fd()))?;
        if let Some(label) = &self.mount {
            let data = std::fs::read("/proc/thread-self/mountinfo")?;
            let mounts = String::from_utf8_lossy(&data);
            let prefix = format!("{id} ");
            let entry = mounts
                .lines()
                .find(|line| line.starts_with(&prefix))
                .context("missing CSI mount")?;
            ensure!(
                entry.split_once(" - ").is_some_and(|(_, opts)| opts
                    .split_ascii_whitespace()
                    .nth(2)
                    .is_some_and(|flags| flags.split(',').any(|f| f.starts_with("context=")))),
                "CSI driver did not install an SELinux mount context"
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
                return Err(std::io::Error::last_os_error()).context("read CSI mount label");
            }
            ensure!(
                bytes[..n as usize]
                    .strip_suffix(&[0])
                    .unwrap_or(&bytes[..n as usize])
                    == label.as_bytes(),
                "CSI filesystem has the wrong SELinux context"
            );
        } else if let Some(label) = &self.recursive {
            super::super::volume_group::relabel(&root, label)?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(in crate::kube::agent) struct Conflict;
impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("conflicting SELinux labels of volume")
    }
}
impl std::error::Error for Conflict {}

impl NodeVolumes {
    fn count(&self, metric: &str, pv: &Value) {
        let modes = pv["spec"]["accessModes"].as_array();
        let mode = [
            ("ReadWriteMany", "RWX"),
            ("ReadOnlyMany", "ROX"),
            ("ReadWriteOnce", "RWO"),
            ("ReadWriteOncePod", "RWOP"),
        ]
        .into_iter()
        .find(|(name, _)| modes.is_some_and(|m| m.iter().any(|v| v == name)))
        .map_or("", |(_, short)| short)
        .to_owned();
        let labels = vec![
            (
                "__name__".into(),
                format!("volume_manager_selinux_{metric}_total"),
            ),
            ("access_mode".into(), mode),
            (
                "volume_plugin".into(),
                format!("kubernetes.io/csi/{}", s(pv, "/spec/csi/driver")),
            ),
        ];
        *self
            .selinux_counts
            .lock()
            .unwrap()
            .entry(labels)
            .or_default() += 1;
    }

    pub(super) fn check_context(
        &self,
        journal: &[Mount],
        intent: &Mount,
        pv: &Value,
    ) -> Result<bool> {
        let mut first = true;
        let mut warn = false;
        for prior in journal
            .iter()
            .filter(|m| m.driver == intent.driver && m.id == intent.id && !m.inline)
        {
            if prior.mount_label != intent.mount_label {
                self.count("volume_context_mismatch_errors", pv);
                return Err(Conflict.into());
            }
            warn |= prior.warning_label != intent.warning_label;
            first = false;
        }
        if warn {
            self.count("volume_context_mismatch_warnings", pv);
        }
        Ok(first && (intent.mount_label.is_some() || intent.warning_label.is_some()))
    }

    /// A directly assigned RWOP Pod may be blocked before receiving any
    /// publication secrets. Compare against the current local holder without
    /// granting the waiting Pod permission to publish or stage.
    pub(in crate::kube::agent) async fn exclusive_error(
        &self,
        pv: &Value,
        owner: &str,
        waiter: &str,
        requested: Option<&str>,
    ) -> Result<String> {
        let _guard = self.operations.lock().await;
        let mut journal = self.load()?;
        let holder = journal.iter().find(|m| {
            !m.inline
                && m.pod == owner
                && m.driver == s(pv, "/spec/csi/driver")
                && m.id == s(pv, "/spec/csi/volumeHandle")
                && m.pv_uid.as_deref() == Some(s(pv, "/metadata/uid"))
                && (m.mount_label.is_some() || m.mount_capable)
        });
        if let Some(holder) = holder {
            if holder.mount_label.as_deref() != requested {
                self.count("volume_context_mismatch_errors", pv);
                return Ok(Conflict.to_string());
            }
            // A second consumer of the same PV and label needs the stage,
            // but must not publish until the control plane transfers ownership.
            // Journal an unpublished reference before reporting FailedMount.
            // Deleting either Pod then follows normal last-consumer cleanup.
            let name = s(pv, "/metadata/name");
            if requested.is_some()
                && !holder.unpublished
                && !holder.staging.is_empty()
                && holder.deferred_pv.is_none()
                && holder.block_pv.is_none()
                && safe_component(waiter)
                && safe_component(name)
                && self
                    .published
                    .lock()
                    .unwrap()
                    .contains_key(Path::new(&holder.target))
            {
                let [target, alternate, legacy] = self.persistent_targets(
                    waiter,
                    name,
                    holder.pv_uid.as_deref(),
                    &holder.driver,
                    &holder.id,
                    false,
                );
                if !journal.iter().any(|m| {
                    [&target, &alternate, &legacy]
                        .iter()
                        .any(|path| Path::new(&m.target) == *path)
                }) {
                    let target = path_str(&target)?.to_owned();
                    journal.push(Mount {
                        pod: waiter.into(),
                        target: target.clone(),
                        unpublished: true,
                        ..holder.clone()
                    });
                    self.save(&journal)?;
                    self.stage_waiters.lock().unwrap().insert(target);
                }
            }
        }
        Ok(
            "volume uses the ReadWriteOncePod access mode and is already in use by another pod"
                .into(),
        )
    }

    pub(super) fn admitted(&self, pv: &Value) {
        self.count("volumes_admitted", pv);
    }
}

#[test]
fn selinux_mount_requires_explicit_options_and_preserves_existing_flags() -> Result<()> {
    use serde_json::json;
    let mut inputs =
        json!({"seLinuxMount":true, "fileLabel":"system_u:object_r:container_file_t:s0:c1,c2"});
    let pod = json!({"spec":{}});
    assert!(Label::new(&inputs, &pod, true).mount.is_none());
    inputs["explicitLabel"] = json!(true);
    let mut flags = vec!["noexec".into(), "noatime".into()];
    let label = Label::new(&inputs, &pod, true);
    label.apply(&mut flags)?;
    assert_eq!(
        flags,
        [
            "noexec",
            "noatime",
            r#"context="system_u:object_r:container_file_t:s0:c1,c2""#
        ]
    );
    assert!(label.apply(&mut flags).is_err());
    let recursive = json!({"spec":{"securityContext":{"seLinuxChangePolicy":"Recursive"}}});
    assert!(Label::new(&inputs, &recursive, true).recursive.is_some());
    assert!(Label::new(&inputs, &pod, false).recursive.is_some());
    inputs["selinuxMountRWOPOnly"] = json!(true);
    let warning = Label::new(&inputs, &pod, true);
    assert_eq!(warning.warning, label.mount);
    assert_eq!(warning.recursive, label.mount);
    assert!(warning.mount.is_none());
    assert!(Label::new(&inputs, &recursive, true).warning.is_none());
    inputs["seLinuxMount"] = json!(false);
    assert!(Label::new(&inputs, &pod, true).recursive.is_some());
    Ok(())
}

#[tokio::test]
async fn selinux_journal_preserves_conflicts_until_unstage() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pv = serde_json::json!({"metadata":{"uid":"pv1"},"spec":{"accessModes":["ReadWriteOnce","ReadWriteMany"],
        "csi":{"driver":"example.csi","volumeHandle":"id"}}});
    let mount: Mount = serde_json::from_value(serde_json::json!({
        "pod":"p1","pv_uid":"pv1","driver":"example.csi","id":"id","staging":"stage",
        "target":"target","unpublished":true,"mount_label":"system_u:object_r:container_file_t:s0:c1,c2"
    }))?;
    NodeVolumes::new(dir.path()).save(&[mount.clone()])?;
    let volumes = NodeVolumes::new(dir.path());
    let journal = volumes.load()?;
    let mut next = mount.clone();
    next.pod = "p2".into();
    assert!(!volumes.check_context(&journal, &next, &pv)?);
    next.mount_label = None;
    assert!(
        volumes
            .check_context(&journal, &next, &pv)
            .unwrap_err()
            .is::<Conflict>()
    );
    assert!(
        volumes
            .exclusive_error(&pv, "p1", "p2", None)
            .await?
            .contains("conflicting SELinux")
    );
    assert!(
        volumes
            .exclusive_error(&pv, "other", "p2", None)
            .await?
            .contains("ReadWriteOncePod")
    );
    let metrics = volumes.selinux_counts.lock().unwrap();
    assert_eq!(metrics.len(), 1);
    let (labels, count) = metrics.first_key_value().unwrap();
    assert!(labels.contains(&("access_mode".into(), "RWX".into())));
    assert_eq!(*count, 2);
    drop(metrics);
    volumes.save(&[])?;
    assert!(volumes.check_context(&volumes.load()?, &mount, &pv)?);
    Ok(())
}

#[tokio::test]
async fn selinux_rwop_waiter_only_holds_a_live_matching_stage() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut node = NodeVolumes::new(dir.path());
    node.kubelet = dir.path().to_owned();
    let pv = serde_json::json!({"metadata":{"name":"pv","uid":"vol"},"spec":{"accessModes":["ReadWriteOncePod"],
        "csi":{"driver":"example.csi","volumeHandle":"id"}}});
    let holder: Mount = serde_json::from_value(serde_json::json!({
        "pod":"owner","pv_uid":"vol","driver":"example.csi","id":"id","staging":"stage",
        "target":"target","unpublished":false,"mount_label":"label"
    }))?;
    let mut privileged = holder.clone();
    privileged.mount_label = None;
    privileged.mount_capable = true;
    node.save(&[privileged])?;
    assert!(
        node.exclusive_error(&pv, "owner", "next", Some("label"))
            .await?
            .contains("conflicting SELinux")
    );
    node.save(&[holder])?;
    node.exclusive_error(&pv, "owner", "next", Some("label"))
        .await?;
    assert_eq!(node.load()?.len(), 1);
    node.record_publication(Path::new("target"), "example.csi", None);
    node.exclusive_error(&pv, "owner", "other", Some("different"))
        .await?;
    assert_eq!(node.load()?.len(), 1);
    for _ in 0..2 {
        assert!(
            node.exclusive_error(&pv, "owner", "next", Some("label"))
                .await?
                .contains("ReadWriteOncePod")
        );
    }
    let mounts = node.load()?;
    assert_eq!(mounts.len(), 2);
    assert!(mounts[1].unpublished);
    assert!(
        node.stage_waiters
            .lock()
            .unwrap()
            .contains(&mounts[1].target)
    );
    assert!(
        NodeVolumes::new(dir.path())
            .stage_waiters
            .lock()
            .unwrap()
            .is_empty()
    );
    node.unpublish("next", None, false).await?;
    assert!(node.stage_waiters.lock().unwrap().is_empty());
    assert_eq!(node.load()?.len(), 1);
    Ok(())
}
