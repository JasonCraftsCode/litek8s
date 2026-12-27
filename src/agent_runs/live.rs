//! Explicitly trusted, namespace-approved OCI image. A projected identity
//! still requires an independent grant for this exact Job, account and Pod.
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use http_body_util::{BodyExt, Limited};
use hyper::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Operation, Owner, Run, journal::Journal, workflow::Phase};
use crate::ui::client::{Endpoint, check, enc};

pub(super) const FINALIZER: &str = "litek8s.dev/agent-result";
const APPROVED: &str = "litek8s.dev/trusted-agent-image";

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Live {
    pub image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared_gateway: bool,
    job_uid: Option<String>,
    account_uid: Option<String>,
    host_revision: Option<String>,
    image_revision: Option<String>,
    requires_image_grant: bool,
}

fn approved_image(ns: &Value, owner: &Owner) -> Result<String> {
    ensure!(ns["metadata"]["uid"] == owner.namespace_uid && ns["metadata"]["deletionTimestamp"].is_null(), "namespace changed");
    ensure!(!crate::kube::podsecurity::untrusted(Some(ns)), "trusted-oci refused in an untrusted or isolated namespace");
    let image = ns["metadata"]["annotations"][APPROVED]
        .as_str()
        .context("trusted-oci requires the namespace administrator to set litek8s.dev/trusted-agent-image")?;
    let (repository, digest) = image.split_once("@sha256:").context("trusted image must be pinned by digest")?;
    let (registry, path) = repository.split_once('/').context("explicit registry required")?;
    let (host, port) = registry.split_once(':').map_or((registry, None), |(host, port)| (host, Some(port)));
    ensure!(
        (host.contains('.') || host == "localhost" || port.is_some())
            && crate::kube::cel::lib::is_dns1123_subdomain(host).is_empty()
            && port.is_none_or(|p| p.bytes().all(|c| c.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n > 0)),
        "explicit registry with a valid host and optional port required"
    );
    ensure!(
        repository.len() <= 255
            && path.split('/').all(|part| !part.is_empty()
                && part != "."
                && part != ".."
                && part.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c)))
            && digest.len() == 64
            && digest.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "invalid trusted image"
    );
    Ok(image.into())
}

async fn approval(ep: &Endpoint, owner: &Owner) -> Result<(String, Option<String>, bool)> {
    let ns = ep.json(Method::GET, &format!("/api/v1/namespaces/{}", owner.namespace), None).await?;
    let route = ns["metadata"]["annotations"]["litek8s.dev/trusted-agent-route"].as_str();
    ensure!(route.is_none_or(|r| !r.is_empty() && r.len() <= 128 && r.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))), "invalid trusted agent route");
    let gateway = &ns["metadata"]["annotations"]["litek8s.dev/trusted-agent-gateway"];
    ensure!(gateway.is_null() || (gateway == "agentgateway" && route.is_some()), "invalid trusted agent gateway");
    Ok((approved_image(&ns, owner)?, route.map(str::to_owned), !gateway.is_null()))
}

pub(super) async fn prepare(ep: &Endpoint, run: &mut Run) -> Result<()> {
    let host_revision = if std::env::var_os("LITEK8S_HOST_TRUST").is_some() {
        Some(tokio::task::spawn_blocking(crate::trust::verify_host).await??)
    } else {
        None
    };
    let (image, route, shared_gateway) = approval(ep, &run.owner).await?;
    run.live = Some(Live {
        image,
        route,
        shared_gateway,
        job_uid: None,
        account_uid: None,
        host_revision,
        image_revision: None,
        requires_image_grant: std::env::var_os("LITEK8S_IMAGE_TRUST").is_some(),
    });
    run.grants = Value::Null;
    Ok(())
}

// The only application output that crosses the boundary. An arbitrary
// termination message may be a log excerpt or contain credentials.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Report {
    items: u32,
    errors: u32,
}

fn report(pod: &Value) -> Option<Report> {
    let statuses = pod["status"]["containerStatuses"].as_array()?;
    let state = &statuses.iter().find(|s| s["name"] == "agent")?["state"]["terminated"];
    let message = state["message"].as_str()?;
    if state["exitCode"] != 0 || message.len() > 256 {
        return None;
    }
    serde_json::from_str(message).ok()
}

