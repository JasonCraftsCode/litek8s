//! Optional private A2A status callbacks. A fixed administrator-enrolled
//! destination can only receive the registering requester's review status.
//! This worker never submits messages, grants authority or holds a client key
//! belonging to the requester. Every retry resolves the public leaf anew.
use super::*;
use crate::connector::https::{Endpoint as Destination, Peer as Receiver};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use rustls::{
    pki_types::UnixTime,
    server::{WebPkiClientVerifier, danger::ClientCertVerifier},
};
use tokio::sync::{Mutex, Notify};

const SUFFIX: &str = "/v1alpha1/a2a/notifications";
const CAPACITY: i64 = 32;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    tenant: String,
    pub(super) subject: String,
    destination: Destination,
}

pub(super) struct Worker {
    tenant: String,
    subject: String,
    receiver: Receiver,
    url: String,
    pin: String,
    verifier: Arc<dyn ClientCertVerifier>,
    db: PathBuf,
    gate: Mutex<()>,
    wake: Notify,
}

struct Subscription {
    id: String,
    task: String,
    leaf: Vec<u8>,
    intent: String,
    expires: i64,
    delivered: Option<String>,
}

async fn transact<T: std::marker::Send + 'static>(
    path: &Path,
    action: impl FnOnce(&Connection) -> Result<T> + std::marker::Send + 'static,
) -> Result<T> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut db =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.busy_timeout(Duration::from_millis(300))?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS a2a_callbacks(
            id TEXT PRIMARY KEY, site TEXT NOT NULL, task TEXT NOT NULL,
            leaf BLOB NOT NULL, intent TEXT NOT NULL, expires INTEGER NOT NULL,
            delivered TEXT, poll INTEGER NOT NULL, UNIQUE(site,task)
        ) STRICT;",
        )?;
        tx.execute(
            "DELETE FROM a2a_callbacks WHERE expires<=?1",
            [i64::try_from(now()?)?],
        )?;
        let value = action(&tx)?;
        tx.commit()?;
        Ok(value)
    })
    .await?
}

impl Worker {
    pub(super) fn prepare(s: &Settings, cfg: &Config, base: &Path) -> Result<Self> {
        ensure!(
            cfg.tls_profile == tls::Profile::Standard
                && cfg.identities.iter().any(|i| i.tenant == s.tenant
                    && i.subject == s.subject
                    && i.role == "requester"),
            "callback requires a pinned requester under standard TLS"
        );
        let (receiver, endpoint) = Receiver::pinned(base, s.destination.clone())?;
        let url = format!("{}{SUFFIX}", receiver.origin());
        let pin = digest(&("actors/a2a/callback/v1", &s.tenant, &s.subject, endpoint))?;
        let verifier = WebPkiClientVerifier::builder_with_provider(
            Arc::new(tls::roots(&cfg.client_ca)?),
            Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
        )
        .build()?;
        Ok(Self {
            tenant: s.tenant.clone(),
            subject: s.subject.clone(),
            receiver,
            url,
            pin,
            verifier,
            db: cfg
                .enrollment_db
                .clone()
                .context("missing enrollment database")?,
            gate: Mutex::new(()),
            wake: Notify::new(),
        })
    }

    pub(super) fn matches(&self, c: &Caller) -> bool {
        c.tenant == self.tenant && c.subject == self.subject && c.role == "requester" && c.fresh
    }

    fn validate_leaf(&self, leaf: &CertificateDer<'_>) -> bool {
        self.verifier
            .verify_client_cert(leaf, &[], UnixTime::now())
            .is_ok()
    }

