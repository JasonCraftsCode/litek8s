use std::collections::BTreeMap;

use base64::Engine;
use serde_json::{Map, Value, json};

use crate::kube::controllers::{
    csi,
    util::{self, s},
};
use crate::kube::server::{ApiError, ApiState};

use super::DriverReport;

const TOPOLOGY: &str = "litek8s.dev/csi-topology";

pub(in crate::kube::agent) fn has_owned_topology(node: &Value) -> bool {
    node.pointer("/metadata/annotations").and_then(|a| a.get(TOPOLOGY))
        .and_then(Value::as_str).is_some_and(|s| s != "{}")
}

fn topology_key_writable(key: &str) -> bool {
    key.split_once('/').is_some_and(|(domain, _)| {
        !["kubernetes.io", "k8s.io", "node-restriction.kubernetes.io", "litek8s.dev"].iter().any(|suffix| {
            domain == *suffix || domain.strip_suffix(suffix).is_some_and(|prefix| prefix.ends_with('.'))
        })
    })
}

pub(in crate::kube::agent) fn update_node(
    api: &ApiState,
    node: &str,
    uid: Option<&str>,
    drivers: &[DriverReport],
    fence: &crate::kube::store::CommitFence,
) -> Result<(), ApiError> {
    if drivers.len() > super::MAX_DRIVERS {
        return Err(ApiError::bad_request("too many CSI drivers on one node"));
    }
    let Some(current) = api.get_object("", "nodes", "", node) else {
        return Ok(());
    };
    if uid.is_some_and(|uid| uid != util::uid(&current) || util::is_deleting(&current)) {
        return Err(ApiError::bad_request("CSI registration requires the current Node identity"));
    }
    let mut entries = BTreeMap::new();
    let mut topology = BTreeMap::new();
    for driver in drivers {
        if !super::safe_component(&driver.name)
            || driver.node_id.is_empty()
            || driver.node_id.len() > 256
            || driver.max_volumes < 0
            || driver.topology.len() > 32
        {
            return Err(ApiError::bad_request("invalid CSI driver registration"));
        }
        let mut entry = json!({
            "name": driver.name, "nodeID": driver.node_id, "topologyKeys": driver.topology.keys().collect::<Vec<_>>(),
        });
        if driver.max_volumes > 0 {
            entry["allocatable"] = json!({"count": driver.max_volumes.min(i32::MAX.into())});
        }
        entries.insert(&driver.name, entry);
        for (key, value) in &driver.topology {
            if topology.insert(key, value).is_some_and(|old| old != value) {
                return Err(ApiError::bad_request(
                    "CSI drivers disagree on node topology",
                ));
            }
        }
    }
    let mut updated = current.clone();
    let previous = current
        .pointer("/metadata/annotations")
        .and_then(|a| a.get(TOPOLOGY))
        .and_then(Value::as_str)
        .and_then(|json| serde_json::from_str::<BTreeMap<String, String>>(json).ok())
        .unwrap_or_default();
    let labels = updated["metadata"]
        .as_object_mut()
        .unwrap()
        .entry("labels")
        .or_insert_with(|| json!({}));
    let mut owned = BTreeMap::new();
    for (key, old) in &previous {
        if topology_key_writable(key) && !topology.contains_key(key) && labels.get(key).and_then(Value::as_str) == Some(old) {
            labels.as_object_mut().unwrap().remove(key);
        }
    }
    for (key, value) in &topology {
        let existing = labels.get(*key).and_then(Value::as_str);
        let can_write = topology_key_writable(key)
            && (existing.is_none() || previous.get(*key).map(String::as_str) == existing);
        if can_write {
            labels[*key] = json!(value);
            owned.insert(*key, *value);
        } else if existing != Some(*value) {
            return Err(ApiError::bad_request("CSI topology conflicts with a protected or operator-owned node label"));
        }
    }
    if !topology.is_empty() || !previous.is_empty() {
        let annotations = updated["metadata"]
            .as_object_mut()
            .unwrap()
            .entry("annotations")
            .or_insert_with(|| json!({}));
        annotations[TOPOLOGY] = json!(serde_json::to_string(&owned).unwrap_or_default());
        annotations["csi.volume.kubernetes.io/nodeid"] = json!(
            serde_json::to_string(
                &drivers
                    .iter()
                    .map(|d| (&d.name, &d.node_id))
                    .collect::<BTreeMap<_, _>>()
            )
            .unwrap_or_default()
        );
    }
    let current = if current == updated { current } else { api.update_object_fenced("", "nodes", updated, fence.clone())? };
    let node_key = crate::kube::store::ObjectKey::new("", "nodes", "", node);
    let node_rv = crate::kube::store::resource_version(&current)
        .ok_or_else(|| ApiError::bad_request("CSI registration requires a stored Node revision"))?;
    let node_uid = util::uid(&current);
    let spec = json!({"drivers": entries.into_values().collect::<Vec<_>>()});
    let owners = json!([{"apiVersion": "v1", "kind": "Node", "name": node, "uid": node_uid}]);
    if let Some(mut object) = api.get_object(csi::GROUP, "csinodes", "", node) {
        if object["spec"] != spec || object["metadata"]["ownerReferences"] != owners {
            object["spec"] = spec;
            object["metadata"]["ownerReferences"] = owners;
            let mut fence = fence.clone();
            fence.guards.push(crate::kube::store::RevisionGuard { key: node_key, rv: node_rv });
            api.update_object_fenced(csi::GROUP, "csinodes", object, fence)?;
        }
    } else {
        api.create_object_fenced(csi::GROUP, "csinodes", None, json!({
            "apiVersion": "storage.k8s.io/v1", "kind": "CSINode",
            "metadata": {"name": node, "ownerReferences": owners},
            "spec": spec,
        }), Some((node_key, node_rv)), fence.clone())?;
    }
    Ok(())
}

