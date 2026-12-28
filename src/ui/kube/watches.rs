use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::Result;
use hyper::Method;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;

use super::table;
use crate::ui::app::Msg;
use crate::ui::model;
use crate::ui::client::{Endpoint, Lines, enc};

/// Keep the pods Home counts (and names cgroups and images by) current:
/// a list, then a watch from its resourceVersion; re-list when the watch
/// ends. Only what `model::pod` reads is kept of each pod.
pub fn spawn_watches(ep: Endpoint, tx: UnboundedSender<Msg>) -> Vec<tokio::task::JoinHandle<()>> {
    vec![tokio::spawn(watch_pods(ep.clone(), tx.clone())), tokio::spawn(watch_nodes(ep, tx))]
}

/// Keep only Node capacity and name. Fall back to listing for list-only RBAC.
async fn watch_nodes(ep: Endpoint, tx: UnboundedSender<Msg>) {
    let mut retry = Duration::ZERO;
    loop {
        tokio::select! {
            _ = tx.closed() => return,
            _ = tokio::time::sleep(retry) => {}
        }
        retry = Duration::from_secs(1);
        let Ok(list) = ep.json_accept::<Value>("/api/v1/nodes", "application/json").await else {
            continue;
        };
        let mut nodes: BTreeMap<_, _> = model::nodes_alloc(&list)
            .into_iter()
            .map(|n| (n.name.clone(), n))
            .collect();
        let publish =
            |nodes: &BTreeMap<String, model::NodeAlloc>| tx.send(Msg::Nodes(nodes.values().cloned().collect())).is_ok();
        if !publish(&nodes) {
            return;
        }
        let Some(rv) = list.pointer("/metadata/resourceVersion").and_then(Value::as_str) else {
            retry = Duration::from_secs(30);
            continue;
        };
        let path = format!("/api/v1/nodes?watch=1&resourceVersion={}", enc(rv));
        drop(list);
        let Ok(resp) = ep.send(Method::GET, &path, None, Vec::new()).await else {
            continue;
        };
        if resp.status() == hyper::StatusCode::FORBIDDEN {
            retry = Duration::from_secs(30);
        }
        if !resp.status().is_success() {
            continue;
        }
        let mut lines = Lines::new(resp.into_body());
        loop {
            let line = tokio::select! {
                _ = tx.closed() => return,
                line = lines.next() => line,
            };
            let Some(line) = line else { break };
            let Ok(ev) = serde_json::from_slice::<Value>(&line) else {
                break;
            };
            let obj = &ev["object"];
            let Some(name) = obj.pointer("/metadata/name").and_then(Value::as_str) else {
                break;
            };
            let changed = match ev["type"].as_str() {
                Some("DELETED") => nodes.remove(name).is_some(),
                Some("ADDED" | "MODIFIED") => {
                    let Some(node) = model::nodes_alloc(&serde_json::json!({"items":[obj]})).pop() else {
                        break;
                    };
                    nodes.insert(name.to_owned(), node.clone()).as_ref() != Some(&node)
                }
                _ => break,
            };
            if changed && !publish(&nodes) {
                return;
            }
        }
    }
}

fn key_of(o: &Value) -> String {
    format!("{}/{}", o.pointer("/metadata/namespace").and_then(Value::as_str).unwrap_or(""), o.pointer("/metadata/name").and_then(Value::as_str).unwrap_or(""))
}

/// A pod with only the fields [`model::pod`] reads: lists are read
/// straight into these, so a cluster's pods never sit in memory whole.
#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct PodLite {
    metadata: PodMeta,
    spec: PodSpec,
    status: PodStatus,
}

#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
struct PodMeta {
    name: String,
    namespace: String,
    uid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    creation_timestamp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deletion_timestamp: Option<String>,
    #[serde(serialize_with = "first_owner")]
    owner_references: Vec<Named>,
}

fn first_owner<S: serde::Serializer>(v: &[Named], s: S) -> std::result::Result<S::Ok, S::Error> {
    serde::Serialize::serialize(&v[..v.len().min(1)], s)
}

#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct Named {
    name: String,
}

#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
struct PodSpec {
    containers: Vec<ContainerLite>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    init_containers: Vec<ContainerLite>,
    #[serde(skip_serializing_if = "Option::is_none")]
    node_name: Option<String>,
}

