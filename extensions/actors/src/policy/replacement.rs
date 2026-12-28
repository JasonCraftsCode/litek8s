//! Isolated HTTP test double for the first replacement trial. The provider
//! process has an ephemeral service key and cannot read the client key.
use super::*;
use crate::{contract::CASES, domain::Authority};
use anyhow::{Context, ensure};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::{
    RootCertStore, ServerConfig, ServerConnection, StreamOwned,
    crypto::aws_lc_rs,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    server::WebPkiClientVerifier,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    process::{Child, Command},
    sync::Arc,
    time::{Duration, Instant},
};

const CHILD: &str = "LITEK8S_TEST_PARENT_PROVIDER";
const PROVIDER: &str = "warehouse-trial";

fn serve(dir: &Path) -> Result<()> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(dir.join("ca.pem"))?)?;
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build()?;
    let config = Arc::new(
        ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![CertificateDer::from_pem_file(dir.join("cert.pem"))?],
                PrivateKeyDer::from_pem_file(dir.join("key.pem"))?,
            )?,
    );
    let listener = TcpListener::bind("127.0.0.1:0")?;
    fs::write(dir.join("tmp"), listener.local_addr()?.to_string())?;
    fs::rename(dir.join("tmp"), dir.join("ready"))?;
    for i in 0..4 {
        let (socket, _) = listener.accept()?;
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        let tls = ServerConnection::new(config.clone())?;
        let mut stream = BufReader::new(StreamOwned::new(tls, socket));
        let mut line = String::new();
        stream.read_line(&mut line)?;
        let mut len = 0;
        for _ in 0..32 {
            let mut header = String::new();
            stream.read_line(&mut header)?;
            if header == "\r\n" {
                break;
            }
            let header = header.to_lowercase();
            ensure!(!header.starts_with("authorization:"));
            if let Some(n) = header.strip_prefix("content-length:") {
                len = n.trim().parse::<usize>()?;
            }
        }
        let reply=if i==0 {
            ensure!(line.starts_with("GET /capabilities "));
            json!({"version":"v1alpha1","tenant":"shop-8","evaluatorVersion":"1","action":"inventory.reserve@1","checks":["parentWarehouseAccess"]})
        } else {
            ensure!(line.starts_with("POST /evaluate ") && len>0 && len<=16*1024);
            let mut body=vec![0;len];
            stream.read_exact(&mut body)?;
            let req:Value=serde_json::from_slice(&body)?;
            ensure!(req["input"]["principal"]["id"]=="service/stock");
            let result=match req["input"]["resource"]["warehouse"].as_str() {
                Some("West") => Reason::Granted.normalized(),
                Some("East") if i==2 => Reason::MissingGrant.normalized(),
                Some("East") => Value::Bool(false),
                _=>anyhow::bail!("unexpected warehouse"),
            };
            json!({"version":"v1alpha1","digest":req["digest"],"policyRevision":req["policyRevision"],
                "evaluatorVersion":"1","expires":120,"result":result})
        }.to_string();
        let stream = stream.get_mut();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            reply.len(),
            reply
        )?;
        stream.flush()?;
    }
    Ok(())
}

struct Peer(Child);
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn replace_only_the_stock_parent_over_mutual_tls() -> Result<()> {
    if let Some(path) = std::env::var_os(CHILD) {
        return serve(Path::new(&path));
    }
    let dir = tempfile::tempdir()?;
    let ca = KeyPair::generate()?;
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let root = params.self_signed(&ca)?.pem();
    let signer = Issuer::new(params, ca);
    let leaf = KeyPair::generate()?;
    let cert = CertificateParams::new(vec!["127.0.0.1".to_owned()])?.signed_by(&leaf, &signer)?;
    fs::write(dir.path().join("ca.pem"), &root)?;
    fs::write(dir.path().join("cert.pem"), cert.pem())?;
    fs::write(dir.path().join("key.pem"), leaf.serialize_pem())?;
    let key = KeyPair::generate()?;
    let identity = CertificateParams::new(vec!["actor.test".to_owned()])?
        .signed_by(&key, &signer)?
        .pem()
        + &key.serialize_pem();
    let mut child = Peer(
        Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "policy::replacement::replace_only_the_stock_parent_over_mutual_tls",
            ])
            .env(CHILD, dir.path())
            .spawn()?,
    );
    let start = Instant::now();
    let address = loop {
        if let Ok(ready) = fs::read_to_string(dir.path().join("ready")) {
            break ready;
        }
        ensure!(
            child.0.try_wait()?.is_none() && start.elapsed() < Duration::from_secs(10),
            "policy test double unavailable"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let provider = HttpProvider::connect(
        PROVIDER,
        &format!("https://{address}"),
        "shop-8",
        "1",
        root.as_bytes(),
        identity.as_bytes(),
    )?;
    let mut spec = CatalogSpec::starter(
        "shop-8",
        27,
        Engine::Cel,
        BTreeSet::from(["user/lee".into()]),
    );
    let parent = spec
        .assignments
        .iter_mut()
        .find(|a| a.check == Check::ParentWarehouseAccess && a.subject_type == "service")
        .context("stock assignment")?;
    parent.binding = Binding::External {
        config_ref: PROVIDER.into(),
        evaluator_version: "1".into(),
    };
    let catalog = Catalog::compile(spec, &BTreeMap::from([(PROVIDER.to_owned(), "1".into())]))?;
    assert!(catalog.clone().bind_endpoints(&BTreeMap::new()).is_err());
    let pin = |binding: String| {
        catalog
            .clone()
            .bind_endpoints(&BTreeMap::from([(PROVIDER.to_owned(), binding)]))
    };
    let changed = pin("0".repeat(64))?;
    let catalog = pin(provider.binding_digest().to_owned())?;
    assert_ne!(catalog.digest(), changed.digest());
    let f = &serde_json::from_str::<Value>(CASES)?["fixture"];
    let mut a = Authority::fixture(f, Engine::Cel)?;
    for (warehouse, reason, sponsor) in [
        ("West", Reason::Granted, false),
        ("East", Reason::MissingGrant, true),
        ("East", Reason::UnclassifiedDenial, false),
        ("West", Reason::InvalidInput, false),
    ] {
        if reason == Reason::InvalidInput {
            a.warehouses.remove("service/stock");
        }
        let p = serde_json::from_value(json!({"requestKey":"trial","action":f["action"],
            "target":{"warehouse":warehouse,"order":"R-17","revision":6},
            "arguments":f["arguments"],"purpose":f["purpose"]}))?;
        let inputs = a.policy_inputs(&p, "user/ana", &BTreeSet::new(), "pod/p7");
        let evidence = catalog.prefetch(&inputs, a.revision, 100, &provider);
        let policy = Prepared {
            catalog: &catalog,
            evidence: &evidence,
        };
        let decision =
            a.evaluate_prepared(&p, "user/ana", &BTreeSet::new(), "pod/p7", 101, &policy);
        assert_eq!(decision.result, reason.normalized());
        assert_eq!(decision.may_request, sponsor);
        assert!(decision.records.iter().any(|r| r["authority"] == "cel"));
    }
    ensure!(child.0.wait()?.success(), "HTTP replacement trial failed");
    Ok(())
}
