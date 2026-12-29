//! Coordinator-owned policy selection. Provider I/O runs outside the
//! journal lock. Reconstruct all inputs when entering the real transaction.
use super::*;
use crate::policy::{
    Binding, Catalog, CatalogSpec, Check, Evidence, HttpProvider, Provider, ProviderError,
    ProviderReply, ProviderRequest,
};
use crate::runner::gateway;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Config {
    catalog: PathBuf,
    #[serde(default)]
    providers: Vec<Service>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Service {
    config_ref: String,
    evaluator_version: String,
    origin: String,
    ca: PathBuf,
    identity: PathBuf,
    checks: BTreeSet<Check>,
}

pub(super) struct Runtime {
    pub catalog: Arc<Catalog>,
    local: Option<CatalogSpec>,
    compiled: Mutex<Option<Arc<Catalog>>>,
    providers: BTreeMap<String, Box<dyn Provider + Send + Sync>>,
}

impl Config {
    pub fn load(self, base: &Path, tenant: &str) -> Result<Runtime> {
        let bytes = std::fs::read(base.join(self.catalog)).context("read policy catalog")?;
        ensure!(bytes.len() <= 512 * 1024, "oversized policy catalog");
        let spec: CatalogSpec = serde_json::from_value(api::parse_object(&bytes)?)?;
        ensure!(
            spec.tenant == tenant && self.providers.len() <= 4,
            "policy tenant or provider limit"
        );
        let mut approved = BTreeMap::new();
        for service in &self.providers {
            let assigned: BTreeSet<_> = spec
                .assignments
                .iter()
                .filter_map(|a| match &a.binding {
                    Binding::External { config_ref, .. } if config_ref == &service.config_ref => {
                        Some(a.check)
                    }
                    _ => None,
                })
                .collect();
            ensure!(
                !assigned.is_empty()
                    && assigned == service.checks
                    && approved
                        .insert(
                            service.config_ref.clone(),
                            service.evaluator_version.clone()
                        )
                        .is_none(),
                "unassigned, unsupported or duplicate policy provider"
            );
        }
        let catalog = Catalog::compile(spec.clone(), &approved)?;
        let mut providers: BTreeMap<String, Box<dyn Provider + Send + Sync>> = BTreeMap::new();
        if self.providers.is_empty() {
            return Ok(Runtime {
                catalog: Arc::new(catalog),
                local: Some(spec),
                compiled: Mutex::default(),
                providers,
            });
        }
        // Discovery is the only startup I/O and runs only for explicitly
        // installed adapters. reqwest's blocking client needs a non-async thread.
        std::thread::scope(|scope| {
            scope
                .spawn(move || {
                    let mut pins = BTreeMap::new();
                    for service in self.providers {
                        let client = HttpProvider::connect(
                            &service.config_ref,
                            &service.origin,
                            tenant,
                            &service.evaluator_version,
                            &std::fs::read(base.join(service.ca))?,
                            &std::fs::read(base.join(service.identity))?,
                        )?;
                        ensure!(
                            service.checks.iter().all(|&c| client.supports(c)),
                            "provider omitted a required check"
                        );
                        pins.insert(
                            service.config_ref.clone(),
                            client.binding_digest().to_owned(),
                        );
                        providers.insert(service.config_ref, Box::new(client));
                    }
                    Ok(Runtime {
                        catalog: Arc::new(catalog.bind_endpoints(&pins)?),
                        local: None,
                        compiled: Mutex::default(),
                        providers,
                    })
                })
                .join()
                .map_err(|_| anyhow::anyhow!("policy discovery interrupted"))?
        })
    }
}

struct Requests<'a> {
    runtime: &'a Runtime,
    started: Instant,
}
impl Provider for Requests<'_> {
    fn evaluate(
        &self,
        name: &str,
        req: &ProviderRequest<'_>,
    ) -> Result<ProviderReply, ProviderError> {
        if self.started.elapsed() >= Duration::from_secs(3) {
            return Err(ProviderError::Timeout);
        }
        self.runtime
            .providers
            .get(name)
            .ok_or(ProviderError::Unavailable)?
            .evaluate(name, req)
    }
}

