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
    if s(&claim, "/status/phase") != "Bound" {
        return Some(json!({"error": "CSI claim is not bound"}));
    }
    let pv = api.get_object("", "persistentvolumes", "", s(&claim, "/spec/volumeName"))?;
    if s(&pv, "/spec/claimRef/uid") != util::uid(&claim) {
        return None;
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
    });
    if csi::attach_required(api, name) {
        let attachment = api.get_object(
            csi::GROUP,
            "volumeattachments",
            "",
            &csi::attachment_name(&util::name(&pv), name, node),
        );
        let Some(attachment) = attachment.filter(|a| {
            a.pointer("/status/attached").and_then(Value::as_bool) == Some(true)
                && !util::is_deleting(a)
                && s(a, "/spec/nodeName") == node
                && s(a, "/spec/attacher") == name
                && s(a, "/spec/source/persistentVolumeName") == util::name(&pv)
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
