//! The immutable image pins the gateway, trust roots and worker revision.
//! The coordinator releases approved inputs only to a verified attempt.
//! Older images can still carry their fixed synthetic proposal.
use crate::{api, contract::Proposal, inventory::INITIAL_STOCK};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Certificate, Client};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    net::SocketAddrV4,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    fs,
    io::AsyncReadExt,
    time::{sleep, timeout},
};

mod connected;
#[cfg(target_os = "linux")]
mod sdk;
#[cfg(target_os = "linux")]
pub use sdk::sdk;

const TOKEN: &str = "/var/run/litek8s/egress/token";
const CONFIG: &str = "/etc/actors/worker.json";
const CA: &str = "/etc/actors/gateway-ca.pem";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    bridge: SocketAddrV4,
    #[serde(default)]
    proposal: Option<Proposal>,
    harness: Option<String>,
}

trait Gateway {
    async fn submit(&self, body: &Value) -> Result<(u16, Value)>;
    async fn wait(&self);
}

struct Listener {
    client: Client,
    url: String,
    projection: PathBuf,
}

impl Listener {
    fn open(bridge: SocketAddrV4, ca: &[u8], projection: PathBuf) -> Result<Self> {
        let roots = Certificate::from_pem_bundle(ca)?;
        ensure!(!roots.is_empty(), "missing gateway trust root");
        let client = Client::builder()
            .tls_certs_only(roots)
            .tls_version_min(reqwest::tls::Version::TLS_1_3)
            .https_only(true)
            .http1_only()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(8))
            .build()?;
        Ok(Self {
            client,
            url: format!("https://{bridge}/v1alpha1/operations"),
            projection,
        })
    }
}

// Resolve the token path for every request. Atomic volume updates replace
// the file beneath it. Never cache either the value or an open handle.
async fn bearer(path: &Path) -> Result<String> {
    let mut token = String::new();
    fs::File::open(path)
        .await?
        .take(16385)
        .read_to_string(&mut token)
        .await?;
    ensure!(
        token.len() <= 16384
            && token.split('.').count() == 3
            && token.split('.').all(|part| !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))),
        "invalid projection"
    );
    Ok(token)
}

impl Gateway for Listener {
    async fn wait(&self) {
        sleep(Duration::from_secs(1)).await;
    }

    async fn submit(&self, body: &Value) -> Result<(u16, Value)> {
        let token = bearer(&self.projection).await?;
        let mut response = self
            .client
            .post(&self.url)
            .bearer_auth(token)
            .json(body)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("bridge transport failed"))?;
        let status = response.status().as_u16();
        ensure!(
            !response.status().is_redirection()
                && response
                    .headers()
                    .get_all(reqwest::header::CONTENT_TYPE)
                    .iter()
                    .count()
                    == 1
                && !response
                    .headers()
                    .contains_key(reqwest::header::CONTENT_ENCODING)
                && response
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.split(';').next() == Some("application/json")),
            "unexpected gateway response"
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(bytes.len() + chunk.len() <= 16384, "large response");
            bytes.extend_from_slice(&chunk);
        }
        Ok((status, api::parse_object(&bytes)?))
    }
}

fn result(p: &Proposal, response: &Value) -> Result<()> {
    ensure!(
        response["status"] == "completed",
        "outcome pending or unknown"
    );
    if p.action == "inventory.lookup@1" {
        let stock = &response["stock"];
        let available = stock["available"].as_u64().context("missing stock")?;
        ensure!(
            available <= u64::from(INITIAL_STOCK)
                && *stock
                    == json!({"order":p.target.order,"revision":p.target.revision,"warehouse":p.target.warehouse,
                "sku":p.arguments.sku,"available":available}),
            "unexpected stock result"
        );
    }
    // Never put order details, credentials or provider replies in Pod logs.
    Ok(())
}

async fn ready(gateway: &impl Gateway, status: Value) -> Result<Value> {
    for _ in 0..300 {
        match gateway.submit(&status).await? {
            (200, v) if v["ready"] == true => return Ok(v),
            (503, _) => gateway.wait().await,
            _ => bail!("gateway readiness denied"),
        }
    }
    bail!("readiness polling limit reached")
}

async fn execute(gateway: &impl Gateway, attempt: &str, p: &Proposal) -> Result<()> {
    p.validate()?;
    ready(gateway, json!({"attempt":attempt})).await?;
    inventory(gateway, attempt, p).await
}

