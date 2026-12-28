//! Deterministic offline driver. Steps call the same transaction methods as
//! management and the connector. Expectations are consulted only afterwards.
use crate::{
    contract::{CASES, Proposal, digest, verify_cases},
    domain::{Authority, Grant, Parent, Role, STOCK, SUPPORT, Succession, workflow},
    inventory::Inventory,
    policy::Engine,
    store::{Gate, Journal, Operation, Site},
};
use anyhow::{Context, Result, bail, ensure};
use ed25519_dalek::{Signer, SigningKey};
use rusqlite::params;
use serde_json::{Value, json};
use std::{collections::BTreeSet as Set, path::Path, sync::Barrier, thread};
const NOW: i64 = 1_798_408_800;
const ATTEMPT: &str = "attempt-2";

pub fn proposal(f: &Value) -> Result<Proposal> {
    Ok(serde_json::from_value(
        json!({"requestKey":"inventory-request","target":f["target"],
        "action":f["action"],"purpose":f["purpose"],"arguments":f["arguments"]}),
    )?)
}

fn race(
    path: &Path,
    tenant: &str,
    run: impl Fn(&Site<'_>, usize) -> Result<bool> + Sync,
) -> Result<[bool; 2]> {
    let mut left = Journal::open(path)?;
    let mut right = Journal::open(path)?;
    let barrier = Barrier::new(2);
    thread::scope(|s| {
        let worker = |db: &mut Journal, i| {
            barrier.wait();
            db.write(tenant, NOW, |site| run(site, i))
        };
        let t = s.spawn(move || worker(&mut left, 0));
        let b = worker(&mut right, 1)?;
        Ok([t.join().expect("worker panic")?, b])
    })
}
fn review(site: &Site<'_>, o: &mut Operation, who: &str, decision: &str) -> Result<bool> {
    site.decide(o, who, o.revision, &o.digest.clone(), decision, true)
}
fn composition(approve: bool) -> Result<Value> {
    let read = Grant {
        issuer: "development".into(),
        recipient: SUPPORT.into(),
        action: "read".into(),
        object: "src/lib.rs".into(),
        fields: Set::from(["contents".into()]),
        purpose: "review".into(),
        destination: "test".into(),
        ceiling: 100,
        until: NOW + 10,
        depth: 0,
    };
    let test = Grant {
        issuer: "testing".into(),
        action: "test".into(),
        object: "snapshot".into(),
        ..read.clone()
    };
    let merged = Grant {
        action: "test".into(),
        ..read.clone()
    };
    let grants = [read, test];
    let approval = approve.then(|| digest(&grants)).transpose()?;
    let allowed = workflow(&grants, &grants, approval.as_deref(), NOW)?;
    Ok(
        json!({"workflow":if allowed {"allowed"}else{"denied"},"combinedGrant":grants.iter().any(|g|g.covers(&merged,NOW))}),
    )
}

fn execute(f: &Value, steps: &[Value], engine: Engine) -> Result<(Value, Value)> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("journal");
    let remote = dir.path().join("provider");
    let mut db = Journal::open(&path)?;
    let mut inventory = Inventory::open(&remote)?;
    let mut a = Authority::fixture(f, engine)?;
    let tenant = a.tenant.clone();
    let account = a.account.clone();
    let id = f["operation"].as_str().context("operation")?;
    let who = f["initiator"].as_str().context("initiator")?;
    let mut proposal = proposal(f)?;
    let mut observed = json!({});
    let mut order = None;
    let mut evidence = None;
    let mut approved_transfer = false;
    let mut loser = None;
    let mut removed_group = false;
    let mut original_exception = None;
    let witness = SigningKey::from_bytes(&[7; 32]);
    let mut ack = None;
    let mut send = false;
    for step in steps {
        match step.as_str().context("step")? {
            "request-east" => proposal.target.warehouse = "East".into(),
            "cap-at-99" => a.budget = 99,
            "service-order" => {
                proposal.action = "support.reserveOwnOrder@1".into();
                a.direct = false;
                a.graph
                    .parents
                    .get_mut(SUPPORT)
                    .unwrap()
                    .retain(|p| p.id == STOCK);
                a.rights.get_mut(who).unwrap().retain(|r| r == "mayInvoke");
            }
            "personal-site" => {
                a.humans.retain(|id| id == who);
                for owner in a.owners.values_mut() {
                    *owner = who.into()
                }
                a.reviewers.clear();
                a.independent = false;
                a.personal = true;
            }
            "require-independent" => a.independent = true,
            "supervisor-ben" => {
                a.graph.roots.insert("user/ben".into());
                a.graph.parents.get_mut(SUPPORT).unwrap().push(Parent {
                    id: "user/ben".into(),
                    role: Role::Supervising,
                    duties: Set::from(["pause".into()]),
                });
            }
            _ => {}
        }
    }
    db.enroll(&a)?;
    let original = db.write(&tenant, NOW, |s| s.propose(id, who, proposal, ATTEMPT))?;
    for step in steps {
        let step = step.as_str().unwrap();
        match step {
            "personal-site"
            | "service-order"
            | "require-independent"
            | "supervisor-ben"
            | "cap-at-99" => continue,
            "request-east" => {
                original_exception = Some(original.evidence.clone());
                continue;
            }
            "restart" => {
                drop(db);
                drop(inventory);
                send = false;
                evidence = None;
                db = Journal::open(&path)?;
                inventory = Inventory::open(&remote)?;
                continue;
            }
            "race-claims" => {
                let wins = race(&path, &tenant, |s, _| {
                    let mut op = s.get(id)?;
                    let p = op.proposal.clone();
                    s.claim(&mut op, &p, ATTEMPT, Gate::Immediate)
                })?;
                ensure!(wins[0] ^ wins[1], "claim race did not yield one winner");
                send = true;
                order = Some(original.order());
                continue;
            }
            "race-child-creation" => {
                let wins = race(&path, &tenant, |s, i| s.child(&format!("child-{i}"), 1))?;
                ensure!(wins[0] ^ wins[1], "child race did not yield one winner");
                loser = Some(format!("child-{}", usize::from(wins[0])));
                continue;
            }
            "deliver" => {
                ensure!(send, "no send permission");
                send = false;
                evidence = Some(inventory.deliver(order.as_ref().context("order")?)?);
                continue;
            }
            "lookup" => {
                evidence = inventory.lookup(order.as_ref().context("order")?)?;
                continue;
            }
            "late-delivery" => {
                observed["lateWrite"] = json!(if inventory
                    .deliver(order.as_ref().context("order")?)
                    .is_err()
                {
                    "denied"
                } else {
                    "allowed"
                });
                continue;
            }
            "close-if-absent" => {
                evidence = Some(inventory.close(order.as_ref().context("order")?)?);
            }
            _ => {}
        }
        db.write(&tenant,NOW,|s|{
            let mut o=s.get(id)?;
            match step{
                "answer-west"=>{ensure!(review(s,&mut o,who,"answer")?,"answer refused")}
                "approve"=>{ensure!(review(s,&mut o,"user/lee","approve")?,"approval refused")}
                "review-as-alias"=>{review(s,&mut o,"user/ana-secondary","approve")?;}
                "review-as-sponsor"=>{review(s,&mut o,"user/pat","approve")?;}
                "confirm-owner"=>{review(s,&mut o,who,"confirm")?;}
                "nominate-ren"=>{s.a.candidate=Some(Succession{accepted_by:"user/ren".into(),expires:NOW+20,revision:s.a.owner_revision});}
                "expire-succession"=>s.a.candidate.as_mut().context("no handoff")?.expires=NOW,
                "disable-owner"|"disable-sam"|"disable-jo"=>s.a.departed(match step{"disable-sam"=>"user/sam","disable-jo"=>"user/jo",_=>"user/mira"},NOW)?,
                "transfer-owner"=>s.a.change_ownership(SUPPORT,"user/ren")?,
                "register-with-group-owner"=>{
                    let active=s.a.change_ownership(SUPPORT,"group/support").is_ok();
                    observed["activated"]=json!(active);
                    if !active{o.status="denied".into();s.save(&o,"activationRefused")?;}
                }
                "remove-stock-parent"=>s.a.graph.parents.get_mut(SUPPORT).unwrap().retain(|p|p.id!=STOCK),
                "revoke-west"=>s.a.permit_warehouse(STOCK,"West",false,28),
                "old-west-event"=>s.a.permit_warehouse(STOCK,"West",true,27),
                "remove-reviewer"=>{s.a.reviewers.remove("user/lee");}
                "use-stale-replica"=>s.a.revision=26,
                "change-unrelated"=>s.a.revision=28,
                "deny-west"=>{s.a.revision=29;s.a.restrictions.insert("West".into());}
                "revoke-service-grant"=>{s.a.rights.remove(SUPPORT);}
                "enable-team-mandate"=>s.a.mandate=Some("group/support".into()),
                "revoke-personal"=>{s.a.rights.remove(who);}
                "sponsor-east"=>s.sponsor(&mut o,"user/pat")?,
                "revoke-sponsor"=>s.a.sponsors.clear(),
                "delegate-exception"|"reuse-exception"=>{
                    let key=if step=="delegate-exception"{"delegation"}else{"reuse"};
                    let other=if key=="delegation"{"child-op"}else{"op42"};
                    observed[key]=json!(if o.permits_exception(&s.a,"user/pat",NOW,other){"allowed"}else{"denied"});
                }
                "share-support"|"share-backup"=>{s.a.shared.insert(format!("group/{}",&step[6..]));}
                "remove-support"=>{removed_group=s.a.shared.remove("group/support");}
                "inspect-as-ben"=>{
                    let ben="user/ben";
                    let invoke=s.a.can_invoke(ben);
                    observed["canInvoke"]=json!(invoke);
                    observed["canViewAnaHistory"]=json!(o.subject==ben);
                    observed["canPause"]=json!(s.a.graph.oversight(SUPPORT,ben,"pause"));
                    observed["canApprove"]=json!(o.reviewable(&s.a,ben));
                    if removed_group{observed["scopeChange"]=json!(if invoke{"incomplete"}else{"complete"});}
                }
                "authorize-read-and-test"=>approved_transfer=true,
                "preview-read-and-test"=>observed.as_object_mut().unwrap().extend(composition(approved_transfer)?.as_object().unwrap().clone()),
                "read-forecast"|"read-catalog"=>s.read("parent",&step[5..],STOCK)?,
                "summarize"=>s.inherit("parent","summary",STOCK)?,
                "pass-to-child"=>{
                    s.inherit("summary",ATTEMPT,SUPPORT)?;
                    let mut next=s.plan(id,who,o.proposal.clone(),ATTEMPT)?;
                    next.revision=o.revision+1;
                    s.save(&next,"sourcesChanged")?;
                }
                "omit-sources"=>{ensure!(!s.sources(ATTEMPT)?.is_empty(),"lost source provenance")}
                "retry-loser"=>ensure!(!s.child(loser.as_deref().context("missing loser")?,1)?,"double child"),
                "hold-same-order"|"hold-other-order"=>{
                    let target=if step=="hold-same-order"{"R-17"}else{"R-18"};
                    s.db.execute("INSERT INTO balances VALUES(?1,'sibling','separate',?2,'SKU-42',20,0,1,0,1)",params![tenant,target])?;
                }
                "cancel"=>s.cancel(&mut o)?,
                "claim"|"claim-new-purpose"|"claim-four"|"claim-attempt-one"|"reserve-for-witness"|"acknowledge"|"lose-issue-reply"=>{
                    let mut p=o.proposal.clone();
                    if step=="claim-new-purpose"{p.purpose.revision+=1}
                    if step=="claim-four"{p.arguments.quantity=4}
                    let attempt=if step=="claim-attempt-one"{"attempt-1"}else{ATTEMPT};
                    let key=witness.verifying_key();
                    let gate=match step{
                        "reserve-for-witness"=>Gate::Reserve(&key),
                        "acknowledge"|"lose-issue-reply"=>Gate::Acknowledge(&key,ack.as_ref().context("ack")?),
                        _=>Gate::Immediate
                    };
                    let issued=s.claim(&mut o,&p,attempt,gate)?;
                    if issued{order=Some(o.order());send=step!="lose-issue-reply";}
                    if let Some(challenge)=o.witness.as_ref(){ack=Some(witness.sign(challenge.as_bytes()));}
                }
                "receipt"|"foreign-receipt"|"effect-only-receipt"|"close-if-absent"=>{
                    let mut r=evidence.clone().context("receipt unavailable")?;
                    if step=="foreign-receipt"{r["providerAccount"]=json!("inventory/other");}
                    if step=="effect-only-receipt"{r["micros"]=Value::Null;r["receiptId"]=json!("quantity-41");}
                    s.receipt(&mut o,&r)?;
                }
                _=>bail!("unknown step {step}"),
            }
            Ok(())
        }).with_context(||format!("step {step}"))?;
    }
    let (effects, markers) = inventory.counts(&tenant, &account)?;
    db.write(&tenant,NOW,|s|{
        let o=s.get(id)?;
        let mut totals=s.balance(id)?;
        totals["result"]=json!(o.status);totals["effects"]=json!(effects);
        let eval=original_exception.as_ref().unwrap_or(&o.evidence);
        ensure!(eval.records.iter().any(|r|r["authority"]==engine.authority() && r["format"]==engine.format() && r["policyRevision"].is_number()),"missing policy trace");
        let (reserved,owner)=s.children()?;
        let live:i64=s.db.query_row("SELECT count(*) FROM children WHERE tenant=?1 AND reserved AND NOT retired",[&tenant],|r|r.get(0))?;
        let settlements:i64=s.db.query_row("SELECT count(*) FROM audit WHERE tenant=?1 AND json_extract(payload,'$.kind')='settled'",[&tenant],|r|r.get(0))?;
        let vote=o.vote.as_ref();
        let valid=o.valid_review(&s.a,NOW);
        let extra=json!({
            "ordinaryDecision":eval.result,"mayRequestException":eval.may_request,
            "newOwner":s.a.owners[SUPPORT],"successorActivated":s.a.owners[SUPPORT]=="user/ren",
            "validReviews":usize::from(valid),"reviewRevision":vote.map(|v|v.revision),
            "claimRevision":o.claim_revision,"ownerConfirmation":vote.is_some_and(|v|v.confirmation),
            "independentVotes":usize::from(valid && vote.is_some_and(|v|!v.confirmation)),
            "mandateUses":usize::from(o.intent["represented"]=="group/support" && totals["claims"]==1),
            "flagged":o.exception.is_some(),"exceptionUses":usize::from(o.exception.is_some() && totals["claims"]==1),
            "quarantined":o.quarantined,"settlements":settlements,"markers":markers,"sendPermissions":totals["claims"],
            "mode":o.proposal.mode(),"directInventoryAccess":s.a.direct,
            "delegatedFallback":o.intent["authority"]["mode"]=="service" && o.proposal.mode()=="delegated",
            "childSlotsReserved":reserved,"childrenCreated":live,"childOwner":owner
        });
        observed.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        Ok((totals,observed))
    })
}

pub fn rehearse() -> Result<Value> {
    let suite = verify_cases(CASES)?;
    let mut results = vec![];
    for engine in [Engine::Cel, Engine::Cedar] {
        for case in suite["cases"].as_array().context("contract cases")? {
            let id = &case["id"];
            let (actual, checks) = execute(
                &suite["fixture"],
                case["steps"].as_array().context("steps")?,
                engine,
            )
            .with_context(|| format!("{engine:?} {id}"))?;
            ensure!(
                case["expect"] == actual,
                "{engine:?} {id} expected {} got {actual}",
                case["expect"]
            );
            if let Some(expected) = case["checks"].as_object() {
                for (key, value) in expected {
                    ensure!(
                        checks.get(key) == Some(value),
                        "{engine:?} {id} expected {key}={value}, got {}",
                        checks[key]
                    );
                }
            }
            results.push(json!({"case":id,"engine":engine,"totals":actual}));
        }
    }
    ensure!(results.len() == 104, "missing engine or cases");
    Ok(json!({"version":"v1alpha1","executions":results.len(),"results":results}))
}

#[cfg(test)]
mod tests {
    #[test]
    fn all_cases_with_both_catalogs() -> anyhow::Result<()> {
        super::rehearse()?;
        Ok(())
    }
}
