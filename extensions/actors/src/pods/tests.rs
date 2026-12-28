use super::*;
use serde_json::json;
use std::cell::RefCell;

struct Fixture {
    observation: Observation,
    approved: bool,
    accepted: bool,
    policy: bool,
    settled: bool,
    sent: RefCell<Vec<Edit>>,
}
fn pod() -> Pod {
    Pod {
        cluster_uid: "cluster".into(),
        namespace_uid: "ns".into(),
        namespace: "actors-jobs".into(),
        name: "agent-a-123".into(),
        uid: "p".into(),
    }
}
fn scope() -> Scope {
    Scope {
        cluster_uid: pod().cluster_uid,
        namespace_uid: pod().namespace_uid,
        namespace: pod().namespace,
        kind: Controller::Job,
        name: "agent-a".into(),
        uid: "j".into(),
        owner: Ownership {
            tenant: "tenant".into(),
            human: "Mira".into(),
        },
        attempt: "a".into(),
    }
}
fn change(access: Access, expected_revision: u64) -> Change {
    Change {
        pod: pod(),
        owner: scope().owner,
        access,
        expected_revision,
        reason: "operator change".into(),
        include_replicas: false,
    }
}
fn fixture(access: Access) -> Fixture {
    Fixture {
        observation: Observation {
            pod: json!({"metadata":{"namespace":pod().namespace,"name":pod().name,"uid":"p","resourceVersion":"42","labels":{"tenant":"private"},"ownerReferences":[{"apiVersion":"batch/v1","kind":"Job","controller":true,"name":"agent-a","uid":"j"}]},"status":{"phase":"Running"}}),
            replica_set: None,
            verbs: access.verbs().to_vec(),
            guarded: true,
            indirect: vec![],
        },
        approved: true,
        accepted: true,
        policy: true,
        settled: false,
        sent: RefCell::new(vec![]),
    }
}
impl Cluster for Fixture {
    type Peer = &'static str;
    fn administrator(&self, peer: &Self::Peer) -> Result<String> {
        ensure!(*peer == "admin", "administrator only");
        Ok("admin".into())
    }
    fn accepted(&self, owner: &Ownership) -> Result<()> {
        ensure!(self.accepted && owner == &scope().owner, "no acceptance");
        Ok(())
    }
    fn approved(&self, _: &Scope) -> Result<()> {
        ensure!(self.approved, "expired");
        Ok(())
    }
    fn observe(&self, _: &Pod) -> Result<Observation> {
        let o = &self.observation;
        Ok(Observation {
            pod: o.pod.clone(),
            replica_set: o.replica_set.clone(),
            verbs: o.verbs.clone(),
            guarded: o.guarded,
            indirect: o.indirect.clone(),
        })
    }
    fn authorize(&self, peer: &Self::Peer, _: &Grant, action: &Action) -> Result<Caller> {
        ensure!(
            self.policy
                && matches!(*peer, "runner" | "second" | "connector")
                && action != &Action::Change(Edit::PatchNote("unapproved".into())),
            "denied"
        );
        Ok(Caller {
            service_account: if *peer == "connector" {
                "connector".into()
            } else {
                RUNNER.into()
            },
            actor: peer.to_string(),
        })
    }
    fn send(&self, _: i64, g: &Grant, version: &str, edit: &Edit) -> Result<()> {
        ensure!(g.pod == pod() && version == "42", "stale send");
        self.sent.borrow_mut().push(edit.clone());
        Ok(())
    }
    fn settled(&self, _: i64, _: &Pod) -> Result<bool> {
        Ok(self.settled)
    }
}
fn registry(access: Access) -> Result<Registry<Fixture>> {
    Registry::open(Path::new(":memory:"), fixture(access))
}

