/// A file of the skill: its path under skills/litek8s/, what it covers.
pub struct Doc {
    pub path: &'static str,
    pub description: &'static str,
    pub text: &'static str,
}

pub const SKILL: &[Doc] = &[
    Doc { path: "SKILL.md", description: "The litek8s agent skill: when to use litek8s vs kubectl, the tools, workflows, guardrails", text: include_str!("../skills/litek8s/SKILL.md") },
    Doc { path: "references/dev-clusters.md", description: "litek8s dev: cluster lifecycle, names, nodes, contexts, images, settings", text: include_str!("../skills/litek8s/references/dev-clusters.md") },
    Doc { path: "references/observability.md", description: "Built-in metrics, log search and alerts, with ready PromQL recipes", text: include_str!("../skills/litek8s/references/observability.md") },
    Doc { path: "references/docker.md", description: "The Docker Engine API of a dev cluster: docker, compose, builds, what is missing", text: include_str!("../skills/litek8s/references/docker.md") },
    Doc { path: "references/ha-and-join.md", description: "HA control plane (3/5 servers over Raft), joining nodes, the load balancer", text: include_str!("../skills/litek8s/references/ha-and-join.md") },
    Doc { path: "references/auth-and-rbac.md", description: "Authentication and RBAC on servers: 401/403 after upgrading, RBAC-audit, fixes", text: include_str!("../skills/litek8s/references/auth-and-rbac.md") },
    Doc { path: "references/differences.md", description: "How litek8s differs from upstream Kubernetes (conformance gaps, missing pieces)", text: include_str!("../skills/litek8s/references/differences.md") },
    Doc { path: "references/troubleshooting.md", description: "Diagnosing pods, nodes, dev clusters and the API server", text: include_str!("../skills/litek8s/references/troubleshooting.md") },
];

/// A skill file by short name: `SKILL.md`, `observability`,
/// `references/observability.md`.
pub fn skill_file(name: &str) -> Option<&'static Doc> {
    let n = name.trim_end_matches(".md");
    SKILL.iter().find(|d| d.path == name || d.path.trim_end_matches(".md") == n || d.path.trim_end_matches(".md").rsplit('/').next() == Some(n))
}
