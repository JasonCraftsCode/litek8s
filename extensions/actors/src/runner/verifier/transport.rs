//! Real TLS transports on random loopback sockets. Mock only the cluster
//! resources and coordinator snapshot. All certificates are disposable.
use super::*;
use crate::runner::tests::{admitted_job, request, signing_key};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request, Response,
    body::{Bytes, Incoming},
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::{RootCertStore, ServerConfig, server::WebPkiClientVerifier};
use std::sync::Mutex;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

struct Stub {
    assigned: Assignment,
    hook: Value,
    feed: Mutex<Value>,
    active: std::sync::atomic::AtomicBool,
}

impl Stub {
    fn route(&self, method: Method, path: &str, body: Value) -> Result<Option<Value>> {
        let p = &self.assigned.placement;
        let value = match (method.as_str(), path) {
            ("GET", "/v1alpha1/assignments") => {
                let items = if self.active.load(std::sync::atomic::Ordering::SeqCst) {
                    json!([self.assigned])
                } else {
                    json!([])
                };
                json!({"items":items,"cursor":1})
            }
            ("GET", HOOK) => self.hook.clone(),
            ("GET", MAP) => {
                json!({"metadata":{"uid":"feed","resourceVersion":"42"},"data":{"proofs.json":self.feed.lock().unwrap().to_string()}})
            }
            ("PATCH", MAP) => {
                ensure!(
                    body[0]["value"] == "feed"
                        && body[1]["value"] == "42"
                        && body[2]["path"] == "/data/proofs.json",
                    "unsafe CAS"
                );
                *self.feed.lock().unwrap() =
                    serde_json::from_str(body[2]["value"].as_str().context("missing proof")?)?;
                json!({})
            }
            ("GET", "/api/v1/nodes/worker") => {
                json!({"metadata":{"name":"worker","uid":"node","annotations":{"litek8s.dev/workload-guard-ready":"true"}},
                "spec":{"podCIDR":"10.42.0.0/24","podCIDRs":["10.42.0.0/24"]},
        "status":{"nodeInfo":{"containerRuntimeVersion":"crun://1","operatingSystem":"linux"},"conditions":[{"type":"Ready","status":"True"}]}})
            }
            ("GET", "/api/v1/namespaces/kube-system") => {
                json!({"metadata":{"name":"kube-system","uid":p.cluster_uid}})
            }
            ("GET", "/api/v1/namespaces/actors-jobs") => {
                json!({"metadata":{"name":p.namespace,"uid":p.namespace_uid,
                "annotations":{"litek8s.dev/trusted-agent-gateway":"agentgateway","litek8s.dev/trusted-agent-route":p.route,
                "litek8s.dev/trusted-agent-image":p.image}}})
            }
            ("GET", "/api/v1/namespaces/actors-jobs/pods?limit=256") => json!({"items":[]}),
            (
                "GET",
                "/apis/batch/v1/namespaces/actors-jobs/jobs/agent-a"
                | "/api/v1/namespaces/actors-jobs/serviceaccounts/agent-a",
            ) => return Ok(None),
            ("POST", "/apis/authorization.k8s.io/v1/subjectaccessreviews") => {
                ensure!(body["spec"]["user"] == pods::RUNNER, "wrong review subject");
                let attrs = &body["spec"]["resourceAttributes"];
                let allowed = (attrs["resource"] == "jobs"
                    || attrs["resource"] == "serviceaccounts")
                    && attrs["subresource"] == "";
                json!({"status":{"allowed":allowed}})
            }
            _ => anyhow::bail!("unexpected API request"),
        };
        Ok(Some(value))
    }

    async fn handle(self: Arc<Self>, req: Request<Incoming>) -> Result<Response<Full<Bytes>>> {
        let (parts, body) = req.into_parts();
        if parts.method == Method::PATCH {
            ensure!(
                parts.headers.get_all("content-type").iter().count() == 1
                    && parts.headers["content-type"] == "application/json-patch+json",
                "patch content type"
            );
        }
        let data = Limited::new(body, 1024 * 1024)
            .collect()
            .await
            .map_err(|_| anyhow::anyhow!("bad body"))?
            .to_bytes();
        let body = if data.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&data)?
        };
        let reply = self.route(parts.method, parts.uri.to_string().as_str(), body)?;
        let bytes = serde_json::to_vec(&reply)?;
        Ok(Response::builder()
            .status(if reply.is_some() { 200 } else { 404 })
            .body(Full::new(Bytes::from(bytes)))?)
    }
}

fn api_server(dir: &Path, rt: &tokio::runtime::Runtime, state: Arc<Stub>) -> Result<Value> {
    let ca_key = KeyPair::generate()?;
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let cert = params.self_signed(&ca_key)?;
    let mut trust = RootCertStore::empty();
    trust.add(cert.der().clone())?;
    fs::write(dir.join("root.pem"), cert.pem())?;
    let ca = Issuer::new(params, ca_key);
    let pairs = ["server", "client"].map(|name| -> Result<_> {
        let key = KeyPair::generate()?;
        let cert = CertificateParams::new(vec!["127.0.0.1".into()])?.signed_by(&key, &ca)?;
        fs::write(
            dir.join(format!("{name}.pem")),
            cert.pem() + &key.serialize_pem(),
        )?;
        Ok((cert, key))
    });
    let [server, client] = pairs;
    let (cert, key) = server?;
    client?;
    fs::write(dir.join("webhook.pem"), cert.pem())?;
    fs::write(dir.join("webhook.key"), key.serialize_pem())?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(trust), provider.clone()).build()?;
    let config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )?;
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = rt.block_on(TcpListener::bind("127.0.0.1:0"))?;
    let url = format!("https://{}", listener.local_addr()?);
    rt.spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (tls, state) = (acceptor.clone(), state.clone());
            tokio::spawn(async move {
                let Ok(tls) = tls.accept(stream).await else {
                    return;
                };
                let service = service_fn(move |r| state.clone().handle(r));
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(tls), service)
                    .await;
            });
        }
    });
    Ok(json!({"url":url,"ca":dir.join("root.pem"),"identity":dir.join("client.pem")}))
}

