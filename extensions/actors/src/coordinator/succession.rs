//! An owner's nomination and a different human's consent are distinct
//! transactions. Only a fresh, independently signed departure can exercise
//! conditional consent. All transitions are serialized by Journal::write.
use super::*;
use crate::domain::{Handoff, Trigger};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserializer, Serialize, de::Error};

pub(super) fn verification_key<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<VerifyingKey>, D::Error> {
    let mut raw = [0; 32];
    hex::decode_to_slice(String::deserialize(d)?, &mut raw).map_err(D::Error::custom)?;
    let key = VerifyingKey::from_bytes(&raw).map_err(D::Error::custom)?;
    if key.is_weak() {
        return Err(D::Error::custom("weak departure key"));
    }
    Ok(Some(key))
}

pub(super) fn matches(body: &Value) -> bool {
    matches!(
        body["change"].as_str(),
        Some("nominate" | "acceptSuccession" | "withdrawSuccession" | "confirmDeparture")
    )
}

#[derive(Deserialize)]
#[serde(
    tag = "change",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Change {
    Nominate {
        revision: u64,
        successor: String,
        trigger: Trigger,
        expires_at: i64,
    },
    AcceptSuccession {
        revision: u64,
        id: String,
    },
    WithdrawSuccession {
        revision: u64,
        id: String,
    },
    ConfirmDeparture {
        revision: u64,
        evidence: Departure,
        signature: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Departure {
    tenant: String,
    actor: String,
    owner: String,
    revision: u64,
    issued_at: i64,
    trigger: Trigger,
    eligible_successor: Option<String>,
}

enum Step {
    Nominate(Handoff),
    Accept(Handoff),
    Withdraw(Handoff),
    Depart {
        event: Departure,
        consent: Option<Handoff>,
    },
}

fn basis(s: &Site<'_>) -> Result<String> {
    digest(&(
        &s.a.tenant,
        s.generation,
        s.a.revision,
        s.a.basis("succession"),
    ))
}
fn eligible(a: &Authority, human: &str) -> bool {
    a.human(human) && a.person(human) == human
}
fn current(s: &Site<'_>, h: &Handoff) -> Result<bool> {
    Ok(!s.a.suspended
        && s.now < s.a.expires
        && s.a.revision >= s.a.minimum
        && h.actor == SUPPORT
        && s.a.owners.get(SUPPORT) == Some(&h.owner)
        && eligible(&s.a, &h.owner)
        && eligible(&s.a, &h.successor)
        && s.a.directory_role(&h.successor, "owner")
        && h.owner != h.successor
        && h.nominated_at <= s.now
        && s.now < h.expires_at
        && h.revision == s.a.owner_revision
        && h.basis == basis(s)?)
}

impl Step {
    fn inputs(&self, s: &Site<'_>) -> Result<Vec<Value>> {
        let h = match self {
            Self::Nominate(h)
            | Self::Accept(h)
            | Self::Depart {
                consent: Some(h), ..
            } => h,
            _ => return Ok(vec![]),
        };
        let p = s.a.catalog_probe()?;
        let check = "mayAcceptOwnership";
        let scope = digest(&(
            &h.actor,
            &h.owner,
            &h.successor,
            h.revision,
            h.trigger,
            h.expires_at,
            &h.basis,
        ))?;
        Ok(vec![s.a.policy_input(
            &p,
            &h.successor,
            check,
            json!({"type":"human","id":h.successor,"rights":[check]}),
            &scope,
        )])
    }
}

impl Coordinator {
    /// Called again under the write lock after any external policy prefetch.
    fn prepare_succession(&self, s: &Site<'_>, c: &Caller, body: &Value) -> Result<Option<Step>> {
        if !c.fresh || s.locked || c.tenant != s.a.tenant {
            return Ok(None);
        }
        let Some(owner) = s.a.owners.get(SUPPORT) else {
            return Ok(None);
        };
        let request: Change = parse(body.clone())?;
        let successor_role = c.role == "owner" && eligible(&s.a, &c.subject);
        let lookup = |id: &str| s.a.handoffs.values().find(|h| h.id == id);
        let operation = match request {
            Change::Nominate {
                revision,
                successor,
                trigger,
                expires_at,
            } => {
                if !successor_role
                    || c.subject != *owner
                    || expires_at > s.now.saturating_add(86400)
                    || s.a
                        .handoffs
                        .get(&trigger)
                        .is_some_and(|p| p.expires_at > s.now && p.revision == revision)
                {
                    return Ok(None);
                }
                let h = Handoff {
                    id: id()?,
                    actor: SUPPORT.into(),
                    owner: owner.clone(),
                    successor,
                    trigger,
                    revision,
                    nominated_at: s.now,
                    expires_at,
                    accepted_at: None,
                    basis: basis(s)?,
                };
                if !current(s, &h)? {
                    return Ok(None);
                }
                Step::Nominate(h)
            }
            Change::AcceptSuccession { revision, id } => {
                let Some(h) = lookup(&id) else {
                    return Ok(None);
                };
                if !successor_role
                    || c.subject != h.successor
                    || h.accepted_at.is_some()
                    || h.revision != revision
                    || !current(s, h)?
                {
                    return Ok(None);
                }
                Step::Accept(h.clone())
            }
            Change::WithdrawSuccession { revision, id } => {
                let Some(h) = lookup(&id) else {
                    return Ok(None);
                };
                if !successor_role
                    || (c.subject != h.successor && c.subject != *owner)
                    || h.revision != revision
                    || revision != s.a.owner_revision
                {
                    return Ok(None);
                }
                Step::Withdraw(h.clone())
            }
            Change::ConfirmDeparture {
                revision,
                evidence,
                signature,
            } => {
                let Some(key) = self.cfg.departure_key.as_ref() else {
                    return Ok(None);
                };
                let mut bytes = [0; 64];
                if c.role != "operator"
                    || s.a.person(&c.subject) == owner
                    || s.a
                        .handoffs
                        .values()
                        .any(|plan| s.a.person(&c.subject) == plan.successor)
                    || evidence.eligible_successor.as_ref().is_some_and(|who| {
                        who.is_empty()
                            || who.chars().count() > 128
                            || s.a.person(&c.subject) == s.a.person(who)
                    })
                    || evidence.trigger != Trigger::ConfirmedDeparture
                    || evidence.actor != SUPPORT
                    || evidence.tenant != c.tenant
                    || evidence.owner != *owner
                    || evidence.revision != revision
                    || revision != s.a.owner_revision
                    || evidence.issued_at > s.now
                    || evidence.issued_at <= s.now.saturating_sub(60)
                    || body["evidence"].get("eligibleSuccessor").is_none()
                    || hex::decode_to_slice(signature, &mut bytes).is_err()
                    || key
                        .verify_strict(
                            &serde_jcs::to_vec(&evidence)?,
                            &Signature::from_bytes(&bytes),
                        )
                        .is_err()
                {
                    return Ok(None);
                }
                let consent = match s.a.handoffs.get(&Trigger::ConfirmedDeparture) {
                    Some(h)
                        if current(s, h)?
                            && h.accepted_at.is_some_and(|t| {
                                h.nominated_at <= t && t <= evidence.issued_at
                            })
                            && evidence.eligible_successor.as_ref() == Some(&h.successor) =>
                    {
                        Some(h.clone())
                    }
                    _ => None,
                };
                Step::Depart {
                    event: evidence,
                    consent,
                }
            }
        };
        Ok(Some(operation))
    }

    pub(super) fn succession_inputs(
        &self,
        s: &Site<'_>,
        c: &Caller,
        body: &Value,
    ) -> Result<Vec<Value>> {
        self.prepare_succession(s, c, body)?
            .context("ineligible succession")?
            .inputs(s)
    }

    pub(super) fn succession(&self, s: &mut Site<'_>, c: &Caller, body: Value) -> Result<Reply> {
        if body["revision"] != s.a.owner_revision {
            return Ok(conflict());
        }
        let Some(step) = self.prepare_succession(s, c, &body)? else {
            return Ok(denied());
        };
        let check = step
            .inputs(s)?
            .first()
            .map(|input| s.a.check_record(input, s.now));
        let permitted = check
            .as_ref()
            .is_some_and(|v| v["result"]["decision"] == "allow");
        match step {
            Step::Nominate(h) => {
                if !permitted {
                    return Ok(denied());
                }
                s.event("successorNominated", json!({"terms":h,"check":check}))?;
                let reply = json!({"status":"nominated","revision":h.revision,"id":h.id});
                s.a.handoffs.insert(h.trigger, h);
                Ok((202, reply))
            }
            Step::Withdraw(h) => {
                s.a.handoffs.remove(&h.trigger);
                s.event(
                    "successionWithdrawn",
                    json!({"id":h.id,"by":c.subject,"revision":h.revision}),
                )?;
                Ok((200, json!({"status":"withdrawn","revision":h.revision})))
            }
            Step::Accept(mut h) => {
                if !permitted {
                    return Ok(denied());
                }
                h.accepted_at = Some(s.now);
                s.event(
                    "successorAccepted",
                    json!({"terms":h,"by":c.subject,"check":check}),
                )?;
                if h.trigger == Trigger::Planned {
                    return complete(s, Some(h));
                }
                let reply = json!({"status":"preaccepted","revision":h.revision,"id":h.id});
                s.a.handoffs.insert(h.trigger, h);
                Ok((202, reply))
            }
            Step::Depart { event, consent } => {
                // Missing eligibility, unavailable policy or lapsed consent
                // prevents the transfer, never containment of confirmed loss.
                s.event(
                    "departureConfirmed",
                    json!({"by":c.subject,"owner":event.owner,
                    "issuedAt":event.issued_at,"evidenceDigest":digest(&event)?,"check":check}),
                )?;
                s.a.humans.remove(&event.owner);
                complete(s, consent.filter(|_| permitted))
            }
        }
    }
}

fn complete(s: &mut Site<'_>, handoff: Option<Handoff>) -> Result<Reply> {
    let former = s.a.owners.get(SUPPORT).cloned();
    let accepted = handoff.as_ref().map(|h| h.successor.as_str());
    if let Some(owner) = accepted {
        s.a.change_ownership(SUPPORT, owner)?;
    } else {
        s.a.owners.remove(SUPPORT);
        s.a.owner_revision += 1;
        s.a.suspended = true;
    }
    // Other services may have relied on the same human. A support-only
    // consent cannot transfer those services or keep the site operating.
    if s.a.owners.values().any(|owner| !s.a.human(owner)) {
        s.a.suspended = true;
    }
    s.a.revision_of_grants += 1;
    let cleanup = fence(s)?;
    let status = if s.a.suspended {
        let affected: Vec<_> = [SUPPORT, STOCK, INVENTORY]
            .into_iter()
            .filter(|actor| !s.a.accepted(actor))
            .collect();
        s.event(
            "operatorAlert",
            json!({"reason":"ownerUnavailable","actor":SUPPORT,
            "affected": affected,
            "ownershipRevision":s.a.owner_revision}),
        )?;
        "suspended"
    } else {
        "transferred"
    };
    s.event(
        "ownershipChanged",
        json!({"actor":SUPPORT,"former":former,"terms":handoff,
        "revision":s.a.owner_revision,"status":status,"cleanupCount":cleanup.len()}),
    )?;
    Ok((
        200,
        json!({"status":status,"owner":accepted,"revision":s.a.owner_revision,"cleanup":cleanup}),
    ))
}

/// Quiesce all active attempts and invalidate unissued work in the same
/// transaction. Never release an issued effect's hold or rewrite its evidence.
pub(super) fn fence(s: &mut Site<'_>) -> Result<Vec<Value>> {
    s.a.handoffs.clear();
    s.a.candidate = None;
    let tenant = &s.a.tenant;
    let mut cleanup = vec![];
    for item in Queue::assignments(s.db, tenant, s.now)?["items"]
        .as_array()
        .context("assignments")?
    {
        cleanup.push(Queue::cancel(
            s.db,
            tenant,
            item["run"].as_str().context("run")?,
        )?);
    }
    let sql =
        "SELECT id FROM operations WHERE tenant=?1 AND state IN ('pending','approved','reserved')";
    let ids =
        s.db.prepare(sql)?
            .query_map([tenant], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in ids {
        let mut op = s.get(&id)?;
        s.cancel(&mut op)?;
    }
    Ok(cleanup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use std::sync::Barrier;

    const PATH: &str = "/v1alpha1/actors/support/changes";
    const SHOP: &str = "shop-8";
    const MIRA: &str = "user/mira";
    const REN: &str = "user/ren";
    const OPS: &str = "operator";
    fn peer(name: &str) -> Caller {
        Caller {
            tenant: SHOP.into(),
            role: if name == OPS { "operator" } else { "owner" }.into(),
            subject: name.into(),
            fresh: true,
        }
    }
    fn trial_placement() -> Value {
        json!({"clusterUid":"cluster","namespaceUid":"ns","namespace":"actors-jobs",
           "image":format!("registry.test/job@sha256:{}","a".repeat(64)),"route":"inventory",
           "node":"worker","bridge":"10.42.0.1:9443"})
    }
    fn open(path: &Path) -> Result<Coordinator> {
        // The checked-in fixture has three distinct, accepted human owners.
        let authority = Authority::fixture(&verify_cases(CASES)?["fixture"], Engine::Cel)?;
        Journal::open(path)?.enroll(&authority)?;
        let cfg: Settings = parse(
            json!({"tenant":SHOP,"profile":"trusted-http","database":path,"tlsConfig":"unused",
            "placement":trial_placement(),
            "departureKey":hex::encode(SigningKey::from_bytes(&[3;32]).verifying_key().to_bytes())}),
        )?;
        Coordinator::open(cfg)
    }
    fn now() -> Result<i64> {
        Ok(i64::try_from(identity::now()?)?)
    }
    fn submit(c: &Coordinator, name: &str, body: Value, expected: u16) -> Result<Value> {
        let (status, view) = c.handle(peer(name), "POST", PATH, body)?;
        ensure!(
            status == expected,
            "{name}: expected {expected} got {status}, {view}"
        );
        Ok(view)
    }
    fn nominate(c: &Coordinator, who: &str, trigger: Trigger) -> Result<Value> {
        let h = submit(
            c,
            MIRA,
            json!({"change":"nominate","trigger":trigger,"successor":who,"expiresAt":now()?+600,"revision":1}),
            202,
        )?;
        Ok(json!({"change":"acceptSuccession","id":h["id"],"revision":1}))
    }
    fn departure(at: i64) -> Result<Value> {
        let evidence = json!({"tenant":SHOP,"actor":SUPPORT,"owner":MIRA,"trigger":"confirmedDeparture","revision":1,"issuedAt":at,"eligibleSuccessor":REN});
        let signature = SigningKey::from_bytes(&[3; 32]).sign(&serde_jcs::to_vec(&evidence)?);
        Ok(
            json!({"change":"confirmDeparture","revision":1,"evidence":evidence,"signature":hex::encode(signature.to_bytes())}),
        )
    }
    fn info(c: &Coordinator) -> Result<Value> {
        Ok(
            c.handle(peer(OPS), "GET", "/v1alpha1/integrations", Value::Null)?
                .1,
        )
    }
    fn preaccept(c: &Coordinator) -> Result<Value> {
        let accept = nominate(c, REN, Trigger::ConfirmedDeparture)?;
        submit(c, REN, accept, 202)
    }
    #[test]
    fn planned_transfer_is_atomic_and_revokes_the_former_owners_access() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("journal");
        let c = open(&path)?;
        let accept = nominate(&c, REN, Trigger::Planned)?;
        submit(&c, MIRA, accept.clone(), 403)?;
        submit(&c, OPS, accept.clone(), 403)?;
        let mut stale = peer(REN);
        stale.fresh = false;
        assert_eq!(c.handle(stale, "POST", PATH, accept.clone())?.0, 403);
        c.db.lock().unwrap().write(SHOP,now()?,|s|{
            let mut o=s.propose("run","user/ana",crate::rehearsal::proposal(&verify_cases(CASES)?["fixture"])?, "management")?;
            let digest=o.digest.clone();
            assert!(s.decide(&mut o,"user/lee",1,&digest,"approve",true)?);
            Queue::enqueue(s.db,SHOP,json!({"attempt":"a","run":"run","generation":1,"deadline":s.now+60,
                "placement":trial_placement()}),s.now)?;
            s.db.execute_batch("CREATE TEMP TRIGGER fail_change BEFORE INSERT ON audit WHEN json_extract(NEW.payload,'$.kind')='ownershipChanged' BEGIN SELECT RAISE(ABORT,'journal fault'); END;")?;
            Ok(())
        })?;
        assert!(c.handle(peer(REN), "POST", PATH, accept.clone()).is_err());
        c.db.lock().unwrap().write(SHOP, now()?, |s| {
            assert_eq!(s.a.owners[SUPPORT], MIRA);
            assert!(s.get("run")?.valid_review(&s.a, s.now));
            assert_eq!(Queue::get(s.db, SHOP, "run")?["phase"], "assigned");
            Ok(())
        })?;
        drop(c);
        let c = open(&path)?;
        let reply = submit(&c, REN, accept.clone(), 200)?;
        assert_eq!(reply["status"], "transferred");
        assert_eq!(reply["cleanup"][0]["phase"], "stopping");
        submit(&c, REN, accept, 409)?;
        for endpoint in ["events", "integrations"] {
            assert_eq!(
                c.handle(
                    peer(MIRA),
                    "GET",
                    &format!("/v1alpha1/{endpoint}"),
                    Value::Null
                )?
                .0,
                403
            );
        }
        submit(&c, MIRA, json!({"change":"revoke","revision":2}), 403)?;
        c.db.lock().unwrap().write(SHOP, now()?, |s| {
            let op = s.get("run")?;
            assert!(op.cancelled && op.vote.is_none());
            assert_eq!(s.a.revision_of_grants, 2);
            assert_eq!(s.a.owners[SUPPORT], REN);
            Ok(())
        })?;
        Ok(())
    }

    #[test]
    fn independent_evidence_and_fresh_consent_are_required_after_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("journal");
        let c = open(&path)?;
        preaccept(&c)?;
        assert_eq!(info(&c)?["owners"][SUPPORT], MIRA);
        drop(c);
        let c = open(&path)?;
        let signed = departure(now()?)?;
        let mut forged = signed.clone();
        forged["evidence"]["eligibleSuccessor"] = json!("user/lee");
        submit(&c, OPS, forged, 403)?;
        submit(&c, OPS, departure(now()? - 61)?, 403)?;
        submit(&c, OPS, departure(now()? + 120)?, 403)?;
        submit(&c, REN, signed.clone(), 403)?;
        let mut stale = peer(OPS);
        stale.fresh = false;
        assert_eq!(c.handle(stale, "POST", PATH, signed.clone())?.0, 403);
        let mut operator = peer(OPS);
        operator.tenant = "another".into();
        assert_eq!(c.handle(operator, "POST", PATH, signed.clone())?.0, 403);
        let view = submit(&c, OPS, signed.clone(), 200)?;
        assert_eq!(view["owner"], REN);
        assert_eq!(view["status"], "transferred");
        submit(&c, OPS, signed, 409)?;
        assert_eq!(info(&open(&path)?)?["owners"][SUPPORT], REN);
        Ok(())
    }

    #[test]
    fn confirmed_departure_without_current_authority_suspends_and_alerts() -> Result<()> {
        for case in [
            "missing",
            "withdrawn",
            "expired",
            "ineligible",
            "stale",
            "dependent",
        ] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("journal");
            let c = open(&path)?;
            if case == "dependent" {
                c.db.lock().unwrap().write(SHOP, now()?, |s| {
                    s.a.owners.insert(STOCK.into(), MIRA.into());
                    Ok(())
                })?;
            }
            if case != "missing" {
                let h = preaccept(&c)?;
                if case == "withdrawn" {
                    submit(
                        &c,
                        REN,
                        json!({"change":"withdrawSuccession","revision":1,"id":h["id"]}),
                        200,
                    )?;
                }
            }
            c.db.lock().unwrap().write(SHOP, now()?, |s| {
                match case {
                    "expired" => {
                        s.a.handoffs
                            .get_mut(&Trigger::ConfirmedDeparture)
                            .unwrap()
                            .expires_at = s.now
                    }
                    "ineligible" => {
                        s.a.humans.remove(REN);
                    }
                    "stale" => s.a.revision += 1,
                    _ => {}
                }
                Ok(())
            })?;
            let reply = submit(&c, OPS, departure(now()?)?, 200)?;
            assert_eq!(reply["status"], "suspended", "{case}");
            drop(c);
            let c = open(&path)?;
            assert_eq!(info(&c)?["suspended"], true);
            let log = c
                .handle(peer(OPS), "GET", "/v1alpha1/events", Value::Null)?
                .1;
            assert!(
                log["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v["event"]["kind"] == "ownershipChanged"
                        && v["event"]["evidence"]["status"] == "suspended")
            );
            assert!(
                log["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v["event"]["kind"] == "operatorAlert")
            );
            assert_eq!(
                c.handle(peer(MIRA), "GET", "/v1alpha1/events", Value::Null)?
                    .0,
                403
            );
        }
        Ok(())
    }

    #[test]
    fn competing_transfer_and_departure_commit_exactly_once_across_connections() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("journal");
        let a = open(&path)?;
        let b = open(&path)?;
        preaccept(&a)?;
        let plan = nominate(&a, "user/ben", Trigger::Planned)?;
        let signed = departure(now()?)?;
        let barrier = Barrier::new(2);
        std::thread::scope(|scope| -> Result<()> {
            let first = scope.spawn(|| {
                barrier.wait();
                a.handle(peer("user/ben"), "POST", PATH, plan)
            });
            barrier.wait();
            let second = b.handle(peer(OPS), "POST", PATH, signed)?;
            let mut statuses = [first.join().unwrap()?.0, second.0];
            statuses.sort();
            assert_eq!(statuses, [200, 409]);
            Ok(())
        })?;
        drop((a, b));
        let c = open(&path)?;
        let current = info(&c)?;
        assert!(matches!(
            current["owners"][SUPPORT].as_str(),
            Some("user/ren" | "user/ben")
        ));
        assert_eq!(current["ownershipRevision"], 2);
        let log = c
            .handle(peer(OPS), "GET", "/v1alpha1/events", Value::Null)?
            .1;
        assert_eq!(
            log["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["event"]["kind"] == "ownershipChanged")
                .count(),
            1
        );
        Ok(())
    }
}
