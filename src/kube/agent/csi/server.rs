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

pub(in crate::kube::agent) fn update_node(
    api: &ApiState,
    node: &str,
    drivers: &[DriverReport],
) -> Result<(), ApiError> {
    if drivers.len() > super::MAX_DRIVERS {
        return Err(ApiError::bad_request("too many CSI drivers on one node"));
    }
    let Some(current) = api.get_object("", "nodes", "", node) else {
        return Ok(());
    };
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
    for (key, old) in &previous {
        if !topology.contains_key(key) && labels.get(key).and_then(Value::as_str) == Some(old) {
            labels.as_object_mut().unwrap().remove(key);
        }
    }
    for (key, value) in &topology {
        if labels
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|current| current != *value)
            && previous.get(*key).map(String::as_str) != labels.get(*key).and_then(Value::as_str)
        {
            return Err(ApiError::bad_request(
                "CSI topology conflicts with a node label",
            ));
        }
        labels[*key] = json!(value);
    }
    if !topology.is_empty() || !previous.is_empty() {
        let annotations = updated["metadata"]
            .as_object_mut()
            .unwrap()
            .entry("annotations")
            .or_insert_with(|| json!({}));
        annotations[TOPOLOGY] = json!(serde_json::to_string(&topology).unwrap_or_default());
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
    if current != updated {
        api.update_object("", "nodes", updated)?;
    }
    let spec = json!({"drivers": entries.into_values().collect::<Vec<_>>()});
    if let Some(mut object) = api.get_object(csi::GROUP, "csinodes", "", node) {
        if object["spec"] != spec {
            object["spec"] = spec;
            api.update_object(csi::GROUP, "csinodes", object)?;
        }
    } else {
        api.create_object(csi::GROUP, "csinodes", None, json!({
            "apiVersion": "storage.k8s.io/v1", "kind": "CSINode",
            "metadata": {"name": node, "ownerReferences": [{"apiVersion": "v1", "kind": "Node", "name": node, "uid": util::uid(&current)}]},
            "spec": spec,
        }))?;
    }
    Ok(())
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
    if s(&claim, "/spec/volumeMode") == "Block" {
        return Some(json!({"error": "CSI raw block volumes are unsupported"}));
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
    let exclusive = csi::read_write_once_pod(&claim) || csi::read_write_once_pod(&pv);
    if exclusive && csi::exclusive_consumer(&pv) != util::uid(&pod) {
        return Some(json!({"error": "ReadWriteOncePod volume is reserved for another Pod"}));
    }
    let name = csi::driver(&pv);
    let driver = api.get_object(csi::GROUP, "csidrivers", "", name);
    let mut result = json!({
        "podInfoOnMount": driver.as_ref().and_then(|d| d.pointer("/spec/podInfoOnMount")).and_then(Value::as_bool).unwrap_or(false),
        "readWriteOncePod": exclusive,
    });
    if csi::attach_required(api, name) {
        let attachment = api.get_object(
            csi::GROUP,
            "volumeattachments",
            "",
            &csi::attachment_name(&util::name(&pv), name, node),
        );
        // Name, driver, and node are not the volume. The attachment has to
        // carry this PV UID and this claim UID. A same-name replacement keeps
        // the previous object until its holder unpublishes; that metadata is
        // not served. An attachment without those annotations was written by
        // an older leader and is not served either: there is no proof it
        // belongs to this volume.
        let Some(attachment) = attachment.filter(|a| {
            s(a, "/spec/source/persistentVolumeName") == util::name(&pv)
                && csi::publish_authorized(
                    a,
                    &util::uid(&pv),
                    namespace,
                    &util::name(&claim),
                    &util::uid(&claim),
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
    Some(result)
}

fn secret(api: &ApiState, reference: &Value) -> Option<Map<String, Value>> {
    let namespace = s(reference, "/namespace");
    let name = s(reference, "/name");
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
            "spec": {"nodeName": "work", "containers": [{"name": "app", "image": "busybox"}],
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
        for field in ["claimUid", "volumeUid", "driver", "volumeHandle"] {
            let mut stale = selected.clone();
            stale[field] = json!("old-generation");
            assert!(context(&stale)["error"].as_str().unwrap().contains("identity has changed"));
        }
        Ok(())
    }
}
