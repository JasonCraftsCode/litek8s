//! Independent sender and local receiver processes. No actor coordinator,
//! Kubernetes, system credentials or external delivery service is running.
use anyhow::{Context, Result, ensure};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use reqwest::{Certificate, Identity, StatusCode, blocking::Client};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    net::{SocketAddr, TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, Command},
    time::{Duration, Instant},
};

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn start(command: &str, dir: &Path) -> Result<Running> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_notify"));
    cmd.env_clear().current_dir(dir).arg(command);
    if command == "receiver" {
        cmd.arg("--socket")
            .arg(dir.join("sock"))
            .arg("--db")
            .arg(dir.join("sink.db"));
    } else {
        cmd.arg("--config").arg(dir.join(format!("{command}.json")));
    }
    Ok(Running(cmd.spawn()?))
}
fn wait(mut ready: impl FnMut() -> bool) -> Result<()> {
    let begin = Instant::now();
    while !ready() {
        ensure!(
            begin.elapsed() < Duration::from_secs(8),
            "notification endpoint did not become ready"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn receipts(dir: &Path, count: usize) -> Result<Vec<Value>> {
    let db = Connection::open_with_flags(dir.join("sink.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    wait(|| {
        db.query_row("SELECT count(*) FROM receipts", [], |r| r.get::<_, i64>(0))
            .is_ok_and(|n| n >= count as i64)
    })?;
    let mut q = db.prepare("SELECT body FROM receipts")?;
    let data = q
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(data.len(), count);
    data.into_iter()
        .map(|d| Ok(serde_json::from_str(&d)?))
        .collect()
}

struct Peer {
    client: Client,
    pin: String,
    addr: SocketAddr,
}
impl Peer {
    fn request(&self, path: &str, body: &Value, expected: u16) -> Result<Value> {
        let response = self
            .client
            .post(format!("https://{}/v1/{path}", self.addr))
            .json(body)
            .send()?;
        assert_eq!(response.status(), StatusCode::from_u16(expected)?);
        if expected == 200 {
            Ok(response.json()?)
        } else {
            Ok(Value::Null)
        }
    }
}

fn exercise(https: bool, sample: Option<bool>) -> Result<()> {
    let dir = tempfile::tempdir_in("/tmp")?;
    let d = dir.path();
    fs::set_permissions(d, fs::Permissions::from_mode(0o700))?;
    let key = KeyPair::generate()?;
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let root = params.self_signed(&key)?;
    fs::write(d.join("ca.pem"), root.pem())?;
    let ca = Issuer::new(params, key);
    let key = KeyPair::generate()?;
    let cert = CertificateParams::new(vec!["127.0.0.1".into()])?.signed_by(&key, &ca)?;
    fs::write(d.join("cert.pem"), cert.pem())?;
    fs::write(d.join("key.pem"), key.serialize_pem())?;
    let first = TcpListener::bind("127.0.0.1:0")?;
    let second = TcpListener::bind("127.0.0.1:0")?;
    let addr = first.local_addr()?;
    let receive = second.local_addr()?;
    let peer = |name: &str| -> Result<Peer> {
        let key = KeyPair::generate()?;
        let leaf = CertificateParams::new(vec![format!("{name}.test")])?.signed_by(&key, &ca)?;
        let pem = leaf.pem() + &key.serialize_pem();
        fs::write(d.join(format!("{name}.pem")), &pem)?;
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .retry(reqwest::retry::never())
            .tls_certs_only([Certificate::from_der(root.der())?])
            .identity(Identity::from_pem(pem.as_bytes())?)
            .build()?;
        Ok(Peer {
            client,
            pin: hex::encode(Sha256::digest(leaf.der())),
            addr,
        })
    };
    let (cluster, ops, sec, admin, ack, provider, monitor, delivery) = (
        peer("cluster")?,
        peer("ops")?,
        peer("sec")?,
        peer("editor")?,
        peer("ack")?,
        peer("provider")?,
        peer("monitor")?,
        peer("delivery")?,
    );
    let base = json!({"listen":addr,"ca":d.join("ca.pem"),"cert":d.join("cert.pem"),"key":d.join("key.pem")});
    let mut config = base.clone();
    config["publishers"] =
        json!({"cluster-west":cluster.pin,"actors-shop-8":ops.pin,"oversight-shop-8":sec.pin});
    // The HTTPS trial installs one explicitly reviewed, same-tenant
    // publisher for both actor kinds. The Unix trial uses the three separate
    // identities from the example. No payload can select the component.
    let binding = if https {
        let mut plan: Value =
            serde_yaml::from_str(include_str!("../contract/17-notification-route.yaml"))?;
        plan["route"]["revision"] = json!(2);
        plan["route"]["stages"][1]["afterSeconds"] = json!(90);
        plan["bindings"][2]["revision"] = json!(2);
        plan["bindings"][2]["publisher"] = json!("actors-shop-8");
        let route = d.join("approved.yaml");
        let bytes = serde_yaml::to_string(&plan)?.into_bytes();
        let pin = hex::encode(Sha256::digest(&bytes));
        fs::write(&route, &bytes)?;
        config["publishers"]
            .as_object_mut()
            .unwrap()
            .remove("oversight-shop-8");
        config["routePlan"] = json!({"path":route,"sha256":pin});
        litek8s_actors::notifications::reviewed_oversight("shop-8", &route, &pin)?
    } else {
        litek8s_actors::notifications::oversight_binding("shop-8")?
    }
    .context("missing reviewed binding")?;
    config["principals"] = json!([
        {"component":"runner-health","subject":"editor","role":"admin","pin":admin.pin},
        {"component":"runner-health","subject":"check","role":"monitor","pin":monitor.pin},
        {"component":"runner-health","subject":"human","role":"responder","pin":ack.pin},
        {"component":"runner-health","subject":"service","role":"provider","pin":provider.pin}]);
    config["db"] = json!(d.join("sender.db"));
    drop(second);
    let sink = if https {
        let mut webhook = base;
        webhook["listen"] = json!(receive);
        webhook["sender"] = json!(delivery.pin);
        webhook["db"] = json!(d.join("sink.db"));
        fs::write(d.join("webhook.json"), serde_json::to_vec(&webhook)?)?;
        config["receiver"] =
            json!({"address":receive,"ca":d.join("ca.pem"),"identity":d.join("delivery.pem")});
        let child = start("webhook", d)?;
        wait(|| TcpStream::connect(receive).is_ok())?;
        let denied = ops
            .client
            .post(format!("https://{receive}/v1/deliver"))
            .json(&json!({}))
            .send()?;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        child
    } else {
        config["receiver"] = json!(d.join("sock"));
        let child = start("receiver", d)?;
        wait(|| d.join("sock").exists())?;
        child
    };
    fs::write(d.join("serve.json"), serde_json::to_vec(&config)?)?;
    drop(first);
    let sender = start("serve", d)?;
    wait(|| TcpStream::connect(addr).is_ok())?;
    if let Some(enabled) = sample {
        return measure(d, enabled, &sender, &sink, &ops, &admin);
    }
    let empty = json!({});
    let event = json!({"kind":"actors.alert","episode":"same","revision":1,"state":"open","severity":"critical"});
    peer("unregistered")?.request("events", &event, 403)?;
    sec.request("events", &event, 403)?;
    let mut forged = event.clone();
    forged["component"] = json!("node-health");
    ops.request("events", &forged, 403)?;
    ops.request("status", &empty, 403)?;
    let change = json!({"action":"preset","target":"operations/runner-secondary"});
    admin.request(
        "preview",
        &json!({"action":"preset","target":"infra/duty-inbox"}),
        403,
    )?;
    let preview = admin.request("preview", &change, 200)?;
    assert!(!preview.to_string().contains("operations/"));
    assert!(receipts(d, 0)?.is_empty());
    let apply = json!({"change":change,"review":preview["review"],"reason":"duty-roster"});
    admin.request("apply", &apply, 200)?;
    admin.request("apply", &apply, 403)?;
    let reply = ops.request("events", &event, 200)?;
    assert_eq!(reply.as_object().context("receipt")?.len(), 1);
    assert_eq!(reply, ops.request("events", &event, 200)?);
    let mut incident = event.clone();
    incident["kind"] = json!("oversight.incident");
    let reporter = if https { &ops } else { &sec };
    reporter.request("events", &incident, 403)?;
    incident["bindingDigest"] = json!("0".repeat(64));
    reporter.request("events", &incident, 403)?;
    incident["bindingDigest"] = binding["bindingDigest"].clone();
    for field in [
        "component",
        "publisher",
        "scope",
        "route",
        "destinations",
        "message",
        "url",
    ] {
        let mut forged = incident.clone();
        forged[field] = json!("node-health");
        reporter.request("events", &forged, 403)?;
    }
    let other = reporter.request("events", &incident, 200)?;
    let cluster_alert = json!({"version":"4","alerts":[{"labels":{"alertname":"same","severity":"critical"},
        "fingerprint":"same","startsAt":"2026-11-01T09:00:00Z","status":"firing",
        "annotations":{"detail":"private-label"},"generatorURL":"https://invalid.invalid/secret"}]});
    let node = cluster.request("alerts", &cluster_alert, 200)?;
    assert_ne!(reply, node["alerts"][0]);
    assert_ne!(reply, other);
    let captured = receipts(d, 4)?;
    let row = captured
        .iter()
        .find(|n| n["deliveryRef"] == reply["deliveryRef"])
        .context("missing ops notice")?;
    assert_eq!(row["target"], "operations/runner-secondary");
    assert!(captured.iter().any(|n| n["target"] == "infra/duty-inbox"));
    assert!(!serde_json::to_string(&captured)?.contains("private-label"));
    let cb = json!({"event":"confirmation-1","id":row["id"],"providerRef":row["providerRef"],"outcome":"delivered"});
    ops.request("callback", &cb, 403)?;
    provider.request("callback", &cb, 200)?;
    provider.request("callback", &cb, 403)?;
    let confirm = json!({"deliveryRef":reply["deliveryRef"],"revision":1,"reason":"reviewed"});
    let mut wrong = confirm.clone();
    wrong["deliveryRef"] = other["deliveryRef"].clone();
    ack.request("ack", &wrong, 403)?;
    provider.request("ack", &confirm, 403)?;
    ack.request("ack", &confirm, 200)?;
    assert_eq!(monitor.request("health", &empty, 200)?["queued"], 0);
    monitor.request("status", &empty, 403)?;
    let report = admin.request("status", &empty, 200)?;
    assert!(report.to_string().contains("human-acknowledged"));
    assert_eq!(report["spentUnits"]["total"], 1);
    assert_eq!(
        report["binding"]["stages"][1]["afterSeconds"],
        if https { 90 } else { 120 }
    );
    assert!(
        !report.to_string().contains("operations/") && !report.to_string().contains("cluster-west")
    );
    admin.request("test", &empty, 200)?;
    let captured = receipts(d, 5)?;
    assert!(captured.iter().any(|n| n["target"] == "test/runner-health"));
    drop(sender);
    let _restarted = start("serve", d)?;
    wait(|| TcpStream::connect(addr).is_ok())?;
    assert_eq!(reply, ops.request("events", &event, 200)?);
    let mut next = cluster_alert;
    next["alerts"][0]["startsAt"] = json!("2026-11-02T09:00:00Z");
    cluster.request("alerts", &next, 200)?;
    assert_eq!(
        receipts(d, 6)?
            .iter()
            .filter(|n| n["target"] == "infra/duty-inbox")
            .count(),
        2
    );
    Ok(())
}

#[test]
fn independent_private_sender_and_unix_receiver() -> Result<()> {
    exercise(false, None)
}
#[test]
fn independent_private_sender_and_https_receiver() -> Result<()> {
    exercise(true, None)
}

fn memory(pid: u32) -> Result<Value> {
    #[cfg(target_os = "linux")]
    {
        let data = fs::read_to_string(format!("/proc/{pid}/smaps_rollup"))?;
        let read = |key: &str| -> Result<u64> {
            let row = data
                .lines()
                .find_map(|line| line.strip_prefix(key))
                .context("missing memory metric")?;
            ensure!(row.ends_with(" kB"), "unknown memory units");
            Ok(row
                .split_whitespace()
                .next()
                .context("missing KiB")?
                .parse()?)
        };
        Ok(json!({"rssKiB":read("Rss:")?,"pssKiB":read("Pss:")?}))
    }
    #[cfg(target_os = "macos")]
    {
        let output = Command::new("/bin/ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .env_clear()
            .output()?;
        ensure!(output.status.success(), "sender sampling failed");
        let rss: u64 = std::str::from_utf8(&output.stdout)?.trim().parse()?;
        Ok(json!({"rssKiB":rss,"pssKiB":null}))
    }
}

fn measure(
    d: &Path,
    enabled: bool,
    sender: &Running,
    sink: &Running,
    publisher: &Peer,
    admin: &Peer,
) -> Result<()> {
    const COUNT: usize = 25;
    let change = json!({"action":"disable","disabled":!enabled});
    let preview = admin.request("preview", &change, 200)?;
    admin.request(
        "apply",
        &json!({"change":change,"review":preview["review"],"reason":"local-burst"}),
        200,
    )?;
    let sample = || -> Result<Value> {
        Ok(
            json!({"sender":memory(sender.0.id())?,"receiver":memory(sink.0.id())?,
            "senderBytes":fs::metadata(d.join("sender.db"))?.len(),"receiverBytes":fs::metadata(d.join("sink.db"))?.len()}),
        )
    };
    // Exercise both binding states on all builds. Only release runs collect
    // memory and latency or emit a benchmark record.
    let measure = cfg!(all(actors_optimized_release, not(debug_assertions)));
    let idle = measure.then(sample).transpose()?;
    let start = measure.then(Instant::now);
    let mut midway = json!(null);
    for i in 0..COUNT {
        publisher.request(
            "events",
            &json!({"kind":"actors.alert","episode":format!("burst-{i}"),
            "severity":"critical","revision":1,"state":"open"}),
            if enabled { 200 } else { 403 },
        )?;
        if measure && i == COUNT / 2 {
            midway = sample()?;
        }
    }
    let submitted = start.map(|t| t.elapsed().as_micros());
    let sent = if enabled { COUNT } else { 0 };
    receipts(d, sent)?;
    let status = admin.request("status", &json!({}), 200)?;
    let finished = start.map(|t| t.elapsed().as_micros());
    let queued = status["health"]["queued"].as_u64().context("queue depth")?;
    assert_eq!(queued, 4 * sent as u64);
    assert_eq!(status["spentUnits"]["total"], sent);
    if !measure {
        return Ok(());
    }
    let report = json!({"target":std::env::consts::ARCH,"os":std::env::consts::OS,
        "debug":cfg!(debug_assertions),"bindingEnabled":enabled,"submitted":COUNT,"received":sent,
        "idle":idle,"during":midway,"after":sample()?,"submitMicros":submitted,"receiptAndStatusMicros":finished,
        "pendingPages":queued,"reservedUnits":status["spentUnits"],"paidMicros":0});
    println!("NOTIFY_SAMPLE {report}");
    Ok(())
}

#[test]
fn sender_cost_with_and_without_the_binding() -> Result<()> {
    exercise(false, Some(false))?;
    exercise(false, Some(true))
}
