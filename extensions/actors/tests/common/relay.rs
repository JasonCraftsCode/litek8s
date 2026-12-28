//! A private receiver returning a redirect, a wrong receipt and then the
//! original receipt. Keep the same delivery identity across process loss.
use super::*;
use ed25519_dalek::SigningKey;
use http_body_util::{BodyExt, Full};
use hyper::{Response, body::Bytes, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use litek8s_actors::rehearsal;
use rustls::{
    RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    server::WebPkiClientVerifier,
};
use std::{path::Path, process::Command};
use tokio_rustls::TlsAcceptor;

fn run(cfg: &Path, source: &Path, ok: bool) -> Result<Value> {
    let output = Command::new(env!("CARGO_BIN_EXE_litek8s-actors"))
        .args(["relay", "--config"])
        .arg(cfg)
        .arg("--evidence")
        .arg(source)
        .output()?;
    ensure!(
        output.status.success() == ok,
        "unexpected relay outcome: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    if !ok {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_callbacks_are_redacted_deduplicable_and_fenced() -> Result<()> {
    let site = Site::new()?;
    let dir = site.dir.path();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(dir.join("ca.pem"))?)?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build()?;
    let tls = TlsAcceptor::from(Arc::new(
        ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![CertificateDer::from_pem_file(dir.join("server.pem"))?],
                PrivateKeyDer::from_pem_file(dir.join("key.pem"))?,
            )?,
    ));
    let log = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let incoming = log.clone();
    let task = tokio::spawn(async move {
        for step in 0..4 {
            let stream = tls.accept(listener.accept().await?.0).await?;
            let entries = incoming.clone();
            let receiver = service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                let entries = entries.clone();
                async move {
                    let path = req.uri().to_string();
                    let body: Value =
                        serde_json::from_slice(&req.into_body().collect().await?.to_bytes())?;
                    entries.lock().unwrap().push((path, body.clone()));
                    let reply = json!({"deliveryId":body["deliveryId"],"digest":body["digest"],"accepted":step!=1});
                    let mut builder =
                        Response::builder().header("content-type", "application/json");
                    if step == 0 {
                        builder = builder
                            .status(307)
                            .header("location", format!("https://{addr}/changed"));
                    }
                    Ok::<_, anyhow::Error>(builder.body(Full::new(Bytes::from(reply.to_string())))?)
                }
            });
            http1::Builder::new()
                .keep_alive(false)
                .serve_connection(TokioIo::new(stream), receiver)
                .await?;
        }
        Ok::<_, anyhow::Error>(())
    });
    let key = SigningKey::from_bytes(&[42; 32]);
    let f = &serde_json::from_str::<Value>(CASES)?["fixture"];
    let mut db = Journal::open(&dir.join("journal.db"))?;
    db.enroll(&Authority::fixture(f, Engine::Cel)?)?;
    let order = db.write("shop-8", now(), |s| {
        let p = rehearsal::proposal(f)?;
        let mut op = s.propose("op41", "user/ana", p.clone(), "a")?;
        let digest = op.digest.clone();
        ensure!(
            s.decide(&mut op, "user/lee", 1, &digest, "approve", true)?,
            "approval failed"
        );
        ensure!(s.claim(&mut op, &p, "a", Gate::Immediate)?, "not issued");
        Ok(op.order())
    })?;
    let early = db.write("shop-8", now(), |s| s.export_evidence(&key))?;
    let history = site.config("evidence.json", json!(early))?;
    let config = |channel: &str, url: String| {
        site.config(
            "config.json",
            json!({"channel":channel,
        "tenant":"shop-8","witnessKey":hex::encode(key.verifying_key().as_bytes()),
        "destination":{"url":url,"ca":"ca.pem","identity":format!("{channel}.pem")},
        "database":format!("{channel}.db")}),
        )
    };
    site.enroll("inbox", "operator")?;
    site.enroll("billing", "operator")?;
    let url = format!("https://{addr}");
    let billing = config("billing", url.clone())?;
    assert_eq!(run(&billing, &history, true)?["delivered"], 0);
    let receipt = inventory::Inventory::open(&dir.join("inventory.db"))?.deliver(&order)?;
    let evidence = db.write("shop-8", now(), |s| {
        let mut op = s.get("op41")?;
        ensure!(
            s.receipt(&mut op, &receipt)? && s.receipt(&mut op, &receipt)?,
            "unsettled"
        );
        s.export_evidence(&key)
    })?;
    let late = site.config("final.json", json!(evidence))?;
    run(&billing, &late, false)?;
    run(
        &config("billing", format!("https://localhost:{}", addr.port()))?,
        &late,
        false,
    )?;
    let billing = config("billing", url.clone())?;
    run(&billing, &late, false)?;
    assert_eq!(run(&billing, &late, true)?["delivered"], 1);
    assert_eq!(run(&billing, &late, true)?["delivered"], 0);
    run(&billing, &history, false)?;
    let inbox = config("inbox", url)?;
    assert_eq!(run(&inbox, &late, true)?["delivered"], 1);
    timeout(Duration::from_secs(5), task).await???;
    let rows = log.lock().unwrap();
    assert_eq!(rows.len(), 4);
    assert!(rows[..3].iter().all(|r| r == &rows[0]));
    let (path, item) = &rows[0];
    assert_eq!(path, "/v1alpha1/billing/usage");
    assert_eq!(item["payload"]["units"], 3);
    assert_eq!(item["payload"]["micros"], 42);
    assert!(!item.to_string().contains("user/"));
    assert_eq!(rows[3].0, "/v1alpha1/inbox/changed");
    assert_eq!(
        rows[3].1["payload"],
        json!({"tenant":"shop-8","type":"inboxChanged"})
    );
    Ok(())
}