fn uid(object: &Value) -> Result<&str> {
    object["metadata"]["uid"].as_str().filter(|v| !v.is_empty()).context("missing resource UID")
}

async fn get(ep: &Endpoint, path: &str) -> Result<Option<Value>> {
    let response = ep.send(Method::GET, path, None, Vec::new()).await?;
    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let bytes = response.into_body().collect().await?.to_bytes();
    check(status, &bytes)?;
    Ok(Some(serde_json::from_slice(&bytes)?))
}

// TTL and background GC may win a race with either deletion. Never
// adopt or delete a replacement just because its name is the same.
async fn delete(ep: &Endpoint, path: &str, id: &str) -> Result<()> {
    let body = json!({"apiVersion":"v1","kind":"DeleteOptions","preconditions":{"uid":id},"propagationPolicy":"Background"});
    let response = ep.send(Method::DELETE, path, Some("application/json"), serde_json::to_vec(&body)?).await?;
    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        return Ok(());
    }
    check(status, &response.into_body().collect().await?.to_bytes())
}

struct Client<'a> {
    ep: &'a Endpoint,
    journal: &'a Journal,
    jobs: String,
    accounts: String,
    pods: String,
    name: String,
}

impl<'a> Client<'a> {
    fn new(ep: &'a Endpoint, journal: &'a Journal, run: &Run) -> Self {
        let namespace = &run.owner.namespace;
        Self {
            ep,
            journal,
            jobs: format!("/apis/batch/v1/namespaces/{namespace}/jobs"),
            accounts: format!("/api/v1/namespaces/{namespace}/serviceaccounts"),
            pods: format!("/api/v1/namespaces/{namespace}/pods"),
            name: format!("agent-{}", run.attempt_id),
        }
    }

    async fn submit(&self, run: &mut Run) -> Result<()> {
        let mut template = run.template();
        // Create suspended first. A lost create reply cannot start a second
        // execution. The Job owns the account, even if the client disappears.
        let response = self.ep.send(Method::POST, &self.jobs, Some("application/json"), serde_json::to_vec(&template["job"])?).await?;
        let status = response.status();
        if status.is_client_error() && status != StatusCode::REQUEST_TIMEOUT {
            // No object to recover. A timeout or lost reply, on the other
            // hand, must keep its slot until the named Job is reconciled.
            run.phase = Phase::Failed;
            run.cleanup_pending = false;
            run.events.push("Job creation rejected".into());
            self.journal.save(run)?;
        }
        let bytes = response.into_body().collect().await?.to_bytes();
        check(status, &bytes)?;
        let job: Value = serde_json::from_slice(&bytes)?;
        let id = uid(&job)?;
        run.live.as_mut().unwrap().job_uid = Some(id.to_owned());
        self.journal.save(run)?;
        let sa = &mut template["service_account"];
        sa["metadata"]["ownerReferences"] = json!([{"apiVersion":"batch/v1","kind":"Job","name":self.name,"uid":id}]);
        let account = self.ep.json(Method::POST, &self.accounts, Some(sa)).await?;
        run.live.as_mut().unwrap().account_uid = Some(uid(&account)?.to_owned());
        self.journal.save(run)?;
        if run.live.as_ref().unwrap().requires_image_grant {
            // A new account UID cannot be granted ahead of time.
            run.phase = Phase::WaitingForApproval;
            run.events.push("waiting for a signed image grant for the new account UID".into());
            return Ok(());
        }
        self.activate(run, &job, None).await
    }