#[test]
fn verifier_publishes_signed_evidence_and_admission_refetches_cancellation_over_mtls() -> Result<()>
{
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let dir = tempfile::tempdir()?;
    let db = rusqlite::Connection::open_in_memory()?;
    Queue::migrate(&db)?;
    let mut launch = request();
    launch["deadline"] = json!(now() + 600);
    let a: Assignment = serde_json::from_value(Queue::enqueue(&db, "tenant", launch, now())?)?;
    let hook = json!({"webhooks":[{"failurePolicy":"Fail","clientConfig":{"url":"https://127.0.0.1:19443/validate"},
        "matchConditions":[{"name":"runner","expression":format!("request.userInfo.username == '{}' && request.namespace == 'actors-jobs'",pods::RUNNER)}],
        "rules":[{"operations":["CREATE","UPDATE","DELETE"],"apiGroups":["batch"],"apiVersions":["v1"],"resources":["jobs"]},
            {"operations":["CREATE","UPDATE","DELETE"],"apiGroups":[""],"apiVersions":["v1"],"resources":["serviceaccounts"]}]}]});
    fs::write(dir.path().join("hook"), hook.to_string())?;
    let state = Arc::new(Stub {
        assigned: a.clone(),
        hook,
        feed: Mutex::new(json!({})),
        active: true.into(),
    });
    let api = api_server(dir.path(), &rt, state.clone())?;
    let cfg: Config = serde_json::from_value(json!({
        "owner":{"tenant":"tenant","human":"user/mira"},"placement":a.placement,
        "nodeUid":"node","administrator":"site","keyId":"site","cluster":api,"coordinator":api,"inspector":api,
        "database":":memory:","socket":"unused","signingKey":"unused","verifierKeys":"unused",
        "webhook":dir.path().join("hook"),"webhookCert":dir.path().join("webhook.pem"),"webhookKey":dir.path().join("webhook.key"),
        "hostConfig":"unused","hostProbe":"unused","approvedImports":[]
    }))?;
    let source = Arc::new(cfg.coordinator.open()?);
    let adapter = Kubernetes {
        api: cfg.cluster.open()?,
        inspector: cfg.inspector.open()?,
        placement: cfg.placement.clone(),
        owner: cfg.owner.clone(),
        administrator: cfg.administrator.clone(),
        assignments: RefCell::default(),
        pinned: RefCell::default(),
    };
    let gate = Gate::default();
    let registry = Registry::open(&cfg.database, adapter)?;
    let (key, public) = signing_key("site")?;
    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some("site".into());
    let signer = Signer {
        key,
        header,
        public,
    };
    let cert = cfg.webhook_cert.clone();
    let key = cfg.webhook_key.clone();
    let mut v = Verifier {
        cfg,
        registry,
        source: source.clone(),
        gate: gate.clone(),
        signer,
    };
    v.tick()?;
    let proof = state.feed.lock().unwrap().clone();
    let snapshot = management::snapshot(
        &a,
        proof["a"]["management"]
            .as_str()
            .context("no management JWT")?,
        &v.signer.public,
        now(),
    )?;
    assert!(snapshot.pod.is_none() && !snapshot.cleanup && proof["a"]["running"].is_null());
    let listener = rt.block_on(TcpListener::bind("127.0.0.1:0"))?;
    let endpoint = format!("https://{}/validate?timeout=4s", listener.local_addr()?);
    rt.spawn(async move { admission::listen(listener, &cert, &key, gate, source).await });
    let client = reqwest::blocking::Client::builder()
        .tls_certs_only([reqwest::Certificate::from_pem(&fs::read(
            dir.path().join("root.pem"),
        )?)?])
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()?;
    let ask = |job: Value| -> Result<bool> {
        let body = json!({"apiVersion":"admission.k8s.io/v1","kind":"AdmissionReview","request":{
            "uid":"probe","resource":{"group":"batch","version":"v1","resource":"jobs"},
            "operation":"CREATE","name":a.name(),"namespace":"actors-jobs","userInfo":{"username":pods::RUNNER},"dryRun":false,
            "object":job,"oldObject":null}});
        let response: Value = client
            .post(&endpoint)
            .json(&body)
            .send()?
            .error_for_status()?
            .json()?;
        ensure!(
            response["response"]["uid"] == "probe",
            "wrong admission response"
        );
        response["response"]["allowed"]
            .as_bool()
            .context("missing verdict")
    };
    assert!(ask(admitted_job(&a))?);
    let mut altered = admitted_job(&a);
    altered["spec"]["template"]["spec"]["hostNetwork"] = json!(true);
    assert!(!ask(altered)?);
    state
        .active
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(!ask(admitted_job(&a))?);
    v.tick()?;
    assert_eq!(*state.feed.lock().unwrap(), json!({}));
    Ok(())
}
