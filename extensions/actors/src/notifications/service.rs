use super::*;
use super::{
    admin::Change,
    wire::{Adapter, Endpoint, private, valid_digest},
};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::DefaultBodyLimit,
    http::{HeaderMap, StatusCode, Uri},
    routing::post,
};
use rustls::pki_types::CertificateDer;
use sha2::{Digest, Sha256};
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{net::TcpListener, time::sleep};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    listen: SocketAddr,
    ca: PathBuf,
    cert: PathBuf,
    key: PathBuf,
    db: PathBuf,
    publishers: BTreeMap<String, String>,
    #[serde(default)]
    principals: Vec<Principal>,
    receiver: Endpoint,
    #[serde(rename = "routePlan")]
    route_plan: Option<RoutePlan>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RoutePlan {
    path: PathBuf,
    sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Principal {
    subject: String,
    component: String,
    role: Role,
    #[serde(default)]
    backup: bool,
    pin: String,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Role {
    Admin,
    Responder,
    Provider,
    Monitor,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Acknowledge {
    delivery_ref: String,
    revision: i64,
    reason: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Apply {
    change: Change,
    review: String,
    reason: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    #[serde(default)]
    after: i64,
}

struct PeerMap {
    publishers: BTreeMap<String, String>,
    principals: Vec<Principal>,
}
impl PeerMap {
    fn validate(&self, def: &Definition) -> Result<()> {
        let mut pins = BTreeSet::new();
        let mut subjects = BTreeSet::new();
        for (p, pin) in &self.publishers {
            def.by_publisher(p)?;
            ensure!(
                valid_digest(pin) && pins.insert(pin) && subjects.insert(p),
                "invalid publisher enrollment"
            );
        }
        for p in &self.principals {
            def.by_component(&p.component)?;
            ensure!(
                (!p.backup || p.role == Role::Responder)
                    && valid_digest(&p.pin)
                    && pins.insert(&p.pin)
                    && valid_id(&p.subject)
                    && subjects.insert(&p.subject),
                "ambiguous principal"
            );
        }
        ensure!(!pins.is_empty(), "no authorized peers");
        Ok(())
    }

    fn dispatch(
        &self,
        s: &mut Sender,
        pin: &str,
        path: &str,
        bytes: &[u8],
        at: i64,
    ) -> Result<Value> {
        let request = crate::api::parse_object(bytes)?;
        if let Some((p, _)) = self.publishers.iter().find(|(_, v)| *v == pin) {
            return match path {
                "/v1/events" => s.event(p, &serde_json::from_value(request)?, at),
                "/v1/alerts" => s.batch(p, bytes, at),
                _ => bail!("publisher denied"),
            };
        }
        let peer = self
            .principals
            .iter()
            .find(|p| p.pin == pin)
            .context("not enrolled")?;
        let (c, who) = (peer.component.as_str(), peer.subject.as_str());
        match (&peer.role, path) {
            (Role::Admin, "/v1/preview") => s.preview(c, &serde_json::from_value(request)?, at),
            (Role::Admin, "/v1/apply") => {
                let req: Apply = serde_json::from_value(request)?;
                s.apply(c, who, &req.change, &req.review, &req.reason, at)
            }
            (Role::Admin, "/v1/test") if request == json!({}) => s.test_contact(c, who, at),
            (Role::Admin, "/v1/status") => {
                let history: History = serde_json::from_value(request)?;
                s.status(c, history.after)
            }
            (Role::Monitor, "/v1/health") if request == json!({}) => s.health(c),
            (Role::Responder, "/v1/ack") => {
                let req: Acknowledge = serde_json::from_value(request)?;
                s.acknowledge(
                    c,
                    (who, peer.backup),
                    &req.delivery_ref,
                    req.revision,
                    &req.reason,
                    at,
                )?;
                Ok(json!({"acknowledged":true}))
            }
            (Role::Provider, "/v1/callback") => {
                s.callback(c, &serde_json::from_value(request)?, at)?;
                Ok(json!({"recorded":true}))
            }
            _ => bail!("action denied"),
        }
    }
}

impl Sender {
    fn health(&self, c: &str) -> Result<Value> {
        let (queued,failed,uncertain,due):(i64,i64,i64,Option<i64>)=self.db.query_row(
            "SELECT count(*) FILTER(WHERE s.state='queued'),count(*) FILTER(WHERE s.state='failed'),
                count(*) FILTER(WHERE s.state='uncertain'),min(due) FILTER(WHERE s.state='queued')
                FROM sends s JOIN episodes e ON s.episode=e.ref WHERE e.component=?",[c],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        Ok(json!({"component":c,"queued":queued,"failed":failed,"uncertain":uncertain,"next":due}))
    }

    fn status(&self, c: &str, after: i64) -> Result<Value> {
        ensure!(after >= 0, "invalid cursor");
        let mut q = self.db.prepare(
            "SELECT cursor,entry FROM (SELECT row_number() OVER(ORDER BY id) AS cursor,entry
                FROM audit WHERE component=?) WHERE cursor>? ORDER BY cursor LIMIT 100",
        )?;
        let mut history = vec![];
        for row in q.query_map(params![c, after], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })? {
            let (cursor, data) = row?;
            let mut entry: Value = serde_json::from_str(&data)?;
            entry["cursor"] = json!(cursor);
            history.push(entry);
        }
        let last:Option<String>=self.db.query_row("SELECT entry FROM audit WHERE component=?
            AND outcome IN ('uncertain','accepted','delivered','failed','answered') ORDER BY id DESC LIMIT 1",
            [c],|r|r.get(0)).optional()?;
        let last = last
            .map(|v| serde_json::from_str::<Value>(&v))
            .transpose()?;
        let active = Active::load(&self.db, c, None)?;
        let mut units = json!({"total":0,"sms":0,"voice":0});
        // Quotas are shared by publisher. The component's operator may
        // inspect only that component's own reservation counts.
        let mut spend = self.db.prepare(
            "SELECT json_extract(entry,'$.channel'),count(*) FROM audit
           WHERE component=? AND at/86400=(SELECT clock/86400 FROM profile)
           AND outcome='uncertain' AND json_extract(entry,'$.reason')='reserved-before-send'
           GROUP BY json_extract(entry,'$.channel')",
        )?;
        let mut total = 0;
        for row in spend.query_map([c], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (category, used) = row?;
            if matches!(category.as_str(), "sms" | "voice") {
                units[category] = json!(used);
            }
            total += used;
        }
        units["total"] = json!(total);
        Ok(
            json!({"binding":admin::outline(&active,&self.def)?,"spentUnits":units,
            "lastDelivery":last,"health":self.health(c)?,"audit":history}),
        )
    }
}

fn now() -> Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_secs()
        .try_into()?)
}

async fn pump(sender: Arc<Mutex<Sender>>, adapter: Adapter) -> Result<()> {
    loop {
        let n = {
            let mut sender = sender.lock().map_err(|_| anyhow::anyhow!("sender lock"))?;
            let at = now()?;
            if sender.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sends WHERE state='queued' AND due<=?)",
                [at],
                |r| r.get::<_, bool>(0),
            )? {
                sender.claim(at)?
            } else {
                None
            }
        };
        if let Some(n) = n {
            let outcome = adapter.send(&n).await;
            sender
                .lock()
                .map_err(|_| anyhow::anyhow!("sender lock"))?
                .settle(&n, outcome, now()?)?;
        } else {
            sleep(Duration::from_millis(100)).await;
        }
    }
}

