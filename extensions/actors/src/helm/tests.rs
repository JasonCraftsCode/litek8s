//! The fake renderer holds sensitive release data in the cluster-side
//! process. There is no credentials or broad inventory method on Evidence.
use super::*;
use std::cell::Cell;

const NOW: u64 = 100;

fn release(name: &str) -> Installation {
    Installation {
        cluster_uid: "cluster".into(),
        namespace_uid: "apps".into(),
        release: name.into(),
        installation_uid: format!("install-{name}"),
    }
}
fn grant(revision: u64, level: Level) -> Grant {
    Grant {
        tenant: "shop".into(),
        target: release("west"),
        owner: "mira".into(),
        level,
        expires_at: 180,
        revision,
    }
}
fn change(operation: &str, expected_revision: u64, action: Action) -> Change {
    Change {
        operation: operation.into(),
        target: release("west"),
        expected_revision,
        grant_revision: 1,
        action,
    }
}
fn admin() -> Peer {
    Peer::ClusterAdmin("root".into())
}
fn executor() -> Peer {
    Peer::Executor("lifecycle".into())
}
fn ana() -> Peer {
    Peer::Actor {
        tenant: "shop".into(),
        subject: "ana".into(),
    }
}
fn site() -> Site {
    Site {
        cluster_uid: "cluster".into(),
        runner_namespace_uid: "jobs".into(),
        administrator: "root".into(),
        executor: "lifecycle".into(),
    }
}

struct Cluster {
    // installation -> revision, chart, raw values
    releases: HashMap<Installation, (u64, String, String)>,
    reads: Cell<usize>,
    impact: Impact,
    accepted: bool,
    allowed: bool,
    continuous: bool,
    approved: Option<String>,
    vote_until: u64,
}
impl Default for Cluster {
    fn default() -> Self {
        let mut releases = HashMap::new();
        releases.insert(
            release("west"),
            (3, "same-chart".into(), "sensitive-value".into()),
        );
        Self {
            releases,
            reads: Cell::new(0),
            accepted: true,
            allowed: true,
            continuous: true,
            approved: None,
            vote_until: 150,
            impact: Impact {
                exclusive_handoff: true,
                complete_and_enforceable: true,
                create_admission: false,
                valid_until: 170,
                rendered_digest: "3".repeat(64),
                resources: vec![Resource {
                    kind: "Deployment".into(),
                    name: "west-app".into(),
                    namespace_uid: Some("apps".into()),
                    installation_uid: "install-west".into(),
                    shared: false,
                    creating: false,
                    hook: false,
                }],
            },
        }
    }
}

impl Evidence for Cluster {
    fn observe(&self, target: &Installation) -> Option<Observation> {
        self.reads.set(self.reads.get() + 1);
        let (revision, _, _) = self.releases.get(target)?;
        Some(Observation {
            target: target.clone(),
            revision: *revision,
            health: Health::Healthy,
            continuity_verified: self.continuous,
            valid_until: 200,
        })
    }
    fn accepted_owner(&self, grant: &Grant, _: u64) -> bool {
        self.accepted && grant.owner == "mira"
    }
    fn read_until(&self, actor: &Peer, _: &Grant, _: u64) -> Option<u64> {
        (self.allowed && *actor == ana()).then_some(190)
    }
    fn impact(&self, _: &Change) -> Option<Impact> {
        Some(self.impact.clone())
    }
    fn approval(&self, _: &Peer, _: &Grant, change: &Change, _: &str, _: u64) -> Option<Approval> {
        Some(Approval {
            id: format!("vote-{}", change.operation),
            digest: self.approved.clone()?,
            expires_at: self.vote_until,
        })
    }
}
fn fixture() -> Result<Adapter<Cluster>> {
    let mut adapter = Adapter::open(Path::new(":memory:"), site(), Cluster::default())?;
    adapter.evidence.releases.insert(
        release("east"),
        (1, "same-chart".into(), "other-secret".into()),
    );
    Ok(adapter)
}
fn approve(adapter: &mut Adapter<Cluster>, change: &Change) -> Result<()> {
    adapter.evidence.approved = Some(adapter.preview(&ana(), change, NOW)?);
    Ok(())
}
fn receipt(issue: &Issue, outcome: Outcome) -> Receipt {
    Receipt {
        tenant: "shop".into(),
        operation: issue.change.operation.clone(),
        digest: issue.digest.clone(),
        outcome,
    }
}

