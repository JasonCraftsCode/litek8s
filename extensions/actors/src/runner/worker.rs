//! Fixed synthetic task. Neither the Pod spec nor the gateway supplies
//! business arguments. The coordinator already knows the exact proposal
//! reviewed for this attempt and independently checks it at every call.
use crate::{api, contract::Proposal, inventory::INITIAL_STOCK};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Certificate, Client};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{net::SocketAddrV4, time::Duration};
use tokio::{
    fs,
    time::{sleep, timeout},
};

const TOKEN: &str = "/var/run/litek8s/egress/token";
const CONFIG: &str = "/etc/actors/worker.json";
const CA: &str = "/etc/actors/gateway-ca.pem";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    bridge: SocketAddrV4,
    proposal: Proposal,
}

trait Gateway {
    async fn submit(&self, body: &Value) -> Result<(u16, Value)>;
    async fn wait(&self);
}

struct Listener {
    client: Client,
    url: String,
}

impl Gateway for Listener {
    async fn wait(&self) {
        sleep(Duration::from_secs(1)).await;
    }

    async fn submit(&self, body: &Value) -> Result<(u16, Value)> {
        // Read the current projection each round. The listener injects the
        // verified identity into a private envelope for the signing adapter.
        let token = fs::read_to_string(TOKEN).await?;
        let token = token.trim();
        ensure!(
            (1..=16384).contains(&token.len()) && token.split('.').count() == 3,
            "invalid projection"
        );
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

async fn execute(gateway: &impl Gateway, attempt: &str, p: &Proposal) -> Result<()> {
    p.validate()?;
    let status = json!({"attempt":attempt});
    let mut bound = None;
    let proposal = json!({"attempt":attempt,"proposal":p});
    let mut ready = false;
    for _ in 0..300 {
        if !ready {
            match gateway.submit(&status).await? {
                (200, v) if v["ready"] == true => ready = true,
                (503, _) => {
                    gateway.wait().await;
                    continue;
                }
                _ => bail!("gateway readiness denied"),
            }
        }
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
    let roots = Certificate::from_pem_bundle(&fs::read(CA).await?)?;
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
    let listener = Listener {
        client,
        url: format!("https://{bridge}/v1alpha1/operations"),
    };
    let seconds = deadline.saturating_sub(time::OffsetDateTime::now_utc().unix_timestamp());
    ensure!(
        (1..=super::MAX_DURATION).contains(&seconds),
        "expired or excessive deadline"
    );
    timeout(
        Duration::from_secs(seconds as u64),
        execute(&listener, attempt, &task.proposal),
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
}
