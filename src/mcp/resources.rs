//! What `litek8s mcp` serves as resources and `litek8s skill` prints: the
//! agent skill (skills/litek8s) and the docs, compiled into the binary so
//! they match the version that runs.

use serde_json::{Value, json};

pub use crate::skill::{Doc, SKILL, skill_file};

pub const DOCS: &[Doc] = &[
    Doc { path: "agents.md", description: "Using litek8s from LLM agents: the MCP server, the skill, -o json", text: include_str!("../../docs/agents.md") },
    Doc { path: "auth.md", description: "Authentication and RBAC: modes, identities, upgrading a cluster made with an earlier litek8s, your own users", text: include_str!("../../docs/auth.md") },
    Doc { path: "clusters.md", description: "Servers and nodes over SSH, cluster files (litek8s cluster apply)", text: include_str!("../../docs/clusters.md") },
    Doc { path: "limitations.md", description: "What litek8s does not do yet", text: include_str!("../../docs/limitations.md") },
    Doc { path: "dev.md", description: "litek8s dev: local clusters (design, commands, internals)", text: include_str!("../../docs/dev.md") },
    Doc { path: "docker.md", description: "The Docker Engine API on litek8s", text: include_str!("../../docs/docker.md") },
    Doc { path: "observability.md", description: "Built-in metrics, PromQL subset, log search, alerts", text: include_str!("../../docs/observability.md") },
    Doc { path: "ha.md", description: "HA control plane with Raft", text: include_str!("../../docs/ha.md") },
    Doc { path: "networking.md", description: "The pod overlay across nodes: NAT, relays, routes, overlay metrics", text: include_str!("../../docs/networking.md") },
    Doc { path: "gpus.md", description: "GPUs and other extended resources from CDI specs or Kubernetes device plugins", text: include_str!("../../docs/gpus.md") },
    Doc { path: "registries.md", description: "Private registries and mirrors for image pulls (registries.yaml)", text: include_str!("../../docs/registries.md") },
    Doc { path: "crds.md", description: "CRDs: schemas, CEL, server-side apply", text: include_str!("../../docs/crds.md") },
    Doc { path: "ui.md", description: "litek8s ui, the terminal UI", text: include_str!("../../docs/ui.md") },
    Doc { path: "litecd.md", description: "GitOps with litecd: Argo CD manifests in one small pod; install, move over from Argo CD, numbers", text: include_str!("../../docs/litecd.md") },
    Doc { path: "CONFORMANCE.md", description: "Kubernetes conformance score and what fails", text: include_str!("../../compat/CONFORMANCE.md") },
];

pub fn list() -> Vec<Value> {
    let skill = SKILL.iter().map(|d| json!({"uri": format!("litek8s://skill/{}", d.path), "name": format!("skill/{}", d.path), "description": d.description, "mimeType": "text/markdown", "size": d.text.len()}));
    let docs = DOCS.iter().map(|d| json!({"uri": format!("litek8s://docs/{}", d.path), "name": format!("docs/{}", d.path), "description": d.description, "mimeType": "text/markdown", "size": d.text.len()}));
    skill.chain(docs).collect()
}

/// A resource's text by URI (only the embedded ones: no file access).
pub fn read(uri: &str) -> Option<&'static str> {
    if let Some(p) = uri.strip_prefix("litek8s://skill/") {
        return SKILL.iter().find(|d| d.path == p).map(|d| d.text);
    }
    let p = uri.strip_prefix("litek8s://docs/")?;
    DOCS.iter().find(|d| d.path == p).map(|d| d.text)
}