impl Runtime {
    /// A local catalog update never changes the trusted bootstrap file. A
    /// committed journal pin selects the active program in every process.
    pub(super) fn active(&self, a: &Authority) -> Result<Arc<Catalog>> {
        let Some(install) = &a.governance.installed else {
            ensure!(
                a.mapping() == Some(self.catalog.digest()),
                "catalog pin mismatch"
            );
            return Ok(self.catalog.clone());
        };
        ensure!(
            self.local.is_some()
                && self.providers.is_empty()
                && install.bootstrap_digest == self.catalog.digest()
                && install.catalog.tenant == a.tenant
                && install.catalog.revision > self.catalog.revision()
                && a.mapping() == Some(digest(&install.catalog)?.as_str()),
            "untrusted catalog update"
        );
        let mut cached = self
            .compiled
            .lock()
            .map_err(|_| anyhow::anyhow!("catalog unavailable"))?;
        if let Some(active) = cached.as_ref()
            && Some(active.digest()) == a.mapping()
        {
            return Ok(active.clone());
        }
        let active = Arc::new(Catalog::compile(install.catalog.clone(), &BTreeMap::new())?);
        *cached = Some(active.clone());
        Ok(active)
    }
    pub(super) fn local_spec<'a>(&'a self, a: &'a Authority) -> Result<&'a CatalogSpec> {
        let root = self.local.as_ref().context("local policyConfig required")?;
        Ok(a.governance.installed.as_ref().map_or(root, |v| &v.catalog))
    }
    pub fn summary(&self) -> Value {
        json!({"catalogDigest":self.catalog.digest(),"revision":self.catalog.revision(),
            "providers":self.providers.keys().collect::<Vec<_>>()})
    }

    pub fn prepare(
        &self,
        coordinator: &Coordinator,
        c: &Caller,
        method: &str,
        parts: &[&str],
        body: &Value,
        handoff: Option<gateway::Handoff<'_>>,
    ) -> Result<(Arc<Catalog>, Evidence)> {
        if self.providers.is_empty()
            || !(method == "POST" || (method == "GET" && parts == ["assignments"]))
        {
            return Ok((self.catalog.clone(), Evidence::default()));
        }
        let (inputs, revision, now) = {
            let mut db = coordinator
                .db
                .lock()
                .map_err(|_| anyhow::anyhow!("journal unavailable"))?;
            let now = i64::try_from(identity::now()?)?;
            db.write(&c.tenant, now, |s| {
                ensure!(
                    s.a.mapping() == Some(self.catalog.digest()),
                    "stale policy catalog"
                );
                governance::sweep(s)?;
                // A malformed or ineligible request produces no provider
                // traffic. The real handler still returns its scoped error.
                let inputs = coordinator
                    .inputs(s, c, method, parts, body, handoff)
                    .unwrap_or_default();
                Ok((inputs, s.a.revision, now))
            })?
        };
        let evidence = self.catalog.prefetch(
            &inputs,
            revision,
            now,
            &Requests {
                runtime: self,
                started: Instant::now(),
            },
        );
        Ok((self.catalog.clone(), evidence))
    }
}

