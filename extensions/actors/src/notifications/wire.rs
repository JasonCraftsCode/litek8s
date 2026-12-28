//! A component-independent delivery handoff. Only two endpoints are
//! accepted: a private Unix socket and a loopback mutual-TLS webhook.
use super::delivery::{Notice, Outcome};
use super::*;
use axum::{
    Extension, Json, Router, body::Bytes, extract::DefaultBodyLimit, http::StatusCode,
    routing::post,
};
use rustls::pki_types::CertificateDer;
use sha2::{Digest, Sha256};
use std::{
    net::SocketAddr,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UnixListener, UnixStream},
    time::timeout,
};

const LIMIT: usize = 4096;
const TIMEOUT: Duration = Duration::from_secs(2);
const MESSAGE: &str = "Open the authenticated source and review this reference.";

pub(super) fn private(path: &Path) -> Result<()> {
    let parent = path.parent().context("missing directory")?;
    let meta = parent.symlink_metadata()?;
    ensure!(
        path.is_absolute()
            && meta.is_dir()
            && meta.permissions().mode() & 0o077 == 0
            && !path.is_symlink(),
        "absolute path under a private directory required"
    );
    Ok(())
}

pub(super) fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Endpoint {
    Unix(PathBuf),
    Https(EndpointConfig),
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EndpointConfig {
    address: SocketAddr,
    ca: PathBuf,
    identity: PathBuf,
}
pub(super) enum Adapter {
    Unix(PathBuf),
    Https(reqwest::Client, String),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Reply {
    id: String,
    provider_ref: String,
    outcome: Outcome,
}

impl Endpoint {
    pub(super) fn connect(self) -> Result<Adapter> {
        match self {
            Self::Unix(path) => {
                private(&path)?;
                Ok(Adapter::Unix(path))
            }
            Self::Https(h) => {
                ensure!(h.address.ip().is_loopback(), "local webhook required");
                let roots = reqwest::Certificate::from_pem_bundle(&std::fs::read(h.ca)?)?;
                ensure!(!roots.is_empty(), "empty receiver CA");
                let client = reqwest::Client::builder()
                    .https_only(true)
                    .http1_only()
                    .tls_version_min(reqwest::tls::Version::TLS_1_3)
                    .tls_certs_only(roots)
                    .identity(reqwest::Identity::from_pem(&std::fs::read(h.identity)?)?)
                    .redirect(reqwest::redirect::Policy::none())
                    .no_proxy()
                    .retry(reqwest::retry::never())
                    .timeout(TIMEOUT)
                    .build()?;
                Ok(Adapter::Https(
                    client,
                    format!("https://{}/v1/deliver", h.address),
                ))
            }
        }
    }
}

async fn read<T: serde::de::DeserializeOwned>(s: &mut UnixStream) -> Result<T> {
    let n = s.read_u32().await? as usize;
    ensure!((1..=LIMIT).contains(&n), "oversize envelope");
    let mut bytes = vec![0; n];
    s.read_exact(&mut bytes).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

async fn write(s: &mut UnixStream, body: &impl Serialize) -> Result<()> {
    let data = serde_jcs::to_vec(body)?;
    ensure!(data.len() <= LIMIT, "oversize envelope");
    s.write_u32(data.len() as u32).await?;
    s.write_all(&data).await?;
    Ok(())
}

impl Adapter {
    async fn request(&self, n: &Notice) -> Result<Reply> {
        match self {
            Self::Unix(path) => {
                private(path)?;
                let mut stream = UnixStream::connect(path).await?;
                write(&mut stream, n).await?;
                read(&mut stream).await
            }
            Self::Https(client, url) => {
                let mut response = client.post(url).json(n).send().await?;
                ensure!(response.status() == 200, "provider returned no receipt");
                let mut data = Vec::new();
                while let Some(chunk) = response.chunk().await? {
                    ensure!(
                        data.len() + chunk.len() <= LIMIT,
                        "oversize provider receipt"
                    );
                    data.extend_from_slice(&chunk);
                }
                Ok(serde_json::from_slice(&data)?)
            }
        }
    }

    pub(super) async fn send(&self, n: &Notice) -> Outcome {
        match timeout(TIMEOUT, self.request(n)).await {
            Ok(Ok(r))
                if r.id == n.id
                    && r.provider_ref == n.provider_ref
                    && r.outcome != Outcome::Answered =>
            {
                r.outcome
            }
            // An absent socket or refused connection proves this invocation
            // never connected. A disconnect after writing proves nothing.
            Ok(Err(e))
                if matches!(self, Self::Unix(_))
                    && e.downcast_ref::<std::io::Error>().is_some_and(|e| {
                        matches!(
                            e.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                        )
                    }) =>
            {
                Outcome::Retryable
            }
            _ => Outcome::Uncertain,
        }
    }
}

struct Receiver {
    db: Connection,
    def: Definition,
}
impl Receiver {
    fn open(path: &Path) -> Result<Self> {
        private(path)?;
        let mut db = Connection::open(path)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let app: i64 = tx.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        if app == 0 {
            ensure!(
                tx.query_row("SELECT count(*) FROM sqlite_master", [], |r| r
                    .get::<_, i64>(0))?
                    == 0,
                "requires empty receiver database"
            );
            tx.execute_batch(
                "PRAGMA application_id=0x4c4b5258;
                CREATE TABLE receipts(id TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT;",
            )?;
        } else {
            ensure!(app == 0x4c4b5258, "wrong receiver journal");
        }
        tx.commit()?;
        Ok(Self {
            db,
            def: Definition::load()?,
        })
    }
    fn accept(&self, n: Notice) -> Result<Reply> {
        ensure!(
            [&n.id, &n.delivery_ref, &n.provider_ref]
                .into_iter()
                .all(|s| valid_digest(s))
                && matches!(n.severity.as_str(), "critical" | "warning")
                && n.message == MESSAGE
                && self.def.bindings.iter().any(|b| {
                    (self.def.contact(&b.component, &n.target).ok() == Some(n.channel.as_str()))
                        || (n.target == format!("test/{}", b.component) && n.channel == "webhook")
                }),
            "invalid handoff"
        );
        let data = serde_json::to_string(&n)?;
        self.db.execute(
            "INSERT INTO receipts VALUES(?,?) ON CONFLICT(id) DO NOTHING",
            params![n.id, data],
        )?;
        let existing: String =
            self.db
                .query_row("SELECT body FROM receipts WHERE id=?", [&n.id], |r| {
                    r.get(0)
                })?;
        ensure!(existing == data, "conflicting receipt");
        Ok(Reply {
            id: n.id,
            provider_ref: n.provider_ref,
            outcome: Outcome::Accepted,
        })
    }
}

pub async fn receiver(socket: &Path, db: &Path) -> Result<()> {
    private(socket)?;
    let sink = Receiver::open(db)?;
    let listener = UnixListener::bind(socket)?;
    loop {
        let (mut stream, _) = listener.accept().await?;
        let _ = timeout(TIMEOUT, async {
            let notice = read(&mut stream).await?;
            write(&mut stream, &sink.accept(notice)?).await
        })
        .await;
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Webhook {
    listen: SocketAddr,
    ca: PathBuf,
    cert: PathBuf,
    key: PathBuf,
    db: PathBuf,
    sender: String,
}

pub async fn webhook(config: &Path) -> Result<()> {
    let c: Webhook = serde_json::from_slice(&std::fs::read(config)?)?;
    ensure!(
        c.listen.ip().is_loopback() && valid_digest(&c.sender),
        "private receiver required"
    );
    let sink = Arc::new(Mutex::new(Receiver::open(&c.db)?));
    let app=Router::new().route("/v1/deliver",post(move|Extension(leaf):Extension<CertificateDer<'static>>,bytes:Bytes|async move{
        if hex::encode(Sha256::digest(leaf.as_ref()))!=c.sender{return Err(StatusCode::FORBIDDEN);}
        let n=serde_json::from_slice(&bytes).map_err(|_|StatusCode::BAD_REQUEST)?;
        let sink=sink.lock().map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?;
        sink.accept(n).map(Json).map_err(|_|StatusCode::CONFLICT)
    })).layer(DefaultBodyLimit::max(LIMIT));
    crate::api::local_listener(
        TcpListener::bind(c.listen).await?,
        &c.ca,
        &c.cert,
        &c.key,
        app,
    )
    .await
}
