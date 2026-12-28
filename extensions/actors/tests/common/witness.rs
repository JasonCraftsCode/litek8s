use super::*;
use ed25519_dalek::SigningKey;
use litek8s_actors::{coordinator, rehearsal, store::recovery::Evidence, witness};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn independent_archive_acknowledges_only_committed_holds_over_tls() -> Result<()> {
    let site = Site::new()?;
    let dir = site.dir.path();
    let key = SigningKey::from_bytes(&[43; 32]);
    let public = key.verifying_key();
    let path = dir.join("journal.db");
    let f = &serde_json::from_str::<Value>(CASES)?["fixture"];
    let mut db = Journal::open(&path)?;
    db.enroll(&Authority::fixture(f, Engine::Cel)?)?;
    let addr = free_port()?;
    let mut auditor = site.enroll("witness", "auditor")?;
    auditor["subject"] = json!("service/auditor");
    let tls=site.config("audit-tls.json",json!({"listen":addr,"allowedHosts":[addr.to_string()],"allowedOrigins":[],
        "enrollmentDb":"owners.db","serverCert":"server.pem","serverKey":"key.pem","clientCa":"ca.pem",
        "identities":[site.enroll("operator","operator")?,site.enroll("owner","owner")?,auditor]}))?;
    let cfg = site.config(
        "actor.json",
        json!({"profile":"management","tenant":"shop-8","database":path,
        "tlsConfig":tls,"auditKey":hex::encode(public.to_bytes())}),
    )?;
    let task = tokio::spawn(async move { coordinator::run(&cfg).await });
    let stop = task.abort_handle();
    let url = wait_ready(addr, task).await?;
    site.activate_owner(&url).await?;
    let ack_path = format!("{url}/v1alpha1/operations/op/acknowledge");
    assert_eq!(
        site.client("operator")?
            .post(&ack_path)
            .json(&json!({}))
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        site.client("witness")?
            .get(format!("{url}/v1alpha1/integrations"))
            .send()
            .await?
            .status(),
        403
    );
    let challenge = db.write("shop-8", now(), |s| {
        let p = rehearsal::proposal(f)?;
        let mut o = s.propose("op", "user/ana", p.clone(), "job")?;
        let pin = o.digest.clone();
        ensure!(
            s.decide(&mut o, "user/lee", 1, &pin, "approve", true)?,
            "missing independent decision"
        );
        assert!(!s.claim(&mut o, &p, "job", Gate::Reserve(&public))?);
        Ok(o.witness.unwrap())
    })?;
    let seed = dir.join("witness.key");
    fs::write(&seed, hex::encode(key.to_bytes()))?;
    let mirror = dir.join("archive.db");
    let config = site.config(
        "witness.json",
        json!({"tenant":"shop-8","signingKey":seed,"database":mirror,
        "coordinator":{"url":url,"ca":"ca.pem","identity":"witness.pem"}}),
    )?;
    let first = witness::run(&config, false).await?;
    assert_eq!(first["acknowledged"], 1);
    assert_eq!(witness::run(&config, false).await?["acknowledged"], 0);
    let snapshot: Evidence = serde_json::from_value(witness::run(&config, true).await?)?;
    snapshot.verify("shop-8", &public)?;
    let evidence = |kind: &str| {
        snapshot
            .events
            .iter()
            .filter(|e| e["kind"] == kind && e["evidence"]["reservation"] == challenge)
            .count()
    };
    assert_eq!(evidence("reserved"), 1);
    assert_eq!(evidence("acknowledged"), 1);
    db.write("shop-8", now(), |s| {
        assert_eq!(s.balance("op")?["claims"], 0);
        assert_eq!(s.balance("op")?["heldMicros"], 100);
        Ok(())
    })?;
    stop.abort();
    let independent = Connection::open(mirror)?;
    independent.execute("DELETE FROM events WHERE position=1", [])?;
    assert!(witness::run(&config, true).await.is_err());
    Ok(())
}
