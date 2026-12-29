//! Both management transports enter here with a verified, canonical caller.
//! Operator settings select a deployment profile. A proposal cannot select a
//! runner, policy implementation, account or tenant.
mod audit;
mod children;
mod directory;
mod execution;
mod external;
mod governance;
mod issuer;
mod oversight;
mod oversight_grants;
pub(crate) mod resident;
pub(crate) use issuer::Proof;
mod policies;
mod review;
mod stock_review;
mod succession;
pub mod watch;
use crate::{
    api::{self, Caller},
    contract::{CASES, Proposal, digest, verify_cases},
    domain::{Authority, INVENTORY, STOCK, SUPPORT},
    environment, identity,
    policy::Engine,
    runner::{Placement, Queue},
    store::{Journal, Operation, Site},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

type Reply = (u16, Value);

enum Source<'a> {
    Peer(Option<&'a Proof>, Option<&'a identity::Directory>),
    Local(Option<crate::runner::gateway::Handoff<'a>>),
}
fn refuse(status: u16, reason: &str) -> Reply {
    (status, json!({"reason":reason}))
}
fn denied() -> Reply {
    refuse(403, "denied")
}
fn conflict() -> Reply {
    refuse(409, "conflict")
}
fn result(o: &Operation, detail: bool) -> Reply {
    let status = match o.status.as_str() {
        "pending" | "reserved" | "unknown" | "billing_pending" => 202,
        "unavailable" => 503,
        "suspended" | "refused" | "denied" => 403,
        "conflict" => 409,
        "budget_exceeded" | "limit_exceeded" => 429,
        _ => 200,
    };
    let mut body = if detail { o.preview() } else { o.status() };
    if status >= 400 {
        body["reason"] = json!(o.status)
    }
    (status, body)
}
fn parse<T: serde::de::DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).context("invalid_input")
}
fn id() -> Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("entropy unavailable"))?;
    Ok(hex::encode(bytes))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Settings {
    tenant: String,
    profile: String,
    tls_config: PathBuf,
    database: PathBuf,
    #[cfg(feature = "postgres")]
    postgres: Option<crate::store::postgres::Config>,
    directory_file: Option<PathBuf>,
    issuer: Option<issuer::Config>,
    external: Option<external::Config>,
    oversight: Option<oversight_grants::Config>,
    stock_review: Option<stock_review::Config>,
    #[serde(skip)]
    directory: Option<crate::domain::directory::SiteDirectory>,
    placement: Option<Placement>,
    execution: Option<resident::Config>,
    gateway_keys: Option<PathBuf>,
    verifier_keys: Option<PathBuf>,
    evidence: Option<PathBuf>,
    #[serde(default, deserialize_with = "succession::verification_key")]
    departure_key: Option<ed25519_dalek::VerifyingKey>,
    #[serde(default, deserialize_with = "succession::verification_key")]
    audit_key: Option<ed25519_dalek::VerifyingKey>,
    #[serde(default, deserialize_with = "succession::verification_key")]
    retirement_key: Option<ed25519_dalek::VerifyingKey>,
    review_quorum: Option<u8>,
    capture: Option<audit::Capture>,
    #[serde(default)]
    child_rights: std::collections::BTreeSet<String>,
    governance: Option<crate::domain::governance::Enrollment>,
    engine: Option<Engine>,
    policy_config: Option<policies::Config>,
    #[serde(skip)]
    active_policy: Option<policies::Runtime>,
    #[serde(skip)]
    transport: Value,
}
impl Settings {
    fn load(path: &Path) -> Result<Self> {
        let mut cfg: Self = serde_json::from_value(api::parse_object(
            &std::fs::read(path).context("coordinator configuration")?,
        )?)?;
        let base = path.parent().context("config path")?;
        #[cfg(feature = "postgres")]
        let remote = cfg.postgres.is_some();
        #[cfg(not(feature = "postgres"))]
        let remote = false;
        if let Some(key) = cfg.retirement_key {
            ensure!(
                !remote && cfg.audit_key != Some(key) && cfg.departure_key != Some(key),
                "retirement requires independent custody and a local journal"
            );
        }
        ensure!(
            (cfg.database == Path::new("@postgres")) == remote,
            "PostgreSQL requires both the @postgres selector and connection settings"
        );
        #[cfg(feature = "postgres")]
        if let Some(config) = &mut cfg.postgres {
            ensure!(cfg.capture.is_none(), "capture requires the local journal");
            config.resolve(base)?;
        }
        for file in [&mut cfg.database, &mut cfg.tls_config]
            .into_iter()
            .chain(cfg.gateway_keys.iter_mut())
            .chain(cfg.verifier_keys.iter_mut())
            .chain(cfg.evidence.iter_mut())
        {
            ensure!(!file.as_os_str().is_empty(), "missing path");
            *file = base.join(&*file);
        }
        cfg.load_directory(base)?;
        if let Some(n) = cfg.review_quorum {
            ensure!(
                (1..=16).contains(&n)
                    && cfg.governance.is_none()
                    && usize::from(n) <= cfg.initial_authority()?.reviewers.len(),
                "invalid organizational review quorum"
            );
        }
        if let Some(config) = &mut cfg.issuer {
            ensure!(
                cfg.directory.is_some() && cfg.profile == "management",
                "issuer requires a management directory"
            );
            config.validate(&cfg.tenant, base)?;
        }
        if let Some(v) = &mut cfg.capture {
            v.validate(base, &cfg.database, &cfg.tenant)?;
        }
        if let Some(rule) = &cfg.governance {
            ensure!(
                cfg.profile == "management" && cfg.child_rights.is_empty(),
                "personal enrollment requires management without child permissions"
            );
            rule.validate(&cfg.initial_authority()?)?;
        }
        match cfg.profile.as_str() {
            "management" => ensure!(
                cfg.execution.is_none()
                    && cfg.placement.is_none()
                    && cfg.gateway_keys.is_none()
                    && cfg.verifier_keys.is_none()
                    && cfg.evidence.is_none(),
                "unexpected execution settings"
            ),
            "trusted-http" => {
                let place = cfg.placement.as_ref().context("placement required")?;
                place.validate()?;
                ensure!(
                    !place.cluster_uid.starts_with("replace-")
                        && !place.namespace_uid.starts_with("replace-"),
                    "unbound placement"
                );
                let (_, verifier) = cfg.verification_keys()?;
                cfg.proofs()?;
                if let Some(config) = &mut cfg.execution {
                    config.resolve(base, &cfg.tenant, &verifier)?;
                    if config.review.is_some() {
                        let peers = config.peers()?;
                        if let Some(review) = &mut config.review {
                            review.resolve(base, place, peers)?;
                        }
                    }
                }
            }
            _ => anyhow::bail!("unsupported profile"),
        }
        cfg.validate_stock_review(base)?;
        cfg.check_child_rights()?;
        if let Some(config) = cfg.policy_config.take() {
            ensure!(
                cfg.engine.is_none(),
                "choose either the starter engine or a policy catalog"
            );
            cfg.active_policy = Some(config.load(base, &cfg.tenant)?);
        }
        Ok(cfg)
    }
    fn verification_keys(&self) -> Result<(Option<Value>, Value)> {
        use crate::runner::gateway::load_keys;
        let verifier = load_keys(
            self.verifier_keys
                .as_ref()
                .context("verifier keys required")?,
        )?;
        if self.execution.is_some() {
            ensure!(
                self.gateway_keys.is_none(),
                "remove obsolete gateway verification keys"
            );
            return Ok((None, verifier));
        }
        // Only loopback protocol fixtures have separate signing peers.
        let gateway = load_keys(
            self.gateway_keys
                .as_ref()
                .context("gateway keys required")?,
        )?;
        for signing in gateway["keys"].as_array().context("gateway key list")? {
            ensure!(
                !verifier["keys"]
                    .as_array()
                    .context("verifier key list")?
                    .iter()
                    .any(|k| k["x"] == signing["x"] && k["y"] == signing["y"]),
                "site verifier and gateway must use independent keys"
            );
        }
        Ok((Some(gateway), verifier))
    }
    fn proofs(&self) -> Result<Value> {
        use std::io::Read;
        let mut buf = Vec::new();
        std::fs::File::open(
            self.evidence
                .as_ref()
                .context("missing Pod management evidence")?,
        )?
        .take(1_048_577)
        .read_to_end(&mut buf)?;
        ensure!(buf.len() <= 1_048_576, "oversized Pod evidence feed");
        Ok(api::parse_object(&buf)?)
    }
    fn pod_capabilities(&self) -> Value {
        if self.placement.is_none() {
            return json!({"enabled":false});
        }
        json!({"enabled":true,"access":"mediated","directPodAccess":false,
            "required":["get","list","watch","patch","update","delete"],
            "grant":"currentFullControlRequired","logs":false,"exec":false,
            "maxEvidenceSeconds":10})
    }
    fn inspect(path: &Path) -> Result<(Self, api::Management)> {
        let mut cfg = Self::load(path)?;
        let transport = api::Management::inspect(
            &cfg.tls_config,
            &cfg.tenant,
            &cfg.database,
            cfg.placement.is_some(),
            cfg.execution.is_some(),
        )?;
        cfg.validate_pins(&transport)?;
        cfg.validate_external(&transport)?;
        cfg.validate_oversight(&transport)?;
        if let Some(review) = &cfg.stock_review {
            ensure!(
                transport
                    .identities()
                    .iter()
                    .any(|pin| pin.tenant == cfg.tenant
                        && pin.role == "owner"
                        && review.owner == pin.subject),
                "stock reviewer owner not enrolled"
            );
        }
        if cfg.review_quorum.unwrap_or(1) > 1 {
            let authority = cfg.initial_authority()?;
            let eligible = transport
                .identities()
                .iter()
                .filter(|e| {
                    e.tenant == cfg.tenant
                        && e.role == "reviewer"
                        && authority.reviewers.contains(authority.person(&e.subject))
                })
                .map(|e| authority.person(&e.subject))
                .collect::<std::collections::BTreeSet<_>>();
            ensure!(
                eligible.len() >= usize::from(cfg.review_quorum.unwrap_or(1)),
                "insufficient distinct reviewer identities"
            );
        }
        ensure!(
            cfg.issuer.is_none() || transport.report["a2a"] != true,
            "private A2A requires a separately qualified issuer audience"
        );
        if !cfg.child_rights.is_empty() {
            let roles = transport.report["roles"]
                .as_array()
                .context("transport roles")?;
            for role in ["service", "reviewer", "recovery"] {
                ensure!(
                    roles.iter().any(|v| v == role),
                    "missing child reservation identity for {role}"
                );
            }
        }
        if cfg.audit_key.is_some() {
            ensure!(
                transport
                    .identities()
                    .iter()
                    .any(|entry| entry.role == "auditor"
                        && entry.subject == "service/auditor"
                        && entry.tenant == cfg.tenant),
                "independent audit requires a dedicated service/auditor leaf"
            );
        }
        cfg.transport = transport.report.clone();
        Ok((cfg, transport))
    }
    fn enrolled_authority(&self) -> Result<Authority> {
        let mut a = self.initial_authority()?;
        a.review_quorum = self.review_quorum.filter(|n| *n != 1);
        if let Some(rule) = &self.governance {
            ensure!(
                self.profile == "management" && self.child_rights.is_empty(),
                "personal enrollment profile"
            );
            rule.initialize(&mut a)?;
        }
        self.check_child_rights()?;
        a.rights
            .get_mut(SUPPORT)
            .context("missing support actor")?
            .extend(self.child_rights.iter().cloned());
        if let Some(runtime) = &self.active_policy {
            a.configure_catalog(&runtime.catalog)?;
        }
        Ok(a)
    }
    fn integrations(&self) -> Value {
        let policy = self
            .active_policy
            .as_ref()
            .map(policies::Runtime::summary)
            .unwrap_or_else(|| json!(self.engine.unwrap_or(Engine::Cel)));
        let mut view = json!({"version":"v1alpha1","profile":self.profile,"tenant":self.tenant,
            "governance":if self.governance.is_some(){"personal"}else{"organizational"},"trust":"standard","audit":self.capture.as_ref().map(|v|json!(v.policy.level)).unwrap_or_else(||json!("essential")),"independentAcknowledgment":self.audit_key.is_some(),
            "authentication":"actor-mtls","policy":policy,"transport":self.transport,
            "reviewQuorum":self.review_quorum.unwrap_or(1),"retirementEnabled":self.retirement_key.is_some(),"journal":"sqlite","placement":self.placement,
            "permissions":if self.placement.is_some(){vec!["runner:Jobs","runner:ServiceAccounts","runner:SelfSubjectAccessReview","verifier:assignedPod"]}else{vec![]},
            "podManagement":self.pod_capabilities(),
            "childReservations":{"rights":self.child_rights,"execution":false},
            "saas":if self.placement.is_some(){"synthetic-native-inventory"}else{"disabled"},
            "inProcessExecution":self.execution.is_some(),"dispatch":self.placement.is_some(),"limits":{"maxMicros":100,"units":3,"reviewSeconds":300},
            "disabled":{"untrusted":"microVM evidence required","publicIngress":"private profile",
            "federation":"issuer unqualified","downstreamMcp":"unqualified","realBilling":"synthetic only",
            "liveDevelopment":"pilot gates unqualified"}});
        #[cfg(feature = "postgres")]
        if let Some(pg) = &self.postgres {
            view["journal"] = json!("postgres");
            view["journalWriterEpoch"] = json!(pg.writer_epoch);
        }
        if let Some(dir) = &self.directory {
            view["directoryDigest"] = json!(digest(dir).ok());
            view["limits"] = json!({"maxMicros":dir.inventory.maximum_micros,"budgetMicros":dir.inventory.budget_micros,"units":dir.inventory.quantity_limit,"reviewSeconds":300});
        }
        if let Some(review) = self.execution.as_ref().and_then(|c| c.review.as_ref()) {
            view["connectedReview"] = review.report();
        }
        if let Some(config) = &self.stock_review {
            view["stockReview"] = config.report();
        }
        if let Some(config) = &self.oversight {
            view["oversight"] = config.report();
        }
        if let Some(config) = &self.external {
            view["external"] = config.report();
        }
        if let Some(config) = &self.issuer {
            view["authentication"] = json!("actor-mtls+issuer");
            view["issuer"] = config.report();
            view["disabled"]
                .as_object_mut()
                .unwrap()
                .remove("federation");
        }
        view
    }
}
#[cfg(feature = "postgres")]
pub fn provision_postgres(config: &Path) -> Result<Value> {
    let (cfg, _) = Settings::inspect(config)?;
    let pg = cfg
        .postgres
        .as_ref()
        .context("missing PostgreSQL configuration")?;
    Journal::provision_postgres(pg, &cfg.enrolled_authority()?)?;
    Ok(json!({"provisioned":cfg.tenant,"writerEpoch":pg.writer_epoch}))
}
pub fn preflight(config: &Path) -> Result<Value> {
    let (cfg, _) = Settings::inspect(config)?;
    if let Some(config) = &cfg.issuer {
        config.inspect(identity::now()?, &cfg.initial_authority()?)?;
    }
    Ok(cfg.integrations())
}
pub async fn run(config: &Path) -> Result<()> {
    let (cfg, transport) = Settings::inspect(config)?;
    let maintenance = cfg.capture.is_some() || cfg.audit_key.is_some();
    let coordinator = std::sync::Arc::new(Coordinator::open(cfg)?);
    let serving = transport.serve_site(coordinator.clone());
    if !maintenance {
        return serving.await;
    }
    tokio::select! {
        result=serving=>result,
        result=audit::maintain(coordinator)=>result,
    }
}