#[test]
fn imported_exact_selection_is_administrator_only_and_subject_to_actor_policy() -> Result<()> {
    let mut r = registry(Access::ReadOnly)?;
    assert!(r.get(&"runner", &pod(), 1).is_err());
    for peer in ["runner", "actor", "installer", "connector"] {
        assert!(r.handoff(&peer, change(Access::ReadOnly, 0)).is_err());
        assert!(r.preauthorize(&peer, &scope()).is_err());
    }
    r.cluster.accepted = false;
    assert!(r.handoff(&"admin", change(Access::ReadOnly, 0)).is_err());
    r.cluster.accepted = true;
    r.handoff(&"admin", change(Access::ReadOnly, 0))?;
    assert!(r.get(&"admin", &pod(), 1).is_err());
    assert!(r.get(&"connector", &pod(), 1).is_err());
    for name in ["", "..", "-x", "x,metadata.name=y"] {
        assert!(
            Pod {
                name: name.into(),
                ..pod()
            }
            .selector()
            .is_err()
        );
    }
    assert!(r.list_named(&"runner", &pod(), 1, "").is_err());
    let view = r.list_named(&"runner", &pod(), 1, &pod().selector()?)?;
    assert!(!serde_json::to_string(&view)?.contains("private"));
    assert!(r.queue(&"runner", &pod(), 1, Edit::Delete).is_err());
    let neighbor = Pod {
        uid: "other".into(),
        ..pod()
    };
    assert!(r.get(&"runner", &neighbor, 1).is_err());
    assert!(r.handoff(&"admin", change(Access::FullControl, 1)).is_err());
    r.cluster.observation.verbs = Access::FullControl.verbs().to_vec();
    r.handoff(&"admin", change(Access::FullControl, 1))?;
    assert!(
        r.queue(&"runner", &pod(), 2, Edit::PatchNote("unapproved".into()))
            .is_err()
    );
    let edit = r.queue(&"runner", &pod(), 2, Edit::UpdateNote("approved".into()))?;
    r.cluster.policy = false;
    assert!(r.dispatch(&"runner", edit).is_err());
    r.cluster.policy = true;
    assert!(r.dispatch(&"second", edit).is_err());
    r.dispatch(&"runner", edit)?;
    assert!(r.dispatch(&"runner", edit).is_err());
    assert!(r.history(&"actor").is_err());
    let audit = r.history(&"admin")?;
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[1].previous, Access::ReadOnly);
    assert_eq!(audit[1].grant.owner, scope().owner);
    assert_eq!(audit[1].grant.revision, 2);
    assert_eq!(audit[1].administrator, "admin");
    Ok(())
}

#[test]
fn automatic_grants_require_complete_rights_and_verified_chain() -> Result<()> {
    let mut r = registry(Access::FullControl)?;
    assert!(r.enroll(pod(), &scope()).is_err());
    r.preauthorize(&"admin", &scope())?;
    r.cluster.observation.verbs.pop();
    assert!(r.enroll(pod(), &scope()).is_err());
    r.cluster.observation.verbs.push(Verb::Delete);
    r.cluster.observation.guarded = false;
    assert!(r.enroll(pod(), &scope()).is_err());
    r.cluster.observation.guarded = true;
    r.cluster.observation.pod["metadata"]["ownerReferences"][0]["uid"] = json!("wrong");
    assert!(r.enroll(pod(), &scope()).is_err());
    r.cluster.observation.pod["metadata"]["ownerReferences"][0]["uid"] = json!("j");
    assert_eq!(r.enroll(pod(), &scope())?.access, Access::FullControl);
    let (stream, _) = r.watch_named(&"runner", &pod(), 1, &pod().selector()?)?;
    r.event(&"runner", &stream)?;
    r.cluster.observation.pod["metadata"]["uid"] = json!("new");
    assert!(r.event(&"runner", &stream).is_err());
    assert!(stream.is_closed());
    assert!(r.cache.is_empty());
    Ok(())
}