    pub(super) async fn configure(
        &self,
        app: &Arc<App>,
        peer: Peer,
        caller: &Caller,
        rpc_id: &Value,
        method: &str,
        params: Value,
    ) -> Result<Reply> {
        let bad = || fault(rpc_id, -32602);
        let absent = || fault(rpc_id, -32001);
        let Some(key) = params["taskId"].as_str().filter(|s| valid_id(s)) else {
            return Ok(bad());
        };
        let Some(op) = lookup(app, &peer, key).await else {
            return Ok(absent());
        };
        let intent = op["digest"].as_str().context("missing intent")?.to_owned();
        let id = digest(&(
            &self.pin,
            context(caller, key)?,
            &intent,
            peer.leaf.as_ref(),
        ))?;
        let config = json!({"id":id,"taskId":key,"url":self.url});
        let create = method == "CreateTaskPushNotificationConfig";
        let list = method == "ListTaskPushNotificationConfigs";
        let delete = method == "DeleteTaskPushNotificationConfig";
        if create {
            if params != json!({"taskId":key,"url":self.url})
                || op["status"] != "pending"
                || !self.validate_leaf(&peer.leaf)
            {
                return Ok(bad());
            }
        } else if list {
            if params != json!({"taskId":key}) {
                return Ok(bad());
            }
        } else if params != json!({"taskId":key,"id":id}) {
            return Ok(absent());
        }
        let _guard = self.gate.lock().await;
        let site = self.pin.clone();
        let task = key.to_owned();
        let exists = transact(&self.db, move |db| {
            if delete {
                return Ok(db.execute(
                    "DELETE FROM a2a_callbacks WHERE id=?1 AND site=?2",
                    [&id, &site],
                )? == 1);
            }
            if create {
                let at = i64::try_from(now()?)?;
                let expires = op["expires"]
                    .as_i64()
                    .filter(|n| *n > at && *n <= at.saturating_add(300))
                    .context("expired operation")?;
                db.execute(
                    "INSERT OR IGNORE INTO a2a_callbacks
                    SELECT ?1,?2,?3,?4,?5,?6,NULL,0 WHERE
                    (SELECT count(*) FROM a2a_callbacks WHERE site=?2) < ?7",
                    params![
                        id,
                        site,
                        task,
                        peer.leaf.as_ref(),
                        intent,
                        expires,
                        CAPACITY
                    ],
                )?;
            }
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM a2a_callbacks WHERE id=?1 AND site=?2)",
                [&id, &site],
                |r| r.get::<_, bool>(0),
            )?)
        })
        .await?;
        if list {
            let configs: Vec<_> = exists.then_some(config).into_iter().collect();
            return Ok(success(
                rpc_id,
                json!({"configs":configs,"nextPageToken":""}),
            ));
        }
        if !exists {
            return Ok(absent());
        }
        if create {
            self.wake.notify_one();
        }
        Ok(success(rpc_id, if delete { json!({}) } else { config }))
    }

    async fn take(&self) -> Result<Option<Subscription>> {
        let site = self.pin.clone();
        transact(&self.db, move |db| {
            let at = i64::try_from(now()?)?;
            let sub = db
                .query_row(
                    "SELECT id,task,leaf,intent,expires,delivered FROM a2a_callbacks
                WHERE site=?1 AND poll<=?2 ORDER BY poll,rowid LIMIT 1",
                    params![site, at],
                    |r| {
                        Ok(Subscription {
                            id: r.get(0)?,
                            task: r.get(1)?,
                            leaf: r.get(2)?,
                            intent: r.get(3)?,
                            expires: r.get(4)?,
                            delivered: r.get(5)?,
                        })
                    },
                )
                .optional()?;
            if let Some(s) = &sub {
                db.execute(
                    "UPDATE a2a_callbacks SET poll=?1 WHERE id=?2",
                    params![at + 3, s.id],
                )?;
            }
            Ok(sub)
        })
        .await
    }

    async fn send(&self, app: &Arc<App>, sub: Subscription) -> Result<()> {
        let peer = Peer {
            leaf: CertificateDer::from(sub.leaf),
            proof: None,
        };
        let Some(c) = app.directory.resolve(&peer.leaf, now()?) else {
            return Ok(());
        };
        if !self.matches(&c)
            || !app.directory.enabled(&c)
            || !self.validate_leaf(&peer.leaf)
            || digest(&(
                &self.pin,
                context(&c, &sub.task)?,
                &sub.intent,
                peer.leaf.as_ref(),
            ))? != sub.id
        {
            return Ok(());
        }
        let (status, access) = app
            .clone()
            .invoke_tool(peer.clone(), "GET", CARD, json!({}))
            .await;
        if !status.is_success() || access["available"] != true {
            return Ok(());
        }
        let Some(op) = lookup(app, &peer, &sub.task).await else {
            return Ok(());
        };
        if op["digest"] != sub.intent
            || op["expires"] != sub.expires
            || i64::try_from(now()?)? >= sub.expires
        {
            return Ok(());
        }
        let message = task(&c, &op)?;
        let event = digest(&(&sub.id, &message["status"], &op["revision"]))?;
        if sub.delivered.as_ref() == Some(&event) {
            return Ok(());
        }
        let payload = json!({"statusUpdate":{"taskId":sub.task,"contextId":message["contextId"],
            "status":message["status"],"metadata":{"deliveryId":event}}});
        // A redirect, connection loss or non-success never acknowledges a hint.
        // Re-evaluate live authority and status on the next bounded attempt.
        if self.receiver.notify(SUFFIX, &payload).await.is_ok() {
            transact(&self.db, move |db| {
                db.execute(
                    "UPDATE a2a_callbacks SET delivered=?1 WHERE id=?2",
                    params![event, sub.id],
                )?;
                Ok(())
            })
            .await?;
        }
        Ok(())
    }

    pub(super) async fn run(&self, app: &Arc<App>) -> Result<()> {
        loop {
            {
                let _guard = self.gate.lock().await;
                // The optional relay must not take down cancellation or
                // reconciliation when its store is busy or unavailable.
                match self.take().await {
                    Ok(Some(sub)) => {
                        if self.send(app, sub).await.is_err() {
                            eprintln!("A2A callback state unavailable");
                        }
                        continue;
                    }
                    Ok(None) => {}
                    Err(_) => eprintln!("A2A subscription store unavailable"),
                }
            }
            tokio::select! {
                _ = self.wake.notified()=>{},
                _ = tokio::time::sleep(Duration::from_secs(1))=>{},
            }
        }
    }
}
