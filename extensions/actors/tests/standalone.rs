//! Reuse the actual managed assignment journal, without submitting the
//! Kubernetes template. This executable is also the fixed synthetic worker.
#[path = "../src/runner/standalone.rs"]
mod standalone;
use anyhow::Result;
use litek8s_actors::{
    contract::CASES, domain::Authority, policy::Engine, runner::Queue, store::Journal,
};
use serde_json::{Value, json};
use standalone::{Local, approve, enroll, key, millis};
use std::{path::Path, time::Duration};
use tempfile::TempDir;

const TENANT: &str = "shop-8";

fn assign(journal: &mut Journal, generation: i64) -> Result<Value> {
    journal.write(TENANT,millis()/1000,|s|{
        Queue::enqueue(s.db,TENANT,json!({
            "run":"r","attempt":format!("a{generation}"),"generation":generation,"deadline":s.now+60,
            "placement":{"clusterUid":"cluster-1","namespace":"actors-jobs","namespaceUid":"ns-1",
                "image":format!("registry.test/job@sha256:{}","b".repeat(64)),
                "route":"inventory","node":"worker","bridge":"10.42.0.1:9443"}
        }),s.now)
    })
}

fn fixture() -> Result<(TempDir, Journal)> {
    let dir = tempfile::tempdir()?;
    let mut j = Journal::open(&dir.path().join("local.db"))?;
    j.enroll(&Authority::fixture(
        &serde_json::from_str::<Value>(CASES)?["fixture"],
        Engine::Cel,
    )?)?;
    assign(&mut j, 1)?;
    Ok((dir, j))
}

fn phase(journal: &mut Journal, expected: &str) -> Result<()> {
    journal.write(TENANT, millis() / 1000, |s| {
        let a = Queue::get(s.db, TENANT, "r")?;
        assert_eq!(a["phase"], expected);
        assert!(Queue::ready(s.db, TENANT, a["attempt"].as_str().unwrap(), s.now).is_err());
        for field in ["jobUid", "podUid", "accountUid", "podName", "grantRevision"] {
            assert!(a[field].is_null());
        }
        assert_eq!(a["validUntil"], 0);
        Ok(())
    })
}

#[test]
fn standalone_lifecycle() -> Result<()> {
    if let Ok(pin) = std::env::var(standalone::CHILD) {
        return standalone::worker(&pin);
    }
    let (dir, mut j) = fixture()?;
    let (issuer, host) = (key()?, key()?);
    enroll(&mut j, &issuer.verifying_key(), &host.verifying_key())?;
    let (authority, verifier) = (issuer.verifying_key(), host.verifying_key());
    assert!(approve(&mut j, &issuer, &authority).is_err());
    let grant = approve(&mut j, &issuer, &verifier)?;
    assert!(Local::launch(&mut j, grant.clone(), key()?.verifying_key(), verifier).is_err());
    assert!(Local::launch(&mut j, grant.clone(), authority, key()?.verifying_key()).is_err());
    let mut local = Local::launch(&mut j, grant.clone(), authority, verifier)?;
    assert!(Local::launch(&mut j, grant.clone(), authority, verifier).is_err());
    phase(&mut j, "assigned")?;
    let bad = local.observe(&key()?)?;
    assert!(local.pulse(&mut j, &issuer, &bad).is_err());
    let first = local.observe(&host)?;
    assert!(local.pulse(&mut j, &key()?, &first).is_err());
    local.pulse(&mut j, &issuer, &first)?;
    assert!(local.pulse(&mut j, &issuer, &first).is_err());
    let second = local.observe(&host)?;
    local.pulse(&mut j, &issuer, &second)?;
    let scratch = local.scratch().to_owned();
    std::fs::write(scratch.join("tenant-only"), "fixture")?;
    phase(&mut j, "assigned")?;
    local.cancel(&mut j)?;
    let stale = local.observe(&host)?;
    assert!(local.pulse(&mut j, &issuer, &stale).is_err());
    assert!(local.cleanup(&mut j, &stale).is_err());
    phase(&mut j, "stopping")?;
    drop(j);
    let mut j = Journal::open(&dir.path().join("local.db"))?;
    assert!(assign(&mut j, 2).is_err());
    let wrong = local.reap(&key()?, false)?;
    assert!(local.cleanup(&mut j, &wrong).is_err());
    phase(&mut j, "stopping")?;
    let stopped = local.reap(&host, false)?;
    local.cleanup(&mut j, &stopped)?;
    assert!(local.cleanup(&mut j, &stopped).is_err());
    assert!(!Path::new(&scratch).exists());
    phase(&mut j, "cleaned")?;
    assign(&mut j, 2)?;
    assert!(local.cancel(&mut j).is_err());
    assert!(Local::launch(&mut j, grant, authority, verifier).is_err());
    let fresh = approve(&mut j, &issuer, &verifier)?;
    let mut replacement = Local::launch(&mut j, fresh, authority, verifier)?;
    assert!(!replacement.scratch().join("tenant-only").exists());
    assert!(replacement.pulse(&mut j, &issuer, &first).is_err());
    replacement.cancel(&mut j)?;
    let proof = replacement.reap(&host, false)?;
    replacement.cleanup(&mut j, &proof)?;
    phase(&mut j, "cleaned")
}

