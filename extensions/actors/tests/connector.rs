//! Synthetic loopback trial. All keys, listeners and databases belong to the
//! individual test. No installed cluster or ambient certificate is consulted.
use anyhow::{Context, Result, ensure};
use litek8s_actors::inventory::{self, Cursor, Page};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use reqwest::{Certificate, Client, Identity, StatusCode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, net::SocketAddr, path::PathBuf, time::Duration};
use tempfile::TempDir;
use tokio::{
    net::TcpStream,
    task::JoinHandle,
    time::{sleep, timeout},
};

struct Site {
    dir: TempDir,
    ca: Issuer<'static, KeyPair>,
}

impl Site {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let key = KeyPair::generate()?;
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let root = params.self_signed(&key)?;
        fs::write(dir.path().join("ca.pem"), root.pem())?;
        let ca = Issuer::new(params, key);
        let server_key = KeyPair::generate()?;
        let server =
            CertificateParams::new(vec!["127.0.0.1".into()])?.signed_by(&server_key, &ca)?;
        fs::write(dir.path().join("server.pem"), server.pem())?;
        fs::write(dir.path().join("key.pem"), server_key.serialize_pem())?;
        Ok(Self { dir, ca })
    }

    fn enroll(&self, name: &str, role: &str) -> Result<Value> {
        let key = KeyPair::generate()?;
        let cert =
            CertificateParams::new(vec![format!("{name}.test")])?.signed_by(&key, &self.ca)?;
        fs::write(
            self.dir.path().join(format!("{name}.pem")),
            cert.pem() + &key.serialize_pem(),
        )?;
        Ok(json!({"sha256":hex::encode(Sha256::digest(cert.der())),
            "tenant":"shop-8","subject":name,"role":role}))
    }

    fn client(&self, name: &str) -> Result<Client> {
        let root = Certificate::from_pem(&fs::read(self.dir.path().join("ca.pem"))?)?;
        let pem = fs::read(self.dir.path().join(format!("{name}.pem")))?;
        Ok(Client::builder()
            .tls_certs_only([root])
            .identity(Identity::from_pem(&pem)?)
            .https_only(true)
            .no_proxy()
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(8))
            .build()?)
    }

    fn config(&self, name: &str, body: Value) -> Result<PathBuf> {
        let path = self.dir.path().join(name);
        fs::write(&path, serde_json::to_vec(&body)?)?;
        Ok(path)
    }

    fn tls(&self, purpose: &str, addr: SocketAddr, identities: Value) -> Result<PathBuf> {
        self.config(
            &format!("{purpose}-tls.json"),
            json!({"purpose":purpose,"listen":addr,
            "serverCert":"server.pem","serverKey":"key.pem","clientCa":"ca.pem",
            "allowedHosts":[addr.to_string()],"allowedOrigins":[],"identities":identities}),
        )
    }

    async fn inventory(&self) -> Result<String> {
        let addr = free_port()?;
        let tls = self.tls(
            "inventory",
            addr,
            json!([
                self.enroll("dispatch", "connector")?,
                self.enroll("reconciler", "connector")?
            ]),
        )?;
        let config = self.config(
            "inventory.json",
            json!({"tlsConfig":tls,"database":"inventory.db",
            "tenant":"shop-8","connector":"dispatch","reconciler":"reconciler","generation":1}),
        )?;
        let task = tokio::spawn(async move { inventory::run(&config).await });
        wait_ready(addr, task).await
    }
}

fn free_port() -> Result<SocketAddr> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?)
}

async fn wait_ready(addr: SocketAddr, task: JoinHandle<Result<()>>) -> Result<String> {
    timeout(Duration::from_secs(3), async {
        loop {
            if task.is_finished() {
                task.await??;
                anyhow::bail!("service stopped during startup");
            }
            if TcpStream::connect(addr).await.is_ok() {
                return Ok(format!("https://{addr}"));
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .context("service startup timed out")?
}

fn order() -> Value {
    json!({"tenant":"shop-8","providerAccount":"inventory/shop-8","operationId":"op41",
        "digest":"c".repeat(64),"order":"R-17","revision":6,"sku":"SKU-42","warehouse":"West",
        "quantity":3,"generation":1})
}

#[tokio::test]
async fn private_inventory_limits_dispatch_and_recovery_to_their_own_credentials() -> Result<()> {
    let site = Site::new()?;
    let base = format!("{}/v1alpha1/inventory", site.inventory().await?);
    let dispatch = site.client("dispatch")?;
    let recover = site.client("reconciler")?;
    site.enroll("unknown", "connector")?;
    let stranger = site.client("unknown")?;
    let deliver = format!("{base}/deliver");
    for request in [
        stranger.post(&deliver),
        recover.post(&deliver),
        dispatch.post(&deliver).header("x-actor-id", "dispatch"),
        dispatch.post(format!("{base}/close")),
    ] {
        assert_eq!(
            request.json(&order()).send().await?.status(),
            StatusCode::FORBIDDEN
        );
    }
    let mut stale = order();
    stale["revision"] = json!(5);
    assert_eq!(
        dispatch.post(&deliver).json(&stale).send().await?.status(),
        StatusCode::CONFLICT
    );
    let lookup = format!("{base}/lookup");
    assert_eq!(
        dispatch.post(&lookup).json(&order()).send().await?.status(),
        StatusCode::NOT_FOUND
    );
    let receipt: Value = dispatch
        .post(&deliver)
        .json(&order())
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(receipt["micros"], 42);
    let start: Cursor = recover
        .post(format!("{base}/snapshot"))
        .json(&json!({}))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let page: Page = recover
        .post(format!("{base}/list"))
        .json(&json!({"cursor":start}))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    page.verify(&start)?;
    ensure!(page.cursor.complete(), "incomplete recovery");
    assert_eq!(page.receipts, vec![receipt]);
    Ok(())
}
