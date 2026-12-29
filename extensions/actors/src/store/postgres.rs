//! One authoritative, versioned row per tenant. The in-memory SQLite
//! projection runs the same transition code as the single-writer store.
//! No output (in particular, no send right) escapes until compare-and-swap
//! succeeds. A dead connection or lost response is never retried here.
use super::*;
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::Arc};
use tokio_postgres::{
    Client,
    config::{SslMode, TargetSessionAttrs},
};
use tokio_postgres_rustls::MakeRustlsConnect;

const FORMAT: i32 = 1;
const LIMIT: usize = 32 << 20;
const TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    host: String,
    port: u16,
    database: String,
    user: String,
    ca: PathBuf,
    identity: PathBuf,
    pub writer_epoch: i64,
}

impl Config {
    pub fn resolve(&mut self, base: &Path) -> Result<()> {
        self.ca = base.join(&self.ca);
        self.identity = base.join(&self.identity);
        self.connection()?;
        Ok(())
    }

    fn connection(&self) -> Result<Remote> {
        ensure!(
            self.writer_epoch > 0
                && self.port > 0
                && !self.host.is_empty()
                && self
                    .host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".:-".contains(&b))
                && !self.user.is_empty()
                && !self.database.is_empty(),
            "invalid PostgreSQL endpoint"
        );
        let mut roots = RootCertStore::empty();
        for cert in CertificateDer::pem_file_iter(&self.ca)? {
            roots.add(cert?)?;
        }
        ensure!(!roots.is_empty(), "missing PostgreSQL trust roots");
        let tls = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_root_certificates(roots)
        .with_client_auth_cert(
            CertificateDer::pem_file_iter(&self.identity)?
                .collect::<std::result::Result<_, _>>()?,
            PrivateKeyDer::from_pem_file(&self.identity)?,
        )?;
        let mut pg = tokio_postgres::Config::new();
        pg.host(&self.host).port(self.port).dbname(&self.database).user(&self.user)
            .application_name("litek8s-actors")
            .ssl_mode(SslMode::Require).target_session_attrs(TargetSessionAttrs::ReadWrite)
            .connect_timeout(TIMEOUT)
            .options("-c synchronous_commit=on -c statement_timeout=3000 -c lock_timeout=2000 -c search_path=pg_catalog");
        Ok(Remote {
            db: pg,
            tls: Arc::new(tls),
            epoch: self.writer_epoch,
        })
    }
}

pub(super) struct Remote {
    db: tokio_postgres::Config,
    tls: Arc<ClientConfig>,
    epoch: i64,
}

pub(super) struct Version {
    revision: i64,
    digest: Vec<u8>,
}

impl Remote {
    // This facade is synchronous, and may itself be called from a Tokio
    // runtime. Run the driver off-thread with a bounded lifetime. A timeout
    // discards the connection and the result, even during COMMIT.
    fn run<T: Send>(&self, f: impl AsyncFnOnce(Client) -> Result<T> + Send) -> Result<T> {
        std::thread::scope(|scope| {
            scope
                .spawn(|| -> Result<T> {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    runtime.block_on(async {
                        tokio::time::timeout(TIMEOUT, async {
                            let tls = MakeRustlsConnect::new((*self.tls).clone());
                            let (client, driver) = self
                                .db
                                .connect(tls)
                                .await
                                .context("PostgreSQL mTLS connection")?;
                            tokio::spawn(driver);
                            f(client).await
                        })
                        .await
                        .context("PostgreSQL operation timed out")?
                    })
                })
                .join()
                .map_err(|_| anyhow::anyhow!("PostgreSQL driver stopped"))?
        })
    }

    pub(super) fn read(&self, tenant: &str, db: &mut Connection) -> Result<Version> {
        let row = self.run(async |client| {
            client.query_one("SELECT revision,digest,payload FROM actors.journals
                WHERE tenant=$1 AND format_version=$2 AND writer_epoch=$3 AND octet_length(payload)<=33554432",
                &[&tenant,&FORMAT,&self.epoch]).await.context("missing tenant, unsupported journal or stale writer")
        })?;
        let version = Version {
            revision: row.try_get(0)?,
            digest: row.try_get(1)?,
        };
        let payload: &[u8] = row.try_get(2)?;
        ensure!(
            version.revision > 0
                && payload.len() <= LIMIT
                && Sha256::digest(payload)[..] == version.digest,
            "invalid journal revision or digest"
        );
        db.deserialize_read_exact("main", payload, payload.len(), false)?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")?;
        ensure!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? == 2
                && db.query_row("SELECT count(*),min(tenant) FROM sites", [], |r| Ok(r
                    .get::<_, i64>(
                    0
                )?
                    == 1
                    && r.get::<_, String>(1)? == tenant))?,
            "wrong projection schema or tenant"
        );
        migrate_reviews(db)?;
        recovery::check_schema(db)?;
        Ok(version)
    }

    pub(super) fn publish(
        &self,
        tenant: &str,
        version: Option<Version>,
        db: &mut Connection,
    ) -> Result<()> {
        let payload = db.serialize("main")?;
        ensure!(
            payload.len() <= LIMIT,
            "journal projection capacity exceeded"
        );
        let hash = Sha256::digest(&*payload).to_vec();
        let data = &*payload;
        self.run(async |client| {
            let count = if let Some(old) = version {
                if old.digest == hash {
                    // Recheck freshness even for reads, without rewriting a large row.
                    client.query("SELECT 1 FROM actors.journals WHERE tenant=$1 AND format_version=$2 AND writer_epoch=$3 AND revision=$4 AND digest=$5",
                        &[&tenant,&FORMAT,&self.epoch,&old.revision,&old.digest]).await?.len() as u64
                } else {
                    client.execute("UPDATE actors.journals SET revision=revision+1,digest=$6,payload=$7
                        WHERE tenant=$1 AND format_version=$2 AND writer_epoch=$3 AND revision=$4 AND digest=$5",
                        &[&tenant,&FORMAT,&self.epoch,&old.revision,&old.digest,&hash,&data]).await?
                }
            } else {
                client.execute("INSERT INTO actors.journals (tenant,format_version,writer_epoch,digest,payload) VALUES ($1,$2,$3,$4,$5)",
                    &[&tenant,&FORMAT,&self.epoch,&hash,&data]).await?
            };
            ensure!(count == 1, "journal changed or writer fenced");
            Ok(())
        })
    }
}
impl Journal {
    pub fn provision_postgres(config: &Config, a: &Authority) -> Result<()> {
        let mut initial = Self::open(Path::new(":memory:"))?;
        initial.enroll(a)?;
        config
            .connection()?
            .publish(&a.tenant, None, &mut initial.db)
    }

    pub fn open_postgres(config: &Config) -> Result<Self> {
        let mut journal = Self::open(Path::new(":memory:"))?;
        journal.remote = Some(config.connection()?);
        Ok(journal)
    }
}