#[test]
fn disconnected_worker_expires_locally_and_unverified_exit_blocks_replacement() -> Result<()> {
    let (_dir, mut j) = fixture()?;
    let (issuer, host) = (key()?, key()?);
    enroll(&mut j, &issuer.verifying_key(), &host.verifying_key())?;
    let grant = approve(&mut j, &issuer, &host.verifying_key())?;
    let mut local = Local::launch(&mut j, grant, issuer.verifying_key(), host.verifying_key())?;
    let stale = local.observe(&host)?;
    std::thread::sleep(Duration::from_millis(1600));
    assert!(local.pulse(&mut j, &issuer, &stale).is_err());
    let proof = local.observe(&host)?;
    let expires = local.pulse(&mut j, &issuer, &proof)?;
    // Leave the channel open and withhold all further coordinator messages.
    // The child must exit successfully before any host termination request.
    let ended = local.reap(&host, true)?;
    assert!(millis() >= expires);
    assert!(local.observe(&host).is_err());
    assert!(assign(&mut j, 2).is_err());
    local.cleanup(&mut j, &ended)?;
    phase(&mut j, "cleaned")?;
    assert_eq!(assign(&mut j, 2)?["generation"], 2);
    Ok(())
}

#[test]
fn authority_changes_fence_a_running_process_even_with_fresh_host_evidence() -> Result<()> {
    let (_dir, mut j) = fixture()?;
    let (issuer, host) = (key()?, key()?);
    enroll(&mut j, &issuer.verifying_key(), &host.verifying_key())?;
    let grant = approve(&mut j, &issuer, &host.verifying_key())?;
    let mut local = Local::launch(&mut j, grant, issuer.verifying_key(), host.verifying_key())?;
    let live = local.observe(&host)?;
    local.pulse(&mut j, &issuer, &live)?;
    j.write(TENANT, millis() / 1000, |s| {
        s.a.users.remove("user/ana");
        s.a.revision_of_grants += 1;
        Ok(())
    })?;
    let live = local.observe(&host)?;
    assert!(local.pulse(&mut j, &issuer, &live).is_err());
    assert!(approve(&mut j, &issuer, &host.verifying_key()).is_err());
    local.cancel(&mut j)?;
    let proof = local.reap(&host, false)?;
    local.cleanup(&mut j, &proof)?;
    phase(&mut j, "cleaned")
}

#[test]
fn enrollment_and_current_authority_are_required_before_spawn() -> Result<()> {
    let (_dir, mut j) = fixture()?;
    let (issuer, host) = (key()?, key()?);
    let (authority, verifier) = (issuer.verifying_key(), host.verifying_key());
    assert!(approve(&mut j, &issuer, &verifier).is_err());
    assert!(enroll(&mut j, &authority, &authority).is_err());
    enroll(&mut j, &authority, &verifier)?;
    assert!(enroll(&mut j, &key()?.verifying_key(), &verifier).is_err());
    assert!(approve(&mut j, &key()?, &verifier).is_err());
    assert!(approve(&mut j, &issuer, &key()?.verifying_key()).is_err());
    let stale = approve(&mut j, &issuer, &verifier)?;
    j.write(TENANT, millis() / 1000, |s| {
        s.a.revision_of_grants += 1;
        Ok(())
    })?;
    assert!(Local::launch(&mut j, stale, authority, verifier).is_err());
    let valid = approve(&mut j, &issuer, &verifier)?;
    j.write(TENANT, millis() / 1000, |s| {
        s.a.suspended = true;
        Ok(())
    })?;
    assert!(Local::launch(&mut j, valid, authority, verifier).is_err());
    assert!(approve(&mut j, &issuer, &verifier).is_err());
    phase(&mut j, "assigned")
}