    async fn activate(&self, run: &mut Run, job: &Value, root: Option<&std::path::Path>) -> Result<()> {
        let id = uid(job)?;
        let template = run.template();
        let spec = &job["spec"];
        let pod = &spec["template"]["spec"];
        let expected = &template["job"]["spec"]["template"]["spec"];
        ensure!(
            spec["suspend"] == true
                && spec["backoffLimit"] == 0
                && spec["parallelism"] == 1
                && pod["serviceAccountName"] == self.name
                && pod["automountServiceAccountToken"] == false
                && pod["containers"].as_array().is_some_and(|c| c.len() == 1)
                && pod["containers"][0]["image"] == expected["containers"][0]["image"]
                && spec["template"]["metadata"]["annotations"]["litek8s.dev/egress-route"]
                    == template["job"]["spec"]["template"]["metadata"]["annotations"]["litek8s.dev/egress-route"]
                && pod["volumes"] == expected["volumes"]
                && pod["initContainers"].is_null()
                && pod["containers"][0]["env"].is_null()
                && pod["containers"][0]["envFrom"].is_null()
                && pod["containers"][0]["command"].is_null()
                && pod["containers"][0]["args"].is_null()
                && pod["containers"][0]["resources"] == expected["containers"][0]["resources"]
                && crate::kube::podsecurity::violations(crate::kube::podsecurity::Level::Restricted, &spec["template"]).is_empty(),
            "admission changed the trusted Job boundary"
        );
        let live = run.live.as_mut().unwrap();
        let (image, route, shared_gateway) = approval(self.ep, &run.owner).await?;
        ensure!(image == live.image && route == live.route && shared_gateway == live.shared_gateway, "trusted image or route approval changed");
        let sa = get(self.ep, &format!("{}/{}", self.accounts, self.name)).await?.context("ServiceAccount missing")?;
        ensure!(live.account_uid.as_deref() == Some(uid(&sa)?) && sa["metadata"]["deletionTimestamp"].is_null(), "ServiceAccount changed");
        if live.requires_image_grant {
            if let Some(revision) = &live.host_revision {
                ensure!(crate::trust::verify_host()? == *revision, "local host policy changed");
            }
            live.image_revision = Some(crate::kube::agent::image_trust::verify_run_image(
                root.context("LITEK8S_IMAGE_TRUST is required for this run")?,
                &run.owner.cluster_uid,
                &run.owner.namespace_uid,
                uid(&sa)?,
                &live.image,
            )?);
        }
        let remaining = run.deadline - chrono::Utc::now().timestamp();
        ensure!(remaining > 0, "deadline reached before submission");
        // The Job controller may update status while the account is being
        // created. Fence the UID and suspension without racing status writes.
        let patch = json!([
            {"op":"test","path":"/metadata/uid","value":id},
            {"op":"test","path":"/spec/suspend","value":true},
            {"op":"test","path":"/spec/template","value":spec["template"]},
            {"op":"replace","path":"/spec/activeDeadlineSeconds","value":remaining},
            {"op":"replace","path":"/spec/suspend","value":false}
        ]);
        self.ep.json_typed(Method::PATCH, &format!("{}/{}", self.jobs, self.name), "application/json-patch+json", Some(&patch)).await?;
        run.phase = Phase::Queued;
        run.events.push("trusted Job submitted".into());
        Ok(())
    }

    async fn current(&self, run: &Run) -> Result<Option<Value>> {
        let job = get(self.ep, &format!("{}/{}", self.jobs, self.name)).await?;
        if let Some(job) = &job {
            ensure!(
                job["metadata"]["annotations"]["litek8s.dev/run-id"] == run.run_id
                    && job["metadata"]["annotations"]["litek8s.dev/attempt-id"] == run.attempt_id
                    && run.live.as_ref().unwrap().job_uid.as_deref().is_none_or(|id| job["metadata"]["uid"] == id),
                "refusing a replacement Job"
            );
        }
        Ok(job)
    }

    async fn pods(&self, job_uid: &str) -> Result<Vec<Value>> {
        let path = format!("{}?labelSelector={}", self.pods, enc(&format!("job-name={}", self.name)));
        let list = self.ep.json(Method::GET, &path, None).await?;
        let items = list["items"].as_array().context("missing Pod list")?;
        Ok(items
            .iter()
            .filter(|p| {
                p["metadata"]["ownerReferences"]
                    .as_array()
                    .is_some_and(|refs| refs.iter().any(|r| r["controller"] == true && r["kind"] == "Job" && r["uid"] == job_uid))
            })
            .cloned()
            .collect())
    }