#[test]
fn no_discovery_before_or_after_install_and_no_self_enrollment() -> Result<()> {
    let mut adapter = fixture()?;
    for name in ["west", "east", "absent"] {
        assert_eq!(adapter.status(&ana(), &release(name), NOW)?, None);
        assert!(adapter.watch(&ana(), &release(name), NOW)?.is_none());
    }
    assert_eq!(adapter.evidence.reads.get(), 0);
    assert!(adapter.audit(&admin())?.is_empty() && adapter.cache.is_empty());
    let wanted = grant(1, Level::ReadOnly);
    for wrong in [
        ana(),
        Peer::Actor {
            tenant: "shop".into(),
            subject: "root".into(),
        },
        Peer::Runner,
        executor(),
        Peer::ClusterAdmin("other".into()),
    ] {
        assert!(adapter.set(&wrong, &wanted, "share", NOW).is_err());
        assert!(adapter.audit(&wrong).is_err());
    }
    adapter.set(&admin(), &wanted, "share", NOW)?;
    let view = adapter.status(&ana(), &wanted.target, NOW)?.unwrap();
    assert_eq!(
        serde_json::to_value(view)?,
        serde_json::json!({"release":"west","revision":3,"health":"healthy"})
    );
    for wrong in [
        admin(),
        executor(),
        Peer::Runner,
        Peer::Actor {
            tenant: "other".into(),
            subject: "ana".into(),
        },
        Peer::Actor {
            tenant: "shop".into(),
            subject: "ben".into(),
        },
    ] {
        assert!(adapter.status(&wrong, &wanted.target, NOW)?.is_none());
    }
    assert!(adapter.status(&ana(), &release("east"), NOW)?.is_none());
    assert!(
        adapter
            .issue(&ana(), change("delete", 3, Action::Uninstall), NOW)
            .is_err()
    );
    let audit = serde_json::to_string(&adapter.audit(&admin())?)?;
    assert!(
        !audit.contains("same-chart")
            && !audit.contains("sensitive-value")
            && !audit.contains("east")
    );
    Ok(())
}

#[test]
fn dispatch_requires_fresh_scope_handoff_owner_and_independent_approval() -> Result<()> {
    let mut adapter = fixture()?;
    adapter.evidence.accepted = false;
    assert!(
        adapter
            .set(&admin(), &grant(1, Level::FullControl), "control", NOW)
            .is_err()
    );
    adapter.evidence.accepted = true;
    adapter.set(&admin(), &grant(1, Level::FullControl), "control", NOW)?;
    let upgrade = change(
        "upgrade",
        3,
        Action::Upgrade {
            chart_digest: "a".repeat(64),
            values_digest: "b".repeat(64),
        },
    );
    assert!(adapter.issue(&ana(), upgrade.clone(), NOW).is_err());
    approve(&mut adapter, &upgrade)?;
    for invalid in 0..11 {
        let mut effects = Cluster::default().impact;
        let item = &mut effects.resources[0];
        match invalid {
            0 => item.hook = true,
            1 => item.namespace_uid = None,
            2 => item.shared = true,
            3 => item.installation_uid = "install-east".into(),
            4 => effects.exclusive_handoff = false,
            5 => effects.complete_and_enforceable = false,
            6 => item.creating = true,
            7 => effects.rendered_digest = "4".repeat(64),
            8 => item.namespace_uid = Some("jobs".into()),
            9 => effects.valid_until = NOW,
            _ => item.kind = "ClusterRole".into(),
        }
        adapter.evidence.impact = effects;
        assert!(
            adapter.issue(&ana(), upgrade.clone(), NOW).is_err(),
            "accepted {invalid}"
        );
    }
    adapter.evidence.impact = Cluster::default().impact;
    adapter.evidence.accepted = false;
    assert!(adapter.issue(&ana(), upgrade.clone(), NOW).is_err());
    adapter.evidence.accepted = true;
    adapter.evidence.allowed = false;
    assert!(adapter.issue(&ana(), upgrade.clone(), NOW).is_err());
    adapter.evidence.allowed = true;
    adapter.evidence.continuous = false;
    assert!(adapter.issue(&ana(), upgrade.clone(), NOW).is_err());
    adapter.evidence.continuous = true;
    let mut sibling = upgrade.clone();
    sibling.target = release("east");
    assert!(adapter.issue(&ana(), sibling, NOW).is_err());
    assert!(adapter.issue(&admin(), upgrade.clone(), NOW).is_err());
    assert!(adapter.issue(&ana(), upgrade.clone(), 150).is_err());
    let issued = adapter.issue(&ana(), upgrade.clone(), NOW)?;
    assert!(adapter.issue(&ana(), upgrade, NOW).is_err());
    assert_eq!(issued.valid_until, 150);
    adapter
        .evidence
        .releases
        .get_mut(&release("west"))
        .unwrap()
        .0 = 4;
    assert!(adapter.reconcile(
        &executor(),
        receipt(&issued, Outcome::Applied { revision: 4 }),
        NOW
    )?);
    let rollback = change("rollback", 4, Action::Rollback { revision: 3 });
    approve(&mut adapter, &rollback)?;
    let issue = adapter.issue(&ana(), rollback, NOW)?;
    adapter
        .evidence
        .releases
        .get_mut(&release("west"))
        .unwrap()
        .0 = 5;
    assert!(adapter.reconcile(
        &executor(),
        receipt(&issue, Outcome::Applied { revision: 5 }),
        NOW
    )?);
    Ok(())
}

