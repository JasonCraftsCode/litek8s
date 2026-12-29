//! The protected connector translates a single bound gateway request into a
//! single coordinator call. Only the winner of a claim can reach dispatch.
//! Recovery is a separate mTLS capability, never an action exposed to the Job.
pub(crate) mod https;
use self::https::{Endpoint, Peer};
use crate::{
    api::{self, Caller},
    contract::Proposal,
    inventory::{INITIAL_STOCK, Order, valid_id},
    runner::gateway::{self, Handoff, bridge::Transport},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::runtime::Handle;

const OPERATIONS: &str = "/v1alpha1/operations";
type Reply = (u16, Value);

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Settings {
    tls_config: PathBuf,
    tenant: String,
    gateway: String,
    route: String,
    gateway_keys: PathBuf,
    generation: i64,
    coordinator: Endpoint,
    inventory: Endpoint,
    recovery: Option<Recovery<Endpoint>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recovery<T, I = T> {
    subject: String,
    coordinator: T,
    inventory: I,
}

pub(crate) struct Connector<T = Peer> {
    tenant: String,
    gateway: String,
    route: String,
    gateway_keys: Option<PathBuf>,
    generation: i64,
    coordinator: T,
    inventory: Peer,
    recovery: Option<Recovery<T, Peer>>,
}

fn denied() -> Reply {
    (403, json!({"reason":"connector_denied"}))
}

fn unavailable() -> Reply {
    (503, json!({"reason":"connector_unavailable"}))
}

fn unknown(id: &str) -> Reply {
    (202, json!({"operationId":id,"status":"unknown"}))
}

// Never pass internal control fields, tokens, or provider responses to a Job.
fn status((code, body): Reply, expected: Option<&str>) -> Reply {
    if matches!(code, 400 | 403 | 404 | 409 | 429 | 503) {
        let reason = body["reason"]
            .as_str()
            .filter(|v| valid_id(v))
            .unwrap_or("coordinator_refused");
        return (code, json!({"reason":reason}));
    }
    if !matches!(code, 200 | 202)
        || !body["operationId"].as_str().is_some_and(valid_id)
        || expected.is_some_and(|id| body["operationId"] != id)
        || !body["status"].as_str().is_some_and(valid_id)
        || !body["digest"]
            .as_str()
            .is_some_and(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return unavailable();
    }
    let mut public = json!({});
    for field in [
        "operationId",
        "status",
        "digest",
        "requestId",
        "revision",
        "cancelled",
        "expires",
    ] {
        if let Some(value) = body.get(field) {
            public[field] = value.clone();
        }
    }
    (code, public)
}

impl Connector {
    fn open(base: &Path, cfg: Settings) -> Result<Self> {
        ensure!(
            valid_id(&cfg.tenant)
                && !cfg.gateway.is_empty()
                && !cfg.route.is_empty()
                && cfg.generation > 0,
            "invalid connector binding"
        );
        let coordinator = Peer::open(base, cfg.coordinator)?;
        let inventory = Peer::open(base, cfg.inventory)?;
        ensure!(
            !coordinator.same_origin(&inventory) && !coordinator.same_credential(&inventory),
            "coordinator and inventory require distinct origins and client identities"
        );
        let recovery = if let Some(recovery) = cfg.recovery {
            let close = Peer::open(base, recovery.coordinator)?;
            let reconcile = Peer::open(base, recovery.inventory)?;
            ensure!(
                !recovery.subject.is_empty()
                    && recovery.subject != cfg.gateway
                    && inventory.same_origin(&reconcile)
                    && !inventory.same_origin(&close)
                    && !close.same_credential(&reconcile)
                    && [&coordinator, &inventory]
                        .iter()
                        .all(|peer| !peer.same_credential(&close)
                            && !peer.same_credential(&reconcile)),
                "invalid recovery endpoint or shared credential"
            );
            Some(Recovery {
                subject: recovery.subject,
                coordinator: close,
                inventory: reconcile,
            })
        } else {
            None
        };
        let connector = Self {
            tenant: cfg.tenant,
            gateway: cfg.gateway,
            route: cfg.route,
            gateway_keys: Some(base.join(cfg.gateway_keys)),
            generation: cfg.generation,
            coordinator,
            inventory,
            recovery,
        };
        connector.keys()?;
        Ok(connector)
    }
}

impl<T: Transport> Connector<T> {
    pub(crate) fn tenant(&self) -> &str {
        &self.tenant
    }
    pub(crate) fn local(
        config: &crate::coordinator::resident::Config,
        tenant: &str,
        route: &str,
        coordinator: T,
        close: T,
    ) -> Result<Self> {
        let (inventory, reconciliation) = config.peers()?;
        Ok(Self {
            tenant: tenant.to_owned(),
            gateway: "service/gateway".into(),
            route: route.to_owned(),
            gateway_keys: None,
            generation: config.generation,
            coordinator,
            inventory,
            recovery: Some(Recovery {
                subject: "service/recovery".into(),
                coordinator: close,
                inventory: reconciliation,
            }),
        })
    }

    // Re-open on each verification so atomically replacing the mounted JWKS
    // withdraws a key even when a claim response is already in flight.
    fn keys(&self) -> Result<Value> {
        gateway::load_keys(
            self.gateway_keys
                .as_deref()
                .context("missing fixture keys")?,
        )
    }

    fn verify(&self, body: &Value, proof: Option<Handoff<'_>>) -> Result<()> {
        if let Some(proof) = proof {
            let Handoff::Operation(binding) = proof else {
                anyhow::bail!("expected operation")
            };
            let a = binding.check(
                &self.tenant,
                "POST",
                body,
                crate::identity::now()?.try_into()?,
            )?;
            ensure!(
                self.gateway_keys.is_none() && a.placement.route == self.route,
                "wrong gateway route"
            );
            return Ok(());
        }
        ensure!(self.gateway_keys.is_some(), "missing local binding");
        let mut signed = body.clone();
        let assertion = signed
            .as_object_mut()
            .and_then(|map| map.remove("assertion"))
            .context("missing gateway assertion")?;
        let a = gateway::verify_binding(
            &self.tenant,
            assertion.as_str().context("invalid gateway assertion")?,
            &self.keys()?,
            "POST",
            &signed,
            crate::identity::now()?.try_into()?,
        )?;
        ensure!(a.placement.route == self.route, "incorrect gateway route");
        Ok(())
    }

    pub(crate) async fn handle(
        &self,
        caller: Caller,
        method: &str,
        path: &str,
        body: Value,
        proof: Option<Handoff<'_>>,
    ) -> Reply {
        if caller.tenant != self.tenant || method != "POST" {
            return denied();
        }
        if caller.role == "recovery" {
            return self.close(&caller.subject, path, &body).await;
        }
        if caller.role != "gateway"
            || caller.subject != self.gateway
            || path != OPERATIONS
            || self.verify(&body, proof).is_err()
        {
            return denied();
        }
        let Ok(proposal) = Proposal::deserialize(&body["proposal"]) else {
            return denied();
        };
        if proposal.validate().is_err() {
            return denied();
        }
        match proposal.action.as_str() {
            "inventory.lookup@1" if body.get("operationId").is_none() => {
                return self.stock(&proposal, &body, proof).await;
            }
            "inventory.reserve@1" | "support.reserveOwnOrder@1" => {}
            _ => return denied(),
        }
        let Some(id) = body.get("operationId") else {
            return match self.coordinator.post(OPERATIONS, &body, proof).await {
                Ok(response) => status(response, None),
                Err(_) => unavailable(),
            };
        };
        let Some(id) = id.as_str().filter(|id| valid_id(id)) else {
            return denied();
        };
        let claim = format!("{OPERATIONS}/{id}/claim");
        let Ok((code, reply)) = self.coordinator.post(&claim, &body, proof).await else {
            // The issue transaction might have committed. There is no order
            // available to look up and the caller must not obtain another send.
            return unknown(id);
        };
        if code != 200 || reply["issued"] != true {
            return status((code, reply), Some(id));
        }
        let Ok(order) = Order::parse(&reply["order"]) else {
            return unknown(id);
        };
        if !self.matches_proposal(&order, &proposal)
            || order.operation_id != id
            || reply.get("digest").is_some_and(|v| v != order.digest)
            || reply.get("operationId").is_some_and(|v| v != id)
            || self.verify(&body, proof).is_err()
        {
            return unknown(id);
        }
        self.reconcile(&self.inventory, &reply["order"], &order, false)
            .await
    }

    fn matches_proposal(&self, order: &Order<'_>, proposal: &Proposal) -> bool {
        order.tenant == self.tenant
            && order.generation == self.generation
            && order.order == proposal.target.order
            && order.revision == proposal.target.revision
            && order.warehouse == proposal.target.warehouse
            && order.sku == proposal.arguments.sku
            && u64::from(order.quantity) == proposal.arguments.quantity
    }

    async fn stock(&self, proposal: &Proposal, body: &Value, proof: Option<Handoff<'_>>) -> Reply {
        // Only a committed source record permits a read. Never turn a stock
        // request into a claim, reservation, receipt lookup, or settlement.
        let Ok((code, reply)) = self.coordinator.post(OPERATIONS, body, proof).await else {
            return unavailable();
        };
        if code >= 400 {
            return status((code, reply), None);
        }
        let original = &reply["lookup"];
        let Ok(order) = Order::parse(original) else {
            return unavailable();
        };
        if code != 200
            || reply["status"] != "read_authorized"
            || reply["operationId"] != order.operation_id
            || reply["digest"] != order.digest
            || !self.matches_proposal(&order, proposal)
            || self.verify(body, proof).is_err()
        {
            return denied();
        }
        let Ok((200, mut result)) = self
            .inventory
            .post("/v1alpha1/inventory/stock", original)
            .await
        else {
            return unavailable();
        };
        let Some(available) = result
            .as_object_mut()
            .and_then(|v| v.remove("available"))
            .and_then(|v| v.as_u64())
            .filter(|n| *n <= u64::from(INITIAL_STOCK))
        else {
            return unavailable();
        };
        if result != *original || self.verify(body, proof).is_err() {
            return unavailable();
        }
        (
            200,
            json!({"operationId":order.operation_id,"digest":order.digest,"status":"completed",
            "stock":{"order":order.order,"revision":order.revision,"sku":order.sku,
                "warehouse":order.warehouse,"available":available}}),
        )
    }

    async fn close(&self, subject: &str, path: &str, body: &Value) -> Reply {
        let Some(recovery) = &self.recovery else {
            return denied();
        };
        let Some(id) = path
            .strip_prefix("/v1alpha1/operations/")
            .and_then(|s| s.strip_suffix("/close"))
            .filter(|id| valid_id(id))
        else {
            return denied();
        };
        if subject != recovery.subject
            || body.as_object().is_none_or(|map| map.len() != 1)
            || !body["revision"]
                .as_u64()
                .is_some_and(|n| (1..=9_007_199_254_740_991).contains(&n))
        {
            return denied();
        }
        let Ok((code, mut reply)) = recovery.coordinator.post(path, body, None).await else {
            return unavailable();
        };
        if code != 200 || reply.get("order").is_none() {
            return status((code, reply), Some(id));
        }
        let original = &mut reply["order"];
        // A verified old operation can be reconciled by a newly fenced site.
        // This is the only path that can change the provider generation.
        if !original["generation"]
            .as_i64()
            .is_some_and(|g| (1..=self.generation).contains(&g))
        {
            return denied();
        }
        original["generation"] = json!(self.generation);
        let Ok(order) = Order::parse(original) else {
            return denied();
        };
        if order.tenant != self.tenant || order.operation_id != id {
            return denied();
        }
        self.reconcile(&recovery.inventory, original, &order, true)
            .await
    }

    async fn reconcile(
        &self,
        peer: &Peer,
        original: &Value,
        order: &Order<'_>,
        close: bool,
    ) -> Reply {
        let path = if close {
            "/v1alpha1/inventory/close"
        } else {
            "/v1alpha1/inventory/deliver"
        };
        let id = order.operation_id;
        let evidence = match peer.post(path, original).await {
            Ok((200, receipt)) => receipt,
            _ => match peer.post("/v1alpha1/inventory/lookup", original).await {
                Ok((200, receipt)) => receipt,
                _ => return unknown(id),
            },
        };
        // The trial provider always supplies both final dimensions, or a
        // permanent zero marker. Never infer either from a missing lookup.
        if evidence != order.receipt(false) && evidence != order.receipt(true) {
            return unknown(id);
        }
        match self
            .coordinator
            .post(&format!("{OPERATIONS}/{id}/receipts"), &evidence, None)
            .await
        {
            Ok((code @ (200 | 202), summary)) if summary["digest"] == order.digest => {
                status((code, summary), Some(id))
            }
            _ => unknown(id),
        }
    }
}

/// HTTPS transport fixture for protocol and lost-response tests.
#[doc(hidden)]
pub async fn run(config: &Path) -> Result<()> {
    let cfg: Settings =
        serde_json::from_slice(&std::fs::read(config).context("read connector settings")?)
            .context("invalid connector settings")?;
    let base = config
        .parent()
        .context("expected connector configuration file")?;
    let tls = base.join(&cfg.tls_config);
    let connector = Connector::open(base, cfg)?;
    // The synchronous service adapter runs on the bounded blocking pool.
    // Drive reqwest on that same runtime, with a separate pool per identity.
    let runtime = Handle::current();
    api::serve(&tls, move |caller, method, path, body| {
        Ok(runtime.block_on(connector.handle(caller, method, path, body, None)))
    })
    .await
}
