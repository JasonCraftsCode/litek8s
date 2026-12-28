//! The VM's host cgroup includes system headroom. The shared workload pool
//! is a separate, smaller cgroup inside the guest.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::super::runtime::SharedVmSpec;

/// Only the authorized pool limits cross the guest boundary. Group identity,
/// namespace grants, idle policy and member accounting remain on the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WorkloadPool {
    cpu_milli: u64,
    memory_bytes: u64,
}

impl From<&SharedVmSpec> for WorkloadPool {
    fn from(config: &SharedVmSpec) -> Self {
        Self { cpu_milli: config.cpu_milli, memory_bytes: config.memory_bytes }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GuestMode {
    Dedicated { sandbox: String, pod_uid: String },
    Shared(WorkloadPool),
}

impl GuestMode {
    /// Called under the guest operation lock before publishing any sandbox.
    /// Keep the mode pinned across member deletion and warm reuse.
    pub(crate) fn configure(
        active: &mut Option<Self>, root: &Path, sandbox: &str, pod_uid: &str, shared: bool, pool: Option<WorkloadPool>,
    ) -> Result<()> {
        ensure!(shared == pool.is_some(), "guest shared workload pool does not match sandbox mode");
        // A failed setup can already have touched the guest. Pin the first
        // owner before setup, even if no sandbox metadata survives cleanup.
        let mode = match pool {
            Some(pool) => Self::Shared(pool),
            None => Self::Dedicated { sandbox: sandbox.to_owned(), pod_uid: pod_uid.to_owned() },
        };
        if let Some(previous) = active.as_ref() {
            ensure!(previous == &mode, "the dedicated sandbox owner or shared workload pool cannot change within a guest boot");
        }
        if let Some(pool) = pool {
            pool.enforce(root, active.is_none())?;
        }
        *active = Some(mode);
        Ok(())
    }
}

impl WorkloadPool {
    fn enforce(self, root: &Path, install: bool) -> Result<()> {
        ensure!((1..=255_000).contains(&self.cpu_milli), "invalid shared workload CPU limit");
        ensure!((1..=i64::MAX as u64).contains(&self.memory_bytes), "invalid shared workload memory limit");
        // crun places all containers below /litek8s/pod<uid>/<id>. PID 1
        // stays at the root, with guest shims in the sibling /litek8s-shims.
        let parent = root.join("litek8s");
        // The memory controller accounts in whole pages. Never round the
        // authorized limit upward, even for classes specified in bytes.
        // SAFETY: sysconf has no pointer arguments.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        ensure!(page > 0, "guest page size is unavailable");
        let memory = self.memory_bytes / page as u64 * page as u64;
        ensure!(memory != 0, "shared workload memory limit is smaller than a guest page");
        // Linux requires at least 1 ms of CFS quota per period, including
        // for a class specifying a single millicore.
        let period = if self.cpu_milli < 10 { 1_000_000 } else { 100_000 };
        let cpu = format!("{} {period}", self.cpu_milli * period / 1000);
        let memory = memory.to_string();
        if install {
            fs::create_dir_all(&parent).context("create shared guest workload cgroup")?;
            let set = |file: &str, value: &str| -> Result<()> {
                OpenOptions::new().write(true).truncate(true).open(parent.join(file))
                    .and_then(|mut out| out.write_all(value.as_bytes()))
                    .with_context(|| format!("set shared guest workload {file}"))
            };
            set("cpu.max", &cpu)?;
            set("memory.max", &memory)?;
            if parent.join("memory.swap.max").try_exists()? {
                set("memory.swap.max", "0")?;
            }
            set("cgroup.subtree_control", "+cpu +memory +pids")?;
        }
        // Recheck on each join, before accepting even a retried sandbox.
        let read = |file: &str, expected: &str| -> Result<String> {
            let value = fs::read_to_string(parent.join(file))
                .with_context(|| format!("read shared guest workload {file}"))?;
            let effective = value.trim();
            ensure!(effective == expected, "unexpected shared guest workload {file}: expected {expected}, got {effective}");
            Ok(effective.to_owned())
        };
        let cpu = read("cpu.max", &cpu)?;
        let memory = read("memory.max", &memory)?;
        if parent.join("memory.swap.max").try_exists()? {
            read("memory.swap.max", "0")?;
        }
        if install {
            eprintln!("microvm-guest: shared workload limits cpu.max={cpu} memory.max={memory}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pool() -> WorkloadPool {
        WorkloadPool::from(&SharedVmSpec {
            cpu_milli: 100, memory_bytes: 96 << 20,
            class_uid: "class".into(), namespace_uid: "namespace".into(), idle_seconds: 60,
        })
    }

    #[test]
    fn dedicated_microvm_pins_one_sandbox_and_pod_uid_for_the_entire_boot() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut mode = None;
        let mut configure = |sandbox: &str, uid: &str| GuestMode::configure(&mut mode, root.path(), sandbox, uid, false, None);
        configure("sandbox", "pod")?;
        for (sandbox, uid) in [("other", "pod"), ("sandbox", "other"), ("other", "other")] {
            assert!(configure(sandbox, uid).is_err());
        }
        configure("sandbox", "pod")?;
        Ok(())
    }

    #[test]
    fn shared_microvm_workload_pool_uses_the_grant_and_stays_fixed() -> Result<()> {
        let pool = pool();
        assert_eq!(serde_json::to_value(pool)?, json!({"cpu_milli":100,"memory_bytes":100663296}));
        let root = tempfile::tempdir()?;
        let parent = root.path().join("litek8s");
        fs::create_dir(&parent)?;
        for file in ["cpu.max", "memory.max", "memory.swap.max", "cgroup.subtree_control"] {
            fs::write(parent.join(file), "max")?;
        }
        let mut mode = None;
        GuestMode::configure(&mut mode, root.path(), "sandbox", "pod", true, Some(pool))?;
        assert_eq!(fs::read_to_string(parent.join("cpu.max"))?, "10000 100000");
        assert_eq!(fs::read_to_string(parent.join("memory.max"))?, "100663296");
        assert_eq!(fs::read_to_string(parent.join("memory.swap.max"))?, "0");
        assert_eq!(fs::read_to_string(parent.join("cgroup.subtree_control"))?, "+cpu +memory +pids");
        GuestMode::configure(&mut mode, root.path(), "other", "other-pod", true, Some(pool))?;
        for changed in [WorkloadPool { cpu_milli: 250, ..pool }, WorkloadPool { memory_bytes: 192 << 20, ..pool }] {
            assert!(GuestMode::configure(&mut mode, root.path(), "sandbox", "pod", true, Some(changed)).is_err());
        }
        assert!(GuestMode::configure(&mut mode, root.path(), "sandbox", "pod", false, None).is_err());
        assert_eq!(mode, Some(GuestMode::Shared(pool)));
        for file in ["cpu.max", "memory.max", "memory.swap.max"] {
            let path = parent.join(file);
            let correct = fs::read_to_string(&path)?;
            fs::write(&path, "max")?;
            let err = GuestMode::configure(&mut mode, root.path(), "sandbox", "pod", true, Some(pool)).unwrap_err();
            assert!(err.to_string().contains(file));
            fs::write(path, format!("{correct}\n"))?;
        }
        GuestMode::configure(&mut mode, root.path(), "sandbox", "pod", true, Some(pool))?;
        Ok(())
    }

    #[test]
    fn shared_microvm_workload_pool_fails_closed_and_leaves_dedicated_guests_alone() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut mode = None;
        assert!(GuestMode::configure(&mut mode, root.path(), "sandbox", "pod", true, None).is_err());
        assert!(GuestMode::configure(&mut mode, root.path(), "sandbox", "pod", false, Some(pool())).is_err());
        GuestMode::configure(&mut mode, root.path(), "sandbox", "pod", false, None)?;
        assert!(GuestMode::configure(&mut mode, root.path(), "sandbox", "pod", true, Some(pool())).is_err());
        let parent = root.path().join("litek8s");
        assert!(!parent.exists());

        let mut mode = None;
        fs::create_dir(&parent)?;
        fs::write(parent.join("cpu.max"), "max")?;
        let small = WorkloadPool { cpu_milli: 1, ..pool() };
        let err = GuestMode::configure(&mut mode, root.path(), "sandbox", "pod", true, Some(small)).unwrap_err();
        assert!(err.to_string().contains("memory.max"));
        assert_eq!(mode, None);
        assert_eq!(fs::read_to_string(parent.join("cpu.max"))?, "1000 1000000");
        fs::write(parent.join("memory.max"), "max")?;
        fs::write(parent.join("cgroup.subtree_control"), "")?;
        let uneven = WorkloadPool { memory_bytes: (96 << 20) + 17, ..small };
        GuestMode::configure(&mut mode, root.path(), "sandbox", "pod", true, Some(uneven))?;
        assert_eq!(fs::read_to_string(parent.join("memory.max"))?, "100663296");
        Ok(())
    }
}
