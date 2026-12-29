//! Generic ephemeral volumes are PVCs controlled by a single Pod.

use serde_json::Value;

use super::util::{self, s};

pub(crate) fn name(pod: &Value, volume: &Value) -> Option<String> {
    let pod_name = s(pod, "/metadata/name");
    let volume_name = s(volume, "/name");
    (!pod_name.is_empty() && !volume_name.is_empty() && volume["ephemeral"]["volumeClaimTemplate"].is_object())
        .then(|| format!("{pod_name}-{volume_name}"))
}

/// A predictable name alone is insufficient after a Pod is replaced
/// or when an unrelated claim already occupies the generated name.
pub(crate) fn owned(pod: &Value, claim: &Value) -> bool {
    let uid = s(pod, "/metadata/uid");
    !uid.is_empty() && s(pod, "/metadata/namespace") == s(claim, "/metadata/namespace")
        && util::controlled_by(claim, uid)
}