#[test]
fn downgrade_revocation_expiry_and_replacement_do_not_mutate_release() -> Result<()> {
    let mut adapter = fixture()?;
    let target = release("west");
    adapter.set(&admin(), &grant(1, Level::FullControl), "control", NOW)?;
    let uninstall = change("uninstall", 3, Action::Uninstall);
    approve(&mut adapter, &uninstall)?;
    let first = adapter.watch(&ana(), &target, NOW)?.unwrap();
    assert!(adapter.poll(&admin(), &first, NOW)?.is_none());
    assert!(adapter.poll(&ana(), &first, NOW)?.is_some());
    adapter.set(&admin(), &grant(2, Level::ReadOnly), "downgrade", NOW)?;
    assert!(adapter.issue(&ana(), uninstall, NOW).is_err());
    assert!(first.closed(NOW) && adapter.cache.is_empty());
    let second = adapter.watch(&ana(), &target, NOW)?.unwrap();
    adapter.set(&admin(), &grant(3, Level::None), "remove", NOW)?;
    assert!(second.closed(NOW) && adapter.cache.is_empty());
    assert!(adapter.poll(&ana(), &second, NOW)?.is_none());
    assert!(
        adapter
            .set(&admin(), &grant(1, Level::FullControl), "stale", NOW)
            .is_err()
    );
    assert_eq!(adapter.evidence.releases[&target].0, 3);
    adapter.set(&admin(), &grant(4, Level::ReadOnly), "read", NOW)?;
    let watch = adapter.watch(&ana(), &target, NOW)?.unwrap();
    for replacement in [
        Installation {
            namespace_uid: "new-apps".into(),
            ..target.clone()
        },
        Installation {
            installation_uid: "reinstalled".into(),
            ..target.clone()
        },
        Installation {
            cluster_uid: "other".into(),
            ..target.clone()
        },
    ] {
        adapter.evidence.releases.insert(
            replacement.clone(),
            (1, "same-chart".into(), "confidential".into()),
        );
        assert!(adapter.status(&ana(), &replacement, NOW)?.is_none());
    }
    assert!(watch.closed(180));
    assert!(adapter.poll(&ana(), &watch, 180)?.is_none() && adapter.cache.is_empty());
    Ok(())
}