#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct ContainerLite {
    name: String,
    image: String,
    ports: Vec<PortLite>,
    /// Requests and limits only (what Home's reserved figures add up).
    resources: ResourcesLite,
}

#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct ResourcesLite {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    requests: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    limits: BTreeMap<String, String>,
}

#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
struct PortLite {
    container_port: u64,
}

#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
struct PodStatus {
    #[serde(skip_serializing_if = "Option::is_none")]
    phase: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    container_statuses: Vec<StatusLite>,
}

#[derive(Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default, rename_all = "camelCase")]
struct StatusLite {
    ready: bool,
    restart_count: i64,
    #[serde(rename = "imageID")]
    image_id: String,
    state: Value,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct PodList {
    metadata: table::ListMeta,
    items: Vec<PodLite>,
}

/// A pod with only the fields [`model::pod`] reads.
pub fn slim_pod(p: &Value) -> Value {
    PodLite::deserialize(p).ok().and_then(|l| serde_json::to_value(l).ok()).unwrap_or(Value::Null)
}

async fn watch_pods(ep: Endpoint, tx: UnboundedSender<Msg>) {
    const PATH: &str = "/api/v1/pods";
    let msg = |items: &BTreeMap<String, model::Pod>| Msg::Pods({
        let mut v: Vec<model::Pod> = items.values().cloned().collect();
        v.sort_by(|a, b| a.namespace.cmp(&b.namespace).then_with(|| a.name.cmp(&b.name)));
        v
    });
    let mut backoff = Duration::from_secs(1);
    loop {
        // Pages read straight into slim pods.
        let mut items: BTreeMap<String, model::Pod> = BTreeMap::new();
        let mut cont = String::new();
        let listed: Result<String> = async {
            loop {
                let q = if cont.is_empty() { format!("{PATH}?limit=2000") } else { format!("{PATH}?limit=2000&continue={}", enc(&cont)) };
                let page: PodList = ep.json_accept(&q, "application/json").await?;
                for p in page.items {
                    let v = serde_json::to_value(&p)?;
                    items.insert(format!("{}/{}", p.metadata.namespace, p.metadata.name), model::pod(&v));
                }
                if page.metadata.cont.is_empty() {
                    return Ok(page.metadata.resource_version);
                }
                cont = page.metadata.cont;
            }
        }
        .await;
        let rv = match listed {
            Ok(rv) => rv,
            Err(e) => {
                if tx.send(Msg::KubeDown(format!("{}: {e:#}", ep.display))).is_err() {
                    return;
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(10));
                continue;
            }
        };
        backoff = Duration::from_secs(1);
        if tx.send(msg(&items)).is_err() {
            return;
        }
        let path = format!("{PATH}?watch=1&allowWatchBookmarks=true&resourceVersion={}", enc(&rv));
        let Ok(resp) = ep.send(Method::GET, &path, None, Vec::new()).await else {
            tokio::time::sleep(backoff).await;
            continue;
        };
        if !resp.status().is_success() {
            tokio::time::sleep(backoff).await;
            continue;
        }
        let mut lines = Lines::new(resp.into_body());
        let mut dirty = false;
        let mut since = std::time::Instant::now();
        loop {
            // Home counts pods: 500 ms of quiet, or every 2 s of a steady
            // stream, is soon enough (and a cluster of thousands of pods
            // is not converted again for every change).
            let wait = Duration::from_millis(500).min(Duration::from_secs(2).saturating_sub(since.elapsed()));
            let next = if dirty { tokio::time::timeout(wait, lines.next()).await } else { Ok(lines.next().await) };
            match next {
                Err(_) => {
                    dirty = false;
                    if tx.send(msg(&items)).is_err() {
                        return;
                    }
                }
                Ok(None) => break,
                Ok(Some(line)) => {
                    let Ok(ev) = serde_json::from_slice::<Value>(&line) else { continue };
                    let obj = &ev["object"];
                    if !dirty {
                        since = std::time::Instant::now();
                    }
                    match ev["type"].as_str() {
                        Some("ADDED") | Some("MODIFIED") => {
                            items.insert(key_of(obj), model::pod(&slim_pod(obj)));
                            dirty = true;
                        }
                        Some("DELETED") => {
                            items.remove(&key_of(obj));
                            dirty = true;
                        }
                        Some("ERROR") => break,
                        _ => {}
                    }
                }
            }
        }
        if dirty {
            let _ = tx.send(msg(&items));
        }
    }
}
