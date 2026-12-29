//! NodeVolumeLimits for native CSI claims, including generic ephemeral PVCs.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::{ApiState, PodPlacements, s, util};
use crate::kube::controllers::{csi, ephemeral_volume};

#[derive(Eq, Hash, PartialEq)]
enum Volume {
    Handle(String),
    // Delayed provisioning has no volume handle yet. Keep the two key spaces disjoint.
    Claim(String),
}

fn volume(pv: &Value) -> Option<Volume> {
    let handle = s(pv, "/spec/csi/volumeHandle");
    (!handle.is_empty()).then(|| Volume::Handle(handle.to_owned()))
}

struct Limit {
    max: usize,
    used: HashSet<Volume>,
}

type Limits = HashMap<String, Limit>;

fn count_pod(api: &ApiState, pod: &Value, limits: &mut Limits) {
    if util::is_terminal(pod) && !csi::pod_protected(pod) {
        return;
    }
    let ns = s(pod, "/metadata/namespace");
    for name in csi::claims(pod) {
        let Some(claim) = api.get_object("", "persistentvolumeclaims", ns, &name) else { continue };
        let uid = util::uid(&claim);
        if csi::assignment_conflicts(pod, &name, &uid) || !ephemeral_volume::allows(pod, &claim) {
            continue;
        }
        let pv_name = s(&claim, "/spec/volumeName");
        if pv_name.is_empty() {
            if let Some(class) = csi::class(api, &claim)
                && let Some(limit) = limits.get_mut(s(&class, "/provisioner"))
            {
                limit.used.insert(Volume::Claim(uid));
            }
        } else if let Some(pv) = api.get_object("", "persistentvolumes", "", pv_name)
            && util::claim_bound_to_volume(&claim, &pv)
            && let Some(limit) = limits.get_mut(csi::driver(&pv))
            && let Some(id) = volume(&pv)
        {
            limit.used.insert(id);
        }
    }
}

/// Sample once, including for any subsequent preemption checks. Avoid listing
/// attachments or resolving peer claims unless an incoming driver has a limit.
pub(super) fn blocked_nodes(
    api: &ApiState,
    bound: &[(Value, bool)],
    waiting: &[(Value, Value)],
    placements: &PodPlacements<'_>,
) -> HashSet<String> {
    let mut requested = HashMap::<&str, HashSet<Volume>>::new();
    for (pv, _) in bound {
        if let Some(id) = volume(pv) {
            requested.entry(csi::driver(pv)).or_default().insert(id);
        }
    }
    for (claim, class) in waiting {
        requested.entry(s(class, "/provisioner")).or_default().insert(Volume::Claim(util::uid(claim)));
    }
    if requested.is_empty() {
        return HashSet::new();
    }

    let mut nodes = HashMap::<String, Limits>::new();
    for node in api.store().list(csi::GROUP, "csinodes", None).0 {
        for driver in node["spec"]["drivers"].as_array().into_iter().flatten() {
            let name = s(driver, "/name");
            if requested.contains_key(name)
                && let Some(count) = driver["allocatable"]["count"].as_u64()
            {
                nodes.entry(util::name(&node)).or_default().insert(name.to_owned(), Limit {
                    max: count as usize,
                    used: HashSet::new(),
                });
            }
        }
    }
    if nodes.is_empty() {
        return HashSet::new();
    }

    // Pending attachment and unfinished detach both reserve a slot. An old
    // attachment must never be resolved to a replacement PV of the same name.
    for attachment in api.store().list(csi::GROUP, "volumeattachments", None).0 {
        let driver = s(&attachment, "/spec/attacher");
        let pv_name = s(&attachment, "/spec/source/persistentVolumeName");
        let recorded = s(&attachment, "/metadata/annotations/storage.litek8s.dev~1pv-uid");
        if let Some(limits) = nodes.get_mut(s(&attachment, "/spec/nodeName"))
            && let Some(limit) = limits.get_mut(driver)
            && !pv_name.is_empty()
            && let Some(pv) = api.get_object("", "persistentvolumes", "", pv_name)
            && driver == csi::driver(&pv)
            && (recorded.is_empty() || recorded == s(&pv, "/metadata/uid"))
            && let Some(id) = volume(&pv)
        {
            limit.used.insert(id);
        }
    }

    let mut blocked = HashSet::new();
    for (name, mut limits) in nodes {
        for peers in [&placements.assigned, &placements.nominations] {
            for pod in peers.get(name.as_str()).into_iter().flatten() {
                count_pod(api, pod, &mut limits);
            }
        }
        for (driver, limit) in limits {
            let extra = requested[driver.as_str()].difference(&limit.used).count();
            if extra > 0 && limit.used.len() + extra > limit.max {
                blocked.insert(name);
                break;
            }
        }
    }
    blocked
}