    async fn logs(&self, run: &Run) -> Result<Value> {
        let mut lines = run.events.clone();
        if let Some(id) = &run.live.as_ref().unwrap().job_uid
            && run.cleanup_pending
        {
            for p in self.pods(id).await?.iter().take(2) {
                let name = enc(p["metadata"]["name"].as_str().context("missing pod name")?);
                let path = format!("{}/{name}/log?container=agent&tailLines=32&limitBytes=4096", self.pods);
                let resp = self.ep.send(Method::GET, &path, None, Vec::new()).await?;
                if resp.status().is_success() {
                    let data = Limited::new(resp.into_body(), 4096)
                        .collect()
                        .await
                        .map_err(|_| anyhow::anyhow!("log size limit exceeded"))?
                        .to_bytes();
                    lines.extend(String::from_utf8_lossy(&data).lines().take(32).map(|line| redact(line).to_owned()));
                } else {
                    lines.push("container logs unavailable".into());
                }
            }
        }
        Ok(json!({"run_id":run.run_id,"lines":lines}))
    }

    async fn cleanup(&self, run: &mut Run, job: Option<&Value>) -> Result<()> {
        let path = format!("{}/{}", self.jobs, self.name);
        if let Some(job) = job {
            let id = uid(job)?;
            if let Some(index) = job["metadata"]["finalizers"].as_array().and_then(|v| v.iter().position(|f| f == FINALIZER)) {
                let field = format!("/metadata/finalizers/{index}");
                let patch = json!([
                    {"op":"test","path":"/metadata/uid","value":id},
                    {"op":"test","path":field,"value":FINALIZER},
                    {"op":"remove","path":field},
                ]);
                self.ep.json_typed(Method::PATCH, &path, "application/json-patch+json", Some(&patch)).await?;
            }
            if job["metadata"]["deletionTimestamp"].is_null() {
                delete(self.ep, &path, id).await?;
            }
        }
        let live = run.live.as_ref().unwrap();
        if self.current(run).await?.is_some() {
            return Ok(());
        }
        if let Some(id) = &live.job_uid
            && !self.pods(id).await?.is_empty()
        {
            return Ok(());
        }
        let path = format!("{}/{}", self.accounts, self.name);
        if let Some(sa) = get(self.ep, &path).await? {
            let id = uid(&sa)?;
            let owned = match &live.account_uid {
                Some(expected) => expected == id,
                None => live.job_uid.as_deref().is_some_and(|job_uid| {
                    sa["metadata"]["ownerReferences"].as_array().is_some_and(|refs| {
                        refs.iter()
                            .any(|r| r["kind"] == "Job" && r["apiVersion"] == "batch/v1" && r["name"] == self.name && r["uid"] == job_uid)
                    })
                }),
            };
            ensure!(owned, "refusing a replacement ServiceAccount");
            delete(self.ep, &path, id).await?;
            if get(self.ep, &path).await?.is_some() {
                return Ok(());
            }
        }
        run.cleanup_pending = false;
        run.events.push("Job, Pods and ServiceAccount removed".into());
        Ok(())
    }