/// Inline volumes use ReadWriteOnce. A missing driver or policy gets
/// the Kubernetes default. The node still checks delegation and read-only.
fn apply_fs_group(driver: Option<&Value>, fs_type: &str, pv: Option<&Value>) -> bool {
    if pv.is_some_and(|pv| csi::volume_mode(pv) == "Block") {
        return false;
    }
    match driver.and_then(|d| d.pointer("/spec/fsGroupPolicy")).filter(|p| !p.is_null()) {
        Some(policy) if policy == "File" => return true,
        Some(policy) if policy != "ReadWriteOnceWithFSType" => return false,
        _ => {}
    }
    !fs_type.is_empty() && pv.is_none_or(|pv| {
        pv.pointer("/spec/accessModes").and_then(Value::as_array)
            .is_some_and(|modes| modes.iter().any(|m| m == "ReadWriteOnce" || m == "ReadWriteOncePod"))
    })
}

// The server chooses the account and audiences from the live Pod and
// driver, never from the node's lookup request. Only return credentials
// after the publication and cleanup fences have succeeded.
fn publish_inputs(
    api: &ApiState,
    pod: &Value,
    driver: Option<&Value>,
    used: impl FnOnce(&std::collections::BTreeSet<String>) -> bool,
    mut inputs: Value,
) -> Value {
    let Some(driver) = driver else { return inputs };
    let spec = &driver["spec"];
    if spec["requiresRepublish"] == true && !util::is_deleting(driver) {
        inputs["requiresRepublish"] = json!(true);
    }
    let Ok(requests) = crate::kube::validation::csi_token_requests(spec) else {
        return json!({"error":"invalid CSI driver token requests"});
    };
    if requests.is_empty() {
        return inputs;
    }
    if util::is_deleting(driver) || !used(&super::super::volumes::mounted_volume_names(pod)) {
        return json!({"error":"CSI token request requires a live driver and volume consumer"});
    }
    let account = super::super::hub::service_account(pod);
    let mut statuses = Map::new();
    for (audience, lifetime) in requests {
        let Some((token, expires)) = api.mint_agent_token_with_expiry(pod, account, audience, lifetime) else {
            return json!({"error":"CSI service account token unavailable"});
        };
        let Some(expiration) = chrono::DateTime::from_timestamp(expires, 0) else {
            return json!({"error":"invalid CSI token expiration"});
        };
        statuses.insert(audience.to_owned(), json!({"token":token,
            "expirationTimestamp":expiration.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)}));
    }
    inputs["serviceAccountTokens"] = Value::String(Value::Object(statuses).to_string());
    inputs["tokensInSecrets"] = json!(spec["serviceAccountTokenInSecrets"] == true);
    inputs
}

