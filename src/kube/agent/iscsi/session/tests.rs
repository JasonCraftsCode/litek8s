use super::*;

fn endpoint() -> Endpoint {
    Endpoint {
        portal: "192.0.2.2:3260".parse().unwrap(),
        iqn: "iqn.2026-01.example:disk".into(),
    }
}

fn id() -> Identity {
    Identity {
        sid: 7,
        boot: "boot".into(),
        inode: 12,
    }
}

#[test]
fn iscsi_node_policy_rejects_unbounded_or_ambiguous_records() {
    let valid = "node.startup = manual
iface.transport_name = tcp
iface.iscsi_ifacename = default
node.session.auth.authmethod = None
node.session.nr_sessions = 1
node.session.initial_login_retry_max = 1
node.conn[0].timeo.login_timeout = 5
node.session.timeo.replacement_timeout = 10";
    assert!(safe_node(valid));
    for (a, b) in [
        ("manual", "automatic"),
        ("tcp", "iser"),
        ("None", "CHAP"),
        ("= 10", "= -1"),
        ("= 5", "= 60"),
        ("default", "other"),
    ] {
        assert!(!safe_node(&valid.replace(a, b)));
    }
    assert!(!safe_node(&format!("{valid}\n{valid}")));
}

fn unexpected_logout(_: &Endpoint, _: &Identity) -> Result<()> {
    panic!("unexpected iSCSI logout")
}

#[test]
fn iscsi_journal_failure_rolls_back_only_a_fresh_login() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut first = Locked::open(&root.path().join("pods/first"), endpoint())?;
    let journal = first.dir.join("state.json");
    fs::create_dir(&journal)?;
    let mut rolled_back = false;
    let err = first
        .attach(
            None,
            |_| Ok(id()),
            |ep, live| {
                assert_eq!(ep, &endpoint());
                assert_eq!(live, &id());
                rolled_back = true;
                Ok(())
            },
        )
        .unwrap_err();
    assert!(rolled_back && err.to_string().contains("persist iSCSI"));
    fs::remove_dir(&journal)?;
    drop(first);
    let mut first = Locked::open(&root.path().join("pods/first"), endpoint())?;
    first.attach(None, |_| Ok(id()), unexpected_logout)?;
    drop(first);
    let mut next = Locked::open(&root.path().join("pods/second"), endpoint())?;
    fs::remove_file(&journal)?;
    fs::create_dir(&journal)?;
    assert!(
        next.attach(Some(id()), |_| panic!(), unexpected_logout)
            .is_err()
    );
    Ok(())
}

#[test]
fn iscsi_session_recovery_shares_luns_and_retries_last_logout() -> Result<()> {
    let root = tempfile::tempdir()?;
    let open = |uid: &str| Locked::open(&root.path().join("pods").join(uid), endpoint());
    let mut first = open("one")?;
    assert!(open("two").is_err());
    assert!(
        first
            .attach(None, |_| bail!("login unavailable"), unexpected_logout)
            .is_err()
    );
    assert_eq!(first.attach(None, |_| Ok(id()), unexpected_logout)?, id());
    drop(first);
    // Re-enter from disk for another LUN in the same Pod and a second Pod.
    for uid in ["one", "two"] {
        let mut session = open(uid)?;
        assert_eq!(
            session.attach(Some(id()), |_| panic!("duplicate login"), unexpected_logout)?,
            id()
        );
    }
    open("one")?.release(|_, _| panic!("premature logout"))?;
    open("one")?.release(|_, _| panic!("duplicate detach"))?;
    assert!(
        open("two")?
            .release(|_, _| bail!("transport busy"))
            .is_err()
    );
    let mut called = false;
    open("two")?.release(|ep, live| {
        assert_eq!(ep, &endpoint());
        assert_eq!(live, &id());
        called = true;
        Ok(())
    })?;
    assert!(called && open("two")?.state.is_none());
    Ok(())
}

