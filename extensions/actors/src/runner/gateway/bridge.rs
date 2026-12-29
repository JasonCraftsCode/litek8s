//! Agentgateway's authenticated Pod endpoint. Resolve a live assignment and
//! bind every request before handing it to the in-process connector.
mod execution;
use super::*;
use crate::{
    api::{self, Caller},
    connector::https::{Endpoint, Peer},
};
use std::path::{Path, PathBuf};
use tokio::runtime::Handle;

const OPERATIONS: &str = "/v1alpha1/operations";
type Reply = (u16, Value);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Settings {
    tls_config: PathBuf,
    #[serde(default)]
    execution_mcp: bool,
    tenant: String,
    gateway: String,
    placement: Placement,
    cluster_keys: PathBuf,
    signing_key: PathBuf,
    key_id: String,
    coordinator: Endpoint,
    connector: Endpoint,
}

pub(crate) trait Transport {
    async fn post(&self, path: &str, body: &Value, proof: Option<Handoff<'_>>) -> Result<Reply>;
}

impl Transport for Peer {
    async fn post(&self, path: &str, body: &Value, proof: Option<Handoff<'_>>) -> Result<Reply> {
        ensure!(proof.is_none(), "local binding cannot cross the network");
        Peer::post(self, path, body).await
    }
}

pub(crate) struct Bridge<T, C = T> {
    execution_mcp: bool,
    tenant: String,
    gateway: String,
    placement: Placement,
    cluster_keys: PathBuf,
    continuation: Option<(EncodingKey, String)>,
    coordinator: T,
    connector: C,
}

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

fn unavailable() -> Reply {
    (503, json!({"reason":"gateway_unavailable"}))
}
fn denied() -> Reply {
    (403, json!({"reason":"gateway_denied"}))
}

impl<T: Transport, C: Transport> Bridge<T, C> {
    pub(crate) fn local(
        config: &crate::coordinator::resident::Config,
        tenant: &str,
        placement: Placement,
        coordinator: T,
        connector: C,
    ) -> Result<Self> {
        Ok(Self {
            execution_mcp: config.execution_mcp,
            tenant: tenant.to_owned(),
            gateway: "service/agentgateway".into(),
            placement,
            cluster_keys: config.cluster_keys.clone(),
            continuation: config.continuation()?,
            coordinator,
            connector,
        })
    }

    fn keys(&self) -> Result<Value> {
        load_keys(&self.cluster_keys)
    }