impl Coordinator {
    /// Prepare only facts about an authenticated request in a supported scope.
    /// No proposal, reservation or vote is made by this pass.
    fn inputs(
        &self,
        s: &Site<'_>,
        c: &Caller,
        method: &str,
        parts: &[&str],
        body: &Value,
        handoff: Option<gateway::Handoff<'_>>,
    ) -> Result<Vec<Value>> {
        ensure!(
            !s.locked && !s.a.suspended && s.now < s.a.expires && s.a.revision >= s.a.minimum,
            "inactive scope"
        );
        let tenant = &c.tenant;
        let who = &c.subject;
        match (method, parts, c.role.as_str()) {
            ("POST", ["actors", "support", "changes"], _)
                if oversight_grants::matches(parts, body) =>
            {
                oversight_grants::inputs(s, c, body)
            }
            ("POST", ["actors", "support", "changes"], _) if governance::matches(body) => {
                governance::inputs(s, c, body)
            }
            ("POST", ["actors", "support", "changes"], "owner" | "operator")
                if succession::matches(body) =>
            {
                self.succession_inputs(s, c, body)
            }
            ("POST", ["ownership", key, "accept"], "owner") => {
                let revision:i64=s.db.query_row("SELECT revision FROM changes WHERE tenant=?1 AND id=?2 AND candidate=?3 AND NOT accepted",
                    params![tenant,key,who],|row|row.get(0))?;
                ensure!(
                    s.a.human(who) && body == &json!({"revision":revision}),
                    "unverified owner"
                );
                let p = s.a.catalog_probe()?;
                Ok(vec![s.a.policy_input(
                    &p,
                    who,
                    "mayAcceptOwnership",
                    json!({"type":"human","id":who,"rights":["mayAcceptOwnership"]}),
                    "enrollment",
                )])
            }
            ("POST", ["access", "preview"] | ["operations"], "requester" | "service") => {
                s.policy_inputs(&parse(body.clone())?, who, "management", &[])
            }
            ("POST", ["requests", id, "correct"], "requester") => {
                let old = s.get(id)?;
                let p: Proposal = parse(body["proposal"].clone())?;
                ensure!(
                    old.subject == *who
                        && old.attempt == "management"
                        && !old.cancelled
                        && body["revision"] == old.revision
                        && old.proposal.request_key == p.request_key,
                    "ineligible correction"
                );
                s.policy_inputs(&p, who, "management", &[])
            }
            ("POST", ["requests", id, "decisions"], "reviewer" | "requester" | "owner") => {
                let op = s.get(id)?;
                let sponsor = body["decision"] == "sponsor";
                ensure!(
                    visible(s, c, &op)
                        && (if sponsor {
                            can_sponsor(s, c, &op)
                        } else {
                            op.status == "pending"
                        })
                        && !op.cancelled
                        && s.now < op.expiry
                        && body["revision"] == op.revision
                        && body["digest"] == op.digest,
                    "ineligible decision"
                );
                let mut additional = Vec::new();
                if sponsor {
                    additional.push(("maySponsor", who.as_str()));
                } else if matches!(body["decision"].as_str(), Some("approve" | "refuse")) {
                    ensure!(
                        c.fresh && c.role == "reviewer" && op.reviewable(&s.a, who),
                        "ineligible reviewer"
                    );
                    additional.push(("mayReview", who.as_str()));
                    additional.extend(
                        op.prior_reviews
                            .iter()
                            .map(|v| ("mayReview", v.human.as_str())),
                    );
                }
                s.policy_inputs(&op.proposal, &op.subject, &op.attempt, &additional)
            }
            ("POST", ["runs"], "requester") if self.cfg.placement.is_some() => {
                let req: execution::Run = parse(body.clone())?;
                let (_, attempt, p) = req.launch(tenant, who, s.now)?.context("invalid launch")?;
                s.policy_inputs(&p, who, &attempt, &[])
            }
            ("GET", ["assignments"], "runner") if self.cfg.placement.is_some() => {
                let mut inputs = Vec::new();
                for item in Queue::assignments(s.db, tenant, s.now)?["items"]
                    .as_array()
                    .context("invalid assignments")?
                {
                    let op = s.get(item["run"].as_str().context("invalid run")?)?;
                    for vote in op.reviews().filter(|v| {
                        !v.confirmation && v.expires > s.now && s.a.reviewers.contains(&v.human)
                    }) {
                        inputs.push(s.a.policy_input(
                            &op.proposal,
                            &op.subject,
                            "mayReview",
                            json!({"type":"human","id":vote.human,"rights":["mayReview"]}),
                            &op.attempt,
                        ));
                    }
                }
                Ok(inputs)
            }
            ("POST", ["operations"] | ["operations", _, "claim"], "connector")
                if self.cfg.placement.is_some() =>
            {
                let mut request = body.clone();
                let signed = match handoff {
                    Some(gateway::Handoff::Operation(binding)) => {
                        binding.check(tenant, method, &request, s.now)?.clone()
                    }
                    None if self.cfg.execution.is_none() => {
                        let assertion = request
                            .as_object_mut()
                            .and_then(|r| r.remove("assertion"))
                            .context("no assertion")?;
                        gateway::verify_binding(
                            tenant,
                            assertion.as_str().context("assertion")?,
                            &self.gateway_keys()?,
                            method,
                            &request,
                            s.now,
                        )?
                    }
                    _ => anyhow::bail!("missing operation binding"),
                };
                let live = Queue::ready(s.db, tenant, &signed.attempt, s.now)?;
                ensure!(
                    Some(&live.placement) == self.cfg.placement.as_ref()
                        && live.run == signed.run
                        && live.generation == signed.generation
                        && live.pod_uid == signed.pod_uid
                        && live.job_uid == signed.job_uid
                        && live.account_uid == signed.account_uid,
                    "stale assignment"
                );
                self.managed(&live, s.now)?;
                let launch = s.get(&live.run)?;
                ensure!(
                    !launch.cancelled
                        && launch.generation == s.generation
                        && launch.attempt == live.attempt
                        && launch.intent["approvedInput"] == request["proposal"],
                    "changed launch"
                );
                let p: Proposal = parse(request["proposal"].clone())?;
                let mut additional = Vec::new();
                for v in launch.reviews().filter(|v| !v.confirmation) {
                    additional.push(("mayReview", v.human.as_str()));
                }
                let op;
                if let [_, id, _] = parts {
                    op = s.get(id)?;
                    ensure!(
                        request["operationId"] == *id
                            && op.attempt == live.attempt
                            && op.subject == launch.subject
                            && op.proposal == p
                            && op.intent.get("run").is_none(),
                        "invalid operation"
                    );
                    for v in op.reviews().filter(|v| !v.confirmation) {
                        additional.push(("mayReview", v.human.as_str()));
                    }
                    if let Some(e) = &op.exception {
                        additional.push(("maySponsor", e.sponsor.as_str()));
                    }
                }
                s.policy_inputs(&p, &launch.subject, &live.attempt, &additional)
            }
            _ => Ok(vec![]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::Reason;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn actor(subject: &str, role: &str) -> Caller {
        Caller {
            tenant: "shop-8".into(),
            subject: subject.into(),
            role: role.into(),
            fresh: true,
        }
    }

    #[test]
    fn preflight_rejects_unqualified_settings_and_restart_cannot_change_assignment() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let config = dir.path().join("settings.json");
        let file = dir.path().join("catalog.json");
        let bytes = include_bytes!("../../policies/starter.json");
        let mut spec: CatalogSpec = serde_json::from_slice(bytes)?;
        assert_eq!(
            json!(spec),
            json!(CatalogSpec::starter(
                "shop-8",
                27,
                Engine::Cel,
                BTreeSet::from(["user/lee".into()])
            ))
        );
        std::fs::write(&file, bytes)?;
        let mut settings = json!({"tenant":"shop-8","database":"trial","profile":"management",
            "tlsConfig":"tls.json","policyConfig":{"catalog":"catalog.json"}});
        std::fs::write(&config, settings.to_string())?;
        assert!(preflight(&config).is_err());
        assert!(!dir.path().join("trial").exists());
        let preview = Settings::load(&config)?.integrations();
        let service = Coordinator::open(Settings::load(&config)?)?;
        let (_, view) = service.handle(
            actor("operator", "operator"),
            "GET",
            "/v1alpha1/integrations",
            json!({}),
        )?;
        assert_eq!(preview["policy"], view["policy"]);
        assert_eq!(preview["policy"]["providers"], json!([]));
        drop(service);
        spec.revision += 1;
        std::fs::write(&file, serde_json::to_vec(&spec)?)?;
        assert!(Coordinator::open(Settings::load(&config)?).is_err());
        spec.assignments[0].binding = Binding::External {
            config_ref: "not-qualified".into(),
            evaluator_version: "1".into(),
        };
        std::fs::write(&file, serde_json::to_vec(&spec)?)?;
        assert!(Settings::load(&config).is_err());
        std::fs::write(&file, bytes)?;
        settings["engine"] = json!("cel");
        std::fs::write(&config, settings.to_string())?;
        assert!(Settings::load(&config).is_err());
        Ok(())
    }

    struct Double {
        deny: Arc<AtomicBool>,
        calls: Arc<AtomicUsize>,
        journal: PathBuf,
    }

    impl Provider for Double {
        fn evaluate(
            &self,
            _: &str,
            req: &ProviderRequest<'_>,
        ) -> Result<ProviderReply, ProviderError> {
            // A separate connection can acquire the writer lock during a
            // provider call. Performing this I/O under a write would fail.
            let db = rusqlite::Connection::open(&self.journal).unwrap();
            db.busy_timeout(Duration::ZERO).unwrap();
            db.execute_batch("BEGIN IMMEDIATE; ROLLBACK;").unwrap();
            self.calls.fetch_add(1, Ordering::Relaxed);
            let reason = if req.input["context"]["check"] == "mayReview"
                && self.deny.load(Ordering::Relaxed)
            {
                Reason::Prohibited
            } else {
                Reason::Granted
            };
            Ok(ProviderReply {
                version: req.version.into(),
                digest: req.digest.into(),
                policy_revision: req.policy_revision,
                evaluator_version: req.evaluator_version.into(),
                expires: i64::MAX,
                result: reason.normalized(),
            })
        }
    }

    #[test]
    fn only_the_assigned_provider_can_authorize_a_review() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let database = dir.path().join("trial");
        let mut spec = CatalogSpec::starter(
            "shop-8",
            27,
            Engine::Cel,
            BTreeSet::from(["user/lee".into()]),
        );
        let name = "operator-installed";
        for row in &mut spec.assignments {
            if row.check == Check::MayReview
                || (row.check == Check::ParentWarehouseAccess && row.subject_type == "service")
            {
                row.binding = Binding::External {
                    config_ref: name.into(),
                    evaluator_version: "1".into(),
                };
            }
        }
        let catalog = Arc::new(Catalog::compile(
            spec,
            &BTreeMap::from([(name.into(), "1".into())]),
        )?);
        let deny = Arc::new(AtomicBool::new(true));
        let calls = Arc::new(AtomicUsize::new(0));
        let provider = Double {
            deny: deny.clone(),
            calls: calls.clone(),
            journal: database.clone(),
        };
        let mut runtime = Runtime {
            catalog: catalog.clone(),
            local: None,
            compiled: Mutex::default(),
            providers: BTreeMap::new(),
        };
        runtime.providers.insert(name.into(), Box::new(provider));
        let f = &verify_cases(CASES)?["fixture"];
        let mut a = Authority::fixture(f, Engine::Cel)?;
        a.configure_catalog(&catalog)?;
        Journal::open(&database)?.enroll(&a)?;
        let service = Coordinator::open(Settings {
            tenant: "shop-8".into(),
            profile: "management".into(),
            tls_config: PathBuf::new(),
            database,
            #[cfg(feature = "postgres")]
            postgres: None,
            directory_file: None,
            issuer: None,
            external: None,
            oversight: None,
            stock_review: None,
            directory: None,
            placement: None,
            execution: None,
            gateway_keys: None,
            verifier_keys: None,
            evidence: None,
            governance: None,
            engine: None,
            departure_key: None,
            audit_key: None,
            retirement_key: None,
            review_quorum: None,
            capture: None,
            child_rights: Default::default(),
            policy_config: None,
            active_policy: Some(runtime),
            transport: Value::Null,
        })?;
        let proposal = json!(crate::rehearsal::proposal(f)?);
        let post = |c, body| service.handle(c, "POST", "/v1alpha1/operations", body);
        assert_eq!(
            post(actor("user/ben", "requester"), proposal.clone())?.0,
            403
        );
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        let (status, reply) = post(actor("user/ana", "requester"), proposal)?;
        assert_eq!(status, 202);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        let path = format!(
            "/v1alpha1/requests/{}/decisions",
            reply["requestId"].as_str().unwrap()
        );
        let body =
            json!({"revision":reply["revision"],"digest":reply["digest"],"decision":"approve"});
        let review = || service.handle(actor("user/lee", "reviewer"), "POST", &path, body.clone());
        assert_eq!(review()?.0, 403);
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        deny.store(false, Ordering::Relaxed);
        let (status, reply) = review()?;
        assert_eq!(status, 200);
        assert_eq!(reply["status"], "approved");
        assert!(
            reply["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["check"] == "mayReview" && r["authority"] == name)
        );
        assert_eq!(calls.load(Ordering::Relaxed), 5);
        Ok(())
    }
}