pub async fn serve(config: &Path) -> Result<()> {
    let data = crate::api::parse_object(&std::fs::read(config)?)?;
    let c: Config = serde_json::from_value(data)?;
    ensure!(c.listen.ip().is_loopback(), "loopback required");
    private(&c.db)?;
    let peers = Arc::new(PeerMap {
        publishers: c.publishers,
        principals: c.principals,
    });
    let definition = match c.route_plan {
        Some(plan) => {
            ensure!(plan.path.is_absolute(), "absolute route plan path required");
            Definition::reviewed(&plan.path, &plan.sha256)?
        }
        None => Definition::load()?,
    };
    peers.validate(&definition)?;
    let adapter = c.receiver.connect()?;
    let sender = Arc::new(Mutex::new(Sender::open_with(&c.db, definition)?));
    let listener = TcpListener::bind(c.listen).await?;
    let state = sender.clone();
    let app = Router::new()
        .fallback(post(
            move |Extension(leaf): Extension<CertificateDer<'static>>,
                  uri: Uri,
                  headers: HeaderMap,
                  bytes: Bytes| {
                let peers = peers.clone();
                let state = state.clone();
                async move {
                    if uri.query().is_some()
                        || headers.get_all("content-type").iter().count() != 1
                        || !headers
                            .get("content-type")
                            .is_some_and(|v| v == "application/json")
                    {
                        return Err(StatusCode::BAD_REQUEST);
                    }
                    let pin = hex::encode(Sha256::digest(leaf.as_ref()));
                    let mut sender = state.lock().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                    let at = now().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                    peers
                        .dispatch(&mut sender, &pin, uri.path(), &bytes, at)
                        .map(Json)
                        .map_err(|e| {
                            if e.downcast_ref::<rusqlite::Error>().is_some_and(|err| {
                                err.sqlite_error_code()
                                    .is_some_and(|c| c != rusqlite::ErrorCode::ConstraintViolation)
                            }) {
                                StatusCode::SERVICE_UNAVAILABLE
                            } else {
                                StatusCode::FORBIDDEN
                            }
                        })
                }
            },
        ))
        .layer(DefaultBodyLimit::max(128 * 1024));
    tokio::select! {
        r=crate::api::local_listener(listener,&c.ca,&c.cert,&c.key,app)=>r,
        r=pump(sender,adapter)=>r,
    }
}
