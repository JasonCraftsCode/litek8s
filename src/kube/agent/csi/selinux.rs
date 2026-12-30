//! The CSI access mode selects one mount context for the entire volume.
//! The driver must install it on the filesystem, including a shared stage.
use super::*;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Label {
    pub mount: Option<String>,
    pub recursive: Option<String>,
}

impl Label {
    pub(super) fn new(inputs: &Value, pod: &Value, persistent: bool) -> Self {
        let requested = inputs["fileLabel"].as_str().filter(|v| !v.is_empty());
        if persistent
            && inputs["seLinuxMount"] == true
            && inputs["explicitLabel"] == true
            && pod["spec"]["securityContext"]["seLinuxChangePolicy"] != "Recursive"
        {
            Self {
                mount: requested.map(str::to_owned),
                recursive: None,
            }
        } else {
            Self {
                recursive: requested.map(str::to_owned),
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
            let mounts = std::fs::read_to_string("/proc/thread-self/mountinfo")?;
            let entry = mounts
                .lines()
                .find(|line| line.starts_with(&format!("{id} ")))
                .context("missing CSI mount")?;
            ensure!(
                entry
                    .split_once(" - ")
                    .is_some_and(|(_, opts)| opts.contains("context=")),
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
            ("ReadWriteOnce", "RWO"),
            ("ReadOnlyMany", "ROX"),
            ("ReadWriteMany", "RWX"),
            ("ReadWriteOncePod", "RWOP"),
        ]
        .into_iter()
        .filter(|(name, _)| modes.is_some_and(|m| m.iter().any(|v| v == name)))
        .map(|(_, short)| short)
        .collect::<Vec<_>>()
        .join(",");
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
        for prior in journal
            .iter()
            .filter(|m| m.driver == intent.driver && m.id == intent.id && !m.inline)
        {
            if prior.mount_label != intent.mount_label {
                self.count("volume_context_mismatch_errors", pv);
                return Err(Conflict.into());
            }
            first = false;
        }
        Ok(first && intent.mount_label.is_some())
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
    inputs["seLinuxMount"] = json!(false);
    assert!(Label::new(&inputs, &pod, true).recursive.is_some());
    Ok(())
}
