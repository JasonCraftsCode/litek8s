use super::*;
use crate::kube::ha::types::Entry;
use crate::kube::tls;
use openraft::entry::RaftEntry;
use openraft::storage::{RaftSnapshotBuilder, RaftStateMachine};
use openraft::{CommittedLeaderId, LogId};
use serde_json::json;
use std::sync::Arc;

fn fixture(root: &Path) -> Result<(Source, Target)> {
    let data_dir = root.join("source");
    fs::create_dir(&data_dir)?;
    let signer = TokenSigner::load_or_create(Some(&data_dir))?;
    let tls = ServerTls::load_or_create(Some(&data_dir), &signer)?;
    fs::write(data_dir.join("join-token"), Token::format(Some(tls.ca_pem()), "join"))?;
    fs::write(data_dir.join("settings"), "--no-node")?;
    let key_file = root.join("key");
    create(&key_file)?.write_all(&[7; 32])?;
    let source = Source {
        data_dir,
        raft: false,
        etcd_archive: None,
        encryption_provider_config: None,
    };
    Ok((
        source,
        Target {
            key_file,
            set: root.join("backup"),
        },
    ))
}

fn plan(source: &Source) -> Result<Plan> {
    let inventory = source.read()?.inventory;
    Ok(Plan {
        ca_sha256: inventory.ca_sha256,
        revision: inventory.revision,
        last_write: 4,
        configuration: source.data_dir.join("settings"),
        volumes: BTreeMap::new(),
        applications: BTreeMap::new(),
    })
}

fn write_secret(store: &Store) -> ObjectKey {
    let key = ObjectKey::new("", "secrets", "default", "test");
    store
        .create(
            key.clone(),
            json!({
                "metadata":{"name":"test", "namespace":"default", "uid":"secret-uid"},
                "data":{"marker":"recovery-marker"}
            }),
        )
        .unwrap();
    key
}

#[test]
fn stopped_encrypted_wal_resumes_upload_and_survives_loss_of_source() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut source, target) = fixture(root.path())?;
    let policy = root.path().join("policy.yaml");
    fs::write(
        &policy,
        r#"
apiVersion: apiserver.config.k8s.io/v1
kind: EncryptionConfiguration
resources:
- resources: [secrets]
  providers:
  - aesgcm:
      keys:
      - {name: k, secret: AAAAAAAAAAAAAAAAAAAAAA==}
"#,
    )?;
    let store = Store::open_encrypted(&source.data_dir, &policy)?;
    let secret = write_secret(&store);
    store
        .create(
            ObjectKey::new("", "persistentvolumes", "", "disk"),
            json!({
                "metadata":{"name":"disk", "uid":"disk-uid"},
                "spec":{"claimRef":{"name":"db", "namespace":"default", "uid":"claim-uid"},
                    "csi":{"driver":"example.csi", "volumeHandle":"handle"}}
            }),
        )
        .unwrap();
    store
        .create(
            ObjectKey::new("", "persistentvolumeclaims", "default", "db"),
            json!({
                "metadata":{"name":"db", "namespace":"default", "uid":"claim-uid"},
                "spec":{"volumeName":"disk"}
            }),
        )
        .unwrap();
    let removed = ObjectKey::new("", "configmaps", "default", "gone");
    store
        .create(removed.clone(), json!({"metadata":{"name":"gone"}}))
        .unwrap();
    store.delete(&removed, None).unwrap();
    let revision = store.current_rv();
    assert!(source.read().is_err(), "live WAL");
    drop(store);
    assert!(source.read().is_err(), "policy missing");
    source.encryption_provider_config = Some(policy.clone());
    assert!(export(&source, &target, plan(&source)?).is_err(), "unlisted PV");
    let data = source.data_dir.join("disk.backup");
    let database = source.data_dir.join("db.backup");
    fs::write(&data, "1\n2\n3\n4\n")?;
    let make_plan = || -> Result<Plan> {
        let mut plan = plan(&source)?;
        let input = |path: &Path, uid| Input {
            path: path.to_owned(),
            reader: "cat".into(),
            format: "lines".into(),
            point: "transaction 4".into(),
            volume_uid: uid,
        };
        plan.volumes
            .insert("disk".into(), input(&data, Some("disk-uid".into())));
        plan.applications.insert("database".into(), input(&database, None));
        Ok(plan)
    };
    assert!(export(&source, &target, make_plan()?).is_err(), "missing database");
    assert!(fs::read_dir(&target.set)?.count() > 0);
    assert!(verify(&target.open()?, None).is_err(), "manifest published early");
    fs::write(&database, "4")?;
    export(&source, &target, make_plan()?)?;
    assert!(
        export(&source, &target, make_plan()?).is_err(),
        "overwrote a complete set"
    );
    let ca = tls::stored_ca(&source.data_dir)?;
    fs::remove_dir_all(&source.data_dir)?;
    let max_age = Duration::from_secs(60);
    assert!(verify_for_upgrade(&target.set, &target.key_file, &ca, max_age).is_err());
    let output = root.path().join("recovered");
    assert!(restore(&target.open()?, &output, None).is_err());
    assert!(!output.exists());
    let manifest = restore(&target.open()?, &output, Some(&policy))?;
    assert!(restore(&target.open()?, &output, Some(&policy)).is_err());
    assert_eq!(manifest.inventory.volumes["disk"].handle.as_deref(), Some("handle"));
    let sequence = fs::read_to_string(output.join("volumes/disk"))?;
    assert_eq!(sequence.lines().last().unwrap().parse::<u64>()?, manifest.last_write);
    assert_eq!(fs::read_to_string(output.join("applications/database"))?, "4");
    let server = output.join("server");
    assert_eq!(tls::stored_ca(&server)?, ca);
    assert!(!server.join("objects.wal.lock").exists());
    let restored_source = Source {
        data_dir: server.clone(),
        raft: false,
        etcd_archive: None,
        encryption_provider_config: Some(policy.clone()),
    };
    assert_eq!(restored_source.read()?.inventory.revision, revision);
    let restored = Store::open_encrypted(&server, &policy)?;
    assert_eq!(restored.get(&secret).unwrap()["data"]["marker"], "recovery-marker");
    assert_eq!(restored.current_rv(), revision);
    assert!(restored.get(&removed).is_none());
    Ok(())
}

