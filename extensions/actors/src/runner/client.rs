//! In-cluster kube-rs transport. No ambient kubeconfig, inherited proxy,
//! automatic mutation retries, watches per actor or provider access.
use super::{queue::Event, reconcile::Site, *};
use futures_util::StreamExt;
use http::{Method, Request, StatusCode};
use http_body_util::{BodyExt, Limited};
use reqwest::{Certificate, Client, Identity};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    fs,
    time::{sleep, timeout},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    tenant: String,
    placement: Placement,
    coordinator: Endpoint,
    verifier_keys: PathBuf,
    evidence: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    url: String,
    ca: PathBuf,
    identity: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    cursor: i64,
    items: Vec<Assignment>,
}

struct Live {
    config: Config,
    kube: kube::Client,
    client: Client,
}

impl Live {
    async fn open(path: &Path) -> Result<Self> {
        let config: Config = serde_json::from_slice(&fs::read(path).await?)?;
        config.placement.validate()?;
        let ep = &config.coordinator;
        let url = reqwest::Url::parse(&ep.url)?;
        ensure!(
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path() == "/",
            "invalid coordinator origin"
        );
        let client = Client::builder()
            .https_only(true)
            .http1_only()
            .tls_version_min(reqwest::tls::Version::TLS_1_3)
            .no_proxy()
            .timeout(Duration::from_secs(4))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .tls_certs_only(Certificate::from_pem_bundle(&fs::read(&ep.ca).await?)?)
            .identity(Identity::from_pem(&fs::read(&ep.identity).await?)?)
            .build()?;
        let mut settings = kube::Config::incluster_dns()?;
        settings.default_retry = false;
        settings.connect_timeout = Some(Duration::from_secs(3));
        let kube = kube::Client::try_from(settings)?;
        Ok(Self {
            config,
            kube,
            client,
        })
    }

    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        data: Option<Value>,
    ) -> Result<T> {
        let url = format!(
            "{}/v1alpha1/{path}",
            self.config.coordinator.url.trim_end_matches('/')
        );
        let req = if let Some(data) = data {
            self.client.post(url).json(&data)
        } else {
            self.client.get(url)
        };
        let mut res = req.send().await?.error_for_status()?;
        ensure!(
            res.status() == StatusCode::OK,
            "unexpected coordinator response"
        );
        let mut buf = Vec::new();
        while let Some(chunk) = res.chunk().await? {
            ensure!(
                buf.len() + chunk.len() <= 256 * 1024,
                "large coordinator response"
            );
            buf.extend_from_slice(&chunk);
        }
        Ok(serde_json::from_slice(&buf)?)
    }

    async fn step(&self) -> Result<bool> {
        // A full, bounded snapshot also recovers from a lost cursor or 410.
        let snap: Snapshot = self.call("assignments", None).await?;
        ensure!(
            snap.cursor >= 0 && snap.items.len() <= 64,
            "invalid assignment snapshot"
        );
        let active = !snap.items.is_empty();
        futures_util::stream::iter(snap.items)
            .for_each_concurrent(4, |a| async move {
                if a.tenant != self.config.tenant || a.placement != self.config.placement {
                    eprintln!("assignment outside enrolled placement");
                    return;
                }
                if !matches!(
                    timeout(Duration::from_secs(8), a.reconcile(self)).await,
                    Ok(Ok(()))
                ) {
                    // Transient outages leave creates recoverable. Refuse lease
                    // renewal. Never log raw API errors, evidence or Pod data.
                    eprintln!("assignment reconciliation incomplete");
                }
            })
            .await;
        Ok(active)
    }
}

impl Site for Live {
    fn now(&self) -> i64 {
        time::OffsetDateTime::now_utc().unix_timestamp()
    }

    async fn report(&self, a: &Assignment, event: Event) -> Result<Assignment> {
        let path = format!("attempts/{}/observations", a.attempt);
        self.call(
            &path,
            Some(serde_json::to_value(a.report(event, self.now()))?),
        )
        .await
    }