/// Recheck live attachment state at the end of the Pod's mount wait.
/// Resolve all used claims, even if preparation stopped at an earlier volume.
pub(in crate::kube::agent) fn attachment_exhausted(api: &ApiState, pod: &Value) -> bool {
    use super::super::volumes;
    use crate::kube::controllers::{ephemeral_volume, scheduler};

    if !csi::pod_protected(pod) || !matches!(s(pod, "/status/phase"), "" | "Pending") {
        return false;
    }
    let node = s(pod, "/spec/nodeName");
    let Some(current) = api.get_object("", "nodes", "", node).filter(|n| !util::is_deleting(n)) else { return false };
    let Some(registration) = api.get_object(csi::GROUP, "csinodes", "", node) else { return false };
    if util::is_deleting(&registration)
        || !registration["metadata"]["ownerReferences"].as_array().is_some_and(|owners| owners.iter().any(|owner|
            owner["kind"] == "Node" && owner["name"] == node && owner["uid"] == current["metadata"]["uid"]))
    {
        return false;
    }

    let ns = s(pod, "/metadata/namespace");
    let mounted = volumes::mounted_volume_names(pod);
    let mut candidates = BTreeMap::new();
    for volume in pod["spec"]["volumes"].as_array().into_iter().flatten() {
        let name = s(volume, "/name");
        if !mounted.contains(name) {
            continue;
        }
        let Some(key) = csi::claim_name(pod, volume) else { continue };
        let Some(claim) = api.get_object("", "persistentvolumeclaims", ns, &key) else { continue };
        let uid = s(&claim, "/metadata/uid");
        if util::is_deleting(&claim) || !ephemeral_volume::allows(pod, &claim)
            || !csi::assignment_covers(pod, &key, uid) || csi::assignment_conflicts(pod, &key, uid)
        {
            continue;
        }
        let Some(pv) = api.get_object("", "persistentvolumes", "", s(&claim, "/spec/volumeName")) else { continue };
        let driver = csi::driver(&pv);
        if driver.is_empty() || s(&pv, "/spec/csi/volumeHandle").is_empty()
            || util::is_deleting(&pv) || pv["status"]["phase"] != "Bound"
            || !util::claim_bound_to_volume(&claim, &pv) || csi::volume_mode(&claim) != csi::volume_mode(&pv)
            || volumes::check_volume_mode(pod, name, csi::volume_mode(&pv)).is_err()
            || !scheduler::volume_fits_node(&pv, &current) || !csi::publication_authorizes(&pv, pod, &claim, node)
            || ((csi::read_write_once_pod(&claim) || csi::read_write_once_pod(&pv))
                && csi::exclusive_consumer(&pv) != s(pod, "/metadata/uid"))
            || !registration["spec"]["drivers"].as_array().is_some_and(|entries| entries.iter().any(|d|
                d["name"] == driver && !s(d, "/nodeID").is_empty()))
        {
            continue;
        }
        let Some(policy) = api.get_object(csi::GROUP, "csidrivers", "", driver) else { continue };
        if !util::is_deleting(&policy) && matches!(policy.pointer("/spec/attachRequired"), None | Some(Value::Bool(true)))
            && policy["spec"]["nodeAllocatableUpdatePeriodSeconds"].as_i64().is_some_and(|period| period >= 10)
        {
            candidates.insert(util::name(&pv), (pv, claim, None));
        }
    }
    if candidates.is_empty() {
        return false;
    }
    // Scan once and retain no attachment payloads. Ambiguous or superseded
    // records cannot turn a retry into an irreversible Pod failure.
    for a in api.store().values(csi::GROUP, "volumeattachments", None).0 {
        if s(&a, "/spec/nodeName") == node
            && let Some((pv, claim, result)) = candidates.get_mut(s(&a, "/spec/source/persistentVolumeName"))
        {
            *result = Some(result.is_none() && csi::attachment_exhausted(&a, pv, claim, pod));
        }
    }
    candidates.values().any(|(_, _, result)| *result == Some(true))
}