async fn download(
    gateway: &impl Gateway,
    attempt: &str,
    deadline: i64,
    harness: &str,
) -> Result<Value> {
    let request = json!({"attempt":attempt,"worker":{"kind":"ready","harness":harness}});
    let response = ready(gateway, request).await?;
    let plan = &response["plan"];
    ensure!(
        response == json!({"ready":true,"plan":plan})
            && plan["run"].as_str().is_some_and(super::identifier)
            && plan["attempt"] == attempt
            && plan["generation"].as_i64().is_some_and(|g| g > 0)
            && plan["harness"] == harness
            && plan["deadline"] == deadline
            && deadline > time::OffsetDateTime::now_utc().unix_timestamp(),
        "wrong or expired worker plan"
    );
    Ok(plan.clone())
}

async fn start(gateway: &impl Gateway, attempt: &str, deadline: i64, task: Task) -> Result<()> {
    if let Some(harness) = task.harness {
        ensure!(
            task.proposal.is_none()
                && matches!(harness.as_str(), "rig@1" | "pi@1" | "goose-managed@1"),
            "unsupported worker image"
        );
        return connected::run(gateway, attempt, deadline, &harness).await;
    }
    if let Some(p) = task.proposal {
        return execute(gateway, attempt, &p).await;
    }
    let plan = download(gateway, attempt, deadline, "inventory@1").await?;
    ensure!(
        plan.as_object().is_some_and(|f| f.len() == 6),
        "unexpected inventory plan"
    );
    let proposal: Proposal = serde_json::from_value(plan["input"].clone())?;
    proposal.validate()?;
    inventory(gateway, attempt, &proposal).await
}

async fn inventory(gateway: &impl Gateway, attempt: &str, p: &Proposal) -> Result<()> {
    let mut bound = None;
    let proposal = json!({"attempt":attempt,"proposal":p});
    for _ in 0..300 {
        // Without an operationId this call can only propose, look up a
        // previous proposal by its stable key, or read synthetic stock.
        let (code, reply) = match gateway.submit(&proposal).await {
            Ok((503, _)) | Err(_) if p.action != "inventory.lookup@1" => {
                gateway.wait().await;
                continue;
            }
            Ok(pair) => pair,
            Err(e) => return Err(e),
        };
        let id = reply["operationId"]
            .as_str()
            .filter(|id| super::identifier(id))
            .context("missing operation ID")?;
        let digest = reply["digest"]
            .as_str()
            .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
            .context("missing reviewed digest")?;
        let binding = (id.to_owned(), digest.to_owned());
        ensure!(
            bound.get_or_insert_with(|| binding.clone()) == &binding,
            "operation changed"
        );
        match (code, reply["status"].as_str()) {
            (200, Some("completed")) => return result(p, &reply),
            (202, Some("pending")) if p.action != "inventory.lookup@1" => gateway.wait().await,
            (200, Some("approved")) if p.action != "inventory.lookup@1" => {
                // Only this transition can send an operationId. An error,
                // timeout, unknown result or lost reply always ends the task.
                let mut continuation = proposal.clone();
                continuation["operationId"] = json!(id);
                let (code, answer) = gateway
                    .submit(&continuation)
                    .await
                    .context("dispatch outcome unknown")?;
                ensure!(
                    code == 200 && answer["operationId"] == id && answer["digest"] == digest,
                    "reconciliation required"
                );
                return result(p, &answer);
            }
            _ => bail!("operation stopped or requires reconciliation"),
        }
    }
    bail!("polling limit reached")
}

