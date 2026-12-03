//! The two stored Event representations share a resourceVersion at the API.

use std::sync::Arc;

use serde_json::Value;

use super::defaults::{event_to_core, event_to_v1};
use super::store::{ObjectKey, resource_version};

pub(crate) const GROUPS: [&str; 2] = ["", "events.k8s.io"];

pub(crate) const WATCH_RESOURCE: &str = "litek8s-internal/logical-events";

// Storage provenance for a converted copy. API writes strip it before
// committing. The reference is usable only while the source revision and
// identity still match, including when restoring older archives.
const MIRRORED_FROM: &str = "litek8sEventMirroredFrom";
// An offline rewrite can assign both copies the same physical revision.
// The marker is valid only on one copy of a same-UID revision tie.
const REWRITE_SOURCE: &str = "litek8sEventRewriteSource";

pub(crate) fn other_group(group: &str, resource: &str) -> Option<&'static str> {
    match (group, resource) {
        ("", "events") => Some(GROUPS[1]),
        ("events.k8s.io", "events") => Some(GROUPS[0]),
        _ => None,
    }
}

pub(crate) fn peer(key: &ObjectKey) -> Option<ObjectKey> {
    other_group(&key.group, &key.resource)
        .map(|group| ObjectKey::new(group, "events", &key.namespace, &key.name))
}

pub(crate) fn same_identity(a: &Value, b: &Value) -> bool {
    let uid = a.pointer("/metadata/uid").and_then(Value::as_str);
    uid.is_some_and(|uid| {
        !uid.is_empty() && b.pointer("/metadata/uid").and_then(Value::as_str) == Some(uid)
    })
}

pub(crate) fn strip_provenance(object: &mut Value) {
    if let Some(fields) = object.as_object_mut() {
        fields.remove(MIRRORED_FROM);
        fields.remove(REWRITE_SOURCE);
    }
}

pub(crate) fn convert(group: &str, mut object: Value) -> Value {
    strip_provenance(&mut object);
    match (
        group.is_empty(),
        object.get("apiVersion").and_then(Value::as_str),
    ) {
        (true, Some("v1")) | (false, Some("events.k8s.io/v1")) => object,
        (true, _) => event_to_core(&object),
        (false, _) => event_to_v1(&object),
    }
}

pub(crate) fn mark_mirror(object: &mut Value, source_rv: u64) {
    object[MIRRORED_FROM] = source_rv.into();
}

pub(super) fn mark_rewrite_source(object: &mut Value) {
    object[REWRITE_SOURCE] = true.into();
}

pub(super) fn is_rewrite_source(object: &Value, peer: &Value) -> bool {
    let marked = |value: &Value| value.get(REWRITE_SOURCE).and_then(Value::as_bool) == Some(true);
    marked(object)
        && !marked(peer)
        && same_identity(object, peer)
        && resource_version(object).is_some()
        && resource_version(object) == resource_version(peer)
}

pub(crate) fn is_mirror(mirror: &Value, source: &Value) -> bool {
    let source_rv = resource_version(source);
    if !same_identity(mirror, source)
        || source_rv.is_none()
        || mirror.get(MIRRORED_FROM).and_then(Value::as_u64) != source_rv
        || resource_version(mirror) <= source_rv
    {
        return false;
    }
    // A physical update that inherited a provenance field cannot use it to
    // disguise a content change. This also checks records loaded from disk.
    let group = if mirror["apiVersion"] == "v1" {
        GROUPS[0]
    } else {
        GROUPS[1]
    };
    let mut expected = convert(group, source.clone());
    let mut actual = mirror.clone();
    strip_provenance(&mut actual);
    expected["metadata"]["resourceVersion"] = actual["metadata"]["resourceVersion"].clone();
    if actual == expected {
        return true;
    }
    // Earlier conversion to core replaced a host-only source when it
    // defaulted the component. Keep its source authoritative after upgrade.
    if group.is_empty()
        && source.pointer("/deprecatedSource/component").is_none()
        && let Some(component) = source.get("reportingController").filter(|v| !v.is_null())
    {
        expected["source"] = serde_json::json!({"component": component});
        return actual == expected;
    }
    false
}

