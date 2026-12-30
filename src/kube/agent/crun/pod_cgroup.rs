//! The cgroup shared by a Pod's workload containers. The pause shim
//! stays outside this subtree, leaving the parent free of processes.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use crate::kube::resources::{limit_nanos, milli_units, nanos_of, request_nanos, units};

/// A partial sum would cap the Pod's unlimited siblings. Check CPU and
/// memory separately and use the same init/sidecar peak as the scheduler.
fn limit(spec: &Value, name: &str) -> Option<i128> {
    let positive =
        |resources: &Value| nanos_of(&resources["limits"][name]).is_some_and(|amount| amount > 0);
    let declared = positive(&spec["resources"])
        || ["containers", "initContainers"]
            .into_iter()
            .flat_map(|key| spec[key].as_array().into_iter().flatten())
            .all(|container| positive(&container["resources"]));
    declared
        .then(|| limit_nanos(spec, name))
        .filter(|amount| *amount > 0)
}

fn enable_children(dir: &Path) -> Result<()> {
    let path = dir.join("cgroup.subtree_control");
    let current = fs::read_to_string(&path)?;
    if !["cpu", "memory"]
        .into_iter()
        .all(|name| current.split_whitespace().any(|c| c == name))
    {
        fs::write(path, "+cpu +memory")?;
    }
    Ok(())
}

fn directory(root: &Path, uid: &str) -> Result<std::path::PathBuf> {
    ensure!(
        !uid.is_empty() && !uid.contains('/'),
        "invalid Pod cgroup UID"
    );
    Ok(root.join("litek8s").join(format!("pod{}", uid.replace('-', "_"))))
}

pub(super) fn check_resize(root: &Path, uid: &str, spec: &Value) -> Result<()> {
    let dir = directory(root, uid)?;
    if dir.try_exists()? && let Some(amount) = limit(spec, "memory") {
        super::check_memory_resize(&dir, i64::try_from(units(amount)).context("Pod memory limit too large")?)?;
    }
    Ok(())
}

pub(super) fn apply(root: &Path, uid: &str, spec: &Value) -> Result<()> {
    let dir = directory(root, uid)?;
    let parent = root.join("litek8s");
    enable_children(root)?;
    fs::create_dir_all(&parent)?;
    enable_children(&parent)?;
    fs::create_dir_all(&dir)?;
    enable_children(&dir)?;

    let shares =
        (milli_units(request_nanos(spec, "cpu")).saturating_mul(1024) / 1000).clamp(2, 262_144);
    let weight = 1 + (shares - 2) * 9999 / 262_142;
    let quota = match limit(spec, "cpu") {
        Some(cpu) => (milli_units(cpu) * 100).max(1000).to_string(),
        None => "max".into(),
    };
    let memory = match limit(spec, "memory") {
        Some(amount) => {
            let bytes = i64::try_from(units(amount)).context("Pod memory limit too large")?;
            super::check_memory_resize(&dir, bytes)?;
            bytes.to_string()
        }
        None => "max".into(),
    };
    // Read every control before changing any. Memory goes last so
    // rollback never requires lowering a live memory ceiling.
    let mut changes = Vec::new();
    for (file, value) in [
        ("cpu.weight", weight.to_string()),
        ("cpu.max", format!("{quota} 100000")),
        ("memory.max", memory),
    ] {
        let path = dir.join(file);
        let prior = fs::read_to_string(&path)?;
        if prior.trim() != value {
            changes.push((path, prior, value));
        }
    }
    for (index, (path, _, value)) in changes.iter().enumerate() {
        if let Err(error) = fs::write(path, value) {
            let mut failures = Vec::new();
            for (control, prior, _) in changes[..index].iter().rev() {
                if let Err(e) = fs::write(control, prior.trim()) {
                    failures.push(format!("restore {}: {e}", control.display()));
                }
            }
            let detail = failures.join(", ");
            return Err(error).with_context(|| format!("apply Pod {} {detail}", path.display()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pod_resize_checks_live_parent_and_preserves_controls_on_failure() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = directory(root.path(), "example")?;
        fs::create_dir_all(&dir)?;
        for d in [root.path(), dir.parent().unwrap(), &dir] {
            fs::write(d.join("cgroup.subtree_control"), "cpu memory")?;
        }
        fs::write(dir.join("cpu.weight"), "4")?;
        fs::write(dir.join("cpu.max"), "10000 100000")?;
        fs::write(dir.join("memory.max"), "31457280")?;
        fs::write(dir.join("memory.current"), "20971520")?;
        let budget = |mem| json!({"containers":[{}], "resources":{
            "requests":{"cpu":"200m","memory":mem}, "limits":{"cpu":"200m","memory":mem}
        }});
        let check = |mem| check_resize(root.path(), "example", &budget(mem));
        let update = |mem| apply(root.path(), "example", &budget(mem));
        assert!(check("10Ki").unwrap_err().to_string().contains("memory limit (10240) below current usage"));
        assert!(update("10Ki").is_err());
        assert_eq!(fs::read_to_string(dir.join("memory.max"))?, "31457280");
        assert_eq!(fs::read_to_string(dir.join("cpu.weight"))?, "4");
        check("35Mi")?;
        fs::remove_file(dir.join("cpu.max"))?;
        assert!(update("35Mi").is_err());
        assert_eq!(fs::read_to_string(dir.join("cpu.weight"))?, "4");
        fs::write(dir.join("cpu.max"), "10000 100000")?;
        update("35Mi")?;
        assert_eq!(fs::read_to_string(dir.join("memory.max"))?, "36700160");
        assert_eq!(fs::read_to_string(dir.join("cpu.max"))?, "20000 100000");
        Ok(())
    }
}