#[test]
fn iscsi_never_adopts_foreign_or_replaced_sessions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let pod = root.path().join("pods/p");
    let mut locked = Locked::open(&pod, endpoint())?;
    assert!(
        locked
            .attach(Some(id()), |_| panic!(), unexpected_logout)
            .is_err()
    );
    locked.attach(None, |_| Ok(id()), unexpected_logout)?;
    for other in [
        None,
        Some(Identity { sid: 8, ..id() }),
        Some(Identity { inode: 13, ..id() }),
        Some(Identity {
            boot: "another".into(),
            ..id()
        }),
    ] {
        assert!(
            locked
                .attach(other, |_| panic!("unauthorized login"), unexpected_logout)
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn iscsi_sysfs_checks_portal_iqn_and_interface() -> Result<()> {
    let root = tempfile::tempdir()?;
    let sys = root.path();
    let s = sys.join("class/iscsi_session/session7");
    let c = sys.join("class/iscsi_connection/connection7:0");
    fs::create_dir_all(&s)?;
    fs::create_dir_all(&c)?;
    fs::write(s.join("targetname"), &endpoint().iqn)?;
    fs::write(s.join("ifacename"), "default")?;
    fs::write(s.join("state"), "LOGGED_IN")?;
    fs::write(c.join("address"), "192.0.2.2")?;
    fs::write(c.join("port"), "3260")?;
    assert_eq!(endpoint().current(sys)?.unwrap().sid, 7);
    for (field, value) in [
        (s.join("ifacename"), "another"),
        (s.join("state"), "FAILED"),
        (c.join("address"), "192.0.2.3"),
        (c.join("port"), "3261"),
    ] {
        let original = fs::read(&field)?;
        fs::write(&field, value)?;
        assert!(endpoint().current(sys).is_err());
        fs::write(field, original)?;
    }
    fs::write(s.join("targetname"), "iqn.2026-01.example:another")?;
    assert_eq!(endpoint().current(sys)?, None);
    Ok(())
}

#[test]
fn iscsi_lost_transport_only_allows_logout_of_exact_owner() -> Result<()> {
    let root = tempfile::tempdir()?;
    let sys = root.path();
    let s = sys.join("class/iscsi_session/session7");
    let c = sys.join("class/iscsi_connection/connection7:0");
    fs::create_dir_all(&s)?;
    fs::create_dir_all(&c)?;
    let ep = endpoint();
    fs::write(s.join("targetname"), &ep.iqn)?;
    fs::write(s.join("ifacename"), "default")?;
    fs::write(s.join("state"), "LOGGED_IN")?;
    fs::write(c.join("address"), "192.0.2.2")?;
    fs::write(c.join("port"), "3260")?;
    let owner = ep.current(sys)?.unwrap();
    fs::remove_file(c.join("address"))?;
    fs::remove_file(c.join("port"))?;
    fs::write(s.join("state"), "FAILED")?;
    assert!(ep.lookup(sys, Some(&owner)).is_err());
    fs::write(c.join("persistent_address"), "192.0.2.2")?;
    fs::write(c.join("persistent_port"), "3260")?;
    for state in ["FAILED", "FREE"] {
        fs::write(s.join("state"), state)?;
        assert!(ep.current(sys).is_err());
        assert_eq!(ep.lookup(sys, Some(&owner))?.as_ref(), Some(&owner));
    }
    for stale in [
        Identity {
            sid: 8,
            ..owner.clone()
        },
        Identity {
            boot: "previous".into(),
            ..owner.clone()
        },
        Identity {
            inode: owner.inode + 1,
            ..owner.clone()
        },
    ] {
        assert!(ep.lookup(sys, Some(&stale)).is_err());
    }
    for (field, value) in [
        (s.join("state"), "UNKNOWN"),
        (s.join("ifacename"), "other"),
        (c.join("persistent_address"), "192.0.2.3"),
        (c.join("persistent_port"), "3261"),
    ] {
        let original = fs::read(&field)?;
        fs::write(&field, value)?;
        assert!(ep.lookup(sys, Some(&owner)).is_err());
        fs::write(field, original)?;
    }
    fs::write(s.join("targetname"), "iqn.2026-01.example:other")?;
    assert_eq!(ep.lookup(sys, Some(&owner))?, None);
    Ok(())
}
