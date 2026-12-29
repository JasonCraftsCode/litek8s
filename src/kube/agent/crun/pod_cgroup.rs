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

pub(super) fn apply(root: &Path, uid: &str, spec: &Value) -> Result<()> {
    ensure!(
        !uid.is_empty() && !uid.contains('/'),
        "invalid Pod cgroup UID"
    );
    let parent = root.join("litek8s");
    let dir = parent.join(format!("pod{}", uid.replace('-', "_")));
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
    for (file, value) in [
        ("cpu.weight", weight.to_string()),
        ("cpu.max", format!("{quota} 100000")),
        ("memory.max", memory),
    ] {
        let path = dir.join(file);
        if fs::read_to_string(&path)?.trim() != value {
            fs::write(&path, value).with_context(|| format!("apply Pod {file}"))?;
        }
    }
    Ok(())
}