    async fn reconcile(&self, run: &mut Run, op: &Operation) -> Result<Value> {
        use Operation::*;
        match op {
            Start(_) => {
                self.submit(run).await?;
                self.journal.save(run)?;
                return Ok(run.status());
            }
            Retry { .. } | Approve { .. } => bail!("trusted Jobs cannot retry or dispatch external actions"),
            Template { .. } => return Ok(run.template()),
            Logs { .. } => return self.logs(run).await,
            Export { .. } => return run.export(),
            Step { attempt_id, .. } => ensure!(*attempt_id == run.attempt_id, "stale attempt"),
            Cancel { .. } => {
                run.cancel();
                self.journal.save(run)?;
            }
            Status { .. } => {}
        }
        if !run.cleanup_pending {
            return Ok(run.status());
        }
        let job = self.current(run).await?;
        if let Some(job) = &job {
            run.live.as_mut().unwrap().job_uid = Some(uid(job)?.into());
            if run.phase == Phase::WaitingForApproval
                && job["spec"]["suspend"] == true
                && chrono::Utc::now().timestamp() < run.deadline
                && job["metadata"]["deletionTimestamp"].is_null()
            {
                if matches!(op, Step { .. }) {
                    let root = std::env::var_os("LITEK8S_IMAGE_TRUST").map(std::path::PathBuf::from);
                    self.activate(run, job, root.as_deref()).await?;
                    self.journal.save(run)?;
                }
                return Ok(run.status());
            }
        }
        if run.phase == Phase::Cancelling {
            if !matches!(op, Status { .. }) {
                self.cleanup(run, job.as_ref()).await?;
                if !run.cleanup_pending {
                    run.phase = Phase::Cancelled;
                    run.record(json!({"run_id":run.run_id, "attempt_id":run.attempt_id,"phase":run.phase,
                        "job_uid":run.live.as_ref().unwrap().job_uid,"image":run.live.as_ref().unwrap().image}));
                }
                self.journal.save(run)?;
            }
            return Ok(run.status());
        }
        if !run.terminal() {
            let phase = job_phase(job.as_ref(), run.deadline, chrono::Utc::now().timestamp());
            if phase != run.phase {
                run.phase = phase;
                run.events.push(format!("Job {phase:?}"));
            }
            if run.terminal() {
                let output = if phase == Phase::Succeeded {
                    let id = uid(job.as_ref().context("missing completed Job")?)?;
                    self.pods(id).await?.iter().find_map(report)
                } else {
                    None
                };
                run.record(json!({"run_id":run.run_id,"attempt_id":run.attempt_id,"phase":phase,"output":output,
                    "image":run.live.as_ref().unwrap().image,"job_uid":run.live.as_ref().unwrap().job_uid,
                    "succeeded":job.as_ref().and_then(|j| j["status"]["succeeded"].as_u64()).unwrap_or(0),
                    "failed":job.as_ref().and_then(|j| j["status"]["failed"].as_u64()).unwrap_or(0)}));
            }
            self.journal.save(run)?;
        }
        if run.terminal() && !matches!(op, Status { .. }) {
            self.cleanup(run, job.as_ref()).await?;
            self.journal.save(run)?;
        }
        Ok(run.status())
    }
}

fn redact(line: &str) -> &str {
    match line {
        "agent: started" | "agent: finished" | "agent: failed" => line,
        _ => "[redacted]",
    }
}

fn job_phase(job: Option<&Value>, deadline: i64, now: i64) -> Phase {
    let Some(job) = job else { return Phase::Failed };
    for condition in job["status"]["conditions"].as_array().into_iter().flatten().filter(|c| c["status"] == "True") {
        match condition["type"].as_str() {
            Some("Complete") => return Phase::Succeeded,
            Some("Failed") if condition["reason"] == "DeadlineExceeded" => return Phase::Expired,
            Some("Failed") => return Phase::Failed,
            _ => {}
        }
    }
    if now >= deadline {
        Phase::Expired
    } else if job["spec"]["suspend"] == true || !job["metadata"]["deletionTimestamp"].is_null() {
        Phase::Failed
    } else if job["status"]["active"].as_u64().unwrap_or(0) > 0 {
        Phase::Running
    } else {
        Phase::Queued
    }
}

