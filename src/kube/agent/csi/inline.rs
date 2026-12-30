//! Publish Pod-scoped CSI filesystem volumes without controller operations.

use super::*;

impl NodeVolumes {
    pub(in crate::kube::agent) async fn publish_inline(
        &self,
        pod: &Value,
        name: &str,
        source: &Value,
        inputs: &Value,
    ) -> Result<PathBuf> {
        self.publish_inline_at(pod, name, source, inputs, None).await
    }

    pub(in crate::kube::agent) async fn publish_inline_at(
        &self,
        pod: &Value,
        name: &str,
        source: &Value,
        inputs: &Value,
        refresh: Option<&Path>,
    ) -> Result<PathBuf> {
        ensure!(
            self.enabled_by_server.load(Ordering::Acquire),
            "CSI is disabled on the API server"
        );
        ensure!(s(inputs, "/error").is_empty(), "{}", s(inputs, "/error"));
        ensure!(
            inputs.get("source") == Some(source),
            "inline CSI volume source has changed"
        );
        let uid = s(pod, "/metadata/uid");
        let driver_name = s(source, "/driver");
        ensure!(
            [uid, name, driver_name].into_iter().all(safe_component),
            "invalid inline CSI mount identity"
        );
        let driver = self
            .drivers
            .read()
            .await
            .get(driver_name)
            .cloned()
            .context("CSI driver is not registered on this node")?;
        let volume_mount_group = driver.mount_group(pod)?;
        let _operation = self.operations.clone().lock_owned().await;
        // Separate this name from PV names even when both are used by one Pod.
        let target = self
            .kubelet
            .join("pods")
            .join(uid)
            .join("volumes/kubernetes.io~csi")
            .join(format!("inline~{name}"))
            .join("mount");
        let intent = Mount {
            pod: uid.into(),
            driver: driver_name.into(),
            id: inline_id(uid, name),
            staging: String::new(),
            target: path_str(&target)?.into(),
            unpublished: false,
            mount_label: None,
            mount_capable: false,
            warning_label: None,
            inline: true,
            block_pv: None,
            pv_uid: None,
            deferred_pv: None,
        };
        if let Some(path) = refresh {
            intent.check_republish(&self.load()?, path)?;
        } else {
            checked_dir(&self.kubelet, &target)?;
            self.record_mount(self.load()?, &intent)?;
        }

        let mut context = string_map(source.get("volumeAttributes"));
        add_pod_context(&mut context, pod, inputs, "true");
        publish_mount(
            &driver,
            inputs,
            wire::Publish {
                id: intent.id,
                publish_context: Default::default(),
                staging: intent.staging,
                target: intent.target,
                capability: Some(wire::VolumeCapability {
                    access_type: Some(wire::AccessType::Mount(wire::Mount {
                        fs_type: s(source, "/fsType").into(),
                        flags: Vec::new(),
                        volume_mount_group,
                    })),
                    // ReadWriteOnce on the Kubernetes side.
                    access: Some(wire::Capability {
                        kind: if driver.single_node_modes { 7 } else { 1 },
                    }),
                }),
                read_only: source["readOnly"] == true,
                secrets: string_map(inputs.get("publishSecrets")),
                context,
            },
        )
        .await?;
        #[cfg(target_os = "linux")]
        if refresh.is_some() {
            subpath::ensure_published(&target)?;
        } else {
            subpath::finish_publish(&target, driver.filesystem_group(pod, inputs, source["readOnly"] == true)?, selinux::Label::new(inputs, pod, false), _operation).await?;
        }
        self.record_publication(&target, driver_name, None);
        Ok(target)
    }
}

fn inline_id(uid: &str, name: &str) -> String {
    // Match Kubernetes' handle for this Pod UID and volume name.
    let mut hash = Sha256::new();
    hash.update(uid.as_bytes());
    hash.update(name.as_bytes());
    format!("csi-{}", hex::encode(hash.finalize()))
}