pub async fn run(attempt: &str, deadline: i64, bridge: SocketAddrV4) -> Result<()> {
    let task: Task = serde_json::from_slice(&fs::read(CONFIG).await?)?;
    ensure!(
        super::label(attempt)
            && attempt.len() <= 50
            && task.bridge == bridge
            && bridge.ip().is_private(),
        "unexpected worker placement"
    );
    let listener = Listener::open(bridge, &fs::read(CA).await?, PathBuf::from(TOKEN))?;
    let seconds = deadline.saturating_sub(time::OffsetDateTime::now_utc().unix_timestamp());
    ensure!(
        (1..=super::MAX_DURATION).contains(&seconds),
        "expired or excessive deadline"
    );
    timeout(
        Duration::from_secs(seconds as u64),
        start(&listener, attempt, deadline, task),
    )
    .await
    .context("deadline reached, reconcile any uncertain effect")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::VecDeque};
    struct Mock {
        replies: RefCell<VecDeque<Option<(u16, Value)>>>,
        calls: RefCell<Vec<Value>>,
    }
    impl Gateway for Mock {
        async fn submit(&self, body: &Value) -> Result<(u16, Value)> {
            self.calls.borrow_mut().push(body.clone());
            self.replies
                .borrow_mut()
                .pop_front()
                .expect("unexpected extra submission")
                .context("lost reply")
        }
        async fn wait(&self) {}
    }
    fn mock(replies: Vec<Option<(u16, Value)>>) -> Mock {
        Mock {
            replies: RefCell::new(replies.into()),
            calls: RefCell::default(),
        }
    }
    fn proposal() -> Proposal {
        serde_json::from_value(json!({"requestKey":"demo-1","action":"inventory.reserve@1",
            "target":{"order":"R-17","revision":6,"warehouse":"West"},"arguments":{"sku":"SKU-42","quantity":3},
            "purpose":{"id":"fulfil-R-17","revision":1}})).unwrap()
    }
    fn response(code: u16, state: &str) -> Option<(u16, Value)> {
        Some((
            code,
            json!({"operationId":"op41","digest":"a".repeat(64),"status":state}),
        ))
    }
    #[tokio::test]
    async fn verified_attempt_downloads_only_its_approved_proposal() -> Result<()> {
        let task = || serde_json::from_value(json!({"bridge":"10.1.0.1:8443"})).unwrap();
        let deadline = time::OffsetDateTime::now_utc().unix_timestamp() + 100;
        let plan = json!({"attempt":"a","run":"run-1","generation":1,"deadline":deadline,
            "harness":"inventory@1","input":proposal()});
        for (key, value) in [
            ("attempt", json!("b")),
            ("run", json!("")),
            ("generation", json!(0)),
            ("deadline", json!(deadline - 1)),
            ("harness", json!("rig@1")),
            ("unexpected", json!(true)),
            ("input", json!({})),
        ] {
            let mut invalid = plan.clone();
            invalid[key] = value;
            let g = mock(vec![Some((200, json!({"ready":true,"plan":invalid})))]);
            assert!(start(&g, "a", deadline, task()).await.is_err());
            assert_eq!(g.calls.borrow().len(), 1);
        }
        let g = mock(vec![
            Some((503, json!({}))),
            Some((200, json!({"ready":true,"plan":plan}))),
            response(200, "approved"),
            response(200, "completed"),
        ]);
        start(&g, "a", deadline, task()).await?;
        let calls = g.calls.borrow();
        assert_eq!(
            calls[0],
            json!({"attempt":"a","worker":{"kind":"ready","harness":"inventory@1"}})
        );
        assert_eq!(calls[1], calls[0]);
        assert_eq!(calls[2], json!({"attempt":"a","proposal":proposal()}));
        assert_eq!(
            calls[3],
            json!({"attempt":"a","proposal":proposal(),"operationId":"op41"})
        );
        Ok(())
    }

    #[tokio::test]
    async fn poll_same_key_until_review_and_never_retry_dispatch() {
        for last in [None, response(202, "unknown"), response(200, "completed")] {
            let ok = matches!(last, Some((200, _)));
            let g = mock(vec![
                Some((503, json!({}))),
                Some((200, json!({"ready":true}))),
                None,
                response(202, "pending"),
                response(200, "approved"),
                last,
            ]);
            assert_eq!(execute(&g, "a", &proposal()).await.is_ok(), ok);
            let calls = g.calls.borrow();
            assert_eq!(calls[0], json!({"attempt":"a"}));
            assert_eq!(calls[1], calls[0]);
            assert_eq!(calls[2], calls[3]);
            assert_eq!(calls[3], calls[4]);
            assert_eq!(calls[5]["operationId"], "op41");
            assert_eq!(
                calls
                    .iter()
                    .filter(|v| v.get("operationId").is_some())
                    .count(),
                1
            );
        }
    }
    #[tokio::test]
    async fn changed_review_or_unknown_status_stops_without_a_claim() {
        let mut changed = response(200, "approved").unwrap();
        changed.1["digest"] = json!("b".repeat(64));
        for reply in [Some(changed), response(202, "unknown")] {
            let g = mock(vec![
                Some((200, json!({"ready":true}))),
                response(202, "pending"),
                reply,
            ]);
            assert!(execute(&g, "a", &proposal()).await.is_err());
            assert!(
                g.calls
                    .borrow()
                    .iter()
                    .all(|v| v.get("operationId").is_none())
            );
        }
    }
    #[tokio::test]
    async fn authorized_stock_lookup_has_no_continuation() {
        let mut p = proposal();
        p.action = "inventory.lookup@1".into();
        let mut success = response(200, "completed").unwrap();
        success.1["stock"] =
            json!({"order":"R-17","revision":6,"warehouse":"West","sku":"SKU-42","available":2});
        let g = mock(vec![Some((200, json!({"ready":true}))), Some(success)]);
        execute(&g, "a", &p).await.unwrap();
        assert_eq!(g.calls.borrow().len(), 2);
    }

    #[tokio::test]
    async fn reject_invalid_or_oversized_projection_before_transport() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let token = dir.path().join("token");
        for value in [
            "a..c",
            "a.b.c.d",
            "a.b.c\r\nX-Other: caller",
            "a.b.=",
            &format!("a.b.{}", "s".repeat(16381)),
        ] {
            fs::write(&token, value).await?;
            assert!(bearer(&token).await.is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn https_worker_rotates_projection_and_never_repeats_an_uncertain_write() -> Result<()> {
        use http_body_util::{BodyExt, Full};
        use hyper::{
            Request, Response,
            body::{Bytes, Incoming},
            service::service_fn,
        };
        use hyper_util::rt::TokioIo;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use tokio::net::TcpListener;
        use tokio_rustls::TlsAcceptor;

        let tmp = tempfile::tempdir()?;
        let token = tmp.path().join("token");
        fs::write(&token, "a.old.sig").await?;
        let pair = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])?;
        let server = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(
            vec![pair.cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(pair.signing_key.serialize_der()).into(),
        )?;
        let tls = TlsAcceptor::from(Arc::new(server));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?.to_string().parse()?;
        let worker = Listener::open(addr, pair.cert.pem().as_bytes(), token.clone())?;
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        let serve = async move {
            let (stream, _) = listener.accept().await?;
            let stream = tls.accept(stream).await?;
            let service = service_fn(move |r: Request<Incoming>| {
                let path = token.clone();
                let n = calls.fetch_add(1, Ordering::SeqCst);
                async move {
                    assert_eq!(r.method(), "POST");
                    assert_eq!(r.uri(), "/v1alpha1/operations");
                    assert_eq!(r.headers()["content-type"], "application/json");
                    assert_eq!(
                        r.headers()["authorization"],
                        if n <= 1 {
                            "Bearer a.old.sig"
                        } else {
                            "Bearer b.new.sig"
                        }
                    );
                    let b = r.collect().await?.to_bytes();
                    let body = api::parse_object(&b)?;
                    let value = match n {
                        0 => {
                            assert_eq!(body, json!({"attempt":"probe"}));
                            return Ok::<_, anyhow::Error>(
                                Response::builder()
                                    .status(307)
                                    .header("location", "/other")
                                    .header("content-type", "application/json")
                                    .body(Full::new(Bytes::new()))?,
                            );
                        }
                        1 => {
                            assert_eq!(body, json!({"attempt":"a"}));
                            let next = path.with_extension("new");
                            fs::write(&next, "b.new.sig").await?;
                            fs::rename(next, path).await?;
                            json!({"ready":true})
                        }
                        2 => {
                            assert_eq!(body, json!({"attempt":"a","proposal":proposal()}));
                            response(200, "approved").unwrap().1
                        }
                        3 => {
                            assert_eq!(
                                body,
                                json!({"attempt":"a","proposal":proposal(),"operationId":"op41"})
                            );
                            anyhow::bail!("reply lost after dispatch");
                        }
                        _ => panic!("unexpected retry"),
                    };
                    Ok::<_, anyhow::Error>(
                        Response::builder()
                            .header("content-type", "application/json")
                            .body(Full::new(Bytes::from(value.to_string())))?,
                    )
                }
            });
            let result = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await;
            assert!(result.is_err());
            // A retry would need a fresh TCP connection.
            assert!(
                timeout(Duration::from_millis(150), listener.accept())
                    .await
                    .is_err()
            );
            Ok::<_, anyhow::Error>(())
        };
        let p = proposal();
        let (server, reply) = timeout(Duration::from_secs(5), async {
            tokio::join!(serve, async {
                assert!(worker.submit(&json!({"attempt":"probe"})).await.is_err());
                execute(&worker, "a", &p).await
            })
        })
        .await?;
        server?;
        assert_eq!(count.load(Ordering::SeqCst), 4);
        assert_eq!(reply.unwrap_err().to_string(), "dispatch outcome unknown");
        Ok(())
    }
}