/// Pick the source of a same-UID pair from its provenance and revisions.
/// Unmarked revision ties keep core as the source.
/// Distinct UIDs occupying the same name stay in their respective groups.
pub(crate) fn logical(group: &str, own: Option<&Value>, peer: Option<&Value>) -> Option<Value> {
    let (source, other) = if use_peer(group, own, peer) {
        (peer?, own)
    } else {
        (own?, peer)
    };
    let mut object = convert(group, source.clone());
    if let Some(other) = other.filter(|other| same_identity(source, other))
        && !super::controllers::util::is_deleting(source)
        && super::controllers::util::is_deleting(other)
    {
        for field in ["deletionTimestamp", "deletionGracePeriodSeconds"] {
            if let Some(value) = other["metadata"].get(field) {
                object["metadata"][field] = value.clone();
            }
        }
        carry_deletion_propagation(other, resource_version(source), &mut object);
    }
    Some(object)
}

/// Preserve GC propagation from the deleting row when an unmarked peer has
/// a strictly newer version. Equal revisions keep the core Event's policy.
pub(super) fn carry_deletion_propagation(marked: &Value, unmarked_revision: Option<u64>, target: &mut Value) {
    if resource_version(marked) >= unmarked_revision {
        return;
    }
    let is_propagation = |value: &Value| {
        matches!(value.as_str(), Some("orphan" | "foregroundDeletion"))
    };
    let Some(original) = marked.pointer("/metadata/finalizers").and_then(Value::as_array) else {
        return;
    };
    let mut propagation = original.iter().filter(|value| is_propagation(value)).peekable();
    if propagation.peek().is_none() {
        return;
    }
    let mut finalizers = target["metadata"]["finalizers"].as_array().cloned().unwrap_or_default();
    finalizers.retain(|value| !is_propagation(value));
    finalizers.extend(propagation.cloned());
    target["metadata"]["finalizers"] = Value::Array(finalizers);
}

pub(super) type RawPair = [Option<Arc<[u8]>>; 2];

pub(super) fn logical_raw(group: &str, pair: RawPair) -> Option<Value> {
    let [own, peer] = pair.map(|raw| raw.and_then(|raw| serde_json::from_slice(&raw).ok()));
    logical(group, own.as_ref(), peer.as_ref())
}

pub(crate) fn pending_delete(event: &Value) -> bool {
    super::controllers::util::is_deleting(event)
        && event
            .pointer("/metadata/finalizers")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
}

pub(crate) fn use_peer(group: &str, own: Option<&Value>, peer: Option<&Value>) -> bool {
    match (own, peer) {
        (Some(a), Some(b)) if same_identity(a, b) => {
            if resource_version(a) == resource_version(b) {
                is_rewrite_source(b, a) || (!is_rewrite_source(a, b) && !group.is_empty())
            } else {
                is_mirror(a, b) || (!is_mirror(b, a) && resource_version(b) > resource_version(a))
            }
        }
        (None, Some(_)) => true,
        _ => false,
    }
}

pub(crate) fn list(group: &str, own: Vec<Value>, peer: Vec<Value>) -> Vec<Value> {
    use std::collections::BTreeMap;

    let mut keys: BTreeMap<(String, String), (Option<Value>, Option<Value>)> = BTreeMap::new();
    let key = |event: &Value| {
        let field = |name| {
            event["metadata"][name]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        (field("namespace"), field("name"))
    };
    for event in own {
        let entry = keys.entry(key(&event)).or_default();
        entry.0 = Some(event);
    }
    for event in peer {
        let entry = keys.entry(key(&event)).or_default();
        entry.1 = Some(event);
    }
    keys.into_values()
        .filter_map(|(own, peer)| logical(group, own.as_ref(), peer.as_ref()))
        .collect()
}

/// Logical watch entries share the ordinary history and cursor, but have a
/// distinct key so controllers continue to consume physical storage events.
pub(crate) fn watch_key(group: &str, namespace: &str, name: &str) -> ObjectKey {
    ObjectKey::new(group, WATCH_RESOURCE, namespace, name)
}