pub(super) fn remove_target(target: &Path) -> Result<()> {
    // Remove the mountpoint and empty parents up through the Pod directory.
    // A driver owns the actual volume data, and sibling volumes may be live.
    for dir in target.ancestors().take(5) {
        match std::fs::remove_dir(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) if dir != target && e.kind() == std::io::ErrorKind::DirectoryNotEmpty => break,
            Err(e) => {
                return Err(e).with_context(|| format!("cleaning CSI directory {}", dir.display()));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::{BodyExt, Full};
    use hyper::body::Bytes;
    use hyper::server::conn::http2;
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use prost::Message as _;
    use serde_json::json;
    use tokio::sync::mpsc;

    const UID: &str = "81136c6b-afa5-4f0d-992b-da9b52f8c179";
    const DRIVER: &str = "inline.test.csi";

    #[test]
    fn inline_csi_uses_kubernetes_identity() {
        let id = inline_id(UID, "data");
        assert_eq!(
            id,
            "csi-2e3143e7401ded029c76b7a1b9db7ef758b22f341ced1e1441611e29403151d2"
        );
        assert_ne!(id, inline_id(UID, "other"));
        assert_ne!(
            id,
            inline_id("fd197ab1-3162-46be-96c5-2536c6103de0", "data")
        );
    }

    #[tokio::test]
    async fn inline_csi_recovers_uncertain_publish_and_unpublish() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let socket = dir.path().join("driver.sock");
        let listener = tokio::net::UnixListener::bind(&socket)?;
        let (calls, mut received) = mpsc::unbounded_channel();
        let statuses = Arc::new(std::sync::Mutex::new([14, 14, 5].into_iter()));
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let calls = calls.clone();
                let statuses = statuses.clone();
                tokio::spawn(async move {
                    let service = hyper::service::service_fn(
                        move |req: hyper::Request<hyper::body::Incoming>| {
                            let calls = calls.clone();
                            let statuses = statuses.clone();
                            async move {
                                let method = req.uri().path().to_owned();
                                let body = req.into_body().collect().await?.to_bytes();
                                calls.send((method, body.slice(5..))).unwrap();
                                let status = statuses.lock().unwrap().next().unwrap();
                                Ok::<_, hyper::Error>(
                                    hyper::Response::builder()
                                        .header("content-type", "application/grpc")
                                        .header("grpc-status", status.to_string())
                                        .body(Full::<Bytes>::default())
                                        .unwrap(),
                                )
                            }
                        },
                    );
                    let _ = http2::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });

        let node = || {
            let mut node = NodeVolumes::new(dir.path());
            node.kubelet = dir.path().join("kubelet");
            node.welcomed(true);
            node.drivers.get_mut().insert(
                DRIVER.into(),
                Arc::new(Driver {
                    client: GrpcClient::unix(socket.clone()),
                    stage: true,
                    stats: false,
                    expand: false,
                    single_node_modes: true,
                    volume_mount_group: true,
                    report: DriverReport {
                        name: DRIVER.into(),
                        node_id: "node".into(),
                        max_volumes: 0,
                        topology: Default::default(),
                    },
                }),
            );
            node
        };
        let pod = json!({
            "metadata": {"uid": UID, "name": "writer", "namespace": "demo"},
            "spec": {"serviceAccountName": "worker", "securityContext": {"fsGroup": 1234}},
        });
        let source = json!({
            "driver": DRIVER, "fsType": "ext4", "readOnly": true,
            "volumeAttributes": {"profile": "scratch", "csi.storage.k8s.io/ephemeral": "false"},
        });
        let inputs = json!({
            "source": source, "podInfoOnMount": true,
            "serviceAccountTokens": "inline-token", "tokensInSecrets": true,
            "publishSecrets": {"credential": "test-value"},
        });
        let first = node();
        let error = first
            .publish_inline(&pod, "data", &source, &inputs)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("gRPC status 14"));
        let (method, body) = received.try_recv()?;
        assert_eq!(method, "/csi.v1.Node/NodePublishVolume");
        let publish = wire::Publish::decode(body)?;
        assert_eq!(publish.id, inline_id(UID, "data"));
        assert!(publish.staging.is_empty() && publish.publish_context.is_empty());
        assert!(publish.read_only);
        let capability = publish.capability.unwrap();
        let Some(wire::AccessType::Mount(mount)) = capability.access_type else {
            panic!("expected a filesystem volume");
        };
        assert_eq!(mount.fs_type, "ext4");
        assert_eq!(mount.volume_mount_group, "1234");
        assert_eq!(capability.access.unwrap().kind, 7);
        assert_eq!(publish.secrets["credential"], "test-value");
        assert_eq!(publish.secrets[SERVICE_ACCOUNT_TOKENS], "inline-token");
        assert!(!publish.context.contains_key(SERVICE_ACCOUNT_TOKENS));
        for (key, value) in [
            ("profile", "scratch"),
            ("csi.storage.k8s.io/ephemeral", "true"),
            ("csi.storage.k8s.io/pod.uid", UID),
            ("csi.storage.k8s.io/pod.name", "writer"),
            ("csi.storage.k8s.io/pod.namespace", "demo"),
            ("csi.storage.k8s.io/serviceAccount.name", "worker"),
        ] {
            assert_eq!(publish.context[key], value);
        }
        assert!(Path::new(&publish.target).is_dir());
        assert!(publish.target.ends_with("/inline~data/mount"));
        assert!(first.has_mounts(UID));
        assert!(!std::fs::read_to_string(&first.journal)?.contains("test-value"));
        drop(first);

        let restarted = node();
        restarted.orphans(&HashSet::new(), |_| false, None).await;
        assert!(restarted.has_mounts(UID));
        restarted.orphans(&HashSet::new(), |_| false, None).await;
        assert!(!restarted.has_mounts(UID));
        assert!(!restarted.kubelet.join("pods").join(UID).exists());
        for _ in 0..2 {
            let (method, body) = received.try_recv()?;
            assert_eq!(method, "/csi.v1.Node/NodeUnpublishVolume");
            let unpublish = wire::Unmount::decode(body)?;
            assert_eq!(unpublish.id, publish.id);
            assert_eq!(unpublish.path, publish.target);
        }
        assert!(received.try_recv().is_err());
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn unpublished_inline_cleans_up_without_a_driver() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut node = NodeVolumes::new(dir.path());
        node.kubelet = dir.path().join("kubelet");
        let target = node.kubelet.join("pods").join(UID).join("volumes/kubernetes.io~csi/inline~data/mount");
        std::fs::create_dir_all(&target)?;
        let mount = |unpublished: bool| Mount {
            pod: UID.into(),
            driver: DRIVER.into(),
            id: inline_id(UID, "data"),
            staging: String::new(),
            target: target.to_str().unwrap().into(),
            unpublished,
            mount_label: None,
            mount_capable: false,
            warning_label: None,
            inline: true,
            block_pv: None,
            pv_uid: None,
            deferred_pv: None,
        };
        node.save(&[mount(false)])?;
        let pending = node.cleanup_pod(UID).await.unwrap_err();
        assert!(pending.to_string().contains("not registered"));
        assert!(target.is_dir());
        assert!(node.has_mounts(UID));

        node.save(&[mount(true)])?;
        node.cleanup_pod(UID).await?;
        assert!(!target.exists());
        assert!(!node.kubelet.join("pods").join(UID).exists());
        assert!(!node.has_mounts(UID));
        node.cleanup_pod(UID).await?;
        Ok(())
    }
}