#[test]
fn withdrawal_fences_queue_watch_cache_and_future_replicas_across_restart() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("grants.db");
    let mut r = Registry::open(&path, fixture(Access::FullControl))?;
    r.preauthorize(&"admin", &scope())?;
    r.enroll(pod(), &scope())?;
    let (stream, _) = r.watch_named(&"runner", &pod(), 1, &pod().selector()?)?;
    let id = r.queue(&"runner", &pod(), 1, Edit::Delete)?;
    r.handoff(&"admin", change(Access::ReadOnly, 1))?;
    assert!(r.dispatch(&"runner", id).is_err());
    assert!(stream.is_closed() && r.cache.is_empty());
    let removed = r.handoff(&"admin", change(Access::None, 2))?;
    assert!(r.cluster.sent.borrow().is_empty());
    r.cluster.observation.verbs.clear();
    r.confirm(&"admin", &removed)?;
    assert_eq!(r.cluster.observation.pod["status"]["phase"], "Running");
    drop(r);
    let mut r = Registry::open(&path, fixture(Access::FullControl))?;
    let replacement = Pod {
        uid: "replacement".into(),
        ..pod()
    };
    r.cluster.observation.pod["metadata"]["uid"] = json!("replacement");
    assert!(r.enroll(replacement, &scope()).is_err());
    r.cluster.observation.pod["metadata"]["uid"] = json!("p");
    r.preauthorize(&"admin", &scope())?;
    assert!(r.enroll(pod(), &scope()).is_err());
    assert!(r.get(&"runner", &pod(), 3).is_err());
    assert!(r.dispatch(&"runner", id).is_err());
    assert_eq!(
        r.handoff(&"admin", change(Access::FullControl, 3))?
            .revision,
        4
    );
    Ok(())
}

#[test]
fn indirect_control_and_in_flight_changes_block_confirmation_not_revocation() -> Result<()> {
    let mut r = registry(Access::FullControl)?;
    r.handoff(&"admin", change(Access::FullControl, 0))?;
    let id = r.queue(&"runner", &pod(), 1, Edit::PatchNote("approved".into()))?;
    r.dispatch(&"runner", id)?;
    let removed = r.handoff(&"admin", change(Access::None, 1))?;
    assert!(r.get(&"runner", &pod(), 1).is_err());
    r.cluster.observation.verbs.clear();
    assert!(r.confirm(&"admin", &removed).is_err());
    r.cluster.settled = true;
    use Exposure::*;
    for e in [
        OverlappingBinding,
        ParentDelete,
        ParentUpdate,
        GarbageCollection,
        JobExpiry,
        ReleaseReconciliation,
        Cleanup,
        StaleAssignment,
    ] {
        r.cluster.observation.indirect = vec![e];
        assert!(r.confirm(&"admin", &removed).is_err());
    }
    r.cluster.observation.indirect.clear();
    r.confirm(&"admin", &removed)?;
    assert_eq!(r.cluster.sent.borrow().len(), 1);
    Ok(())
}

#[test]
fn deployment_replicas_follow_verified_chain_and_explicit_future_choice() -> Result<()> {
    let mut r = registry(Access::FullControl)?;
    let s = Scope {
        kind: Controller::Deployment,
        ..scope()
    };
    r.preauthorize(&"admin", &s)?;
    r.cluster.observation.pod["metadata"]["ownerReferences"] = json!([{"apiVersion":"apps/v1","kind":"ReplicaSet","name":"rs","uid":"r","controller":true}]);
    assert!(r.enroll(pod(), &s).is_err());
    r.cluster.observation.replica_set = Some(
        json!({"metadata":{"namespace":s.namespace,"name":"rs","uid":"r","ownerReferences":[{"apiVersion":"apps/v1","kind":"Deployment","name":s.name,"uid":s.uid,"controller":true}]}}),
    );
    r.enroll(pod(), &s)?;
    r.handoff(
        &"admin",
        Change {
            include_replicas: true,
            ..change(Access::None, 1)
        },
    )?;
    assert!(r.enroll(pod(), &s).is_err());
    r.cluster.observation.pod["metadata"]["uid"] = json!("second");
    r.enroll(
        Pod {
            uid: "second".into(),
            ..pod()
        },
        &s,
    )?;
    Ok(())
}

