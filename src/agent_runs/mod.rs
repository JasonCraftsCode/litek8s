//! Opt-in client workflow for a simulated or explicitly trusted Job. Nothing runs
//! in the API server or on a node when this command is unused.
mod journal;
mod live;
mod template;
mod workflow;

#[cfg(test)]
mod tests;

use anyhow::{Context, Result, bail, ensure};
use clap::{Subcommand, ValueEnum};
use hyper::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ui::client::Endpoint;
use workflow::Run;

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Kubeconfig context for identity, authorization and admission.
    #[arg(long)]
    context: Option<String>,
    #[arg(short, long)]
    namespace: String,
    #[command(subcommand)]
    operation: Operation,
}

#[derive(Debug, Clone, Copy, ValueEnum, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Profile {
    Mock,
    TrustedOci,
    HardenedPod,
    Gvisor,
    DedicatedVm,
    DedicatedNode,
}

impl Profile {
    fn qualify(self) -> Result<()> {
        let reason = match self {
            Self::Mock | Self::TrustedOci => return Ok(()),
            Self::HardenedPod => "shared OCI isolation is insufficient for untrusted runs",
            Self::Gvisor => "gVisor has no independent qualification",
            Self::DedicatedVm => "no qualified dedicated VM with TAP egress enforcement",
            Self::DedicatedNode => "no qualified dedicated node with verified exclusive placement",
        };
        let name = self.to_possible_value().unwrap();
        // Local verification is necessary but cannot attest a remote worker.
        let host = match crate::trust::verify_host() {
            Ok(revision) => format!("verified local policy {revision}"),
            Err(_) => "local host policy is unverified".into(),
        };
        bail!("refused {} (effective runtime: none): {reason}; {host}", name.get_name())
    }
}

#[derive(Debug, clap::Args, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Start {
    /// Explicitly select mock or an administrator-approved trusted-oci Job.
    #[arg(long, value_enum)]
    profile: Profile,
    #[arg(long, default_value_t = seconds())]
    #[serde(default = "seconds")]
    seconds: i64,
    /// Mock provider budget only.
    #[arg(long)]
    cost_micros: Option<u64>,
    /// Mock provider budget only.
    #[arg(long)]
    tokens: Option<u64>,
    /// Mock provider budget only.
    #[arg(long)]
    requests: Option<u64>,
    /// Mock provider budget only.
    #[arg(long)]
    outbound_bytes: Option<u64>,
}

fn seconds() -> i64 {
    900
}

#[derive(Debug, Subcommand)]
pub(crate) enum Operation {
    /// Start an approved trusted Job or queue a dry-run simulation.
    Start(Start),
    /// Inspect the current attempt, budget and approval request.
    Status { run_id: String },
    /// Show the dedicated ServiceAccount and Job.
    Template { run_id: String },
    /// Read redacted lifecycle events.
    Logs { run_id: String },
    /// Export the saved report as JSON on stdout.
    Export { run_id: String },
    /// Advance the simulation or reconcile a trusted Job and clean up after completion.
    Step { run_id: String, attempt_id: String },
    /// Fence this attempt and queue another under the same budget.
    Retry { run_id: String, attempt_id: String },
    /// Approve exactly the operation reviewed in status (human CLI only).
    Approve { run_id: String, approval_digest: String },
    /// Revoke all access, even if worker cleanup has to wait.
    Cancel { run_id: String },
}