    async fn kube(&self, method: Method, path: &str, body: Value) -> Result<Option<Value>> {
        let data = if body.is_null() {
            vec![]
        } else {
            serde_json::to_vec(&body)?
        };
        let content = if method == Method::PATCH {
            "application/json-patch+json"
        } else {
            "application/json"
        };
        let request = Request::builder()
            .method(method.clone())
            .uri(path)
            .header("content-type", content)
            .body(kube::client::Body::from(data))?;
        let response = self.kube.send(request).await?;
        if response.status() == StatusCode::NOT_FOUND
            && matches!(method, Method::GET | Method::DELETE)
        {
            return Ok(None);
        }
        ensure!(response.status().is_success(), "Kubernetes request failed");
        let bytes = Limited::new(response.into_body(), 4 * 1024 * 1024)
            .collect()
            .await
            .map_err(|_| anyhow::anyhow!("Kubernetes response unavailable"))?
            .to_bytes();
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    async fn denials(&self, namespace: &str) -> Result<()> {
        // Read only the status of named negative probes. A successful
        // response or 404 means the authorizer allowed the request.
        for path in [
            format!("/api/v1/namespaces/{namespace}/pods/actors-denial-probe"),
            format!("/api/v1/namespaces/{namespace}/secrets/actors-denial-probe"),
            format!(
                "/apis/rbac.authorization.k8s.io/v1/namespaces/{namespace}/roles/actors-denial-probe"
            ),
            "/apis/batch/v1/namespaces/actors-system/jobs/actors-denial-probe".to_owned(),
        ] {
            let req = Request::get(path).body(kube::client::Body::from(Vec::new()))?;
            ensure!(
                self.kube.send(req).await?.status() == StatusCode::FORBIDDEN,
                "expected access denial"
            );
        }
        Ok(())
    }
    async fn management(&self, a: &Assignment) -> Result<management::Management> {
        let keys = serde_json::from_slice(&fs::read(&self.config.verifier_keys).await?)?;
        let evidence: Value = serde_json::from_slice(&fs::read(&self.config.evidence).await?)?;
        let token = evidence[&a.attempt]["management"]
            .as_str()
            .context("missing management proof")?;
        management::snapshot(a, token, &keys, self.now())
    }

    async fn guard(&self, a: &Assignment, pod: Option<&str>, check: &str) -> Result<i64> {
        // Refresh both trust roots and evidence even on a cache hit. The
        // operator verifier is separate from any data supplied by the Job.
        let keys = serde_json::from_slice(&fs::read(&self.config.verifier_keys).await?)?;
        let evidence: Value = serde_json::from_slice(&fs::read(&self.config.evidence).await?)?;
        let token = evidence[&a.attempt][check]
            .as_str()
            .context("no host evidence")?;
        guard(a, pod, check, token, &keys, self.now())
    }
}

pub(super) fn guard(
    a: &Assignment,
    pod: Option<&str>,
    check: &str,
    token: &str,
    keys: &Value,
    now: i64,
) -> Result<i64> {
    let c = guard_claims(a, pod, check, token, keys, now)?;
    c["exp"].as_i64().context("missing host evidence expiry")
}

pub(super) fn guard_claims(
    a: &Assignment,
    pod: Option<&str>,
    check: &str,
    token: &str,
    keys: &Value,
    now: i64,
) -> Result<Value> {
    let c = gateway::signed(
        token,
        keys,
        "litek8s.dev/site-verifier",
        "litek8s.dev/actors/runner",
        now,
        30,
    )?;
    ensure!(
        c["subject"]
            == json!({"tenant":a.tenant,"placement":a.placement,"attempt":a.attempt,"generation":a.generation,
        "templateDigest":a.template_digest,"jobUid":a.job_uid,"accountUid":a.account_uid,"podUid":pod})
            && c["check"] == check,
        "host evidence binding mismatch"
    );
    if check == "destroyed" {
        ensure!(
            c["stopped"] == true && c["workspaceRemoved"] == true,
            "containment unconfirmed"
        );
    } else {
        ensure!(
            matches!(check, "activate" | "running")
                && c["runtime"] == "bundled-ipv4-crun"
                && [
                    "rbac",
                    "singleServer",
                    "workerGuard",
                    "imageTrusted",
                    "bridgeTls",
                    "dnsRestricted",
                    "noAlternateRoute",
                    "gatewayBinding",
                    "workloadIsolated"
                ]
                .iter()
                .all(|k| c[*k] == true),
            "host control unverified"
        );
    }
    Ok(c)
}

pub async fn run(config: &Path) -> Result<()> {
    let live = Live::open(config).await?;
    loop {
        match live.step().await {
            Ok(true) => sleep(Duration::from_secs(2)).await,
            Ok(false) => sleep(Duration::from_secs(3)).await,
            Err(_) => {
                eprintln!("assignment source unavailable, no lease renewal");
                sleep(Duration::from_secs(2)).await;
            }
        }
    }
}
