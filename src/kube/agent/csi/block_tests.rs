use super::*;
use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::service::service_fn;
use hyper::{HeaderMap, Request, Response, server::conn::http2};
use hyper_util::rt::{TokioExecutor, TokioIo};
use prost::Message;
use serde_json::json;
use std::convert::Infallible;
use std::sync::atomic::AtomicU32;
use tokio::net::UnixListener;
use tokio::sync::mpsc;

struct TestDriver {
    dir: tempfile::TempDir,
    stage_status: Arc<AtomicU32>,
    next_unstage_status: Arc<AtomicU32>,
    single_publication: Arc<Mutex<Option<(String, String)>>>,
    calls: mpsc::UnboundedReceiver<(String, Bytes)>,
    task: tokio::task::JoinHandle<()>,
}

impl TestDriver {
    fn start() -> Result<Self> {
        Self::start_with_mount_group(false)
    }

    fn start_with_mount_group(mount_group: bool) -> Result<Self> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let plugins = dir.path().join("kubelet/plugins");
        std::fs::create_dir_all(&plugins)?;
        let socket = plugins.join("driver.sock");
        let listener = UnixListener::bind(&socket)?;
        let (tx, calls) = mpsc::unbounded_channel();
        let single_publication: Arc<Mutex<Option<(String, String)>>> = Arc::default();
        let existing = Arc::clone(&single_publication);
        let stage_status = Arc::new(AtomicU32::new(0));
        let stage = Arc::clone(&stage_status);
        let next_unstage_status = Arc::new(AtomicU32::new(0));
        let unstage = Arc::clone(&next_unstage_status);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let tx = tx.clone();
                let existing = Arc::clone(&existing);
                let stage = Arc::clone(&stage);
                let unstage = Arc::clone(&unstage);
                tokio::spawn(async move {
                    let service = service_fn(|request: Request<Incoming>| {
                        let tx = tx.clone();
                        let existing = Arc::clone(&existing);
                        let stage = Arc::clone(&stage);
                        let unstage = Arc::clone(&unstage);
                        async move {
                            let method = request.uri().path().rsplit('/').next().unwrap().to_owned();
                            let payload = request.into_body().collect().await.unwrap().to_bytes();
                            let payload = payload.slice(5..);
                            let mut status = 0;
                            if method == "NodeStageVolume" {
                                status = stage.load(Ordering::Relaxed);
                            }
                            if method == "NodeUnstageVolume" {
                                status = unstage.swap(0, Ordering::Relaxed);
                            }
                            if method == "NodePublishVolume" {
                                let request = wire::Publish::decode(payload.clone()).unwrap();
                                if existing.lock().unwrap().as_ref().is_some_and(|(id, target)| {
                                    request.id == *id && request.target != *target
                                }) {
                                    status = 9;
                                } else if matches!(request.capability.unwrap().access_type, Some(wire::AccessType::Block(_)))
                                    && !Path::new(&request.target).exists()
                                {
                                    // A successful RPC with a regular file must not grant a device.
                                    std::fs::write(request.target, "")?;
                                }
                            }
                            let response = match method.as_str() {
                                "GetPluginInfo" => wire::DriverInfo { name: "test.csi".into() }.encode_to_vec(),
                                "NodeGetInfo" => wire::NodeInfo { id: "node".into(), ..Default::default() }.encode_to_vec(),
                                "NodeGetVolumeStats" => {
                                    tx.send((method, payload)).unwrap();
                                    wire::StatsResponse { usage: vec![
                                        wire::VolumeUsage { total: 400, available: 250, used: 140, unit: 1 },
                                        wire::VolumeUsage { total: 20, available: 17, used: 3, unit: 2 },
                                    ] }.encode_to_vec()
                                }
                                "NodeGetCapabilities" => {
                                    let mut capabilities = vec![1, 2]; // STAGE_UNSTAGE_VOLUME, GET_VOLUME_STATS
                                    if mount_group {
                                        capabilities.push(6); // VOLUME_MOUNT_GROUP
                                    }
                                    wire::Capabilities {
                                        capabilities: capabilities.into_iter().map(|kind| wire::ServiceCapability {
                                            rpc: Some(wire::Capability { kind }),
                                        }).collect(),
                                    }.encode_to_vec()
                                }
                                _ => {
                                    tx.send((method, payload)).unwrap();
                                    Vec::new()
                                }
                            };
                            let mut record = vec![0];
                            record.extend((response.len() as u32).to_be_bytes());
                            record.extend(response);
                            let mut trailers = HeaderMap::new();
                            trailers.insert("grpc-status", status.into());
                            let body = StreamBody::new(futures_util::stream::iter([
                                Ok::<_, Infallible>(Frame::data(Bytes::from(record))),
                                Ok(Frame::trailers(trailers)),
                            ]));
                            Ok::<_, std::io::Error>(
                                Response::builder()
                                    .header("content-type", "application/grpc")
                                    .body(body)
                                    .unwrap(),
                            )
                        }
                    });
                    let _ = http2::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        Ok(Self { dir, stage_status, next_unstage_status, single_publication, calls, task })
    }

    fn open(&self) -> NodeVolumes {
        self.open_with_stage(true)
    }

    fn open_with_stage(&self, stage: bool) -> NodeVolumes {
        let mut volumes = NodeVolumes::new(self.dir.path());
        volumes.kubelet = self.dir.path().join("kubelet");
        volumes.welcomed(true);
        volumes.drivers.get_mut().insert(
            "test.csi".into(),
            Arc::new(Driver {
                client: GrpcClient::unix(self.dir.path().join("kubelet/plugins/driver.sock")),
                report: DriverReport {
                    name: "test.csi".into(),
                    node_id: "node".into(),
                    max_volumes: 0,
                    topology: BTreeMap::new(),
                },
                stage,
                stats: false,
                expand: false,
                single_node_modes: false,
                volume_mount_group: false,
            }),
        );
        volumes
    }
}

impl Drop for TestDriver {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[tokio::test]
async fn csi_tokens_reach_only_the_selected_publish_field() -> Result<()> {
    let key = "csi.storage.k8s.io/serviceAccount.tokens";
    for secrets in [false, true] {
        let mut driver = TestDriver::start()?;
        let node = driver.open();
        let pod = json!({"metadata":{"uid":"first"}});
        let pv = json!({"metadata":{"name":"disk","uid":"id"},"spec":{"csi":{
            "driver":"test.csi","volumeHandle":"vol","volumeAttributes":{(key):"spoof","profile":"test"}
        }}});
        let inputs = json!({"serviceAccountTokens":"minted", "tokensInSecrets":secrets,
            "publishSecrets":{"existing":"value"}});
        let result = node.publish(&pod, &pv, &inputs, false).await;
        #[cfg(target_os = "linux")]
        assert!(format!("{:#}", result.unwrap_err()).contains("CSI publish mount is missing"));
        #[cfg(not(target_os = "linux"))]
        result?;
        let stage = wire::Stage::decode(driver.calls.try_recv()?.1)?;
        assert!(!stage.context.contains_key(key) && !stage.secrets.contains_key(key));
        let publish = wire::Publish::decode(driver.calls.try_recv()?.1)?;
        assert_eq!(publish.context["profile"], "test");
        assert_eq!(publish.secrets["existing"], "value");
        assert_eq!(publish.secrets.get(key).map(String::as_str), secrets.then_some("minted"));
        assert_eq!(publish.context.get(key).map(String::as_str), (!secrets).then_some("minted"));
        assert!(!std::fs::read_to_string(&node.journal)?.contains("minted"));

        let before = std::fs::read(&node.journal)?;
        let target = Path::new(&publish.target);
        let refreshed = json!({"serviceAccountTokens":"renewed", "tokensInSecrets":true});
        let renewal = node.publish_persistent(&pod, &pv, &refreshed, false, Some(target)).await;
        // The socket recorder deliberately does not mount anything. Linux
        // must reject a vanished mount before sending fresh credentials.
        #[cfg(target_os = "linux")]
        assert!(format!("{:#}", renewal.unwrap_err()).contains("CSI publish mount is missing"));
        #[cfg(not(target_os = "linux"))]
        {
            assert_eq!(renewal?, target);
            let (method, body) = driver.calls.try_recv()?;
            assert_eq!(method, "NodePublishVolume");
            let request = wire::Publish::decode(body)?;
            assert_eq!(request.secrets[key], "renewed");
            assert!(!request.context.contains_key(key));
        }
        assert_eq!(std::fs::read(&node.journal)?, before);
        let mut changed = pv.clone();
        changed["metadata"]["uid"] = json!("replacement");
        assert!(node.publish_persistent(&pod, &changed, &refreshed, false, Some(target)).await.is_err());
        let mut journal = node.load()?;
        journal[0].unpublished = true;
        node.save(&journal)?;
        assert!(node.publish_persistent(&pod, &pv, &refreshed, false, Some(target)).await.is_err());
        assert!(node.load()?[0].unpublished);
        assert!(driver.calls.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn csi_mount_group_requires_node_support_and_a_pod_group() -> Result<()> {
    for (supported, group, expected) in [
        (false, Some(1234), &[][..]),
        (true, None, &[][..]),
        (true, Some(0), &b"\x1a\x010"[..]),
        (true, Some(1234), &b"\x1a\x041234"[..]),
    ] {
        let mut driver = TestDriver::start_with_mount_group(supported)?;
        let mut node = driver.open();
        let plugin = node.connect_driver(&wire::PluginInfo {
            kind: "CSIPlugin".into(), name: "test.csi".into(),
            endpoint: path_str(&node.kubelet.join("plugins/driver.sock"))?.into(),
            versions: vec!["1.0".into()],
        }).await?;
        let pod = json!({"metadata":{"uid":"first"}, "spec":{"securityContext":{"fsGroup":group,"fsGroupChangePolicy":"OnRootMismatch"}}});
        let policy = json!({"applyFSGroup":true});
        let ownership = plugin.filesystem_group(&pod, &policy, false)?;
        assert_eq!(ownership.map(|g| g.gid), group.filter(|_| !supported));
        assert!(ownership.is_none_or(|g| g.only_on_mismatch));
        assert!(plugin.filesystem_group(&pod, &policy, true)?.is_none());
        assert!(plugin.filesystem_group(&pod, &json!({}), false)?.is_none());
        assert!(plugin.filesystem_group(&pod, &json!({"applyFSGroup":false}), false)?.is_none());
        node.drivers.get_mut().insert("test.csi".into(), Arc::new(plugin));
        let pv = json!({"metadata":{"name":"disk","uid":"pv-uid"},
            "spec":{"csi":{"driver":"test.csi","volumeHandle":"disk"}}});
        let result = node.publish(&pod, &pv, &policy, false).await;
        // Our RPC recorder creates no mount. Linux must still reject the target.
        #[cfg(target_os = "linux")]
        assert!(format!("{:#}", result.unwrap_err()).contains("CSI publish mount is missing"));
        #[cfg(not(target_os = "linux"))]
        result?;
        let (method, stage) = driver.calls.try_recv()?;
        assert_eq!(method, "NodeStageVolume");
        let (method, publish) = driver.calls.try_recv()?;
        assert_eq!(method, "NodePublishVolume");
        for capability in [wire::Stage::decode(stage)?.capability, wire::Publish::decode(publish)?.capability] {
            let Some(wire::AccessType::Mount(mount)) = capability.unwrap().access_type else {
                panic!("expected a filesystem mount");
            };
            // MountVolume.volume_mount_group is protobuf string field 3.
            assert_eq!(mount.encode_to_vec(), expected);
        }
    }
    Ok(())
}

#[tokio::test]
async fn csi_stage_rejection_does_not_unstage_a_never_staged_volume() -> Result<()> {
    let mut driver = TestDriver::start()?;
    let pod = json!({"metadata": {"uid": "first"}});
    for mode in ["Filesystem", "Block"] {
        let pv = json!({
            "metadata": {"name": "disk", "uid": "pv-uid"},
            "spec": {"volumeMode": mode, "csi": {"driver": "test.csi", "volumeHandle": "a/b"}}
        });
        driver.stage_status.store(3, Ordering::Relaxed); // InvalidArgument
        for _ in 0..2 {
            let err = driver.open().publish(&pod, &pv, &json!({}), false).await.unwrap_err();
            assert_eq!(err.downcast_ref::<GrpcStatus>().unwrap().code, 3);
            assert_eq!(driver.calls.try_recv()?.0, "NodeStageVolume");
        }
        driver.open().cleanup_pod("first").await?;
        assert!(driver.calls.is_empty(), "unexpected cleanup RPC after a rejected stage");
        NodeVolumes::verify_disabled(driver.dir.path())?;
    }
    Ok(())
}

#[tokio::test]
async fn csi_stage_timeouts_allow_retry_and_cleanup_after_success() -> Result<()> {
    let mut driver = TestDriver::start()?;
    let pv = json!({
        "metadata": {"name": "disk", "uid": "pv-uid"},
        "spec": {"volumeMode": "Block", "csi": {"driver": "test.csi", "volumeHandle": "a/b"}}
    });
    let pod = json!({"metadata": {"uid": "first"}});
    let volumes = driver.open();
    driver.stage_status.store(4, Ordering::Relaxed); // DeadlineExceeded
    for _ in 0..3 {
        let err = volumes.publish(&pod, &pv, &json!({}), false).await.unwrap_err();
        assert_eq!(err.downcast_ref::<GrpcStatus>().unwrap().code, 4);
        assert_eq!(driver.calls.try_recv()?.0, "NodeStageVolume");
        assert!(volumes.has_mounts("first"));
    }
    driver.stage_status.store(0, Ordering::Relaxed);
    // The RPCs succeed but the fake driver's regular file is never a device.
    let err = volumes.publish(&pod, &pv, &json!({}), false).await.unwrap_err();
    assert!(err.to_string().contains("not a block device"), "{err:#}");
    assert_eq!(driver.calls.try_recv()?.0, "NodeStageVolume");
    assert_eq!(driver.calls.try_recv()?.0, "NodePublishVolume");
    driver.open().cleanup_pod("first").await?;
    assert_eq!(driver.calls.try_recv()?.0, "NodeUnpublishVolume");
    assert_eq!(driver.calls.try_recv()?.0, "NodeUnstageVolume");
    assert!(driver.calls.is_empty());
    Ok(())
}

#[tokio::test]
async fn csi_failed_unstage_does_not_strand_an_independent_volume() -> Result<()> {
    for code in [3, 4] { // InvalidArgument and DeadlineExceeded
        let mut driver = TestDriver::start()?;
        let node = driver.open();
        let pod = json!({"metadata":{"uid":"consumer"}});
        for id in ["first", "second"] {
            let pv = json!({"metadata":{"name":id,"uid":id},
                "spec":{"csi":{"driver":"test.csi","volumeHandle":id}}});
            let result = node.publish(&pod, &pv, &json!({}), false).await;
            // The recorder leaves a directory in place of a real mount.
            #[cfg(target_os = "linux")]
            assert!(format!("{:#}", result.unwrap_err()).contains("CSI publish mount is missing"));
            #[cfg(not(target_os = "linux"))]
            result?;
            assert_eq!(driver.calls.try_recv()?.0, "NodeStageVolume");
            assert_eq!(driver.calls.try_recv()?.0, "NodePublishVolume");
        }

        driver.next_unstage_status.store(code, Ordering::Relaxed);
        let error = node.cleanup_pod("consumer").await.unwrap_err();
        assert_eq!(error.downcast_ref::<GrpcStatus>().unwrap().code, code);
        let restarted = driver.open();
        let pending = restarted.load()?;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, "first");
        assert!(pending[0].unpublished);
        for id in ["first", "second"] {
            for method in ["NodeUnpublishVolume", "NodeUnstageVolume"] {
                let (actual, data) = driver.calls.try_recv()?;
                assert_eq!(actual, method);
                assert_eq!(wire::Unmount::decode(data)?.id, id);
            }
        }
        restarted.cleanup_pod("consumer").await?;
        let (method, data) = driver.calls.try_recv()?;
        assert_eq!(method, "NodeUnstageVolume");
        assert_eq!(wire::Unmount::decode(data)?.id, "first");
        assert!(driver.calls.is_empty());
        NodeVolumes::verify_disabled(driver.dir.path())?;
    }
    Ok(())
}

#[tokio::test]
async fn csi_restage_after_failed_unstage_transfers_cleanup_to_the_last_consumer() -> Result<()> {
    let pv = json!({"metadata":{"name":"disk","uid":"pv-uid"},
        "spec":{"csi":{"driver":"test.csi","volumeHandle":"disk"}}});
    // Exercise the node side of both upstream two-consumer cases. The API
    // decides when the second consumer can actually be scheduled.
    for code in [3, 4] {
        let mut driver = TestDriver::start()?;
        let mut staging = None;
        let (tx, mut rx) = mpsc::channel(4);
        let link = super::super::Link::new(tx);
        let reply = |frame, action: Value, response| {
            use super::super::protocol::{Frame, Message};
            let Frame::Control(Message::Get { id, resource, namespace, name, pod }) = frame else {
                panic!("expected a CSI stage report");
            };
            assert_eq!(resource, stage::RESOURCE);
            assert!(namespace.is_empty() && pod.is_none());
            assert_eq!(serde_json::from_str::<Value>(&name).unwrap(), json!({
                "pod_uid":"first", "pv_uid":"pv-uid", "driver":"test.csi", "handle":"disk", "action":action,
            }));
            link.pending.lock().unwrap().remove(&id).unwrap().send(response).unwrap();
        };
        for uid in ["first", "second"] {
            let node = driver.open();
            let pod = json!({"metadata":{"uid":uid}});
            let result = node.publish(&pod, &pv, &json!({}), false).await;
            // The recorder completes the RPC without creating a real mount.
            #[cfg(target_os = "linux")]
            assert!(format!("{:#}", result.unwrap_err()).contains("CSI publish mount is missing"));
            #[cfg(not(target_os = "linux"))]
            result?;
            let (method, payload) = driver.calls.try_recv()?;
            assert_eq!(method, "NodeStageVolume");
            let stage = wire::Stage::decode(payload)?;
            assert_eq!(stage.id, "disk");
            let (method, payload) = driver.calls.try_recv()?;
            assert_eq!(method, "NodePublishVolume");
            let publish = wire::Publish::decode(payload)?;
            assert_eq!(publish.staging, stage.staging);
            assert_eq!(staging.get_or_insert(stage.staging), &publish.staging);
            if uid == "first" {
                driver.next_unstage_status.store(code, Ordering::Relaxed);
                let (result, ()) = tokio::join!(node.cleanup_with_link(uid, Some(&link), true), async {
                    reply(rx.recv().await.unwrap(), json!("probe"), Some(json!("disk")));
                    let hold = rx.recv().await.unwrap();
                    let recorded = node.load().unwrap();
                    assert!(recorded[0].unpublished);
                    assert_eq!(recorded[0].deferred_pv.as_deref(), Some("disk"));
                    reply(hold, json!({"hold":"disk"}), Some(json!(true)));
                });
                let err = result.unwrap_err();
                assert_eq!(err.downcast_ref::<GrpcStatus>().unwrap().code, code);
                assert!(node.has_mounts(uid));
            } else {
                // Retrying the old journal entry must leave the new stage alone.
                assert!(node.cleanup_pod("first").await.is_err());
                assert!(node.has_mounts("first"));
                let (result, ()) = tokio::join!(node.cleanup_with_link("first", Some(&link), false), async {
                    reply(rx.recv().await.unwrap(), json!({"release":"disk"}), Some(json!(true)));
                });
                result?;
                assert!(!node.has_mounts("first"));
                assert!(node.has_mounts(uid));
                assert!(driver.calls.is_empty());
                node.cleanup_pod(uid).await?;
            }
            let (method, payload) = driver.calls.try_recv()?;
            assert_eq!(method, "NodeUnpublishVolume");
            assert_eq!(wire::Unmount::decode(payload)?.path, publish.target);
            let (method, payload) = driver.calls.try_recv()?;
            assert_eq!(method, "NodeUnstageVolume");
            assert_eq!(wire::Unmount::decode(payload)?.path, publish.staging);
            assert!(driver.calls.is_empty());
        }
        NodeVolumes::verify_disabled(driver.dir.path())?;
    }
    Ok(())
}

#[tokio::test]
async fn csi_stage_rejection_keeps_earlier_uncertain_and_shared_stages() -> Result<()> {
    let mut driver = TestDriver::start()?;
    let pv = json!({
        "metadata": {"name": "disk", "uid": "pv-uid"},
        "spec": {"csi": {"driver": "test.csi", "volumeHandle": "a/b"}}
    });
    for (uid, code) in [("first", 4), ("first", 3), ("second", 3)] {
        driver.stage_status.store(code, Ordering::Relaxed);
        let pod = json!({"metadata": {"uid": uid}});
        let err = driver.open().publish(&pod, &pv, &json!({}), false).await.unwrap_err();
        assert_eq!(err.downcast_ref::<GrpcStatus>().unwrap().code, code);
        assert_eq!(driver.calls.try_recv()?.0, "NodeStageVolume");
    }
    let volumes = driver.open();
    assert!(volumes.has_mounts("first"));
    assert!(!volumes.has_mounts("second"));
    let staging = volumes.staging_path("test.csi", "a/b", false);
    assert!(staging.is_dir());
    volumes.cleanup_pod("first").await?;
    assert_eq!(driver.calls.try_recv()?.0, "NodeUnpublishVolume");
    assert_eq!(driver.calls.try_recv()?.0, "NodeUnstageVolume");
    assert!(driver.calls.is_empty());
    assert!(!staging.exists());
    Ok(())
}

#[tokio::test]
async fn csi_block_cleanup_replays_the_journal_and_preserves_shared_stage() -> Result<()> {
    let mut driver = TestDriver::start()?;
    let volumes = driver.open();
    let pv = json!({
        "metadata": {"name": "disk", "uid": "pv-uid"},
        "spec": {"volumeMode": "Block", "csi": {"driver": "test.csi", "volumeHandle": "a/b"}}
    });
    let mut targets = Vec::new();
    let mut staged = None;
    for (uid, read_only) in [("first", false), ("second", true)] {
        let pod = json!({"metadata": {"uid": uid}});
        let err = volumes
            .publish(&pod, &pv, &json!({}), read_only)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("not a block device"), "{err:#}");
        let (method, payload) = driver.calls.try_recv()?;
        assert_eq!(method, "NodeStageVolume");
        let stage = wire::Stage::decode(payload)?;
        assert!(matches!(
            stage.capability.unwrap().access_type,
            Some(wire::AccessType::Block(_))
        ));
        let (method, payload) = driver.calls.try_recv()?;
        assert_eq!(method, "NodePublishVolume");
        let publish = wire::Publish::decode(payload)?;
        assert!(matches!(
            publish.capability.unwrap().access_type,
            Some(wire::AccessType::Block(_))
        ));
        assert_eq!(publish.read_only, read_only);
        assert_eq!(publish.staging, stage.staging);
        assert_eq!(staged.get_or_insert(stage.staging), &publish.staging);
        assert!(Path::new(&publish.target).is_file());
        targets.push(publish.target);
    }
    assert_ne!(targets[0], targets[1]);
    drop(volumes);

    let volumes = driver.open();
    let publication = volumes.load()?.into_iter().find(|mount| mount.pod == "first").unwrap();
    // A prior filesystem publication for this driver and handle returned
    // FailedPrecondition while the block intents still held the volume.
    volumes.block_expansion(&publication);
    assert!(volumes.has_mounts("first"));
    volumes.cleanup_pod("first").await?;
    assert_eq!(driver.calls.try_recv()?.0, "NodeUnpublishVolume");
    assert!(driver.calls.try_recv().is_err());
    assert!(!Path::new(&targets[0]).exists());
    assert!(Path::new(&targets[1]).exists());
    assert!(Path::new(staged.as_deref().unwrap()).is_dir());
    assert!(volumes.expansion_suppressed(&publication));

    volumes.cleanup_pod("second").await?;
    assert!(!volumes.expansion_suppressed(&publication));
    assert_eq!(driver.calls.try_recv()?.0, "NodeUnpublishVolume");
    assert_eq!(driver.calls.try_recv()?.0, "NodeUnstageVolume");
    assert!(!Path::new(&targets[1]).exists());
    assert!(!Path::new(staged.as_deref().unwrap()).exists());
    NodeVolumes::verify_disabled(driver.dir.path())?;
    Ok(())
}

#[tokio::test]
async fn csi_same_name_pv_replacement_keeps_both_publications_through_restart() -> Result<()> {
    for (mode, new_handle, legacy, old_staged) in [
        ("Filesystem", "new/handle", false, true),
        ("Block", "new/handle", false, true),
        ("Filesystem", "old/handle", false, true),
        ("Block", "old/handle", false, true),
        ("Filesystem", "new/handle", true, true),
        ("Block", "new/handle", true, true),
        ("Filesystem", "old/handle", true, false),
        ("Block", "old/handle", true, false),
    ] {
        let mut driver = TestDriver::start()?;
        let pod = json!({"metadata": {"uid": "pod"}});
        let pv = |uid: &str, handle: &str| json!({
            "metadata": {"name": "disk", "uid": uid},
            "spec": {"volumeMode": mode, "csi": {"driver": "test.csi", "volumeHandle": handle}}
        });
        let old_pv = pv("pv-before", "old/handle");
        let new_pv = pv("pv-after", new_handle);
        let next_publication = |driver: &mut TestDriver, staged: bool| -> Result<wire::Publish> {
            let stage = if staged {
                let (method, payload) = driver.calls.try_recv()?;
                assert_eq!(method, "NodeStageVolume");
                Some(wire::Stage::decode(payload)?)
            } else {
                None
            };
            let (method, payload) = driver.calls.try_recv()?;
            assert_eq!(method, "NodePublishVolume");
            let publish = wire::Publish::decode(payload)?;
            if let Some(stage) = stage {
                assert_eq!(publish.id, stage.id);
                assert_eq!(publish.staging, stage.staging);
            } else {
                assert!(publish.staging.is_empty());
            }
            assert!(driver.calls.try_recv().is_err());
            Ok(publish)
        };
        let check_publish = |result: Result<PathBuf>, publication: &wire::Publish| {
            if mode == "Block" {
                assert!(result.unwrap_err().to_string().contains("not a block device"));
            } else if cfg!(target_os = "linux") {
                // The mock driver reports success without mounting a filesystem.
                assert!(result.unwrap_err().to_string().contains("mount is not visible"));
            } else {
                assert_eq!(result.unwrap(), Path::new(&publication.target));
            }
        };
        let node = driver.open_with_stage(old_staged);
        let result = node.publish(&pod, &old_pv, &json!({}), false).await;
        let old = next_publication(&mut driver, old_staged)?;
        check_publish(result, &old);
        if legacy {
            let mut journal = node.load()?;
            journal[0].pv_uid = None;
            node.save(&journal)?;
            assert!(!std::fs::read_to_string(&node.journal)?.contains("pv_uid"));
        }

        // Model a sibling still using the old publication while the PVC
        // points to a new PV object with the same name.
        let held = if mode == "Block" {
            PathBuf::from(&old.target)
        } else {
            Path::new(&old.target).join("held")
        };
        std::fs::write(&held, b"old publication")?;
        drop(node);
        let node = driver.open();
        let result = node.publish(&pod, &new_pv, &json!({}), false).await;
        let new = next_publication(&mut driver, true)?;
        check_publish(result, &new);
        assert_eq!(old.id, "old/handle");
        assert_eq!(new.id, new_handle);
        assert_ne!(old.target, new.target);
        assert_eq!(old.staging == new.staging, old.id == new.id && old_staged);
        assert_eq!(std::fs::read(&held)?, b"old publication");
        drop(node);

        let restarted = driver.open();
        let result = restarted.publish(&pod, &new_pv, &json!({}), false).await;
        let retried = next_publication(&mut driver, true)?;
        check_publish(result, &retried);
        assert_eq!(retried.target, new.target);
        let journal = restarted.load()?;
        assert_eq!(journal.len(), 2);
        assert_eq!(journal[0].pv_uid.as_deref(), (!legacy).then_some("pv-before"));
        assert_eq!(journal[1].pv_uid.as_deref(), Some("pv-after"));
        assert_eq!(std::fs::read(&held)?, b"old publication");
        if mode != "Block" {
            std::fs::remove_file(held)?;
        }

        restarted.cleanup_pod("pod").await?;
        let mut teardown = vec![("NodeUnpublishVolume", &old, &old.target)];
        if old_staged && old.staging != new.staging {
            teardown.push(("NodeUnstageVolume", &old, &old.staging));
        }
        teardown.extend([
            ("NodeUnpublishVolume", &new, &new.target),
            ("NodeUnstageVolume", &new, &new.staging),
        ]);
        for (expected_method, publication, expected_path) in teardown {
            let (method, payload) = driver.calls.try_recv()?;
            assert_eq!(method, expected_method);
            let unmount = wire::Unmount::decode(payload)?;
            assert_eq!(unmount.id, publication.id);
            assert_eq!(&unmount.path, expected_path);
            assert!(!Path::new(expected_path).exists());
        }
        assert!(driver.calls.try_recv().is_err());
        NodeVolumes::verify_disabled(driver.dir.path())?;
    }
    Ok(())
}

#[tokio::test]
async fn csi_upgrade_reuses_the_legacy_target_for_a_single_writer() -> Result<()> {
    let pod = json!({"metadata": {"uid": "pod"}});
    let pv = json!({
        "metadata": {"name": "disk", "uid": "pv-uid"},
        "spec": {"csi": {"driver": "test.csi", "volumeHandle": "a/b"}}
    });
    for (block, alternate) in [(false, false), (false, true), (true, true)] {
        // Set the publication in a pre-UID journal before the new node agent opens it.
        let mut driver = TestDriver::start()?;
        let node = driver.open();
        let [standard, _, legacy_alternate] =
            node.persistent_targets("pod", "disk", None, "test.csi", "a/b", block);
        let target = if alternate { legacy_alternate } else { standard };
        let staging = node.staging_path("test.csi", "a/b", block);
        std::fs::create_dir_all(&staging)?;
        let held = if block { target.clone() } else { target.join("held") };
        std::fs::create_dir_all(held.parent().unwrap())?;
        std::fs::write(&held, b"legacy publication")?;
        let legacy = Mount {
            pod: "pod".into(),
            driver: "test.csi".into(),
            id: "a/b".into(),
            staging: path_str(&staging)?.into(),
            target: path_str(&target)?.into(),
            unpublished: false,
            block_pv: block.then(|| "disk".into()),
            pv_uid: None,
            deferred_pv: None,
            mount_label: None,
            mount_capable: false,
            warning_label: None,
            inline: false,
        };
        node.save(std::slice::from_ref(&legacy))?;
        assert!(!std::fs::read_to_string(&node.journal)?.contains("pv_uid"));
        *driver.single_publication.lock().unwrap() = Some((legacy.id.clone(), legacy.target.clone()));
        drop(node);
        let pv = if block {
            let mut pv = pv.clone();
            pv["spec"]["volumeMode"] = json!("Block");
            pv
        } else {
            pv.clone()
        };

        for _ in 0..2 {
            // Reopen the journal as on agent restart and retry the publish.
            let node = driver.open();
            let result = node.publish(&pod, &pv, &json!({}), false).await;
            assert_eq!(driver.calls.try_recv()?.0, "NodeStageVolume");
            let (method, payload) = driver.calls.try_recv()?;
            assert_eq!(method, "NodePublishVolume");
            let publish = wire::Publish::decode(payload)?;
            assert_eq!(publish.target, legacy.target);
            if block {
                assert!(result.unwrap_err().to_string().contains("not a block device"));
            } else if cfg!(target_os = "linux") {
                assert!(result.unwrap_err().to_string().contains("mount is not visible"));
            } else {
                assert_eq!(result?, target);
            }
            assert!(driver.calls.try_recv().is_err());
            assert_eq!(std::fs::read(&held)?, b"legacy publication");
            let journal = node.load()?;
            assert_eq!(journal.len(), 1);
            assert_eq!(journal[0].pv_uid.as_deref(), Some("pv-uid"));
            if !block {
                let mount = node.expansion_mount("pod", &pv, &target)?;
                assert_eq!(mount.staging, legacy.staging);
                let mut replacement = pv.clone();
                replacement["metadata"]["uid"] = json!("different-pv");
                assert!(node.expansion_mount("pod", &replacement, &target).is_err());
            }
        }

        if !block {
            std::fs::remove_file(held)?;
        }
        driver.open().cleanup_pod("pod").await?;
        let (method, payload) = driver.calls.try_recv()?;
        assert_eq!(method, "NodeUnpublishVolume");
        assert_eq!(wire::Unmount::decode(payload)?.path, legacy.target);
        assert_eq!(driver.calls.try_recv()?.0, "NodeUnstageVolume");
        assert!(driver.calls.try_recv().is_err());
        assert!(!target.exists());
        NodeVolumes::verify_disabled(driver.dir.path())?;
    }
    Ok(())
}

#[tokio::test]
async fn csi_block_cleanup_replays_a_legacy_alternate_target() -> Result<()> {
    let mut driver = TestDriver::start()?;
    let node = driver.open();
    let suffix = hex::encode(Sha256::digest(b"disk\0test.csi\0old/handle"));
    let target = node.kubelet.join("plugins/kubernetes.io/csi/volumeDevices/publish")
        .join(format!("pv~{suffix}")).join("pod");
    std::fs::create_dir_all(target.parent().unwrap())?;
    std::fs::write(&target, b"legacy publication")?;
    node.save(&[Mount {
        pod: "pod".into(),
        driver: "test.csi".into(),
        id: "old/handle".into(),
        staging: String::new(),
        target: path_str(&target)?.into(),
        unpublished: false,
        block_pv: Some("disk".into()),
        pv_uid: None,
        deferred_pv: None,
        mount_label: None,
        mount_capable: false,
        warning_label: None,
        inline: false,
    }])?;
    drop(node);

    driver.open().cleanup_pod("pod").await?;
    let (method, payload) = driver.calls.try_recv()?;
    assert_eq!(method, "NodeUnpublishVolume");
    let unmount = wire::Unmount::decode(payload)?;
    assert_eq!(unmount.id, "old/handle");
    assert_eq!(Path::new(&unmount.path), target);
    assert!(!target.exists());
    assert!(driver.calls.try_recv().is_err());
    NodeVolumes::verify_disabled(driver.dir.path())?;
    Ok(())
}

#[test]
fn csi_block_capability_uses_the_block_oneof_tag() {
    let capability = wire::VolumeCapability {
        access_type: Some(wire::AccessType::Block(wire::Empty {})),
        access: Some(wire::Capability { kind: 1 }),
    };
    assert_eq!(capability.encode_to_vec(), [0x0a, 0, 0x1a, 2, 8, 1]);
}

#[tokio::test]
async fn csi_volume_manager_tracks_successful_publication_until_unpublish() -> Result<()> {
    let driver = TestDriver::start()?;
    let node = driver.open();
    let pod = json!({"metadata":{"uid":"writer"}});
    let pv = json!({"metadata":{"name":"disk","uid":"id"},"spec":{"csi":{
        "driver":"test.csi","volumeHandle":"vol"
    }}});
    let result = node.publish(&pod, &pv, &json!({}), false).await;
    // The socket recorder creates a directory. Linux also requires a mount.
    #[cfg(target_os = "linux")]
    {
        assert!(format!("{:#}", result.unwrap_err()).contains("CSI publish mount is missing"));
        assert!(node.published.lock().unwrap().is_empty());
    }
    #[cfg(not(target_os = "linux"))]
    assert_eq!(node.published.lock().unwrap().get(&result?).map(|p| p.driver.as_str()), Some("test.csi"));
    assert_eq!(node.load()?.len(), 1);
    node.cleanup_pod("writer").await?;
    assert!(node.published.lock().unwrap().is_empty());
    Ok(())
}

#[tokio::test]
async fn csi_volume_stats_uses_published_path_without_requesting_health() -> Result<()> {
    use crate::obs::node::{ClaimRef, VolumeStats};
    let mut driver = TestDriver::start()?;
    let mut node = driver.open();
    let target = node.kubelet.join("target");
    node.record_publication(&target, "test.csi", Some("disk".into()));
    node.record_publication(&node.kubelet.join("inline"), "test.csi", None);
    node.collect_usage().await;
    assert!(driver.calls.is_empty(), "driver has not advertised GET_VOLUME_STATS");

    let plugin = node.connect_driver(&wire::PluginInfo {
        kind: "CSIPlugin".into(), name: "test.csi".into(),
        endpoint: path_str(&node.kubelet.join("plugins/driver.sock"))?.into(),
        versions: vec!["1.0".into()],
    }).await?;
    node.drivers.get_mut().insert("test.csi".into(), Arc::new(plugin));
    node.collect_usage().await;
    let (method, payload) = driver.calls.try_recv()?;
    assert_eq!(method, "NodeGetVolumeStats");
    let request = wire::StatsRequest::decode(payload)?;
    assert_eq!(request.id, "disk");
    assert_eq!(Path::new(&request.path), target);
    assert!(driver.calls.is_empty());

    let claim = ClaimRef { namespace: "ns".into(), claim: "data".into(), path: target.clone(), ..Default::default() };
    let mut claims = [claim.clone()];
    node.add_usage(&mut claims);
    let samples = VolumeStats::default().samples(&claims);
    let value = |name: &str| samples.iter().find(|(labels, _)| labels.iter().any(|(k, v)| k == "__name__" && v == name)).map(|(_, v)| *v);
    assert_eq!(value("kubelet_volume_stats_capacity_bytes"), Some(400.0));
    assert_eq!(value("kubelet_volume_stats_available_bytes"), Some(250.0));
    assert_eq!(value("kubelet_volume_stats_used_bytes"), Some(140.0));
    assert_eq!(value("kubelet_volume_stats_inodes_used"), Some(3.0));
    node.published.lock().unwrap().remove(&target);
    node.record_publication(&target, "test.csi", Some("replacement".into()));
    let mut claims = [claim];
    node.add_usage(&mut claims);
    assert!(claims[0].usage.is_none());
    Ok(())
}