pub(in crate::kube::agent) fn volume_context(
    api: &ApiState,
    node: &str,
    namespace: &str,
    query: &str,
) -> Option<Value> {
    let query: Value = serde_json::from_str(query).ok()?;
    let pod = api.get_object("", "pods", namespace, s(&query, "/pod"))?;
    let claim = s(&query, "/claim");
    if util::uid(&pod) != s(&query, "/uid")
        || s(&pod, "/spec/nodeName") != node
        || !csi::claims(&pod).any(|c| c == claim)
    {
        return None;
    }
    if !util::is_active(&pod) || !csi::pod_protected(&pod) {
        return Some(json!({"error": "waiting for CSI pod mount protection"}));
    }
    let claim = api.get_object("", "persistentvolumeclaims", namespace, claim)?;
    if !crate::kube::controllers::ephemeral_volume::allows(&pod, &claim) {
        return None;
    }
    if s(&claim, "/status/phase") != "Bound" {
        return Some(json!({"error": "CSI claim is not bound"}));
    }
    let pv = api.get_object("", "persistentvolumes", "", s(&claim, "/spec/volumeName"))?;
    if !util::claim_bound_to_volume(&claim, &pv) {
        return None;
    }
    if s(&query, "/claimUid") != util::uid(&claim)
        || s(&query, "/volumeUid") != util::uid(&pv)
        || s(&query, "/driver") != csi::driver(&pv)
        || s(&query, "/volumeHandle") != s(&pv, "/spec/csi/volumeHandle")
    {
        return Some(json!({"error": "CSI volume identity has changed or the node agent needs an upgrade"}));
    }
    if !csi::publication_authorizes(&pv, &pod, &claim, node) {
        return Some(json!({"error": "waiting for CSI volume publication ownership"}));
    }
    if csi::volume_mode(&claim) != csi::volume_mode(&pv) {
        return Some(json!({"error": "CSI claim and volume have different volume modes"}));
    }
    let exclusive = csi::read_write_once_pod(&claim) || csi::read_write_once_pod(&pv);
    if exclusive && csi::exclusive_consumer(&pv) != util::uid(&pod) {
        return Some(json!({"error": "ReadWriteOncePod volume is reserved for another Pod"}));
    }
    let name = csi::driver(&pv);
    let driver = api.get_object(csi::GROUP, "csidrivers", "", name);
    let mut result = json!({
        "podInfoOnMount": driver.as_ref().and_then(|d| d.pointer("/spec/podInfoOnMount")).and_then(Value::as_bool).unwrap_or(false),
        "readWriteOncePod": exclusive,
        "selinuxMountRWOPOnly": api.integrations().selinux_mount_rwop_only && !csi::read_write_once_pod(&pv),
        "seLinuxMount": driver.as_ref().is_some_and(|d| d["spec"]["seLinuxMount"] == true),
        "applyFSGroup": apply_fs_group(driver.as_ref(), s(&pv, "/spec/csi/fsType"), Some(&pv)),
    });
    if csi::attach_required(api, name) {
        // Name, driver, and node are not the volume. The attachment has to
        // carry this PV UID and this claim UID. A same-name replacement keeps
        // the previous object until its holder unpublishes; that metadata is
        // not served. An attachment without those annotations was written by
        // an older leader and is not served either: there is no proof it
        // belongs to this volume.
        let Some(attachment) = api.store().list(csi::GROUP, "volumeattachments", None).0.into_iter().find(|a| {
            s(a, "/spec/source/persistentVolumeName") == s(&pv, "/metadata/name")
                && csi::publish_authorized(
                    a,
                    s(&pv, "/metadata/uid"),
                    namespace,
                    s(&claim, "/metadata/name"),
                    s(&claim, "/metadata/uid"),
                    node,
                    name,
                )
        }) else {
            return Some(json!({"error": "waiting for CSI volume attachment"}));
        };
        result["publishContext"] = attachment
            .pointer("/status/attachmentMetadata")
            .cloned()
            .unwrap_or_default();
    }
    for (reference, key) in [
        ("nodeStageSecretRef", "stageSecrets"),
        ("nodePublishSecretRef", "publishSecrets"),
    ] {
        let pointer = format!("/spec/csi/{reference}");
        if let Some(ref_obj) = pv.pointer(&pointer) {
            let Some(data) = secret(api, ref_obj) else {
                return Some(
                    json!({"error": "referenced CSI node secret is unavailable or invalid"}),
                );
            };
            result[key] = Value::Object(data);
        }
    }
    // Kubernetes requests Pod credentials for the filesystem mounter,
    // not the raw block mapper.
    if csi::volume_mode(&pv) == "Block" {
        return Some(result);
    }
    Some(publish_inputs(api, &pod, driver.as_ref(), |mounted| {
        pod["spec"]["volumes"].as_array().into_iter().flatten().any(|v| {
            csi::claim_name(&pod, v).as_deref() == Some(s(&claim, "/metadata/name"))
                && mounted.contains(s(v, "/name"))
        })
    }, result))
}

#[cfg(test)]
pub(in crate::kube::agent) fn inline_volume_context(api: &ApiState, node: &str, namespace: &str, query: &str) -> Option<Value> {
    inline_volume_context_fenced(api, node, namespace, query, &Default::default())
}

