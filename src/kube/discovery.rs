//! Discovery documents: `/api`, `/apis`, per-group-version resource lists,
//! aggregated discovery (one request instead of one per group version). The
//! OpenAPI documents are in `openapi.rs`.

use std::collections::HashMap;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use super::aggregator::{self, CUSTOM_METRICS, EXTERNAL_METRICS};
use super::controllers::util::s;
use super::registry::{Registry, ResourceType};
use super::server::ApiState;

pub const KUBE_MAJOR: &str = "1";
pub const KUBE_MINOR: &str = "37";
pub const KUBE_GIT_VERSION: &str = "v1.37.3+litek8s";

pub fn version() -> Value {
    json!({
        "major": KUBE_MAJOR,
        "minor": KUBE_MINOR,
        "gitVersion": KUBE_GIT_VERSION,
        "gitCommit": env!("CARGO_PKG_VERSION"),
        "gitTreeState": "clean",
        "buildDate": "1970-01-01T00:00:00Z",
        "goVersion": "rust",
        "compiler": "rustc",
        "platform": format!("{}/{}", std::env::consts::OS, go_arch()),
    })
}

fn go_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    }
}

pub fn api_versions(server_address: &str) -> Value {
    json!({
        "kind": "APIVersions",
        "versions": ["v1"],
        "serverAddressByClientCIDRs": [{"clientCIDR": "0.0.0.0/0", "serverAddress": server_address}],
    })
}

fn group_entry(group: &str, versions: &[String]) -> Value {
    let versions: Vec<Value> = versions
        .iter()
        .map(|v| json!({"groupVersion": format!("{group}/{v}"), "version": v}))
        .collect();
    json!({
        "name": group,
        "versions": versions,
        "preferredVersion": versions[0],
    })
}

fn groups(state: &ApiState) -> Vec<(String, Vec<String>)> {
    let mut groups = state.registry.groups();
    for group in [CUSTOM_METRICS, EXTERNAL_METRICS] {
        let registered = aggregator::metric_versions(state, group);
        if registered.is_empty() {
            continue;
        }
        if let Some((_, versions)) = groups.iter_mut().find(|(name, _)| name == group) {
            *versions = registered;
        } else {
            groups.push((group.into(), registered));
        }
    }
    groups
}

pub fn group_list(state: &ApiState) -> Value {
    let groups: Vec<Value> = groups(state)
        .into_iter()
        .filter(|(g, _)| !g.is_empty())
        .map(|(g, vs)| group_entry(&g, &vs))
        .collect();
    json!({"kind": "APIGroupList", "apiVersion": "v1", "groups": groups})
}

pub fn group(state: &ApiState, name: &str) -> Option<Value> {
    let (g, vs) = groups(state).into_iter().find(|(g, _)| g == name)?;
    let mut entry = group_entry(&g, &vs);
    entry["kind"] = json!("APIGroup");
    entry["apiVersion"] = json!("v1");
    Some(entry)
}

fn subresources(rt: &ResourceType) -> Vec<&'static str> {
    let mut subs = Vec::new();
    if rt.has_status {
        subs.push("status");
    }
    if rt.has_scale {
        subs.push("scale");
    }
    match (rt.group.as_str(), rt.plural.as_str()) {
        ("", "pods") => subs.extend([
            "attach",
            "binding",
            "ephemeralcontainers",
            "eviction",
            "exec",
            "log",
            "portforward",
            "proxy",
            "resize",
        ]),
        ("", "nodes" | "services") => subs.push("proxy"),
        ("", "namespaces") => subs.push("finalize"),
        ("certificates.k8s.io", "certificatesigningrequests") => subs.push("approval"),
        _ => {}
    }
    subs
}

/// (group, version, kind) a subresource answers with.
fn sub_kind(rt: &ResourceType, sub: &str) -> (String, String, String) {
    let own = (rt.group.clone(), rt.version.clone(), rt.kind.clone());
    let other = |g: &str, v: &str, k: &str| (g.to_string(), v.to_string(), k.to_string());
    match sub {
        "scale" => other("autoscaling", "v1", "Scale"),
        "eviction" => other("policy", "v1", "Eviction"),
        "binding" => other("", "v1", "Binding"),
        "attach" => other("", "v1", "PodAttachOptions"),
        "exec" => other("", "v1", "PodExecOptions"),
        "portforward" => other("", "v1", "PodPortForwardOptions"),
        "proxy" if rt.plural == "pods" => other("", "v1", "PodProxyOptions"),
        "proxy" if rt.plural == "nodes" => other("", "v1", "NodeProxyOptions"),
        "proxy" => other("", "v1", "ServiceProxyOptions"),
        _ => own,
    }
}

