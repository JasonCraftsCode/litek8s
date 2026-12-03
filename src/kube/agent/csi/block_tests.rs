use super::*;
use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::service::service_fn;
use hyper::{HeaderMap, Request, Response, server::conn::http2};
use hyper_util::rt::{TokioExecutor, TokioIo};
use prost::Message;
use serde_json::json;
use std::convert::Infallible;
use tokio::net::UnixListener;
use tokio::sync::mpsc;

#[tokio::test]
async fn csi_block_cleanup_replays_the_journal_and_preserves_shared_stage() -> Result<()> {
    let dir = tempfile::tempdir_in("/tmp")?;
    let socket = dir.path().join("driver.sock");
    let listener = UnixListener::bind(&socket)?;
    let (tx, mut calls) = mpsc::unbounded_channel();
    let driver_task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let tx = tx.clone();
            tokio::spawn(async move {
                let service = service_fn(|request: Request<Incoming>| {
                    let tx = tx.clone();
                    async move {
                        let method = request.uri().path().rsplit('/').next().unwrap().to_owned();
                        let payload = request.into_body().collect().await.unwrap().to_bytes();
                        let payload = payload.slice(5..);
                        if method == "NodePublishVolume" {
                            let request = wire::Publish::decode(payload.clone()).unwrap();
                            // A successful RPC with a regular file must not grant a device.
                            std::fs::write(request.target, "")?;
                        }
                        tx.send((method, payload)).unwrap();
                        let mut trailers = HeaderMap::new();
                        trailers.insert("grpc-status", "0".parse().unwrap());
                        let body = StreamBody::new(futures_util::stream::iter([
                            Ok::<_, Infallible>(Frame::data(Bytes::from_static(&[0; 5]))),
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
    let open = || async {
        let mut volumes = NodeVolumes::new(dir.path());
        volumes.kubelet = dir.path().join("kubelet");
        volumes.welcomed(true);
        volumes.drivers.write().await.insert(
            "test.csi".into(),
            Arc::new(Driver {
                client: GrpcClient::unix(socket.clone()),
                report: DriverReport {
                    name: "test.csi".into(),
                    node_id: "node".into(),
                    max_volumes: 0,
                    topology: BTreeMap::new(),
                },
                stage: true,
                expand: false,
                single_node_modes: false,
            }),
        );
        volumes
    };
    let volumes = open().await;
    let pv = json!({
        "metadata": {"name": "disk"},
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
        let (method, payload) = calls.try_recv()?;
        assert_eq!(method, "NodeStageVolume");
        let stage = wire::Stage::decode(payload)?;
        assert!(matches!(
            stage.capability.unwrap().access_type,
            Some(wire::AccessType::Block(_))
        ));
        let (method, payload) = calls.try_recv()?;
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

    let volumes = open().await;
    let publication = volumes.load()?.into_iter().find(|mount| mount.pod == "first").unwrap();
    // A prior filesystem publication for this driver and handle returned
    // FailedPrecondition while the block intents still held the volume.
    volumes.block_expansion(&publication);
    assert!(volumes.has_mounts("first"));
    volumes.cleanup_pod("first").await?;
    assert_eq!(calls.try_recv()?.0, "NodeUnpublishVolume");
    assert!(calls.try_recv().is_err());
    assert!(!Path::new(&targets[0]).exists());
    assert!(Path::new(&targets[1]).exists());
    assert!(Path::new(staged.as_deref().unwrap()).is_dir());
    assert!(volumes.expansion_suppressed(&publication));

    volumes.cleanup_pod("second").await?;
    assert!(!volumes.expansion_suppressed(&publication));
    assert_eq!(calls.try_recv()?.0, "NodeUnpublishVolume");
    assert_eq!(calls.try_recv()?.0, "NodeUnstageVolume");
    assert!(!Path::new(&targets[1]).exists());
    assert!(!Path::new(staged.as_deref().unwrap()).exists());
    NodeVolumes::verify_disabled(dir.path())?;
    driver_task.abort();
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