impl Operation {
    fn id(&self) -> Option<&str> {
        use Operation::*;
        match self {
            Start(_) => None,
            Status { run_id }
            | Logs { run_id }
            | Template { run_id }
            | Export { run_id }
            | Step { run_id, .. }
            | Retry { run_id, .. }
            | Approve { run_id, .. }
            | Cancel { run_id } => Some(run_id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Owner {
    cluster_uid: String,
    namespace: String,
    namespace_uid: String,
    principal: String,
    uid: String,
}

async fn namespace_uid(ep: &Endpoint, name: &str) -> Result<String> {
    let ns = ep.json(Method::GET, &format!("/api/v1/namespaces/{name}"), None).await?;
    let meta = &ns["metadata"];
    ensure!(meta["name"] == name && meta["deletionTimestamp"].is_null(), "namespace unavailable");
    Ok(meta["uid"].as_str().filter(|s| !s.is_empty()).context("missing namespace UID")?.into())
}

async fn authorize(ep: &Endpoint, namespace: &str, op: &Operation) -> Result<Owner> {
    ensure!(crate::kube::cel::lib::is_dns1123_label(namespace).is_empty(), "invalid namespace");
    let identity = ep
        .json(
            Method::POST,
            "/apis/authentication.k8s.io/v1/selfsubjectreviews",
            Some(&json!({"apiVersion":"authentication.k8s.io/v1","kind":"SelfSubjectReview"})),
        )
        .await?;
    let user = &identity["status"]["userInfo"];
    let principal = user["username"].as_str().context("missing initiating principal")?;
    ensure!(!principal.is_empty() && principal != crate::kube::rbac::ANONYMOUS, "authenticated principal required");
    check_access(ep, namespace, permissions(op, principal, None)?).await?;
    Ok(Owner {
        cluster_uid: namespace_uid(ep, "kube-system").await?,
        namespace: namespace.into(),
        namespace_uid: namespace_uid(ep, namespace).await?,
        principal: principal.into(),
        uid: user["uid"].as_str().unwrap_or_default().into(),
    })
}

type Permission = (&'static str, &'static str, &'static str, &'static str);

fn permissions(op: &Operation, principal: &str, existing: Option<&Run>) -> Result<Vec<Permission>> {
    use Operation::*;
    let cleanup = [
        ("batch", "jobs", "get", ""),
        ("batch", "jobs", "patch", ""),
        ("batch", "jobs", "delete", ""),
        ("", "serviceaccounts", "get", ""),
        ("", "serviceaccounts", "delete", ""),
        ("", "pods", "list", ""),
    ];
    let human = !principal.starts_with("system:serviceaccount:");
    let mut checks = Vec::new();
    match op {
        Start(options) => {
            checks.extend([("batch", "jobs", "create", ""), ("", "serviceaccounts", "create", "")]);
            if matches!(options.profile, Profile::TrustedOci) {
                checks.extend(cleanup);
            } else {
                ensure!(human, "mock runs require a human principal for approval");
                checks.push(("batch", "jobs", "update", ""));
            }
        }
        Logs { .. } => checks.extend([("", "pods", "list", ""), ("", "pods", "get", "log")]),
        Status { .. } | Template { .. } | Export { .. } => checks.push(("batch", "jobs", "get", "")),
        Retry { .. } => checks.push(("batch", "jobs", "create", "")),
        Approve { .. } => {
            ensure!(human, "human approval required");
            checks.push(("batch", "jobs", "update", ""));
        }
        // Select these permissions under the journal lock, once the profile
        // and current phase are known. Cleanup never needs create privileges.
        Step { .. } | Cancel { .. } => {
            if let Some(run) = existing {
                if run.live.is_some() {
                    checks.extend(cleanup);
                } else if matches!(op, Cancel { .. }) || run.terminal() || run.phase == workflow::Phase::Cancelling {
                    checks.push(("batch", "jobs", "delete", ""));
                } else {
                    checks.push(("batch", "jobs", "create", ""));
                }
            } else {
                checks.push(("batch", "jobs", "get", ""));
            }
        }
    }
    Ok(checks)
}

async fn check_access(ep: &Endpoint, namespace: &str, checks: Vec<Permission>) -> Result<()> {
    for (group, resource, verb, subresource) in checks {
        let review = json!({"apiVersion":"authorization.k8s.io/v1","kind":"SelfSubjectAccessReview",
            "spec":{"resourceAttributes":{"namespace":namespace, "group":group, "resource":resource, "verb":verb, "subresource":subresource}}});
        let answer = ep.json(Method::POST, "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews", Some(&review)).await?;
        ensure!(
            answer["status"]["allowed"] == true && answer["status"]["denied"] != true,
            "not authorized to {verb} {resource} in {namespace}"
        );
    }
    Ok(())
}

pub(crate) async fn execute(ep: &Endpoint, namespace: &str, operation: Operation) -> Result<Value> {
    if let Operation::Start(options) = &operation {
        options.profile.qualify()?;
    }
    let owner = authorize(ep, namespace, &operation).await?;
    let root = crate::config::data_dir()?.join("agent-runs");
    let new = if let Operation::Start(options) = &operation {
        let mut run = Run::new(owner.clone(), options, chrono::Utc::now().timestamp())?;
        if matches!(options.profile, Profile::TrustedOci) {
            live::prepare(ep, &mut run).await?;
        } else {
            let template = run.template();
            for (prefix, resource, key) in [("/api/v1", "serviceaccounts", "service_account"), ("/apis/batch/v1", "jobs", "job")] {
                let path = format!("{prefix}/namespaces/{namespace}/{resource}?dryRun=All");
                ep.json(Method::POST, &path, Some(&template[key])).await.with_context(|| format!("dry-run admission of {key}"))?;
            }
            ensure!(namespace_uid(ep, namespace).await? == owner.namespace_uid, "namespace replaced during admission");
        }
        Some(run)
    } else {
        None
    };
    let ep = ep.clone();
    tokio::task::spawn_blocking(move || {
        let journal = journal::Journal::open(&root, &owner)?;
        let now = chrono::Utc::now().timestamp();
        let mut run = if let Some(id) = operation.id() {
            journal.load(&owner, id)?
        } else {
            let run = new.context("missing admission")?;
            journal.enqueue(&run, now)?;
            if run.live.is_none() {
                return Ok(run.status());
            }
            run
        };
        let handle = tokio::runtime::Handle::current();
        if matches!(operation, Operation::Step { .. } | Operation::Cancel { .. }) {
            if run.live.is_none() {
                run.expire(now);
            }
            let checks = permissions(&operation, &owner.principal, Some(&run))?;
            handle.block_on(check_access(&ep, &owner.namespace, checks))?;
        }
        if run.live.is_some() {
            handle.block_on(live::execute(&ep, &journal, run, &operation))
        } else {
            journal.apply(&owner, operation, None, chrono::Utc::now().timestamp())
        }
    })
    .await?
}

pub async fn run(args: Args) -> Result<()> {
    let ep = crate::obs::cli::endpoint(args.context.as_deref())?;
    let result = execute(&ep, &args.namespace, args.operation).await?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
