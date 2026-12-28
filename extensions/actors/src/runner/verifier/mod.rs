//! Single-server verifier. Run under the cluster administrator, either
//! separately or inside the opt-in site server. No Kubernetes credential,
//! admission key or signing key crosses into a Job.
mod admission;
mod control;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transport;
use super::*;
use crate::pods::{
    self, Controller, Ownership, Pod, Registry, Scope,
    kubernetes::{Api, Endpoint, Kubernetes, Peer, Remote, resource},
};
use admission::{Gate, Permit};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use reqwest::Method;
use serde_json::json;
use std::{
    cell::RefCell,
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

const MAP: &str = "/api/v1/namespaces/actors-system/configmaps/actors-host-evidence";
const HOOK: &str =
    "/apis/admissionregistration.k8s.io/v1/validatingwebhookconfigurations/actors-runner-guard";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    placement: Placement,
    node_uid: String,
    owner: Ownership,
    administrator: String,
    database: PathBuf,
    socket: PathBuf,
    cluster: Endpoint,
    inspector: Endpoint,
    coordinator: Endpoint,
    key_id: String,
    signing_key: PathBuf,
    verifier_keys: PathBuf,
    policy_keys: Option<PathBuf>,
    webhook: PathBuf,
    webhook_cert: PathBuf,
    webhook_key: PathBuf,
    host_config: PathBuf,
    host_probe: PathBuf,
    approved_imports: Vec<Pod>,
}

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

fn load(path: &Path) -> Result<Value> {
    read_object(&fs::File::open(path)?)
}

fn read_object(file: &fs::File) -> Result<Value> {
    let mut bytes = Vec::new();
    file.take(1_048_577).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 1_048_576, "file too large");
    Ok(crate::api::parse_object(&bytes)?)
}

fn assignments(source: &impl Api) -> Result<Vec<Assignment>> {
    let reply = source.get("/v1alpha1/assignments")?;
    let items: Vec<Assignment> = serde_json::from_value(reply["items"].clone())?;
    ensure!(
        items.len() <= 64 && reply["cursor"].is_u64(),
        "invalid assignment snapshot"
    );
    let mut attempts = std::collections::HashSet::new();
    for a in &items {
        a.validate()?;
        ensure!(attempts.insert(&a.attempt), "duplicate assignment");
    }
    Ok(items)
}

struct Signer {
    header: Header,
    key: EncodingKey,
    public: Value,
}

impl Signer {
    fn issue(
        &self,
        a: &Assignment,
        check: &str,
        pod: Option<&str>,
        mut claims: Value,
        start: i64,
    ) -> Result<String> {
        claims["iss"] = json!("litek8s.dev/site-verifier");
        claims["aud"] = json!(["litek8s.dev/actors/runner"]);
        claims["iat"] = json!(start);
        claims["nbf"] = json!(start);
        claims["exp"] = json!(start + MAX_LEASE);
        claims["check"] = json!(check);
        claims["subject"] = json!({"tenant":a.tenant,"placement":a.placement,"attempt":a.attempt,
            "generation":a.generation,"templateDigest":a.template_digest,"jobUid":a.job_uid,
            "accountUid":a.account_uid,"podUid":pod});
        if check == "management" && a.phase == Phase::Stopping {
            claims["stoppingRevision"] = json!(a.revision);
        }
        let token = encode(&self.header, &claims, &self.key)?;
        if check == "management" {
            management::snapshot(a, &token, &self.public, start)?;
        } else {
            client::guard(a, pod, check, &token, &self.public, start)?;
        }
        Ok(token)
    }
}