#[test]
fn restart_fences_duplicate_issue_and_preserves_reconciliation_after_withdrawal() -> Result<()> {
    let db = tempfile::NamedTempFile::new()?;
    let open = || Adapter::open(db.path(), site(), Cluster::default());
    let mut adapter = open()?;
    adapter.set(&admin(), &grant(1, Level::FullControl), "control", NOW)?;
    let uninstall = change("uninstall", 3, Action::Uninstall);
    approve(&mut adapter, &uninstall)?;
    let issued = adapter.issue(&ana(), uninstall.clone(), NOW)?;
    drop(adapter);
    let mut adapter = open()?;
    approve(&mut adapter, &uninstall)?;
    assert!(adapter.issue(&ana(), uninstall, NOW).is_err());
    let second = change("another", 3, Action::Uninstall);
    approve(&mut adapter, &second)?;
    assert!(adapter.issue(&ana(), second, NOW).is_err());
    adapter.set(&admin(), &grant(2, Level::None), "revoke", NOW)?;
    drop(adapter);
    let mut adapter = open()?;
    assert!(adapter.status(&ana(), &release("west"), NOW)?.is_none());
    assert!(
        adapter
            .reconcile(&ana(), receipt(&issued, Outcome::NoEffect), NOW)
            .is_err()
    );
    assert!(
        adapter
            .reconcile(
                &executor(),
                receipt(&issued, Outcome::Applied { revision: 4 }),
                NOW
            )
            .is_err()
    );
    let mut bad = receipt(&issued, Outcome::NoEffect);
    bad.digest = "substitution".into();
    assert!(adapter.reconcile(&executor(), bad, NOW).is_err());
    assert!(adapter.reconcile(&executor(), receipt(&issued, Outcome::NoEffect), NOW)?);
    assert!(!adapter.reconcile(&executor(), receipt(&issued, Outcome::NoEffect), NOW)?);
    assert!(
        adapter
            .reconcile(&executor(), receipt(&issued, Outcome::Uninstalled), NOW)
            .is_err()
    );
    assert_eq!(adapter.audit(&admin())?.len(), 4);
    Ok(())
}

#[test]
fn explicit_uninstall_is_bound_to_cluster_revision_and_send_deadline() -> Result<()> {
    let db = tempfile::NamedTempFile::new()?;
    let mut adapter = Adapter::open(db.path(), site(), Cluster::default())?;
    assert!(
        Adapter::open(
            db.path(),
            Site {
                cluster_uid: "another".into(),
                ..site()
            },
            Cluster::default()
        )
        .is_err()
    );
    adapter.set(&admin(), &grant(1, Level::FullControl), "control", NOW)?;
    let queued = change("first", 3, Action::Uninstall);
    approve(&mut adapter, &queued)?;
    adapter
        .evidence
        .releases
        .get_mut(&release("west"))
        .unwrap()
        .0 = 4;
    assert!(adapter.issue(&ana(), queued, NOW).is_err());
    let stale = change("expired", 4, Action::Uninstall);
    approve(&mut adapter, &stale)?;
    let issue = adapter.issue(&ana(), stale, NOW)?;
    let no_effect = receipt(&issue, Outcome::NoEffect);
    assert!(
        issue
            .dispatch::<()>(150, |_, _| panic!("expired dispatch"))
            .is_err()
    );
    adapter.reconcile(&executor(), no_effect, 151)?;
    let authorized = change("approved", 4, Action::Uninstall);
    assert!(adapter.issue(&ana(), authorized.clone(), 152).is_err());
    adapter
        .evidence
        .releases
        .insert(release("east"), (1, "same-chart".into(), "private".into()));
    adapter.evidence.approved = Some(adapter.preview(&ana(), &authorized, 152)?);
    adapter.evidence.vote_until = 160;
    let issued = adapter.issue(&ana(), authorized, 152)?;
    let evidence = issued.dispatch(152, |plan, hash| {
        assert_eq!(plan.action, Action::Uninstall);
        adapter
            .evidence
            .releases
            .remove(&plan.target)
            .context("missing_installation")?;
        Ok(Receipt {
            tenant: "shop".into(),
            operation: plan.operation.clone(),
            digest: hash.into(),
            outcome: Outcome::Uninstalled,
        })
    })?;
    assert!(adapter.reconcile(&executor(), evidence, 153)?);
    assert!(adapter.status(&ana(), &release("west"), 153)?.is_none());
    assert!(adapter.evidence.releases.contains_key(&release("east")));
    Ok(())
}