    async fn handle(
        &self,
        caller: Caller,
        method: &str,
        path: &str,
        input: Value,
    ) -> Result<Reply> {
        if path == execution::PATH {
            if !self.execution_mcp
                || caller.role != "gateway"
                || caller.tenant != self.tenant
                || caller.subject != self.gateway
                || method != "POST"
            {
                return Ok(denied());
            }
            return self.mcp(caller, input).await;
        }
        self.forward(caller, method, path, input).await
    }
    async fn forward(
        &self,
        caller: Caller,
        method: &str,
        path: &str,
        input: Value,
    ) -> Result<Reply> {
        if caller.role != "gateway"
            || caller.tenant != self.tenant
            || caller.subject != self.gateway
            || method != "POST"
            || path != OPERATIONS
            || input.as_object().is_none_or(|v| v.len() != 2)
        {
            return Ok(denied());
        }
        let Some(projection) = input["projection"].as_str() else {
            return Ok(denied());
        };
        let body = input["request"].clone();
        let Some(attempt) = body["attempt"]
            .as_str()
            .filter(|id| label(id) && id.len() <= 50)
        else {
            return Ok(denied());
        };
        let keys = self.keys()?;
        let Ok(proof) =
            signed(projection, &keys, CLUSTER, AUDIENCE, now(), 600).and_then(|claims| {
                Projection::verify(&self.tenant, &self.placement, attempt, claims, now())
            })
        else {
            return Ok(denied());
        };
        let path = format!("/v1alpha1/attempts/{attempt}/readiness");
        // Worker envelopes never enter the effect connector. Construct the
        // private request here so a Pod cannot supply a provider completion.
        if let Some(worker) = body.get("worker") {
            if body.as_object().is_none_or(|fields| fields.len() != 2) {
                return Ok(denied());
            }
            let (code, out) = self
                .coordinator
                .post(
                    &path,
                    &json!({"worker":worker}),
                    Some(Handoff::Readiness(&proof)),
                )
                .await?;
            return Ok(match code {
                200 => {
                    signed(projection, &self.keys()?, CLUSTER, AUDIENCE, now(), 600)?;
                    (200, out)
                }
                503 if out["reason"] == "unready" => (503, json!({"reason":"attempt_unready"})),
                409 | 429 => (code, json!({"reason":"worker_stopped"})),
                _ => denied(),
            });
        }
        let (status, reply) = self
            .coordinator
            .post(&path, &json!({}), Some(Handoff::Readiness(&proof)))
            .await?;
        if status != 200 {
            return Ok(if status == 403 {
                denied()
            } else if status == 503 {
                (503, json!({"reason":"attempt_unready"}))
            } else {
                unavailable()
            });
        }
        let a: Assignment = serde_json::from_value(reply)?;
        ensure!(
            a.tenant == self.tenant
                && a.placement == self.placement
                && a.attempt == attempt
                && a.is_ready(now()),
            "inactive attempt"
        );
        // Only a readiness read can be repeated when there is no verified
        // Pod. No implicit resend, even after a lost downstream response.
        if body.as_object().is_some_and(|v| v.len() == 1) {
            projected(&a, projection, &self.keys()?, now())?;
            return Ok((200, json!({"ready":true})));
        }
        let Ok(binding) = Binding::new(&a, projection, &self.keys()?, method, &body, now()) else {
            return Ok(denied());
        };
        let (status, reply) = self
            .connector
            .post(OPERATIONS, &body, Some(Handoff::Operation(&binding)))
            .await?;
        if !matches!(status, 200 | 202 | 400 | 403 | 404 | 409 | 429 | 503) {
            return Ok(unavailable());
        }
        let mut out = json!({});
        for key in [
            "operationId",
            "requestId",
            "status",
            "digest",
            "revision",
            "cancelled",
            "expires",
            "reason",
        ] {
            if let Some(value) = reply.get(key) {
                ensure!(
                    value.is_string() || value.is_number() || value.is_boolean(),
                    "unexpected status field"
                );
                out[key] = value.clone();
            }
        }
        if let Some(stock) = reply.get("stock") {
            ensure!(
                status == 200 && reply["status"] == "completed" && a.is_ready(now()),
                "unexpected or stale stock response"
            );
            projected(&a, projection, &self.keys()?, now())?;
            out["stock"] = stock_result(&body, stock)?;
        }
        ensure!(out != json!({}), "empty connector reply");
        Ok((status, out))
    }
}

// A stock read exposes exactly the requested object and current count.
// Reconstruct from typed fields so no application metadata can leak.
fn stock_result(body: &Value, stock: &Value) -> Result<Value> {
    let p: crate::contract::Proposal = serde_json::from_value(body["proposal"].clone())?;
    p.validate()?;
    let count = stock["available"].as_u64().context("missing stock count")?;
    let expected = json!({"order":p.target.order,"revision":p.target.revision,"sku":p.arguments.sku,
        "warehouse":p.target.warehouse,"available":count});
    ensure!(
        p.action == "inventory.lookup@1"
            && body.get("operationId").is_none()
            && count <= u64::from(crate::inventory::INITIAL_STOCK)
            && stock == &expected,
        "invalid stock response"
    );
    Ok(expected)
}

// Only the loopback integration tests send these calls over HTTPS.
struct FixturePeer {
    peer: Peer,
    signer: EncodingKey,
    kid: String,
}

impl Transport for FixturePeer {
    async fn post(&self, path: &str, body: &Value, proof: Option<Handoff<'_>>) -> Result<Reply> {
        let proof = proof.context("missing fixture binding")?;
        let mut payload = body.clone();
        let field = match proof {
            Handoff::Readiness(_) => "projection",
            Handoff::Operation(_) => "assertion",
        };
        payload[field] = json!(proof.encode(&self.signer, &self.kid)?);
        self.peer.post(path, &payload).await
    }
}

/// Loopback protocol fixture for exercising independently authenticated peers.
#[doc(hidden)]
pub async fn run(path: &Path) -> Result<()> {
    let cfg: Settings = serde_json::from_slice(&std::fs::read(path)?)?;
    let base = path.parent().context("bridge configuration path")?;
    cfg.placement.validate()?;
    ensure!(
        identifier(&cfg.tenant) && identifier(&cfg.key_id) && cfg.gateway == "service/agentgateway",
        "invalid bridge identity"
    );
    let coordinator = Peer::open(base, cfg.coordinator)?;
    let connector = Peer::open(base, cfg.connector)?;
    ensure!(
        !coordinator.same_credential(&connector) && !coordinator.same_origin(&connector),
        "separate gateway credentials required"
    );
    let key = EncodingKey::from_ec_pem(&std::fs::read(base.join(cfg.signing_key))?)?;
    let fixture = |peer| FixturePeer {
        peer,
        signer: key.clone(),
        kid: cfg.key_id.clone(),
    };
    let bridge = Bridge {
        execution_mcp: cfg.execution_mcp,
        tenant: cfg.tenant,
        gateway: cfg.gateway,
        placement: cfg.placement,
        cluster_keys: base.join(cfg.cluster_keys),
        coordinator: fixture(coordinator),
        connector: fixture(connector),
        continuation: Some((key, cfg.key_id)),
    };
    bridge.keys()?;
    std::sync::Arc::new(bridge)
        .serve(&base.join(cfg.tls_config))
        .await
}

impl<T: Transport + Send + Sync + 'static, C: Transport + Send + Sync + 'static> Bridge<T, C> {
    pub(crate) async fn serve(self: std::sync::Arc<Self>, config: &Path) -> Result<()> {
        let bridge = self;
        let handle = Handle::current();
        api::serve_bridge(config, move |caller, method, path, input| {
            Ok(handle
                .block_on(bridge.handle(caller, method, path, input))
                .unwrap_or_else(|_| unavailable()))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::tests::{request, signing_key};
    use std::{cell::Cell, rc::Rc};

    struct Trial {
        db: Connection,
        projection: String,
        calls: Cell<usize>,
    }

    impl Transport for Rc<Trial> {
        async fn post(
            &self,
            path: &str,
            body: &Value,
            proof: Option<Handoff<'_>>,
        ) -> Result<Reply> {
            assert!(!body.to_string().contains(&self.projection));
            if path == "/v1alpha1/attempts/a/readiness" {
                assert_eq!(body, &json!({}));
                let Some(Handoff::Readiness(proof)) = proof else {
                    panic!("missing local projection")
                };
                return Ok(match proof.ready(&self.db, "tenant", "a", now())? {
                    Some(a) => (200, json!(a)),
                    None => (503, json!({})),
                });
            }
            assert_eq!(path, OPERATIONS);
            assert!(body.get("assertion").is_none());
            let Some(Handoff::Operation(binding)) = proof else {
                panic!("missing local binding")
            };
            binding.consume(&self.db, "tenant", "POST", body, now())?;
            assert!(
                binding
                    .consume(&self.db, "tenant", "POST", body, now())
                    .is_err()
            );
            self.calls.set(self.calls.get() + 1);
            Ok((202, json!({"status":"pending","secret":"redact"})))
        }
    }

    #[test]
    fn stock_requires_exact_typed_target_and_bounded_count() -> Result<()> {
        let mut body = json!({"attempt":"a","proposal":{"action":"inventory.lookup@1","requestKey":"q",
            "target":{"order":"R-17","warehouse":"West","revision":6},
            "arguments":{"sku":"SKU-42","quantity":3},"purpose":{"id":"check","revision":1}}});
        let stock =
            json!({"order":"R-17","warehouse":"West","revision":6,"sku":"SKU-42","available":2});
        assert_eq!(stock_result(&body, &stock)?, stock);
        for (key, value) in [
            ("warehouse", json!("East")),
            ("revision", json!(7)),
            ("available", json!(4)),
            ("extra", json!(true)),
        ] {
            let mut bad = stock.clone();
            bad[key] = value;
            assert!(stock_result(&body, &bad).is_err());
        }
        body["proposal"]["action"] = json!("inventory.reserve@1");
        assert!(stock_result(&body, &stock).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn status_never_forwards_bearer_or_dispatches() -> Result<()> {
        let db = Connection::open_in_memory()?;
        let t = now();
        Queue::migrate(&db)?;
        let mut req = request();
        req["deadline"] = json!(t + 100);
        let a = Queue::enqueue(&db, "tenant", req, t)?;
        for (revision, event) in [
            (
                1,
                json!({"type":"registered","jobUid":"j","accountUid":"sa"}),
            ),
            (2, json!({"type":"starting"})),
        ] {
            Queue::observe(
                &db,
                "tenant",
                "a",
                json!({"generation":1,"revision":revision,"observedAt":t,"event":event}),
                t,
            )?;
        }
        let (cluster_signer, cluster_keys) = signing_key("cluster")?;
        let mut h = Header::new(Algorithm::ES256);
        h.kid = Some("cluster".into());
        let projection = encode(
            &h,
            &json!({"iss":CLUSTER,"aud":[AUDIENCE],"iat":t,"exp":t+600,"nbf":t,
            "sub":"system:serviceaccount:actors-jobs:agent-a","kubernetes.io":{"namespace":"actors-jobs",
            "serviceaccount":{"name":"agent-a","uid":"sa"},"pod":{"name":"agent-a-123","uid":"p"}},
            "litek8s.dev":{"route":"inventory","run":"run-1","attempt":"a","jobUid":"j"}}),
            &cluster_signer,
        )?;
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("cluster.json");
        std::fs::write(&file, serde_json::to_vec(&cluster_keys)?)?;
        let trial = Rc::new(Trial {
            db,
            projection: projection.clone(),
            calls: Cell::new(0),
        });
        let bridge = Bridge {
            execution_mcp: true,
            tenant: "tenant".into(),
            gateway: "parent".into(),
            placement: serde_json::from_value(a["placement"].clone())?,
            cluster_keys: file.clone(),
            continuation: None,
            coordinator: trial.clone(),
            connector: trial.clone(),
        };
        let caller = Caller {
            role: "gateway".into(),
            tenant: "tenant".into(),
            subject: "parent".into(),
            fresh: false,
        };
        let mut rejected = signed(&projection, &cluster_keys, CLUSTER, AUDIENCE, t, 600)?;
        rejected["kubernetes.io"]["secret"] = json!({"name":"unbound"});
        let rejected = encode(&h, &rejected, &cluster_signer)?;
        for (path, body) in [
            (
                OPERATIONS,
                json!({"request":{"attempt":"a"},"projection":rejected}),
            ),
            (
                execution::PATH,
                json!({"request":{"jsonrpc":"2.0","method":"tools/list","params":{},"id":1},
                "protocol":"2025-06-18","projection":rejected}),
            ),
        ] {
            assert_eq!(
                bridge.handle(caller.clone(), "POST", path, body).await?,
                denied()
            );
        }
        assert_eq!(trial.calls.get(), 0);
        let poll = json!({"request":{"attempt":"a"},"projection":projection});
        let action =
            json!({"request":{"attempt":"a","proposal":{"quantity":3}},"projection":projection});
        let submit = |body: Value| bridge.handle(caller.clone(), "POST", OPERATIONS, body);
        assert_eq!(submit(action.clone()).await?.0, 503);
        Queue::observe(
            &trial.db,
            "tenant",
            "a",
            json!({"generation":1,"revision":3,"observedAt":t,
            "event":{"type":"running","grantRevision":1,"access":"fullControl","podName":"agent-a-123","podUid":"p","guardExpiry":t+30}}),
            t,
        )?;
        assert_eq!(submit(poll).await?, (200, json!({"ready":true})));
        assert_eq!(trial.calls.get(), 0);
        assert_eq!(
            submit(action.clone()).await?,
            (202, json!({"status":"pending"}))
        );
        assert_eq!(trial.calls.get(), 1);
        std::fs::write(file, serde_json::to_vec(&signing_key("replacement")?.1)?)?;
        assert_eq!(submit(action).await?.0, 403);
        assert_eq!(trial.calls.get(), 1);
        Ok(())
    }
}