#[test]
fn receipts_bind_the_observed_job_before_and_after_registration() -> Result<()> {
    let mut r = registry(Access::FullControl)?;
    r.preauthorize(&"admin", &scope())?;
    r.enroll(pod(), &scope())?;
    let mut a: Assignment = serde_json::from_value(json!({
        "tenant":"tenant","run":"r","attempt":"a","generation":1,"deadline":1100,
        "placement":{"clusterUid":"cluster","namespaceUid":"ns","namespace":"actors-jobs","image":"stub","route":"route","node":"worker","bridge":"10.0.0.1:9443"},
        "templateDigest":"digest","revision":2,"phase":"starting","jobUid":"j","accountUid":"sa","observedAt":1000,"validUntil":1010
    }))?;
    let (initial, effective) = r.snapshot(&a, pod())?;
    initial.verify_job(&a, &effective)?;
    assert!(initial.verify_assignment(&a).is_err());
    a.pod_name = Some(pod().name);
    a.pod_uid = Some(pod().uid);
    a.grant_revision = Some(1);
    assert_eq!(r.receipt(&a)?, initial);
    initial.verify_assignment(&a)?;
    let mut duplicate = initial.clone();
    duplicate.verbs[0] = Verb::Delete;
    assert!(duplicate.verify_assignment(&a).is_err());
    a.grant_revision = Some(2);
    assert!(initial.verify_assignment(&a).is_err());
    a.grant_revision = Some(1);
    r.cluster.approved = false;
    assert!(r.receipt(&a).is_err());
    r.cluster.approved = true;
    r.handoff(&"admin", change(Access::None, 1))?;
    assert!(r.receipt(&a).is_err());
    Ok(())
}

#[test]
fn changed_resource_version_and_lost_ownership_deny_mutation() -> Result<()> {
    let mut r = registry(Access::FullControl)?;
    r.handoff(&"admin", change(Access::FullControl, 0))?;
    let id = r.queue(&"runner", &pod(), 1, Edit::Delete)?;
    r.cluster.observation.pod["metadata"]["resourceVersion"] = json!("43");
    assert!(r.dispatch(&"runner", id).is_err());
    r.cluster.observation.pod["metadata"]["resourceVersion"] = json!("42");
    r.cluster.accepted = false;
    assert!(r.dispatch(&"runner", id).is_err());
    r.handoff(&"admin", change(Access::None, 1))?;
    assert!(r.cluster.sent.borrow().is_empty());
    Ok(())
}

#[test]
fn automatic_enrollment_keeps_controller_tombstone_after_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("test.db");
    let mut r = Registry::open(&path, fixture(Access::FullControl))?;
    r.automatic(&"admin", pod(), &scope())?;
    r.automatic(&"admin", pod(), &scope())?;
    assert_eq!(r.history(&"admin")?.len(), 1);
    r.handoff(&"admin", change(Access::None, 1))?;
    drop(r);
    let mut r = Registry::open(&path, fixture(Access::FullControl))?;
    let replacement = Pod {
        uid: "next".into(),
        ..pod()
    };
    r.cluster.observation.pod["metadata"]["uid"] = json!("next");
    assert!(r.automatic(&"admin", replacement, &scope()).is_err());
    assert_eq!(r.history(&"admin")?.len(), 2);
    Ok(())
}

#[test]
fn prior_lease_and_action_replay_remain_fenced_across_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("registry.db");
    let mut r = Registry::open(&file, fixture(Access::FullControl))?;
    let old = r.handoff(&"admin", change(Access::FullControl, 0))?;
    let revoked = r.handoff(&"admin", change(Access::None, 1))?;
    r.consume("one-request", 1010, 1000)?;
    let withdrawn: i64 =
        r.db.query_row("SELECT MAX(recorded) FROM history", [], |r| r.get(0))?;
    drop(r);
    let mut r = Registry::open(&file, fixture(Access::None))?;
    assert!(r.consume("one-request", 1010, 1001).is_err());
    assert!(r.drained(&old, withdrawn + 11, 10).is_err());
    assert!(r.drained(&revoked, withdrawn - 1, 10).is_err());
    assert!(r.drained(&revoked, withdrawn + 10, 10).is_err());
    r.drained(&revoked, withdrawn + 11, 10)?;
    r.confirm(&"admin", &revoked)?;
    Ok(())
}
