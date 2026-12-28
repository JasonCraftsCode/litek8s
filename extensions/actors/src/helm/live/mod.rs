//! Optional single-writer host adapter. All commands run in the private
//! operator security domain. The actor entry point accepts only decisions
//! from a pinned, independent authority and returns redacted JSON.
use super::*;
use crate::pods::kubernetes::{Api, Endpoint, resource};
use crate::runner::gateway;
use reqwest::Method;
use serde_json::{Value, json};
use std::{cell::RefCell, fs::File, io::Read, path::PathBuf};

mod fence;
mod operator;
pub use fence::render;
pub use operator::Renderer;
use operator::{Plan, slot};

const SLOTS: u64 = 8;
const MAX: usize = 2_097_152;
const ADMIN: &str = "local-cluster-administrator";
const EXECUTOR: &str = "local-helm-executor";
const AUDIENCE: &str = "litek8s.dev/actors/helm-adapter";

fn now() -> u64 {
    time::OffsetDateTime::now_utc().unix_timestamp() as u64
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    namespace: String,
    runner_namespace: String,
    runner_namespace_uid: String,
    target: Installation,
}
impl Scope {
    fn validate(&self) -> Result<()> {
        render(
            &self.namespace,
            &self.target.release,
            &self.runner_namespace,
        )?;
        ensure!(
            id(&self.runner_namespace_uid)
                && id(&self.target.cluster_uid)
                && id(&self.target.namespace_uid)
                && id(&self.target.installation_uid)
                && self.runner_namespace_uid != self.target.namespace_uid,
            "invalid identity pins"
        );
        Ok(())
    }
    fn setting(&self) -> String {
        format!("{}-setting", self.target.release)
    }
    fn site(&self) -> Site {
        Site {
            cluster_uid: self.target.cluster_uid.clone(),
            runner_namespace_uid: self.runner_namespace_uid.clone(),
            administrator: ADMIN.into(),
            executor: EXECUTOR.into(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    api: Endpoint,
    database: PathBuf,
    scope: Scope,
    renderer: Renderer,
    policy_keys: PathBuf,
    owner_keys: PathBuf,
    handoff: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Handoff {
    target: Installation,
    tenant: String,
    owner: String,
    revision: u64,
    fence: String,
    exp: u64,
}

#[derive(Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Request {
    Status,
    Preview {
        change: Change,
    },
    Dispatch {
        change: Change,
        approval_id: String,
        digest: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Authority {
    target: Installation,
    tenant: String,
    subject: String,
    grant_revision: u64,
    request: Request,
    exp: u64,
}
impl Authority {
    fn peer(&self) -> Peer {
        Peer::Actor {
            tenant: self.tenant.clone(),
            subject: self.subject.clone(),
        }
    }
}

struct Operator<A> {
    api: A,
    scope: Scope,
    renderer: Renderer,
    authority: Option<Authority>,
    handoff: Option<Handoff>,
    plan: RefCell<Option<Plan>>,
}

impl<A: Api> Adapter<Operator<A>> {
    fn execute(&mut self) -> Result<Value> {
        let auth = self.evidence.authority.as_ref().context("unavailable")?;
        let actor = auth.peer();
        let target = auth.target.clone();
        let tenant = auth.tenant.clone();
        let expires = auth.exp;
        let result = match &auth.request {
            Request::Status => serde_json::to_value(
                self.status(&actor, &target, now())?
                    .context("unavailable")?,
            )?,
            Request::Preview { change } => {
                ensure!(change.target == target, "unavailable");
                json!({"digest":self.preview(&actor,change,now())?})
            }
            Request::Dispatch { change, .. } => {
                ensure!(change.target == target, "unavailable");
                let issue = self.issue(&actor, change.clone(), now())?;
                let until = issue.valid_until;
                let receipt = issue.dispatch(now(), |change, fingerprint| {
                    // Reauthorize while holding the same exclusive host
                    // lock as grant changes. Never replay a dropped Issue.
                    ensure!(
                        self.preview(&actor, change, now())? == fingerprint,
                        "stale approval"
                    );
                    let outcome = self.evidence.apply(change, until)?;
                    Ok(Receipt {
                        operation: change.operation.clone(),
                        tenant,
                        digest: fingerprint.into(),
                        outcome,
                    })
                })?;
                let result = json!({"operation":receipt.operation,"outcome":receipt.outcome});
                self.reconcile(&Peer::Executor(EXECUTOR.into()), receipt, now())?;
                result
            }
        };
        ensure!(now() < expires, "decision expired");
        Ok(result)
    }
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    File::open(path)?.take(65_537).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 65_536, "oversized request");
    Ok(bytes)
}

fn decision(path: &Path, keys: &Value, issuer: &str) -> Result<Value> {
    let token = read(path)?;
    let claims = gateway::signed(
        std::str::from_utf8(&token)?.trim(),
        keys,
        issuer,
        AUDIENCE,
        i64::try_from(now())?,
        120,
    )?;
    let mut body = claims["decision"].clone();
    ensure!(
        claims["allow"] == true && body.is_object(),
        "invalid decision"
    );
    body["exp"] = claims["exp"].clone();
    Ok(body)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum Admin {
    Fence {},
    Audit {},
    Set { grant: Grant, reason: String },
}

/// A dedicated local command, never an actor endpoint. The root-owned
/// config and journal must be inaccessible to every workload.
pub fn admin(config: &Path, request: &Path) -> Result<Value> {
    let command = serde_json::from_value::<Admin>(crate::api::parse_object(&read(request)?)?)?;
    with_operator(config, None, |adapter| {
        let peer = Peer::ClusterAdmin(ADMIN.into());
        match command {
            Admin::Fence {} => Ok(json!({"fence":adapter.evidence.fence()?})),
            Admin::Audit {} => Ok(serde_json::to_value(adapter.audit(&peer)?)?),
            Admin::Set { grant, reason } => {
                ensure!(
                    grant.target == adapter.evidence.scope.target,
                    "wrong installation"
                );
                adapter.set(&peer, &grant, &reason, now())?;
                Ok(json!({"revision":grant.revision}))
            }
        }
    })
}

pub fn actor(config: &Path, token: &Path) -> Result<Value> {
    with_operator(config, Some(token), |adapter| adapter.execute())
}

fn with_operator(
    config: &Path,
    token: Option<&Path>,
    f: impl FnOnce(&mut Adapter<Operator<crate::pods::kubernetes::Remote>>) -> Result<Value>,
) -> Result<Value> {
    let cfg: Config = serde_json::from_value(crate::api::parse_object(&read(config)?)?)?;
    cfg.scope.validate()?;
    ensure!(cfg.database.is_absolute(), "absolute journal path required");
    let lock = File::options()
        .create(true)
        .append(true)
        .open(cfg.database.with_added_extension("lock"))?;
    lock.try_lock().context("operator busy")?;
    let authority = token
        .map(|p| -> Result<Authority> {
            let keys = gateway::load_keys(&cfg.policy_keys)?;
            Ok(serde_json::from_value(decision(
                p,
                &keys,
                "litek8s.dev/helm-policy",
            )?)?)
        })
        .transpose()?;
    // Invalid or expired owner decisions must never block withdrawal.
    let handoff = cfg
        .handoff
        .as_deref()
        .map(|p| -> Result<Handoff> {
            let keys = gateway::load_keys(&cfg.owner_keys)?;
            let policy = gateway::load_keys(&cfg.policy_keys)?;
            let independent = keys["keys"]
                .as_array()
                .context("missing owner keys")?
                .iter()
                .all(|owner| {
                    policy["keys"].as_array().is_some_and(|list| {
                        list.iter()
                            .all(|actor| actor["x"] != owner["x"] || actor["y"] != owner["y"])
                    })
                });
            ensure!(independent, "independent owner required");
            let mut body = decision(p, &keys, "litek8s.dev/helm-owner")?;
            for claim in ["previousWriterStopped", "privateSetting", "admissionTested"] {
                ensure!(
                    body.as_object_mut()
                        .context("missing decision")?
                        .remove(claim)
                        == Some(json!(true)),
                    "handoff unverified"
                );
            }
            Ok(serde_json::from_value(body)?)
        })
        .and_then(Result::ok);
    let site = cfg.scope.site();
    let operator = Operator {
        api: cfg.api.open()?,
        scope: cfg.scope,
        renderer: cfg.renderer,
        authority,
        handoff,
        plan: RefCell::new(None),
    };
    let mut adapter = Adapter::open(&cfg.database, site, operator)?;
    f(&mut adapter)
}