pub(in crate::kube::agent) fn inline_volume_context_fenced(
    api: &ApiState, node: &str, namespace: &str, query: &str, fence: &crate::kube::store::CommitFence,
) -> Option<Value> {
    let query: Value = serde_json::from_str(query).ok()?;
    let pod = api.get_object("", "pods", namespace, s(&query, "/pod"))?;
    if util::uid(&pod) != s(&query, "/uid")
        || s(&pod, "/spec/nodeName") != node
        || !util::is_active(&pod)
    {
        return None;
    }
    let volume_name = s(&query, "/volume");
    let source = pod
        .pointer("/spec/volumes")?
        .as_array()?
        .iter()
        .find(|v| s(v, "/name") == volume_name)?
        .get("csi")?
        .as_object()?;
    let driver = source.get("driver")?.as_str()?;
    let driver = api.get_object(csi::GROUP, "csidrivers", "", driver);
    let ephemeral = driver_allows_ephemeral(driver.as_ref());
    if !ephemeral {
        return Some(
            json!({"error": "CSI driver has not opted into the Ephemeral volume lifecycle"}),
        );
    }
    let mut result = json!({
        "source": source,
        "applyFSGroup": apply_fs_group(driver.as_ref(), source.get("fsType").and_then(Value::as_str).unwrap_or_default(), None),
        "podInfoOnMount": driver.as_ref().and_then(|d| d.pointer("/spec/podInfoOnMount")).and_then(Value::as_bool).unwrap_or(false),
    });
    if let Some(reference) = source.get("nodePublishSecretRef") {
        let Some(data) = secret_data(api, namespace, s(reference, "/name")) else {
            return Some(json!({"error": "referenced CSI node secret is unavailable or invalid"}));
        };
        result["publishSecrets"] = Value::Object(data);
    }
    // There is no PV reconciler for this volume. Fence the Pod before the
    // agent can publish; the resourceVersion check makes a racing delete win
    // or observe the finalizer. The agent releases it after journal cleanup.
    if csi::protect_fenced(api, "pods", pod.clone(), csi::POD_PROTECTION, true, fence.clone())
        .is_ok_and(|protected| csi::pod_protected(&protected) && protected["spec"] == pod["spec"])
    {
        Some(publish_inputs(api, &pod, driver.as_ref(), |mounted| mounted.contains(volume_name), result))
    } else {
        Some(json!({"error": "waiting for CSI pod mount protection"}))
    }
}

/// Ephemeral inline volumes require an explicit lifecycle mode. An omitted
/// list means Persistent, including when Persistent is also advertised.
fn driver_allows_ephemeral(driver: Option<&Value>) -> bool {
    driver
        .filter(|driver| !util::is_deleting(driver))
        .and_then(|driver| driver.pointer("/spec/volumeLifecycleModes"))
        .and_then(Value::as_array)
        .is_some_and(|modes| modes.iter().any(|mode| mode == "Ephemeral"))
}

pub(super) fn secret(api: &ApiState, reference: &Value) -> Option<Map<String, Value>> {
    secret_data(api, s(reference, "/namespace"), s(reference, "/name"))
}