fn sub_verbs(rt: &ResourceType, sub: &str) -> Vec<&'static str> {
    match sub {
        "eviction" | "binding" => vec!["create"],
        "attach" | "exec" | "portforward" => vec!["create", "get"],
        "proxy" if rt.plural == "nodes" => vec!["get"],
        "proxy" => vec!["create", "delete", "get", "patch", "update"],
        "log" => vec!["get"],
        "finalize" => vec!["update"],
        _ => vec!["get", "patch", "update"],
    }
}

pub fn resource_list(registry: &Registry, group: &str, version: &str) -> Value {
    let mut resources = Vec::new();
    for rt in registry.resources(group, version) {
        if let Some(entry) = rt.legacy_discovery {
            resources.push(entry);
            continue;
        }
        let mut resource = json!({
            "name": rt.plural,
            "singularName": rt.singular,
            "namespaced": rt.namespaced,
            "kind": rt.kind,
            "verbs": rt.verbs(),
            "shortNames": rt.short_names,
            "categories": rt.categories,
        });
        if let Some(hash) = rt.storage_version_hash {
            resource["storageVersionHash"] = json!(STANDARD.encode(hash));
        }
        resources.push(resource);
        for sub in subresources(&rt) {
            let (sub_group, sub_version, kind) = sub_kind(&rt, sub);
            resources.push(json!({
                "name": format!("{}/{sub}", rt.plural),
                "singularName": "",
                "namespaced": rt.namespaced,
                "group": sub_group,
                "version": sub_version,
                "kind": kind,
                "verbs": sub_verbs(&rt, sub),
            }));
        }
    }
    let group_version = if group.is_empty() {
        version.to_string()
    } else {
        format!("{group}/{version}")
    };
    json!({
        "kind": "APIResourceList",
        "apiVersion": "v1",
        "groupVersion": group_version,
        "resources": resources,
    })
}

/// Convert the extension's legacy discovery to v2. A metric advertised as
/// pods/backlog has a synthetic parent when the adapter only serves the metric.
fn extension_resources(entries: &[&Value]) -> Vec<Value> {
    let mut resources = Vec::new();
    let mut parents = HashMap::new();
    let response_kind = |entry: &Value| {
        let component = |key: &str| entry[key].as_str().unwrap_or_default();
        json!({"group": component("group"), "version": component("version"), "kind": component("kind")})
    };

    let scope = |entry: &Value| {
        if entry["namespaced"] == true {
            "Namespaced"
        } else {
            "Cluster"
        }
    };
    for entry in entries
        .iter()
        .filter(|entry| !s(entry, "/name").contains('/'))
    {
        parents.insert(s(entry, "/name"), resources.len());
        let mut resource = json!({
            "resource": s(entry, "/name"),
            "scope": scope(entry),
            "responseKind": response_kind(entry),
            "singularResource": entry["singularName"].as_str().unwrap_or_default(),
        });
        for (legacy, field) in [
            ("verbs", "verbs"),
            ("shortNames", "shortNames"),
            ("categories", "categories"),
        ] {
            if let Some(values) = entry.get(legacy).filter(|values| values.is_array()) {
                resource[field] = values.clone();
            }
        }
        resources.push(resource);
    }
    for entry in entries {
        let Some((parent, subresource)) = s(entry, "/name").split_once('/') else {
            continue;
        };
        let index = *parents.entry(parent).or_insert_with(|| {
            resources.push(json!({"resource": parent, "scope": scope(entry), "responseKind": {}}));
            resources.len() - 1
        });
        let subs = &mut resources[index]["subresources"];
        if subs.is_null() {
            *subs = json!([]);
        }
        let mut sub = json!({"subresource": subresource, "responseKind": response_kind(entry)});
        if let Some(verbs) = entry.get("verbs").filter(|verbs| verbs.is_array()) {
            sub["verbs"] = verbs.clone();
        }
        subs.as_array_mut().expect("subresource list").push(sub);
    }
    resources
}