pub(super) async fn execute(ep: &Endpoint, journal: &Journal, mut run: Run, op: &Operation) -> Result<Value> {
    let client = Client::new(ep, journal, &run);
    let context = format!("trusted run {}, attempt {} (check status before cleanup)", run.run_id, run.attempt_id);
    tokio::time::timeout(Duration::from_secs(30), client.reconcile(&mut run, op))
        .await
        .context("Job API timeout")
        .and_then(|r| r)
        .context(context)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::{ApiState, serve_listener};
    use std::sync::Arc;
    use tokio::net::TcpListener;

    #[test]
    fn termination_output_is_limited_to_declared_counts() {
        let pod = |message: &str| json!({"status":{"containerStatuses":[{"name":"agent","state":{"terminated":{"exitCode":0,"message":message}}}]}});
        assert_eq!(report(&pod(r#"{"items":7,"errors":2}"#)).unwrap().items, 7);
        assert!(report(&pod(r#"{"items":7,"errors":2,"token":"secret"}"#)).is_none());
        assert!(report(&pod("arbitrary logs")).is_none());
    }

    #[tokio::test]
    async fn trusted_job_persists_completion_before_cleanup_and_never_mounts_tokens() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?.to_string();
        let state = Arc::new(ApiState::open(None, address.clone(), false)?);
        tokio::spawn(serve_listener(state.clone(), listener));
        let ep = Endpoint::parse_http(&format!("http://{address}"), None)?;
        let options = || serde_json::from_value(json!({"profile":"trusted-oci"})).unwrap();
        let request = Operation::Start(options());
        let owner = super::super::authorize(&ep, "default", &request).await?;
        let mut ns = state.get_object("", "namespaces", "", "default").unwrap();
        assert!(approved_image(&ns, &owner).is_err());
        ns["metadata"]["annotations"][APPROVED] = json!("example.invalid/agent:latest");
        assert!(approved_image(&ns, &owner).is_err());
        ns["metadata"]["annotations"][APPROVED] = json!(format!("example.invalid/agent@sha256:{}", "a".repeat(64)));
        for (repository, valid) in [("team/demo", false), ("registry.example:5000/a", true), ("localhost:70000/a", false)] {
            let mut candidate = ns.clone();
            candidate["metadata"]["annotations"][APPROVED] = json!(format!("{repository}@sha256:{}", "a".repeat(64)));
            assert_eq!(approved_image(&candidate, &owner).is_ok(), valid);
        }
        let mut untrusted = ns.clone();
        untrusted["metadata"]["labels"]["litek8s.dev/isolation"] = json!("untrusted");
        assert!(approved_image(&untrusted, &owner).is_err());
        state.update_object("", "namespaces", ns).unwrap();
        let root = tempfile::tempdir()?;
        let journal = Journal::open(root.path(), &owner)?;
        let now = chrono::Utc::now().timestamp();
        let mut rejected = Run::new(owner.clone(), &options(), now)?;
        prepare(&ep, &mut rejected).await?;
        journal.enqueue(&rejected, now)?;
        let mut client = Client::new(&ep, &journal, &rejected);
        client.jobs = "/apis/batch/v1/namespaces/default/nonexistent".into();
        assert!(client.submit(&mut rejected).await.is_err());
        let failed = journal.load(&owner, &rejected.run_id)?;
        assert_eq!(failed.phase, Phase::Failed);
        assert!(!failed.cleanup_pending);
        for expected in ["succeeded", "expired", "cancelled"] {
            let now = chrono::Utc::now().timestamp();
            let mut run = Run::new(owner.clone(), &options(), now)?;
            prepare(&ep, &mut run).await?;
            run.live.as_mut().unwrap().requires_image_grant = expected == "succeeded";
            journal.enqueue(&run, now)?;
            let id = run.run_id.clone();
            let attempt = run.attempt_id.clone();
            let name = format!("agent-{attempt}");
            let started = execute(&ep, &journal, run, &request).await?;
            assert_eq!(started["runtime"], "trusted-oci");
            assert!(started["operation"].is_null());
            if expected == "succeeded" {
                let mut waiting = journal.load(&owner, &id)?;
                let client = Client::new(&ep, &journal, &waiting);
                let job = client.current(&waiting).await?.unwrap();
                assert_eq!(job["spec"]["suspend"], true);
                assert_eq!(waiting.phase, Phase::WaitingForApproval);
                assert!(client.activate(&mut waiting, &job, None).await.is_err());
                let approved = waiting.live.as_ref().unwrap();
                let (repository, digest) = approved.image.split_once('@').unwrap();
                let mut grant = json!({"cluster":owner.cluster_uid,"namespace_uid":owner.namespace_uid,
                    "service_account_uid":"replaced","repository":repository,"digest":digest,"revision":"one","expires":now+300});
                let account_uid = approved.account_uid.clone().unwrap();
                let policy =
                    |grant: &Value| crate::trust::tests::signed(root.path(), json!({"revision":"one","expires":now+300,"grants":[grant]}));
                assert!(client.activate(&mut waiting, &job, Some(&policy(&grant)?)).await.is_err());
                grant["service_account_uid"] = json!(account_uid);
                client.activate(&mut waiting, &job, Some(&policy(&grant)?)).await?;
                assert_eq!(waiting.live.as_ref().unwrap().image_revision.as_deref(), Some("one"));
                journal.save(&waiting)?;
            }
            let mut job = state.get_object("batch", "jobs", "default", &name).unwrap();
            let pod = &job["spec"]["template"]["spec"];
            assert_eq!(job["spec"]["suspend"], false);
            assert_eq!(job["metadata"]["finalizers"], json!([FINALIZER]));
            assert_eq!(pod["automountServiceAccountToken"], false);
            assert_eq!(pod["volumes"].as_array().unwrap().len(), 1);
            assert!(pod["volumes"][0]["emptyDir"].is_object());
            assert!(!job.to_string().contains("egress-route"));
            let sa = state.get_object("", "serviceaccounts", "default", &name).unwrap();
            assert_eq!(sa["automountServiceAccountToken"], false);
            assert_eq!(sa["metadata"]["ownerReferences"][0]["uid"], job["metadata"]["uid"]);
            let load = || journal.load(&owner, &id);
            let status = Operation::Status { run_id: id.clone() };
            job["status"] = json!({"active":1});
            state.update_status("batch", "jobs", job).unwrap();
            assert_eq!(execute(&ep, &journal, load()?, &status).await?["phase"], "running");
            if expected == "cancelled" {
                // Delay deletion behind an unrelated finalizer. Simulate
                // losing the account create response before saving its UID.
                let mut pending = load()?;
                pending.live.as_mut().unwrap().account_uid = None;
                journal.save(&pending)?;
                let path = format!("/apis/batch/v1/namespaces/default/jobs/{name}");
                ep.json_typed(
                    Method::PATCH,
                    &path,
                    "application/merge-patch+json",
                    Some(&json!({"metadata":{"finalizers":[FINALIZER,"example.org/hold"]}})),
                )
                .await?;
                let cancel = Operation::Cancel { run_id: id.clone() };
                for op in [&cancel, &Operation::Step { run_id: id.clone(), attempt_id: attempt.clone() }] {
                    let checks = super::super::permissions(op, "alice", Some(&pending))?;
                    assert!(checks.contains(&("batch", "jobs", "patch", "")));
                    assert!(!checks.iter().any(|c| c.2 == "create"));
                }
                let result = execute(&ep, &journal, load()?, &cancel).await?;
                assert_eq!(result["phase"], "cancelling");
                assert_eq!(result["cleanup_pending"], true);
                assert_eq!(execute(&ep, &journal, load()?, &status).await?["phase"], "cancelling");
                assert!(load()?.export().is_err());
                let held = get(&ep, &path).await?.unwrap();
                assert_eq!(held["metadata"]["finalizers"], json!(["example.org/hold"]));
                ep.json_typed(Method::PATCH, &path, "application/merge-patch+json", Some(&json!({"metadata":{"finalizers":[]}}))).await?;
            } else {
                let mut job = state.get_object("batch", "jobs", "default", &name).unwrap();
                job["status"] = if expected == "expired" {
                    json!({"conditions":[{"type":"Failed","status":"True","reason":"DeadlineExceeded"}]})
                } else {
                    json!({"succeeded":1,"conditions":[{"type":"Complete","status":"True"}]})
                };
                state.update_status("batch", "jobs", job).unwrap();
                let result = execute(&ep, &journal, load()?, &status).await?;
                assert_eq!(result["phase"], expected);
                assert!(result["manifest"]["sha256"].is_string());
                assert_eq!(result["cleanup_pending"], true);
            }
            let step = Operation::Step { run_id: id.clone(), attempt_id: attempt };
            let result = execute(&ep, &journal, load()?, &step).await?;
            assert_eq!(result["cleanup_pending"], false);
            assert!(state.get_object("batch", "jobs", "default", &name).is_none());
            assert!(state.get_object("", "serviceaccounts", "default", &name).is_none());
            assert_eq!(load()?.export()?["phase"], expected);
        }
        for _ in 0..2 {
            let mut stale = Run::new(owner.clone(), &options(), now - 1000)?;
            prepare(&ep, &mut stale).await?;
            stale.phase = Phase::Expired;
            journal.save(&stale)?;
        }
        assert!(journal.enqueue(&Run::new(owner.clone(), &options(), now)?, now).is_err());
        assert_eq!(redact("agent: started"), "agent: started");
        assert_eq!(redact("agent: started token=secret"), "[redacted]");
        Ok(())
    }
}