fn secret_data(api: &ApiState, namespace: &str, name: &str) -> Option<Map<String, Value>> {
    if namespace.is_empty() || name.is_empty() {
        return None;
    }
    let object = api.get_object("", "secrets", namespace, name)?;
    object
        .pointer("/data")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(k, v)| {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(v.as_str()?)
                .ok()?;
            Some((k.clone(), json!(String::from_utf8(bytes).ok()?)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csi_group_policy_distinguishes_access_modes_and_untyped_sources() {
        let file = json!({"spec":{"fsGroupPolicy":"File"}});
        let none = json!({"spec":{"fsGroupPolicy":"None"}});
        let default = json!({"spec":{"fsGroupPolicy":"ReadWriteOnceWithFSType"}});
        for mode in ["ReadWriteOnce", "ReadWriteOncePod", "ReadWriteMany", "ReadOnlyMany"] {
            let pv = json!({"spec":{"accessModes":[mode]}});
            let single = matches!(mode, "ReadWriteOnce" | "ReadWriteOncePod");
            assert_eq!(apply_fs_group(None, "ext4", Some(&pv)), single);
            assert_eq!(apply_fs_group(Some(&default), "ext4", Some(&pv)), single);
            assert!(!apply_fs_group(None, "", Some(&pv)));
            assert!(apply_fs_group(Some(&file), "", Some(&pv)));
            assert!(!apply_fs_group(Some(&none), "ext4", Some(&pv)));
        }
        assert!(!apply_fs_group(Some(&file), "", Some(&json!({"spec":{"volumeMode":"Block"}}))));
        assert!(!apply_fs_group(None, "ext4", Some(&json!({}))));
        assert!(!apply_fs_group(None, "", None));
        assert!(apply_fs_group(None, "ext4", None));
        assert!(!apply_fs_group(Some(&none), "ext4", None));
    }

    #[test]
    fn csi_credentials_require_a_request_and_a_mounted_volume() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let pod = json!({"spec":{"volumes":[{"name":"unused"}]}});
        let inputs = |driver: Option<&Value>| publish_inputs(&api, &pod, driver, |used| used.contains("unused"), json!({}));
        assert_eq!(inputs(None), json!({}));
        assert_eq!(inputs(Some(&json!({"spec":{}}))), json!({}));
        let driver = json!({"spec":{"tokenRequests":[{}]}});
        assert!(inputs(Some(&driver))["error"].as_str().unwrap().contains("consumer"));
        Ok(())
    }

    #[test]
    fn csi_attach_policy_change_allows_publish_but_preserves_the_holder_until_cleanup() -> anyhow::Result<()> {
        for attached in [false, true] {
            let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
            let driver = |required| api.create_object(csi::GROUP, "csidrivers", None, json!({
                "metadata":{"name":"test.csi"}, "spec":{"attachRequired":required}
            }));
            if attached {
                driver(true)?;
            }
            api.create_object(csi::GROUP, "csinodes", None, json!({
                "metadata":{"name":"work"}, "spec":{"drivers":[{"name":"test.csi","nodeID":"work"}]}
            }))?;
            let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
                "metadata":{"name":"data"}, "spec":{"storageClassName":"","accessModes":["ReadWriteOnce"],
                    "resources":{"requests":{"storage":"1Gi"}}}
            }))?;
            let pv = api.create_object("", "persistentvolumes", None, json!({
                "metadata":{"name":"disk"}, "spec":{"capacity":{"storage":"1Gi"},"accessModes":["ReadWriteOnce"],
                    "csi":{"driver":"test.csi","volumeHandle":"handle"}}
            }))?;
            csi::bind(&api, &claim, pv.clone())?;
            let pod = api.create_object("", "pods", Some("default"), json!({
                "metadata":{"name":"consumer"},
                "spec":{"nodeName":"work","containers":[{"name":"app","image":"busybox",
                    "volumeMounts":[{"name":"disk","mountPath":"/data"}]}],
                    "volumes":[{"name":"disk","persistentVolumeClaim":{"claimName":"data"}}]}
            }))?;
            let query = json!({"pod":"consumer","uid":util::uid(&pod),"claim":"data","claimUid":util::uid(&claim),
                "volumeUid":util::uid(&pv),"driver":"test.csi","volumeHandle":"handle"}).to_string();
            let context = || volume_context(&api, "work", "default", &query).unwrap();
            let attachments = || api.store().list(csi::GROUP, "volumeattachments", None).0;
            csi::reconcile_volume(&api, "disk")?;
            let mut current = attachments();
            assert_eq!(current.len(), 1);
            let mut attachment = current.pop().unwrap();
            assert_eq!(context()["error"], "waiting for CSI volume attachment");
            if attached {
                attachment["status"] = json!({"attached":true,"attachmentMetadata":{"device":"old"}});
                api.update_status(csi::GROUP, "volumeattachments", attachment.clone())?;
                assert_eq!(context()["publishContext"]["device"], "old");
                api.delete_named(csi::GROUP, "csidrivers", "", "test.csi")?;
            }
            driver(false)?;
            csi::reconcile_volume(&api, "disk")?;
            let inputs = context();
            assert!(inputs.get("error").is_none() && inputs.get("publishContext").is_none());
            let held = attachments();
            assert_eq!(held.len(), 1);
            assert_eq!(util::uid(&held[0]), util::uid(&attachment));
            assert!(!util::is_deleting(&held[0]));
            api.delete_named("", "pods", "default", "consumer")?;
            csi::reconcile_volume(&api, "disk")?;
            assert_eq!(attachments().len(), 1);
            api.finish_pod_deletion("work", "default", "consumer", &util::uid(&pod), true, false);
            csi::reconcile_volume(&api, "disk")?;
            assert!(attachments().is_empty());
        }
        Ok(())
    }

    #[test]
    fn publish_context_is_for_the_claim_and_volume_selected_by_the_agent() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.create_object(csi::GROUP, "csidrivers", None, json!({
            "metadata": {"name": "test.csi"}, "spec": {"attachRequired": false},
        }))?;
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata": {"name": "data"},
            "spec": {"storageClassName": "", "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "1Gi"}}},
        }))?;
        let pv = api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name": "disk"},
            "spec": {"capacity": {"storage": "1Gi"}, "accessModes": ["ReadWriteOnce"],
                "csi": {"driver": "test.csi", "volumeHandle": "handle"}},
        }))?;
        csi::bind(&api, &claim, pv.clone())?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "consumer"},
            "spec": {"nodeName": "work", "serviceAccountName":"reader",
                "containers": [{"name": "app", "image": "busybox", "volumeMounts":[{"name":"disk","mountPath":"/data"}]}],
                "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]},
        }))?;
        csi::reconcile_volume(&api, "disk")?;
        let context = |query: &Value| volume_context(&api, "work", "default", &query.to_string()).unwrap();
        let selected = json!({
            "pod": "consumer", "uid": util::uid(&pod), "claim": "data",
            "claimUid": util::uid(&claim), "volumeUid": util::uid(&pv),
            "driver": "test.csi", "volumeHandle": "handle",
        });
        assert!(context(&selected).get("error").is_none());
        // An untyped filesystem is ineligible by default. A driver can
        // opt in and back out again between publications of the same PV.
        assert_eq!(context(&selected)["applyFSGroup"], false);
        for (policy, apply) in [("File", true), ("None", false)] {
            let mut driver = api.get_object(csi::GROUP, "csidrivers", "", "test.csi").unwrap();
            driver["spec"]["fsGroupPolicy"] = json!(policy);
            api.update_object(csi::GROUP, "csidrivers", driver)?;
            assert_eq!(context(&selected)["applyFSGroup"], apply);
        }
        for field in ["claimUid", "volumeUid", "driver", "volumeHandle"] {
            let mut stale = selected.clone();
            stale[field] = json!("old-generation");
            assert!(context(&stale)["error"].as_str().unwrap().contains("identity has changed"));
        }
        assert!(context(&selected).get("serviceAccountTokens").is_none());
        let mut driver = api.get_object(csi::GROUP, "csidrivers", "", "test.csi").unwrap();
        driver["spec"]["tokenRequests"] = json!([{}, {"audience":"storage", "expirationSeconds":600}]);
        driver["spec"]["requiresRepublish"] = json!(true);
        api.update_object(csi::GROUP, "csidrivers", driver)?;
        assert!(context(&selected)["error"].is_string(), "missing account or node must block publish");
        api.create_object("", "nodes", None, json!({"metadata":{"name":"work"}}))?;
        let account = api.create_object("", "serviceaccounts", Some("default"), json!({"metadata":{"name":"reader"}}))?;
        let inputs = context(&selected);
        assert_eq!(inputs["requiresRepublish"], true);
        assert_eq!(inputs["tokensInSecrets"], false);
        let tokens: Value = serde_json::from_str(inputs["serviceAccountTokens"].as_str().unwrap())?;
        assert_eq!(tokens.as_object().unwrap().len(), 2);
        for (audience, lifetime) in [("", 3600), ("storage", 600)] {
            let status = &tokens[audience];
            let claims = api.verified_service_account_claims(status["token"].as_str().unwrap()).unwrap();
            let binding = &claims["kubernetes.io"];
            assert_eq!(binding["pod"]["uid"], util::uid(&pod));
            assert_eq!(binding["node"]["name"], "work");
            assert_eq!(binding["serviceaccount"]["uid"], util::uid(&account));
            assert_eq!(claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(), lifetime);
            assert_eq!(claims["exp"], util::parse_time(status["expirationTimestamp"].as_str().unwrap()).unwrap().timestamp());
            if audience.is_empty() {
                assert_eq!(claims["aud"], json!(crate::kube::sa_token::DEFAULT_AUDIENCES));
            } else {
                assert_eq!(claims["aud"], json!([audience]));
            }
        }
        let mut stale = selected.clone();
        stale["volumeUid"] = json!("old");
        assert!(context(&stale).get("serviceAccountTokens").is_none());
        assert!(volume_context(&api, "other", "default", &selected.to_string()).is_none());
        Ok(())
    }

    #[test]
    fn ephemeral_lifecycle_requires_an_explicit_mode() {
        assert!(!driver_allows_ephemeral(None));
        assert!(!driver_allows_ephemeral(Some(&json!({"spec": {}}))));
        assert!(!driver_allows_ephemeral(Some(&json!({"spec": {"volumeLifecycleModes": ["Persistent"]}}))));
        assert!(driver_allows_ephemeral(Some(&json!({"spec": {"volumeLifecycleModes": ["Ephemeral"]}}))));
        assert!(driver_allows_ephemeral(Some(&json!({"spec": {"volumeLifecycleModes": ["Persistent", "Ephemeral"]}}))));
        assert!(!driver_allows_ephemeral(Some(&json!({
            "metadata": {"deletionTimestamp": "2026-01-01T00:00:00Z"},
            "spec": {"volumeLifecycleModes": ["Ephemeral"]},
        }))));
    }

    #[test]
    fn inline_csi_context_checks_opt_in_scope_and_cleanup_fence() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let driver = "inline.test.csi";
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "writer"},
            "spec": {
                "nodeName": "worker",
                "containers": [{"name": "test", "image": "busybox", "volumeMounts":[{"name":"data","mountPath":"/data"}]}],
                "volumes": [{
                    "name": "data",
                    "csi": {"driver": driver, "nodePublishSecretRef": {"name": "credentials", "namespace": "kube-system"}}
                }],
            },
        }))?;
        let uid = util::uid(&pod);
        let query = |uid: &str, volume: &str| {
            json!({"pod": "writer", "uid": uid, "volume": volume}).to_string()
        };
        let request = query(&uid, "data");
        let context = || inline_volume_context(&api, "worker", "default", &request).unwrap();
        let get = || api.get_object("", "pods", "default", "writer").unwrap();

        assert!(context()["error"].as_str().unwrap().contains("Ephemeral"));
        api.create_object(
            csi::GROUP,
            "csidrivers",
            None,
            json!({
                "metadata": {"name": driver},
                "spec": {"volumeLifecycleModes": ["Persistent"]},
            }),
        )?;
        assert!(context()["error"].as_str().unwrap().contains("Ephemeral"));
        assert!(!csi::pod_protected(&get()));
        api.delete_named(csi::GROUP, "csidrivers", "", driver)?;
        api.create_object(csi::GROUP, "csidrivers", None, json!({
            "metadata": {"name": driver},
            "spec": {"attachRequired": true, "podInfoOnMount": true, "volumeLifecycleModes": ["Ephemeral"], "fsGroupPolicy": "File"},
        }))?;
        for (node, ns, request) in [
            ("another-node", "default", request.clone()),
            ("worker", "kube-system", request.clone()),
            ("worker", "default", query("old-uid", "data")),
            ("worker", "default", query(&uid, "another-volume")),
        ] {
            assert!(inline_volume_context(&api, node, ns, &request).is_none());
        }
        for (ns, value) in [("kube-system", "b3RoZXI="), ("default", "c2NvcGVk")] {
            api.create_object(
                "",
                "secrets",
                Some(ns),
                json!({
                    "metadata": {"name": "credentials"},
                    "data": {"key": value},
                }),
            )?;
            if ns == "kube-system" {
                assert!(context()["error"].as_str().unwrap().contains("secret"));
                assert!(!csi::pod_protected(&get()));
            }
        }
        let mounted = context();
        assert_eq!(mounted["source"]["driver"], driver);
        assert_eq!(mounted["publishSecrets"]["key"], "scoped");
        assert_eq!(mounted["podInfoOnMount"], true);
        assert_eq!(mounted["applyFSGroup"], true);
        api.create_object("", "nodes", None, json!({"metadata":{"name":"worker"}}))?;
        if api.get_object("", "serviceaccounts", "default", "default").is_none() {
            api.create_object("", "serviceaccounts", Some("default"), json!({"metadata":{"name":"default"}}))?;
        }
        let mut updated = api.get_object(csi::GROUP, "csidrivers", "", driver).unwrap();
        updated["spec"]["tokenRequests"] = json!([{"audience":"inline"}]);
        updated["spec"]["requiresRepublish"] = json!(true);
        updated["spec"]["serviceAccountTokenInSecrets"] = json!(true);
        api.update_object(csi::GROUP, "csidrivers", updated)?;
        let credentials = context();
        assert_eq!(credentials["requiresRepublish"], true);
        assert_eq!(credentials["tokensInSecrets"], true);
        assert!(credentials["serviceAccountTokens"].is_string());
        assert_eq!(credentials["publishSecrets"]["key"], "scoped");
        assert!(mounted.get("publishContext").is_none());
        assert!(
            api.store()
                .list(csi::GROUP, "volumeattachments", None)
                .0
                .is_empty()
        );
        assert!(csi::pod_protected(&get()));
        assert!(csi::verify_disabled(api.store()).is_err());

        api.delete_named("", "pods", "default", "writer")?;
        assert!(util::is_deleting(&get()));
        assert!(inline_volume_context(&api, "worker", "default", &request).is_none());
        api.finish_pod_deletion("worker", "default", "writer", &uid, false, false);
        assert!(csi::pod_protected(&get()));
        api.finish_pod_deletion("worker", "default", "writer", &uid, true, false);
        assert!(api.get_object("", "pods", "default", "writer").is_none());
        csi::verify_disabled(api.store())?;
        Ok(())
    }
}
