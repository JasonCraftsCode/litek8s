//! Effective Pod resource quantities. Keep milli-units through the entire
//! calculation, including for byte quantities and extended resources.

use serde_json::Value;

use super::{quantity, resize};

fn milli(map: &Value, name: &str) -> i128 {
    map.get(name).and_then(quantity::milli_of).unwrap_or(0)
}

fn desired(container: &Value, name: &str) -> i128 {
    let resources = &container["resources"];
    resources["requests"]
        .get(name)
        .or_else(|| resources["limits"].get(name))
        .and_then(quantity::milli_of)
        .unwrap_or(0)
}

/// Each init overlaps the preceding restartable inits. All restartable
/// inits overlap the apps. Overhead is charged once at the peak.
fn effective(spec: &Value, name: &str, limit: bool, amount: impl Fn(&str, &Value) -> i128) -> i128 {
    let mut sidecars: i128 = 0;
    let mut peak = 0;
    for c in spec["initContainers"].as_array().into_iter().flatten() {
        let value = amount("initContainerStatuses", c);
        peak = peak.max(sidecars.saturating_add(value));
        if c["restartPolicy"] == "Always" {
            sidecars = sidecars.saturating_add(value);
        }
    }
    let steady = spec["containers"]
        .as_array()
        .into_iter()
        .flatten()
        .fold(sidecars, |sum, c| {
            sum.saturating_add(amount("containerStatuses", c))
        });
    let peak = peak.max(steady);
    // Overhead alone does not introduce a limit on an unlimited Pod.
    if limit && peak == 0 {
        return 0;
    }
    peak.saturating_add(milli(&spec["overhead"], name))
}

pub(crate) fn request(spec: &Value, name: &str) -> i128 {
    effective(spec, name, false, |_, c| desired(c, name))
}

pub(super) fn limit(spec: &Value, name: &str) -> i128 {
    effective(spec, name, true, |_, c| {
        milli(&c["resources"]["limits"], name)
    })
}

/// Scheduling and ResourceQuota retain the larger of desired, granted
/// and actuated requests per container. Resize grants compare against
/// held resources only, so two pending increases can still make progress.
pub(super) fn resident(pod: &Value, name: &str, include_desired: bool) -> i128 {
    if !matches!(name, "cpu" | "memory") {
        return request(&pod["spec"], name);
    }
    effective(&pod["spec"], name, false, |statuses, c| {
        let desired = desired(c, name);
        let Some(status) = resize::status_for(pod, statuses, &c["name"]) else {
            return desired;
        };
        let granted = status
            .get("allocatedResources")
            .map_or(desired, |r| milli(r, name));
        let running = if status.pointer("/state/running").is_some() {
            milli(&status["resources"]["requests"], name)
        } else {
            0
        };
        let held = granted.max(running);
        if include_desired {
            held.max(desired)
        } else {
            held
        }
    })
}