pub struct Coordinator {
    db: Mutex<Journal>,
    cfg: Settings,
}
impl Coordinator {
    pub fn management(database: &Path, tenant: &str) -> Result<Self> {
        Self::open(Settings {
            database: database.into(),
            #[cfg(feature = "postgres")]
            postgres: None,
            directory_file: None,
            issuer: None,
            external: None,
            oversight: None,
            stock_review: None,
            directory: None,
            tenant: tenant.into(),
            profile: "management".into(),
            placement: None,
            execution: None,
            gateway_keys: None,
            verifier_keys: None,
            evidence: None,
            tls_config: PathBuf::new(),
            governance: None,
            engine: None,
            departure_key: None,
            audit_key: None,
            retirement_key: None,
            review_quorum: None,
            capture: None,
            child_rights: Default::default(),
            policy_config: None,
            active_policy: None,
            transport: Value::Null,
        })
    }
    fn open(cfg: Settings) -> Result<Self> {
        #[cfg(feature = "postgres")]
        let mut db = match &cfg.postgres {
            Some(pg) => Journal::open_postgres(pg)?,
            None => Journal::open(&cfg.database)?,
        };
        #[cfg(not(feature = "postgres"))]
        let mut db = Journal::open(&cfg.database)?;
        if let Some(v) = &cfg.capture {
            db.attach_vault(v.open(&cfg.tenant)?)?;
        }
        let a = cfg.enrolled_authority()?;
        // A missing feed prevents dependent requests. Independent operators
        // must still be able to recover a site during an issuer outage.
        let latest = if let Some(config) = &cfg.issuer {
            config.inspect(identity::now()?, &a).ok()
        } else {
            None
        };
        if db.is_local() {
            db.enroll_with_retirement_key(&a, cfg.retirement_key.as_ref())?;
        }
        db.write(&cfg.tenant, i64::try_from(identity::now()?)?, |s| {
            ensure!(
                s.a.scope == a.scope,
                "the enrolled tenant directory cannot be replaced"
            );
            // Preserve the exact cleanup route through every restart. An
            // expired or stopping assignment still needs its original runner.
            ensure!(
                s.a.review_quorum == a.review_quorum,
                "work approval quorum differs from enrollment"
            );
            let outstanding = Queue::snapshot(s.db, &cfg.tenant)?;
            for attempt in outstanding["items"]
                .as_array()
                .context("invalid assignments")?
            {
                let placement = cfg
                    .placement
                    .as_ref()
                    .context("drain active Jobs before disabling the runner")?;
                ensure!(
                    attempt["placement"] == json!(placement),
                    "drain active Jobs before changing placement"
                );
            }
            if let Some(snapshot) = &latest {
                snapshot.publish(s)?;
            }
            audit::enroll(s, cfg.audit_key.as_ref())?;
            external::reconcile(s, cfg.external.as_ref())?;
            oversight_grants::reconcile(s, cfg.oversight.as_ref())?;
            ensure!(
                s.a.governance.enrollment == cfg.governance,
                "governance enrollment differs from journal"
            );
            ensure!(
                cfg.matches_child_rights(&s.a),
                "child grants differ from the enrolled journal"
            );
            ensure!(
                s.a.engine == a.engine,
                "review a policy change before switching engines"
            );
            if let Some(runtime) = &cfg.active_policy {
                runtime.active(&s.a)?;
            } else {
                ensure!(
                    s.a.mapping().is_none() && s.a.governance.installed.is_none(),
                    "reviewed catalog required"
                );
            }
            Ok(())
        })?;
        Ok(Self {
            db: Mutex::new(db),
            cfg,
        })
    }
    // Invitations are held in the separate identity database. Serialize
    // their issuance and acceptance with retirement under the journal lock.
    pub(crate) fn enrollment<T>(
        &self,
        tenant: &str,
        now: u64,
        action: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        ensure!(self.cfg.tenant == tenant, "unknown enrollment tenant");
        if self.cfg.retirement_key.is_none() {
            return action();
        }
        self.db
            .lock()
            .map_err(|_| anyhow::anyhow!("journal unavailable"))?
            .write(tenant, i64::try_from(now)?, |s| {
                ensure!(!s.locked, "enrollment locked");
                action()
            })
    }
    pub fn handle(&self, c: Caller, method: &str, path: &str, body: Value) -> Result<Reply> {
        self.handle_authenticated(c, method, path, body, None, None)
    }
    pub(crate) fn handle_authenticated(
        &self,
        c: Caller,
        method: &str,
        path: &str,
        body: Value,
        proof: Option<&Proof>,
        directory: Option<&identity::Directory>,
    ) -> Result<Reply> {
        self.handle_call(c, method, path, body, Source::Peer(proof, directory))
    }
    fn handle_call(
        &self,
        c: Caller,
        method: &str,
        path: &str,
        body: Value,
        source: Source<'_>,
    ) -> Result<Reply> {
        let (proof, directory, handoff) = match source {
            Source::Peer(proof, directory) => (proof, directory, None),
            Source::Local(handoff) => (None, None, handoff),
        };
        if c.tenant != self.cfg.tenant || self.needs_issuer(&c) != proof.is_some() {
            return Ok(denied());
        }
        let Some(path) = path.strip_prefix("/v1alpha1/") else {
            return Ok(denied());
        };
        let parts: Vec<_> = path.split('/').collect();
        let prepared = match &self.cfg.active_policy {
            Some(runtime) => Some(runtime.prepare(self, &c, method, &parts, &body, handoff)?),
            None => None,
        };
        // An MCP handler or policy prefetch can outlive a login. Read the
        // latest complete feed before taking the SQLite write lock.
        let refreshed = if proof.is_some() {
            let Ok(loaded) = self.load_issuer() else {
                return Ok(denied());
            };
            Some(loaded)
        } else {
            None
        };
        let mut db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("journal unavailable"))?;
        let now = i64::try_from(identity::now()?)?;
        let response = db.write(&c.tenant, now, |s| {
            if let (Some(proof), Some(refreshed)) = (proof, &refreshed)
                && (!refreshed.publish(s)? || !proof.current(s, &c, method, path, &body))
            {
                s.event(
                    "refused",
                    json!({"subject":c.subject,"interface":"issuer","status":403}),
                )?;
                return Ok(denied());
            }
            if let Some((_, evidence)) = prepared {
                let runtime = self.cfg.active_policy.as_ref().context("missing catalog")?;
                s.bind_policy(runtime.active(&s.a)?, evidence)?;
            }
            governance::sweep(s)?;
            if self.cfg.audit_key.is_some() && !s.locked {
                audit::sweep(s)?;
            }
            let out = if method == "POST" && oversight_grants::matches(&parts, &body) {
                match (&self.cfg.oversight, directory) {
                    (Some(config), Some(directory)) => {
                        config.handle(s, directory, &c, &parts, body)?
                    }
                    _ => denied(),
                }
            } else if parts.first() == Some(&"external") {
                match (&self.cfg.external, directory) {
                    (Some(config), Some(directory)) => {
                        config.handle(s, directory, &c, method, &parts, body)?
                    }
                    _ => denied(),
                }
            } else if matches!(c.role.as_str(), "externalCaller" | "externalAgent") {
                denied()
            } else {
                self.route(s, &c, method, &parts, body, handoff)?
            };
            if out.0 >= 400 {
                s.event(
                    "refused",
                    json!({"subject":c.subject,"interface":parts.first(),"status":out.0}),
                )?;
            }
            Ok(out)
        });
        match response {
            Err(e) if matches!(e.to_string().as_str(), "child change" | "governance change") => {
                let interface = if e.to_string() == "child change" {
                    "children"
                } else {
                    "governance"
                };
                // Failed writes roll back before the refusal is recorded.
                if e.downcast_ref::<rusqlite::Error>()
                    .is_some_and(|err| !matches!(err, rusqlite::Error::QueryReturnedNoRows))
                {
                    return Err(e);
                }
                let reply = match e.chain().nth(1).map(ToString::to_string).as_deref() {
                    Some("invalid_input") => refuse(400, "invalid_input"),
                    Some(
                        "conflict"
                        | "child key conflict"
                        | "child template revision conflict"
                        | "stale template"
                        | "conflicting child receipt",
                    ) => conflict(),
                    _ => denied(),
                };
                db.write(&c.tenant, now, |s| {
                    s.event(
                        "refused",
                        json!({"subject":c.subject,"interface":interface,"status":reply.0}),
                    )
                })?;
                Ok(reply)
            }
            Err(e) if e.to_string() == "invalid_input" => Ok(refuse(400, "invalid_input")),
            Err(e)
                if matches!(
                    e.to_string().as_str(),
                    "unknown operation" | "invocation denied" | "sponsorship denied"
                ) =>
            {
                Ok(denied())
            }
            Err(e) if e.to_string() == "unverified management" => {
                Ok(refuse(503, "unverified_management"))
            }
            Err(e) if e.to_string() == "invalid cursor" => Ok(refuse(400, "invalid_cursor")),
            Err(e) if e.to_string() == "conflict" => Ok(conflict()),
            other => other,
        }
    }
    fn route(
        &self,
        s: &mut Site<'_>,
        c: &Caller,
        method: &str,
        parts: &[&str],
        body: Value,
        handoff: Option<crate::runner::gateway::Handoff<'_>>,
    ) -> Result<Reply> {
        let who = c.subject.as_str();
        let role = c.role.as_str();
        let tenant = &c.tenant;
        if role == "supervisor"
            || (method == "POST" && parts == ["events"])
            || (method == "POST"
                && matches!(parts, ["requests", _, "decisions"])
                && body["decision"] == "resolveOversight")
        {
            return self.oversight_request(s, c, method, parts, body);
        }

        if let ("GET", ["operations", id, "evidence"], "owner" | "reviewer") = (method, parts, role)
        {
            return Ok(match s.evidence_for(c, id)? {
                Some(values) => (200, json!({"operationId":id,"items":values})),
                None => denied(),
            });
        }
        if role == "auditor" {
            let Some(key) = self
                .cfg
                .audit_key
                .as_ref()
                .filter(|_| who == "service/auditor")
            else {
                return Ok(denied());
            };
            return match (method, parts) {
                ("GET", ["events"]) => {
                    s.escalate_oversight()?;
                    let mut page = s.events(body["cursor"].as_i64().unwrap_or_default())?;
                    page["generation"] = json!(s.generation);
                    Ok((200, page))
                }
                ("POST", ["operations", id, "acknowledge"]) => audit::acknowledge(s, key, id, body),
                _ => Ok(denied()),
            };
        }
        if method == "POST"
            && parts == ["actors", "support", "changes"]
            && governance::matches(&body)
        {
            if s.locked {
                return Ok(denied());
            }
            return governance::apply(self.cfg.active_policy.as_ref(), s, c, body)
                .context("governance change");
        }
        if method == "POST" && parts == ["actors", "support", "changes"] && children::matches(&body)
        {
            if self.cfg.child_rights.is_empty() || s.locked || !self.cfg.matches_child_rights(&s.a)
            {
                return Ok(denied());
            }
            return children::apply(s, c, body).context("child change");
        }
        if matches!(
            role,
            "runner" | "connector" | "recovery" | "gateway" | "verifier"
        ) {
            return self.execution(s, c, method, parts, body, handoff);
        }
        if review::matches(method, parts, &body) {
            return self.review_management(s, c, method, parts, body);
        }
        // Enrollment authorizes a human to accept a proposal. Only a current
        // assignment gives access to operator diagnostics and owner actions.
        if role == "owner"
            && (!s.a.human(who)
                || s.a.person(who) != who
                || (!s.a.owners.values().any(|owner| owner == who)
                    && !matches!(
                        (method, parts),
                        (
                            "POST",
                            ["ownership", _, "accept"] | ["actors", "support", "changes"]
                        )
                    )))
        {
            return Ok(denied());
        }
        match (method, parts, role) {
            ("GET", ["a2a", "card"], "requester") => {
                if self.cfg.transport["a2a"] != true
                    || s.locked
                    || s.a.suspended
                    || !s.a.can_invoke(who)
                    || !s.a.accepted(SUPPORT)
                    || s.now >= s.a.expires
                    || s.a.revision < s.a.minimum
                {
                    return Ok(denied());
                }
                Ok((200, json!({"available":true})))
            }
            ("GET", ["integrations"], "operator" | "owner") => {
                let mut v = self.cfg.integrations();
                v["locked"] = json!(s.locked);
                v["owners"] = json!(s.a.owners);
                if let Some(update) = &s.a.governance.installed {
                    v["policy"] = json!({"catalogDigest":s.a.mapping(),"revision":update.catalog.revision,"providers":[],"bootstrapDigest":update.bootstrap_digest});
                }
                v["governance"] = json!(if s.a.personal {
                    "personal"
                } else {
                    "organizational"
                });
                if !s.a.owners.is_empty() || s.a.owner_revision > 1 {
                    v["ownershipRevision"] = json!(s.a.owner_revision);
                    v["grantRevision"] = json!(s.a.revision_of_grants);
                    v["suspended"] = json!(s.a.suspended);
                }
                Ok((200, v))
            }
            ("GET", ["events"], "operator" | "owner") => {
                let cursor = body["cursor"].as_i64().unwrap_or(0);
                if cursor < 0 {
                    return Ok(conflict());
                }
                Ok((200, s.events(cursor)?))
            }
            ("POST", ["actors"], "operator") => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields, rename_all = "camelCase")]
                struct Create {
                    actor: String,
                    owner: String,
                    request_key: String,
                }
                let req: Create = parse(body)?;
                if ![SUPPORT, STOCK, INVENTORY].contains(&req.actor.as_str())
                    || !s.a.human(&req.owner)
                    || !s.a.directory_role(&req.owner, "owner")
                    || req.request_key.is_empty()
                    || req.request_key.len() > 128
                    || s.locked
                {
                    return Ok(denied());
                }
                let key = digest(&(tenant, who, "actors", &req.request_key))?;
                let existing:Option<(String,String,i64,bool)>=s.db.query_row(
                    "SELECT actor,candidate,revision,accepted FROM changes WHERE tenant=?1 AND id=?2",params![tenant,key],
                    |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
                if let Some((actor, owner, revision, accepted)) = existing {
                    if req.actor != actor || req.owner != owner {
                        return Ok(conflict());
                    }
                    return Ok((
                        if accepted { 200 } else { 202 },
                        json!({"id":key,"revision":revision,"accepted":accepted}),
                    ));
                }
                if s.a.owners.contains_key(&req.actor) {
                    return Ok(conflict());
                }
                s.db.execute(
                    "INSERT INTO changes VALUES(?1,?2,?3,?4,1,0)",
                    params![tenant, key, req.actor, req.owner],
                )?;
                s.event(
                    "ownerProposed",
                    json!({"id":key,"actor":req.actor,"candidate":req.owner}),
                )?;
                Ok((202, json!({"id":key,"revision":1,"accepted":false})))
            }
            ("POST", ["ownership", key, "accept"], "owner") => {
                let pending:Option<(String,i64)>=s.db.query_row("SELECT actor,revision FROM changes WHERE tenant=?1 AND id=?2 AND candidate=?3 AND NOT accepted",
                    params![tenant,key,who],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
                let Some((actor, revision)) = pending else {
                    return Ok(denied());
                };
                if s.locked
                    || !s.a.human(who)
                    || s.a.owners.contains_key(&actor)
                    || body["revision"] != revision
                    || body.as_object().is_none_or(|m| m.len() != 1)
                {
                    return Ok(conflict());
                }
                let p = s.a.catalog_probe()?;
                if !s
                    .a
                    .human_check(&p, who, who, "mayAcceptOwnership", true, "enrollment")
                {
                    return Ok(denied());
                }
                s.db.execute(
                    "UPDATE changes SET accepted=1 WHERE tenant=?1 AND id=?2",
                    params![tenant, key],
                )?;
                s.a.owners.insert(actor.clone(), who.into());
                s.a.owner_revision += 1;
                s.a.handoffs.clear();
                s.event(
                    "ownerAccepted",
                    json!({"actor":actor,"owner":who,"revision":s.a.owner_revision}),
                )?;
                Ok((200, json!({"accepted":true,"revision":s.a.owner_revision})))
            }
            ("POST", ["actors", actor, "changes"], "owner" | "operator") => {
                let Some(id) = ([SUPPORT, STOCK, INVENTORY])
                    .into_iter()
                    .find(|id| id.split('/').next_back() == Some(actor))
                else {
                    return Ok(denied());
                };
                if s.locked {
                    return Ok(denied());
                }
                if id == SUPPORT && succession::matches(&body) {
                    return self.succession(s, c, body);
                }
                if role == "owner" && s.a.owners.get(id).map(String::as_str) != Some(who) {
                    return Ok(denied());
                }
                if body["revision"] != s.a.owner_revision {
                    return Ok(conflict());
                }
                if !matches!(body["change"].as_str(), Some("suspend" | "revoke"))
                    || body.as_object().is_none_or(|m| m.len() != 2)
                {
                    return Ok(denied());
                }
                s.a.suspended = true;
                s.a.owner_revision += 1;
                s.a.revision_of_grants += 1;
                let pending = succession::fence(s)?;
                s.event("revoked", json!({"actor":id,"by":who}))?;
                Ok((
                    200,
                    json!({"status":"suspended","revision":s.a.owner_revision,"cleanup":pending}),
                ))
            }
            ("POST", ["access", "preview"], "requester" | "service") => {
                if !s.a.can_invoke(who) {
                    return Ok(denied());
                }
                if body["profile"] == "review" && body.get("requestKey").is_some() {
                    return self.review_management(s, c, method, parts, body);
                }
                if body.get("profile").is_some() {
                    return Ok((200, environment::preview(&body).context("invalid_input")?));
                }
                let o = s.plan("preview", who, parse(body)?, "management")?;
                let mut view = s.consequences(&o)?;
                view["dispatch"] = json!(false);
                view["podManagement"] = self.cfg.pod_capabilities();
                Ok((200, view))
            }
            ("POST", ["operations"], "requester" | "service") => {
                let p: Proposal = parse(body)?;
                p.validate().context("invalid_input")?;
                let o = s.propose(&id()?, who, p, "management")?;
                Ok(result(&o, true))
            }
            ("GET", ["requests"], "requester" | "reviewer" | "owner") => {
                let mut stmt=s.db.prepare("SELECT data FROM operations WHERE tenant=?1 AND (state='pending' OR (state='denied' AND ?4)) AND (?2 OR subject=?3) ORDER BY rowid DESC LIMIT 100")?;
                let mut items = vec![];
                for row in stmt.query_map(
                    params![
                        tenant,
                        role == "reviewer",
                        who,
                        role == "reviewer" && s.a.sponsors.contains(who)
                    ],
                    |r| r.get::<_, String>(0),
                )? {
                    let o: Operation = serde_json::from_str(&row?)?;
                    if visible(s, c, &o)
                        && s.now < o.expiry
                        && (o.status == "pending" || can_sponsor(s, c, &o))
                    {
                        items.push(s.consequences(&o)?)
                    }
                }
                self.review_inbox(s, c, &mut items)?;
                let mut inbox = json!({"items":items});
                if matches!(role, "owner" | "reviewer") {
                    let incidents = oversight::inbox(s, c)?;
                    if !incidents.is_empty() {
                        inbox["incidents"] = json!(incidents);
                    }
                }
                Ok((200, inbox))
            }
            ("GET", ["requests" | "operations", id], _) => {
                let o = s.get(id)?;
                if !visible(s, c, &o) {
                    return Ok(denied());
                }
                Ok((200, s.consequences(&o)?))
            }
            ("POST", ["requests", id, "correct"], "requester") => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Correction {
                    revision: u64,
                    proposal: Proposal,
                }
                let change: Correction = parse(body)?;
                let old = s.get(id)?;
                if old.subject != who || old.attempt != "management" || old.cancelled {
                    return Ok(denied());
                }
                if old.revision != change.revision
                    || old.proposal.request_key != change.proposal.request_key
                    || !matches!(old.status.as_str(), "pending" | "approved" | "denied")
                {
                    return Ok(conflict());
                }
                let mut replacement = s.plan(id, who, change.proposal, "management")?;
                replacement.revision = old.revision + 1;
                replacement.intent["replaces"] = json!(old.digest);
                replacement.digest = digest(&replacement.intent)?;
                s.save(&replacement, "corrected")?;
                Ok(result(&replacement, true))
            }
            ("POST", ["requests", id, "decisions"], "reviewer" | "requester" | "owner") => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Decision {
                    revision: u64,
                    digest: String,
                    decision: String,
                }
                let d: Decision = parse(body)?;
                let mut o = s.get(id)?;
                if !visible(s, c, &o) {
                    return Ok(denied());
                }
                if d.decision == "sponsor" {
                    if !can_sponsor(s, c, &o) {
                        return Ok(denied());
                    }
                    if d.revision != o.revision || d.digest != o.digest {
                        return Ok(conflict());
                    }
                    s.sponsor(&mut o, who)?;
                    return Ok((200, s.consequences(&o)?));
                }
                if !matches!(
                    (role, d.decision.as_str()),
                    ("owner", "confirm")
                        | ("reviewer", "approve" | "refuse" | "answer")
                        | ("requester", "answer")
                ) {
                    return Ok(denied());
                }
                if !s.decide(
                    &mut o,
                    who,
                    d.revision,
                    &d.digest,
                    &d.decision,
                    c.fresh || d.decision == "answer",
                )? {
                    return Ok(denied());
                }
                if o.status == "approved" && o.intent.get("run").is_some() {
                    self.activate(s, &o)?;
                }
                if d.decision == "confirm" {
                    s.event("owner_confirmation",json!({"operation":o.id,"owner":who,"digest":o.digest,"independentVotes":0}))?;
                }
                Ok((200, s.consequences(&o)?))
            }
            ("POST", ["runs", id, "cancel"], "operator" | "requester" | "owner") => {
                let mut o = s.get(id)?;
                if !(o.subject == who
                    || role == "operator"
                    || (role == "owner" && s.a.owners.get(SUPPORT) == Some(&c.subject)))
                {
                    return Ok(denied());
                }
                if body["revision"] != o.revision {
                    return Ok(conflict());
                }
                s.cancel(&mut o)?;
                let mut reply = o.status();
                if o.intent.get("run").is_some() && Queue::get(s.db, tenant, id).is_ok() {
                    reply["cleanup"] = Queue::cancel(s.db, tenant, id)?;
                }
                Ok((200, reply))
            }
            ("POST", ["runs"], "requester") | ("GET", ["runs", _], "requester") => {
                self.execution(s, c, method, parts, body, handoff)
            }
            _ => Ok(denied()),
        }
    }
}
fn can_sponsor(s: &Site<'_>, c: &Caller, o: &Operation) -> bool {
    c.fresh
        && c.role == "reviewer"
        && o.status == "denied"
        && !s.locked
        && !o.cancelled
        && o.claim_revision.is_none()
        && s.now < o.expiry
        && o.evidence.may_request
        && o.exception.is_none()
        && s.a.human(&c.subject)
        && s.a.sponsors.contains(&c.subject)
        && s.a.person(&c.subject) != o.subject
}
fn visible(s: &Site<'_>, c: &Caller, o: &Operation) -> bool {
    match c.role.as_str() {
        "requester" | "service" | "owner" => {
            s.a.person(&c.subject) == o.subject && s.a.can_invoke(&c.subject)
        }
        "reviewer" if o.status == "denied" => can_sponsor(s, c, o),
        "reviewer" => o.reviewable(&s.a, &c.subject),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