fn host(cfg: &Config, check: &str, pod: Option<&str>, status: &Value) -> Result<()> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| anyhow::anyhow!("entropy unavailable"))?;
    let nonce = hex::encode(random);
    let request =
        json!({"placement":cfg.placement,"check":check,"uid":pod,"status":status,"nonce":nonce});
    let mut proc = Command::new("/usr/bin/python3")
        .arg("-I")
        .arg(&cfg.host_probe)
        .arg(&cfg.host_config)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    proc.stdin
        .take()
        .context("missing host input")?
        .write_all(&serde_json::to_vec(&request)?)?;
    let start = std::time::Instant::now();
    while proc.try_wait()?.is_none() {
        if start.elapsed() > Duration::from_secs(5) {
            let _ = proc.kill();
            let _ = proc.wait();
            anyhow::bail!("host probe timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = proc.wait_with_output()?;
    ensure!(
        out.status.success() && crate::api::parse_object(&out.stdout)? == json!({"verified":nonce}),
        "host evidence incomplete"
    );
    Ok(())
}

fn approved_node(node: &Value, p: &Placement, uid: &str) -> Result<()> {
    let m = &node["metadata"];
    let an = &m["annotations"];
    // The bundled IPv4 bridge is the first usable address in the
    // worker's only Pod subnet. An unrelated private address is not
    // evidence that this node owns the enrolled endpoint.
    let cidr = node["spec"]["podCIDR"]
        .as_str()
        .context("missing Pod CIDR")?;
    let (ip, prefix) = cidr.split_once('/').context("invalid Pod CIDR")?;
    let base = u32::from(ip.parse::<std::net::Ipv4Addr>()?);
    let prefix: u32 = prefix.parse()?;
    ensure!(
        (8..=30).contains(&prefix)
            && base & (u32::MAX >> prefix) == 0
            && base.checked_add(1) == Some(u32::from(*p.bridge.ip()))
            && node["spec"]["podCIDRs"] == json!([cidr])
            && node["status"]["nodeInfo"]["operatingSystem"] == "linux",
        "unsupported network or operating system"
    );
    let mut ready = node["status"]["conditions"]
        .as_array()
        .context("missing worker status")?
        .iter()
        .filter(|item| item["type"] == "Ready");
    ensure!(
        !uid.is_empty()
            && m["name"] == p.node
            && m["uid"] == uid
            && m["deletionTimestamp"].is_null()
            && an["litek8s.dev/workload-guard-ready"] == "true"
            && (an["litek8s.dev/pod-network-profile"].is_null()
                || an["litek8s.dev/pod-network-profile"] == "builtin/builtin")
            && (an["litek8s.dev/service-dataplane"].is_null()
                || an["litek8s.dev/service-dataplane"] == "builtin")
            && node["status"]["nodeInfo"]["containerRuntimeVersion"]
                .as_str()
                .is_some_and(|s| s.starts_with("crun://"))
            && ready.next().is_some_and(|c| c["status"] == "True")
            && ready.next().is_none(),
        "worker profile unavailable"
    );
    Ok(())
}

fn discover(a: &Assignment, list: &Value) -> Result<Option<Pod>> {
    ensure!(
        list["metadata"]["continue"]
            .as_str()
            .is_none_or(str::is_empty),
        "partial Pod inventory"
    );
    let mut matches = vec![];
    for pod in list["items"].as_array().context("missing Pod inventory")? {
        let metadata = &pod["metadata"];
        let owned = metadata["ownerReferences"].as_array().is_some_and(|v| {
            v.iter().any(|r| {
                r["kind"] == "Job"
                    && (r["name"] == a.name()
                        || a.job_uid.as_ref().is_some_and(|id| r["uid"] == *id))
            })
        });
        if owned || pod["spec"]["serviceAccountName"] == a.name() {
            ensure!(
                owned
                    && a.job_uid.is_some()
                    && pod["spec"]["serviceAccountName"] == a.name()
                    && metadata["namespace"] == a.placement.namespace,
                "ambiguous owner"
            );
            matches.push(Pod {
                cluster_uid: a.placement.cluster_uid.clone(),
                namespace_uid: a.placement.namespace_uid.clone(),
                namespace: a.placement.namespace.clone(),
                name: resource(pod, "name")?,
                uid: resource(pod, "uid")?,
            });
        }
    }
    ensure!(matches.len() <= 1, "multiple candidate Pods");
    Ok(matches.pop())
}

fn redact(pod: &Value) -> Value {
    let m = &pod["metadata"];
    let mut annotations = json!({});
    for key in [
        "litek8s.dev/isolation",
        "litek8s.dev/egress-route",
        "litek8s.dev/egress-endpoint",
        "litek8s.dev/agentgateway-binding",
    ] {
        annotations[key] = m["annotations"][key].clone();
    }
    let status = &pod["status"];
    let states=status["containerStatuses"].as_array().into_iter().flatten().map(|s|{
        let state=&s["state"];
        json!({"name":s["name"],"state":{"running":state["running"].as_object().map(|_|json!({})),
            "terminated":{"exitCode":state["terminated"]["exitCode"],"finishedAt":state["terminated"]["finishedAt"]}}})
    }).collect::<Vec<_>>();
    json!({"metadata":{"namespace":m["namespace"],"name":m["name"],"uid":m["uid"],
        "ownerReferences":m["ownerReferences"],"annotations":annotations},
        "spec":pod["spec"],"status":{"phase":status["phase"],"containerStatuses":states}})
}

fn job_outcome(a: &Assignment, job: &Value) -> Option<Outcome> {
    a.verify_job(job, false).ok()?;
    let mut terminal = job["status"]["conditions"]
        .as_array()?
        .iter()
        .filter(|c| c["status"] == "True" && (c["type"] == "Complete" || c["type"] == "Failed"));
    let condition = terminal.next()?;
    if terminal.next().is_some() {
        return None;
    }
    match condition["type"].as_str()? {
        "Complete" if job["status"]["completionTime"].is_string() => Some(Outcome::Succeeded),
        "Failed" if job["status"]["completionTime"].is_null() => Some(Outcome::Failed),
        _ => None,
    }
}

struct Verifier {
    cfg: Config,
    registry: Registry<Kubernetes<Remote>>,
    source: Arc<Remote>,
    gate: Gate,
    signer: Signer,
}

impl Verifier {
    fn preflight(&self) -> Result<()> {
        let k = self.registry.adapter();
        let p = &k.placement;
        let hook = k.api.get(HOOK)?;
        let expected = load(&self.cfg.webhook)?;
        let req = &expected["webhooks"][0];
        ensure!(
            hook["webhooks"] == expected["webhooks"]
                && hook["webhooks"].as_array().is_some_and(|v| v.len() == 1)
                && req["clientConfig"]["url"] == "https://127.0.0.1:19443/validate"
                && req["failurePolicy"] == "Fail"
                && req["matchConditions"]
                    == json!([{"name":"runner","expression":format!("request.userInfo.username == '{}' && request.namespace == '{}'",pods::RUNNER,p.namespace)}])
                && req["rules"]
                    == json!([
                {"operations":["CREATE","UPDATE","DELETE"],"apiGroups":["batch"],"apiVersions":["v1"],"resources":["jobs"]},
                {"operations":["CREATE","UPDATE","DELETE"],"apiGroups":[""],"apiVersions":["v1"],"resources":["serviceaccounts"]}])
                && req["namespaceSelector"].is_null()
                && req["objectSelector"].is_null()
                && hook["metadata"]["deletionTimestamp"].is_null(),
            "admission webhook changed"
        );
        approved_node(
            &k.api.get(&format!("/api/v1/nodes/{}", p.node))?,
            p,
            &self.cfg.node_uid,
        )?;
        for (expected, group, kind, verbs) in [
            (true, "batch", "jobs", "get list watch patch create delete"),
            (true, "", "serviceaccounts", "get create delete"),
            (
                false,
                "",
                "pods",
                "create list watch get patch delete update deletecollection",
            ),
            (false, "", "pods/exec", "create"),
            (false, "", "serviceaccounts/token", "create"),
            (false, "", "secrets", "get list watch"),
            (
                false,
                "rbac.authorization.k8s.io",
                "rolebindings",
                "create patch update",
            ),
        ] {
            for verb in verbs.split_whitespace() {
                ensure!(
                    k.runner_access(&p.namespace, group, kind, "", verb)? == expected,
                    "runner scope changed"
                );
            }
        }
        Ok(())
    }

    fn observe(&mut self, a: &Assignment, list: &Value, start: i64) -> Result<(Value, Permit)> {
        let cfg = &self.cfg;
        ensure!(
            a.tenant == cfg.owner.tenant && a.placement == cfg.placement,
            "outside site enrollment"
        );
        let k = self.registry.adapter();
        let ns = &cfg.placement.namespace;
        a.verify_namespace(
            &k.api.get("/api/v1/namespaces/kube-system")?,
            &k.api.get(&format!("/api/v1/namespaces/{ns}"))?,
        )?;
        let job = k.api.call(
            Method::GET,
            &format!("/apis/batch/v1/namespaces/{ns}/jobs/{}", a.name()),
            None,
        )?;
        let sa = k.api.call(
            Method::GET,
            &format!("/api/v1/namespaces/{ns}/serviceaccounts/{}", a.name()),
            None,
        )?;
        let job_uid = job.as_ref().map(|j| resource(j, "uid")).transpose()?;
        let account = sa.as_ref().map(|s| resource(s, "uid")).transpose()?;
        let stopping = a.phase == Phase::Stopping;
        if let Some(job) = &job {
            if stopping {
                a.verify_cleanup_job(job)?;
            } else {
                a.verify_job(job, matches!(a.phase, Phase::Registered | Phase::Assigned))?;
            }
        } else {
            ensure!(stopping || a.phase == Phase::Assigned, "Job lost");
        }
        if let Some(sa) = &sa {
            a.verify_account(sa, job_uid.as_deref().context("missing Job")?)?;
        } else {
            ensure!(stopping || a.phase == Phase::Assigned, "account lost");
        }
        let mut proofs = json!({});
        let mut pods = json!([]);
        let mut check = None;
        let mut uid = None;
        let mut status = Value::Null;
        let found = discover(a, list)?;
        if let Some(p) = found {
            ensure!(
                matches!(a.phase, Phase::Starting | Phase::Ready | Phase::Stopping)
                    && a.pod_uid.as_ref().is_none_or(|v| *v == p.uid)
                    && a.pod_name.as_ref().is_none_or(|v| *v == p.name),
                "unexpected Pod"
            );
            let scope = Scope {
                cluster_uid: p.cluster_uid.clone(),
                namespace_uid: p.namespace_uid.clone(),
                namespace: p.namespace.clone(),
                kind: Controller::Job,
                name: a.name(),
                uid: job_uid.clone().context("missing Job")?,
                owner: cfg.owner.clone(),
                attempt: a.attempt.clone(),
            };
            if !stopping && a.grant_revision.is_none() {
                self.registry
                    .automatic(&Peer::Operator, p.clone(), &scope)?;
            }
            let (receipt, pod) = self.registry.snapshot(a, p)?;
            a.verify_pod(&pod)?;
            uid = Some(receipt.uid.clone());
            status = pod["status"].clone();
            if !stopping && status["phase"] == "Running" {
                ensure!(
                    status["containerStatuses"]
                        .as_array()
                        .is_some_and(|v| v.len() == 1)
                        && status["containerStatuses"][0]["state"]["running"].is_object(),
                    "agent not running"
                );
                check = Some("running");
            }
            pods = json!([{"receipt":receipt,"pod":redact(&pod)}]);
        } else if a.phase == Phase::Registered {
            check = Some("activate");
        } else if stopping && job.is_none() && sa.is_none() && a.pod_uid.is_some() {
            uid = a.pod_uid.clone();
            check = Some("destroyed");
        } else {
            ensure!(a.phase != Phase::Ready, "bound Pod missing");
        }
        if let Some(check) = check {
            host(cfg, check, uid.as_deref(), &status)?;
            let claims = if check == "destroyed" {
                json!({"stopped":true,"workspaceRemoved":true})
            } else {
                json!({"runtime":"bundled-ipv4-crun","rbac":true,"singleServer":true,"workerGuard":true,
                    "imageTrusted":true,"bridgeTls":true,"dnsRestricted":true,"noAlternateRoute":true,
                    "gatewayBinding":true,"workloadIsolated":true})
            };
            proofs[check] = json!(self.signer.issue(a, check, uid.as_deref(), claims, start)?);
        }
        let outcome = job.as_ref().and_then(|job| job_outcome(a, job));
        let cleanup = stopping
            && !a.awaiting_exit(start)
            && job.is_some()
            && ((a.grant_revision.is_some() && a.pod_uid.is_some() && uid == a.pod_uid)
                || (a.grant_revision.is_none()
                    && uid.is_none()
                    && job.as_ref().is_some_and(|j| j["spec"]["suspend"] == true)));
        proofs["management"] = json!(self.signer.issue(
            a,
            "management",
            None,
            json!({
                "runner":pods::RUNNER,"controllerAuthorized":true,"exclusiveController":true,
                "noDirectPodAccess":true,"checkedDenials":true,"revisionEnforced":true,
                "ownerAccepted":true,"cleanupAuthorized":cleanup,"pods":pods,"jobOutcome":outcome
            }),
            start
        )?);
        Ok((
            proofs,
            Permit {
                assignment: a.clone(),
                expires: start + MAX_LEASE,
                cleanup,
                job: job_uid,
                account,
            },
        ))
    }

    fn publish(&self, proofs: &Value) -> Result<()> {
        let api = &self.registry.adapter().api;
        let current = api.get(MAP)?;
        let data = serde_json::to_string(proofs)?;
        ensure!(data.len() < 1_000_000, "proof feed capacity exceeded");
        if current["data"]["proofs.json"] != data {
            let patch = json!([
                {"op":"test","path":"/metadata/uid","value":resource(&current,"uid")?},
                {"op":"test","path":"/metadata/resourceVersion","value":resource(&current,"resourceVersion")?},
                {"op":"replace","path":"/data/proofs.json","value":data}
            ]);
            api.call(Method::PATCH, MAP, Some(&patch))?
                .context("proof feed update failed")?;
        }
        Ok(())
    }

    fn tick(&mut self) -> Result<()> {
        let items = assignments(&*self.source)?;
        self.registry.adapter().assignments.replace(items.clone());
        let mut permits = HashMap::new();
        let mut feed = json!({});
        if !items.is_empty() {
            self.preflight()?;
            let start = now();
            let list = self.registry.adapter().inspector.get(&format!(
                "/api/v1/namespaces/{}/pods?limit=256",
                self.cfg.placement.namespace
            ))?;
            for a in items {
                match self.observe(&a, &list, start) {
                    Ok((proof, permit)) if permit.expires > now() + 1 => {
                        feed[&a.attempt] = proof;
                        permits.insert(a.name(), permit);
                    }
                    _ => eprintln!("withholding proof for unverifiable assignment"),
                }
            }
        }
        self.publish(&feed)?;
        *self.gate.lock().unwrap() = permits;
        Ok(())
    }
}

pub fn serve(path: &Path) -> Result<()> {
    serve_while(&fs::File::open(path)?, || true)
}

/// Host the verifier while the administrator's enrollment remains current.
/// The site server can withdraw and replace its verifier without restarting
/// the Kubernetes API. As on a standalone restart, old leases expire.
pub fn serve_while(file: &fs::File, active: impl Fn() -> bool) -> Result<()> {
    let cfg: Config = serde_json::from_value(read_object(file)?)?;
    cfg.placement.validate()?;
    ensure!(
        cfg.placement.namespace == "actors-jobs"
            && !cfg.administrator.is_empty()
            && !cfg.owner.human.is_empty()
            && cfg.owner.tenant == "shop-8"
            && identifier(&cfg.key_id),
        "invalid site enrollment"
    );
    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some(cfg.key_id.clone());
    let signer = Signer {
        header,
        key: EncodingKey::from_ec_pem(&fs::read(&cfg.signing_key)?)?,
        public: gateway::load_keys(&cfg.verifier_keys)?,
    };
    let source = Arc::new(cfg.coordinator.open()?);
    let adapter = Kubernetes {
        api: cfg.cluster.open()?,
        inspector: cfg.inspector.open()?,
        placement: cfg.placement.clone(),
        owner: cfg.owner.clone(),
        administrator: cfg.administrator.clone(),
        assignments: RefCell::default(),
        pinned: RefCell::new(cfg.approved_imports.clone()),
    };
    let registry = Registry::open(&cfg.database, adapter)?;
    let gate = Gate::default();
    let mut verifier = Verifier {
        cfg,
        registry,
        source: source.clone(),
        gate: gate.clone(),
        signer,
    };
    // Start the local withdrawal channel even while the API is offline.
    // Admission has no permits until the entire first observation succeeds.
    let _ = verifier.publish(&json!({}));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:19443"))?;
    let cert = verifier.cfg.webhook_cert.clone();
    let key = verifier.cfg.webhook_key.clone();
    let admission =
        rt.spawn(async move { admission::listen(listener, &cert, &key, gate, source).await });
    let control = control::listen(&verifier.cfg.socket)?;
    while active() {
        ensure!(!admission.is_finished(), "admission listener stopped");
        if verifier.tick().is_err() {
            verifier.registry.adapter().assignments.borrow_mut().clear();
            verifier.gate.lock().unwrap().clear();
            let _ = verifier.publish(&json!({}));
            eprintln!("site observations unavailable, permissions withdrawn");
        }
        control::service(&control, &mut verifier)?;
    }
    verifier.gate.lock().unwrap().clear();
    admission.abort();
    let _ = verifier.publish(&json!({}));
    Ok(())
}

pub use control::request;
