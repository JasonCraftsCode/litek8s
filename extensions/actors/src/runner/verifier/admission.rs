//! Loopback validating admission. Only the API server's runner requests
//! select this webhook. It has no administrative or mutation routes.
use super::*;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    routing::post,
};
use hyper::server::conn::http1;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::{net::TcpListener, task::JoinSet, time::timeout};
use tokio_rustls::TlsAcceptor;

pub(super) struct Permit {
    pub assignment: Assignment,
    pub expires: i64,
    pub cleanup: bool,
    pub job: Option<String>,
    pub account: Option<String>,
}

pub(super) type Gate = Arc<Mutex<HashMap<String, Permit>>>;

impl Permit {
    fn authorize(&self, r: &Value, live: &Assignment, now: i64) -> Result<()> {
        let a = &self.assignment;
        ensure!(
            r["userInfo"]["username"] == pods::RUNNER
                && r["namespace"] == a.placement.namespace
                && r["name"] == a.name()
                && r["subResource"].as_str().unwrap_or("").is_empty()
                && r["resource"]["version"] == "v1"
                && r["dryRun"] == false
                && now < self.expires
                && !a.awaiting_exit(now),
            "invalid runner admission"
        );
        let old = &r["oldObject"];
        let new = &r["object"];
        let group = r["resource"]["group"].as_str();
        let op = r["operation"].as_str();
        let kind = r["resource"]["resource"].as_str();
        ensure!(
            live == a
                || (a.phase == Phase::Registered
                    && live.phase == Phase::Starting
                    && live.revision == a.revision + 1
                    && live.attempt == a.attempt
                    && live.job_uid == a.job_uid
                    && live.account_uid == a.account_uid
                    && live.tenant == a.tenant
                    && live.template_digest == a.template_digest
                    && live.generation == a.generation),
            "assignment changed"
        );
        ensure!(
            a.phase == Phase::Stopping || a.deadline > now,
            "expired assignment"
        );
        match (group, kind, op, a.phase) {
            (Some("batch"), Some("jobs"), Some("CREATE"), Phase::Assigned) => {
                ensure!(
                    self.job.is_none() && self.account.is_none() && old.is_null(),
                    "Job already exists"
                );
                a.verify_job(new, true)?;
            }
            (Some(""), Some("serviceaccounts"), Some("CREATE"), Phase::Assigned) => {
                ensure!(
                    self.account.is_none() && old.is_null(),
                    "account already exists"
                );
                a.verify_account(new, self.job.as_deref().context("unseen Job")?)?;
            }
            (Some("batch"), Some("jobs"), Some("UPDATE"), Phase::Registered | Phase::Starting) => {
                ensure!(live.phase == Phase::Starting, "activation not acknowledged");
                a.verify_job(old, true)?;
                a.verify_job(new, false)?;
                let duration = new["spec"]["activeDeadlineSeconds"]
                    .as_i64()
                    .context("missing deadline")?;
                ensure!(duration <= a.deadline - now + 1, "extended activation");
                let mut expected = old["spec"].clone();
                expected["suspend"] = json!(false);
                expected["activeDeadlineSeconds"] = json!(duration);
                ensure!(new["spec"] == expected, "unexpected activation change");
            }
            (Some("batch"), Some("jobs"), Some("UPDATE" | "DELETE"), Phase::Stopping) => {
                a.owned(old)?;
                ensure!(
                    self.cleanup && Some(resource(old, "uid")?) == self.job,
                    "unapproved cleanup"
                );
                if op == Some("UPDATE") {
                    a.owned(new)?;
                    ensure!(
                        old["metadata"]["finalizers"] == a.job()["metadata"]["finalizers"]
                            && new["metadata"]["finalizers"].is_null()
                            && new["spec"] == old["spec"]
                            && new["metadata"]["uid"] == old["metadata"]["uid"],
                        "unexpected cleanup mutation"
                    );
                }
            }
            (Some(""), Some("serviceaccounts"), Some("DELETE"), Phase::Stopping) => {
                ensure!(
                    self.cleanup && Some(resource(old, "uid")?) == self.account,
                    "different account"
                );
                a.verify_account(old, self.job.as_deref().context("missing Job")?)?;
            }
            _ => anyhow::bail!("operation outside assignment"),
        }
        if kind == Some("jobs") {
            for obj in [new, old].into_iter().filter(|obj| !obj.is_null()) {
                // Do not allow mutable parentage, other deletion schedules or
                // alternate templates even if a runner credential is stolen.
                ensure!(
                    obj["metadata"]["ownerReferences"].is_null()
                        && obj["spec"]
                            .as_object()
                            .context("missing Job")?
                            .keys()
                            .all(|k| k == "selector" || a.job()["spec"].get(k).is_some()),
                    "unexpected Job fields"
                );
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
struct StateData {
    gate: Gate,
    source: Arc<Remote>,
}

async fn review(State(state): State<StateData>, body: axum::body::Bytes) -> Json<Value> {
    let review = crate::api::parse_object(&body).unwrap_or_default();
    let req = &review["request"];
    let uid = req["uid"].clone();
    let allowed = tokio::task::spawn_blocking(move || -> Result<()> {
        ensure!(
            review["apiVersion"] == "admission.k8s.io/v1" && review["kind"] == "AdmissionReview",
            "invalid review"
        );
        let req = &review["request"];
        let name = req["name"].as_str().context("missing name")?;
        let attempt = name.strip_prefix("agent-").context("unassigned")?;
        let live = assignments(&*state.source)?
            .into_iter()
            .find(|a| a.attempt == attempt)
            .context("assignment lost")?;
        state
            .gate
            .lock()
            .unwrap()
            .get(name)
            .context("no current permit")?
            .authorize(req, &live, now())
    })
    .await
    .is_ok_and(|v| v.is_ok());
    Json(
        json!({"apiVersion":"admission.k8s.io/v1","kind":"AdmissionReview",
        "response":{"uid":uid,"allowed":allowed}}),
    )
}

pub(super) async fn listen(
    listener: TcpListener,
    cert: &Path,
    key: &Path,
    gate: Gate,
    source: Arc<Remote>,
) -> Result<()> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let tls = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(
            CertificateDer::pem_file_iter(cert)?.collect::<Result<Vec<_>, _>>()?,
            PrivateKeyDer::from_pem_file(key)?,
        )?;
    let tls = TlsAcceptor::from(Arc::new(tls));
    let router = Router::new()
        .route("/validate", post(review))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(StateData { gate, source });
    let mut pending = JoinSet::new();
    loop {
        let (stream, peer) = listener.accept().await?;
        while pending.try_join_next().is_some() {}
        if !peer.ip().is_loopback() || pending.len() >= 16 {
            continue;
        }
        let (tls, router) = (tls.clone(), router.clone());
        pending.spawn(async move {
            let _ = timeout(Duration::from_secs(4), async move {
                let stream = tls.accept(stream).await?;
                http1::Builder::new()
                    .keep_alive(false)
                    .max_headers(24)
                    .serve_connection(TokioIo::new(stream), TowerToHyperService::new(router))
                    .await?;
                anyhow::Ok(())
            })
            .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::tests::{admitted_job, request};
    #[test]
    fn activation_needs_matching_live_assignment_and_expiring_permit() -> Result<()> {
        let db = rusqlite::Connection::open_in_memory()?;
        Queue::migrate(&db)?;
        let mut a: Assignment =
            serde_json::from_value(Queue::enqueue(&db, "tenant", request(), 1000)?)?;
        a.phase = Phase::Registered;
        a.job_uid = Some("j".into());
        a.account_uid = Some("sa".into());
        let mut live = a.clone();
        live.phase = Phase::Starting;
        live.revision += 1;
        let mut permit = Permit {
            assignment: a.clone(),
            expires: 1010,
            job: a.job_uid.clone(),
            account: a.account_uid.clone(),
            cleanup: false,
        };
        let mut r = json!({"resource":{"version":"v1","resource":"jobs","group":"batch"},"name":a.name(),
            "namespace":a.placement.namespace,"operation":"UPDATE","userInfo":{"username":pods::RUNNER},"dryRun":false,
            "oldObject":admitted_job(&a),"object":admitted_job(&a)});
        r["object"]["spec"]["suspend"] = json!(false);
        r["object"]["spec"]["activeDeadlineSeconds"] = json!(599);
        permit.authorize(&r, &live, 1001)?;
        assert!(permit.authorize(&r, &a, 1001).is_err());
        assert!(permit.authorize(&r, &live, 1010).is_err());
        r["object"]["spec"]["ttlSecondsAfterFinished"] = json!(0);
        assert!(permit.authorize(&r, &live, 1001).is_err());
        live.phase = Phase::Stopping;
        r["operation"] = json!("DELETE");
        r["object"] = Value::Null;
        assert!(permit.authorize(&r, &live, 1001).is_err());
        permit.assignment = live.clone();
        assert!(permit.authorize(&r, &live, 1001).is_err());
        permit.cleanup = true;
        permit.authorize(&r, &live, 1001)?;
        r["oldObject"]["metadata"]["uid"] = json!("replacement");
        assert!(permit.authorize(&r, &live, 1001).is_err());
        Ok(())
    }
}