#[test]
fn unknown_key_corruption_and_torn_wal_fail_closed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (source, target) = fixture(root.path())?;
    assert!(lock_stopped_wal(&source.data_dir.join("objects.wal")).is_err());
    assert!(!source.data_dir.join("objects.wal.lock").exists());
    write_secret(&Store::open(Some(&source.data_dir))?);
    fs::remove_file(source.data_dir.join("objects.wal.lock"))?;
    export(&source, &target, plan(&source)?)?;
    fs::write(&target.key_file, [9; 32])?;
    assert!(verify(&target.open()?, None).is_err());
    fs::write(&target.key_file, [7; 32])?;
    let set = target.open()?;
    let chunk = fs::read_dir(&target.set)?
        .map(|e| e.unwrap().path())
        .find(|p| p.file_name().unwrap() != "manifest.v1")
        .unwrap();
    let mut contents = fs::read(&chunk)?;
    contents[13] ^= 1;
    fs::write(chunk, contents)?;
    assert!(verify(&set, None).is_err());
    let output = root.path().join("recovered");
    assert!(restore(&set, &output, None).is_err());
    assert!(!output.exists());
    OpenOptions::new()
        .append(true)
        .open(source.data_dir.join("objects.wal"))?
        .write_all(b"{")?;
    assert!(source.read().is_err());
    Ok(())
}

#[tokio::test]
async fn raft_snapshot_reseeds_without_member_or_log_and_etcd_uses_verified_archive() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut source, target) = fixture(root.path())?;
    source.raft = true;
    let dir = source.data_dir.join("raft/snapshots");
    let store = Arc::new(Store::open(None)?);
    let secret = write_secret(&store);
    let mut state = sm::StateMachine::open(&dir, store)?;
    state
        .apply([Entry::new_blank(LogId::new(CommittedLeaderId::new(3, 7), 43))])
        .await?;
    state.get_snapshot_builder().await.build_snapshot().await?;
    let manifest = export(&source, &target, plan(&source)?)?;
    assert_eq!(manifest.inventory.raft_index, Some(43));
    let ca = tls::stored_ca(&source.data_dir)?;
    let max_age = Duration::from_secs(60);
    verify_for_upgrade(&target.set, &target.key_file, &ca, max_age)?;
    assert!(verify_for_upgrade(&target.set, &target.key_file, "other cluster", max_age).is_err());
    assert!(verify_for_upgrade(&target.set, &target.key_file, &ca, Duration::ZERO).is_err());
    let output = root.path().join("recovered");
    restore(&target.open()?, &output, None)?;
    assert!(
        Store::open(Some(&output.join("server"))).is_err(),
        "Raft seed opened as WAL"
    );
    let restored_dir = output.join("server/raft");
    assert!(!restored_dir.join("id").exists() && !restored_dir.join("log").exists());
    let restored = Arc::new(Store::open(None)?);
    let mut fresh = sm::StateMachine::open(&restored_dir.join("snapshots"), restored.clone())?;
    assert_eq!(fresh.applied_state().await?, (None, Default::default()));
    assert!(restored.get(&secret).is_some());
    assert!(sm::recovery_snapshot(&restored_dir.join("snapshots"), None).is_err());

    let archive = source.read()?.archive;
    let work = tempfile::tempdir()?;
    let (mut etcd, target) = fixture(work.path())?;
    let path = work.path().join("etcd-archive");
    fs::write(&path, serde_json::to_vec(&archive)?)?;
    etcd.etcd_archive = Some(path.clone());
    export(&etcd, &target, plan(&etcd)?)?;
    let output = work.path().join("etcd-restore");
    restore(&target.open()?, &output, None)?;
    assert_eq!(Archive::read(&output.join("etcd.json"))?.objects, archive.objects);
    assert!(!output.join("server/objects.wal").exists());
    fs::write(path, "{}")?;
    assert!(etcd.read().is_err());
    Ok(())
}
