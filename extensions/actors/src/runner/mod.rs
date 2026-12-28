//! Trusted HTTP execution. The coordinator stores assignments in its own
//! transaction. Only the execution profile constructs a Kubernetes client.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

mod client;
pub mod gateway;
mod management;
mod reconcile;
pub(crate) use client::Runner;
pub use management::verify_management;
mod queue;
mod template;
pub mod verifier;
pub mod worker;

pub use queue::Queue;

const MAX_LEASE: i64 = 10;
const MAX_DURATION: i64 = 3600;
const AUDIENCE: &str = "litek8s.dev/agentgateway";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Placement {
    pub cluster_uid: String,
    pub namespace: String,
    pub namespace_uid: String,
    pub image: String,
    pub route: String,
    pub node: String,
    pub bridge: std::net::SocketAddrV4,
}

fn label(text: &str) -> bool {
    let chars = text.as_bytes();
    (1..=63).contains(&chars.len())
        && !text.starts_with('-')
        && !text.ends_with('-')
        && chars
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

impl Placement {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            identifier(&self.cluster_uid)
                && identifier(&self.namespace_uid)
                && label(&self.namespace)
                && !self.namespace.starts_with("kube-")
                && !matches!(
                    self.namespace.as_str(),
                    "default" | "actors-system" | "actors-inventory"
                )
                && identifier(&self.route)
                && self.node.split('.').all(label),
            "invalid placement identity"
        );
        let (repo, digest) = self
            .image
            .split_once("@sha256:")
            .context("image must be pinned")?;
        let (registry, path) = repo.split_once('/').context("explicit registry required")?;
        let (host, port) = registry
            .split_once(':')
            .map_or((registry, None), |(h, p)| (h, Some(p)));
        ensure!(
            repo.len() <= 255
                && (host.contains('.') || host == "localhost" || port.is_some())
                && host.split('.').all(label)
                && port.is_none_or(|p| p.parse::<u16>().is_ok_and(|n| n != 0)
                    && p.bytes().all(|n| n.is_ascii_digit()))
                && path.split('/').all(|p| !p.is_empty()
                    && p != "."
                    && p != ".."
                    && p.bytes().all(|b| b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || b"._-".contains(&b)))
                && digest.len() == 64
                && digest
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "invalid digest or repository"
        );
        let port = self.bridge.port();
        ensure!(
            self.bridge.ip().is_private()
                && port >= 1024
                && port != 1053
                && !(30000..=32767).contains(&port),
            "invalid bridge endpoint"
        );
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    run: String,
    attempt: String,
    generation: i64,
    deadline: i64,
    placement: Placement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Assigned,
    Registered,
    Starting,
    Ready,
    Stopping,
    Cleaned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Succeeded,
    Failed,
    Expired,
    Cancelled,
    Fenced,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Assignment {
    pub tenant: String,
    pub run: String,
    pub attempt: String,
    pub generation: i64,
    pub deadline: i64,
    pub placement: Placement,
    pub template_digest: String,
    pub revision: i64,
    pub phase: Phase,
    pub job_uid: Option<String>,
    pub account_uid: Option<String>,
    pub pod_uid: Option<String>,
    pub pod_name: Option<String>,
    #[serde(default)]
    pub grant_revision: Option<u64>,
    // Set only by a journal transition that preempted Starting. Existing
    // records without this proof must still establish runtime destruction.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    activation_withheld: bool,
    pub observed_at: i64,
    pub valid_until: i64,
    pub outcome: Option<Outcome>,
}

impl Assignment {
    fn validate(&self) -> Result<()> {
        self.placement.validate()?;
        ensure!(
            identifier(&self.tenant)
                && identifier(&self.run)
                && label(&self.attempt)
                && self.attempt.len() <= 50
                && self.generation > 0
                && self.deadline > 0
                && self.revision > 0,
            "invalid assignment"
        );
        ensure!(
            !self.activation_withheld
                || (matches!(self.phase, Phase::Stopping | Phase::Cleaned)
                    && self.pod_uid.is_none()
                    && self.pod_name.is_none()
                    && self.grant_revision.is_none()
                    && self.outcome.is_some()),
            "invalid pre-activation cancellation"
        );
        ensure!(
            self.digest()? == self.template_digest,
            "unrecognized template"
        );
        Ok(())
    }

    fn name(&self) -> String {
        format!("agent-{}", self.attempt)
    }

    fn digest(&self) -> Result<String> {
        // Stable across suspension, activation and each observation.
        digest(&serde_json::json!({
            "version":"v1alpha1","tenant":self.tenant,"generation":self.generation,
            "deadline":self.deadline,"placement":self.placement,
            "job":self.job(),"account":self.account("JOB-UID")
        }))
    }

    // Job completion, Pod termination and host guard loss are observed
    // independently. Revoke dispatch immediately, but give the verifier a
    // bounded window to establish an already completed exit before removal.
    fn awaiting_exit(&self, now: i64) -> bool {
        self.phase == Phase::Stopping
            && self.outcome == Some(Outcome::Fenced)
            && self.valid_until == 0
            && self.pod_uid.is_some()
            && self.grant_revision.is_some()
            && now < self.observed_at.saturating_add(MAX_LEASE)
    }

    fn is_ready(&self, now: i64) -> bool {
        self.phase == Phase::Ready
            && self.grant_revision.is_some_and(|v| v > 0)
            && self.outcome.is_none()
            && self.observed_at <= now
            && now < self.valid_until
            && now < self.deadline
            && self.valid_until <= self.observed_at.saturating_add(MAX_LEASE)
            && [
                &self.job_uid,
                &self.account_uid,
                &self.pod_uid,
                &self.pod_name,
            ]
            .iter()
            .all(|id| id.as_deref().is_some_and(identifier))
    }
}

fn digest(v: &Value) -> Result<String> {
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_jcs::to_vec(v)?)
    ))
}

#[cfg(test)]
mod tests;