fn local_resource(rt: &ResourceType) -> Value {
    let subs: Vec<Value> = subresources(rt)
        .into_iter()
        .map(|sub| {
            let (sg, sv, sk) = sub_kind(rt, sub);
            let kind = json!({"group": sg, "version": sv, "kind": sk});
            json!({"subresource": sub, "responseKind": kind, "verbs": sub_verbs(rt, sub)})
        })
        .collect();
    let mut r = json!({
        "resource": rt.plural,
        "responseKind": {"group": rt.group, "version": rt.version, "kind": rt.kind},
        "scope": if rt.namespaced { "Namespaced" } else { "Cluster" },
        "singularResource": rt.singular,
        "verbs": rt.verbs(),
    });
    if !rt.short_names.is_empty() {
        r["shortNames"] = json!(rt.short_names);
    }
    if !rt.categories.is_empty() {
        r["categories"] = json!(rt.categories);
    }
    if !subs.is_empty() {
        r["subresources"] = json!(subs);
    }
    r
}

/// `apidiscovery.k8s.io/v2` APIGroupDiscoveryList for either the core group
/// (`/api`) or every named group (`/apis`).
pub fn aggregated(state: &ApiState, core: bool) -> Value {
    let groups = if core {
        state.registry.groups()
    } else {
        groups(state)
    };
    let items: Vec<Value> = groups
        .into_iter()
        .filter(|(g, _)| g.is_empty() == core)
        .map(|(g, versions)| {
            let versions: Vec<Value> = versions
                .iter()
                .map(|v| {
                    let (types, discovered) = state.registry.discovered_resources(&g, v);
                    let entries: Vec<_> = types
                        .iter()
                        .filter_map(|rt| rt.legacy_discovery.as_ref())
                        .collect();
                    let resources: Vec<Value> = if entries.is_empty() {
                        types.iter().map(local_resource).collect()
                    } else {
                        extension_resources(&entries)
                    };
                    let freshness = if aggregator::is_metric_group(&g) && !discovered {
                        "Stale"
                    } else {
                        "Current"
                    };
                    json!({"version": v, "resources": resources, "freshness": freshness})
                })
                .collect();
            json!({"metadata": {"name": g}, "versions": versions})
        })
        .collect();
    json!({
        "kind": "APIGroupDiscoveryList",
        "apiVersion": "apidiscovery.k8s.io/v2",
        "metadata": {},
        "items": items,
    })
}

pub(crate) fn gv_path(group: &str, version: &str) -> String {
    if group.is_empty() {
        format!("api/{version}")
    } else {
        format!("apis/{group}/{version}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kubelet_pod_proxy_discovery_is_read_only() {
        let registry = Registry::with_builtins();
        let list = resource_list(&registry, "", "v1");
        let proxy = list["resources"].as_array().unwrap().iter().find(|r| r["name"] == "nodes/proxy").unwrap();
        assert_eq!(proxy["kind"], "NodeProxyOptions");
        assert_eq!(proxy["verbs"], json!(["get"]));
        let node = local_resource(&registry.find("", "v1", "nodes").unwrap());
        let proxy = node["subresources"].as_array().unwrap().iter().find(|s| s["subresource"] == "proxy").unwrap();
        assert_eq!(proxy["responseKind"]["kind"], "NodeProxyOptions");
        assert_eq!(proxy["verbs"], json!(["get"]));
    }

    #[test]
    fn crd_discovery_hash_tracks_the_served_storage_version() -> anyhow::Result<()> {
        let registry = Registry::with_builtins();
        let group = "order.example.test";
        let mut crd = json!({"spec": {
            "group": group, "names": {"kind": "Pool", "plural": "pools"},
            "versions": [
                {"name": "v2beta1", "served": true, "storage": false, "subresources": {"status": {}}},
                {"name": "v1", "served": true, "storage": true, "subresources": {"status": {}}}
            ]
        }});
        // Kubernetes StorageVersionHash(group, storageVersion, "Pool").
        for (beta, expected) in [(false, "SSkbGylULRA="), (true, "t2fHVPBACtc=")] {
            crd["spec"]["versions"][0]["storage"] = json!(beta);
            crd["spec"]["versions"][1]["storage"] = json!(!beta);
            registry.register_crd(&crd)?;
            for version in ["v1", "v2beta1"] {
                let list = resource_list(&registry, group, version);
                let resources = &list["resources"];
                assert_eq!(resources[0]["storageVersionHash"], expected);
                assert_eq!(resources[1]["name"], "pools/status");
                assert!(resources[1].get("storageVersionHash").is_none());
            }
        }
        crd["spec"]["versions"][0]["served"] = json!(false);
        registry.register_crd(&crd)?;
        let list = resource_list(&registry, group, "v1");
        assert_eq!(list["resources"][0]["name"], "pools");
        assert!(list["resources"][0].get("storageVersionHash").is_none());
        Ok(())
    }
}
