use super::*;
use crate::kube::agent::{
    Link,
    protocol::Frame,
    quiet_tests::{Calls, window},
};
use prost::Message as _;
use tokio::sync::{mpsc, watch};

async fn inventory(rx: &mut mpsc::Receiver<Frame>) -> Result<Vec<DriverReport>> {
    let frame = tokio::time::timeout(Duration::from_secs(4), rx.recv()).await?;
    let Some(Frame::Control(Message::CsiNode { drivers })) = frame else {
        bail!("missing CSI inventory")
    };
    Ok(drivers)
}

#[tokio::test]
async fn dra_registration_reports_complete_inventory_and_removal() -> Result<()> {
    let dir = tempfile::tempdir_in("/tmp")?;
    let root = dir.path().canonicalize()?;
    let registry = root.join("plugins_registry");
    std::fs::create_dir(&registry)?;
    std::fs::create_dir(root.join("plugins"))?;
    let socket = root.join("plugins/example");
    let _listener = std::os::unix::net::UnixListener::bind(&socket)?;
    let registrar = registry.join("registrar");
    let calls = Calls::default();
    calls.serve(&registrar, move |method| {
        Some(match method {
            "GetInfo" => wire::PluginInfo {
                kind: "DRAPlugin".into(),
                name: "device.example".into(),
                endpoint: socket.to_string_lossy().into_owned(),
                versions: vec!["v1.DRAPlugin".into()],
            }.encode_to_vec(),
            "NotifyRegistrationStatus" => vec![],
            _ => panic!("unexpected registrar call {method}"),
        })
    })?;
    let node = dra::NodeResources::at_test_root(&root);
    node.welcomed(true);
    let (tx, mut rx) = mpsc::channel(8);
    let link = Link::new(tx);
    link.dra_driver_reports.store(true, Ordering::Release);
    let (_links, changes) = watch::channel(Some(Arc::new(link)));
    let task = tokio::spawn(async move { follow_registry(changes, None, Some(&node), &registry).await });
    let first = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await?;
    assert!(matches!(first, Some(Frame::Control(Message::DraDrivers { drivers })) if drivers == ["device.example"]));
    std::fs::remove_file(registrar)?;
    let last = tokio::time::timeout(Duration::from_secs(6), rx.recv()).await?;
    assert!(matches!(last, Some(Frame::Control(Message::DraDrivers { drivers })) if drivers.is_empty()));
    task.abort();
    Ok(())
}

#[tokio::test]
async fn spec18_quiet_csi() -> Result<()> {
    tokio::try_join!(measure(false), measure(true))?;
    Ok(())
}

async fn measure(installed: bool) -> Result<()> {
    let dir = tempfile::tempdir_in("/tmp")?;
    let root = dir.path().canonicalize()?;
    let registry = root.join("plugins_registry");
    std::fs::create_dir(&registry)?;
    let calls = Calls::default();
    let registrar = registry.join("registrar");
    let socket = root.join("plugins/driver");
    let limit = Arc::new(std::sync::atomic::AtomicI64::new(8));
    if installed {
        std::fs::create_dir(root.join("plugins"))?;
        let endpoint = socket.to_string_lossy().into_owned();
        calls.serve(&registrar, move |method| {
            Some(match method {
                "GetInfo" => wire::PluginInfo {
                    kind: "CSIPlugin".into(),
                    name: "test.csi".into(),
                    endpoint: endpoint.clone(),
                    versions: vec!["1.0".into()],
                }
                .encode_to_vec(),
                "NotifyRegistrationStatus" => vec![],
                _ => panic!("unexpected registrar call {method}"),
            })
        })?;
        let current = limit.clone();
        calls.serve(&socket, move |method| {
            Some(match method {
                "GetPluginInfo" => wire::DriverInfo {
                    name: "test.csi".into(),
                }
                .encode_to_vec(),
                "NodeGetInfo" => wire::NodeInfo {
                    id: "node".into(),
                    max_volumes: current.load(Ordering::Relaxed),
                    topology: None,
                }
                .encode_to_vec(),
                "NodeGetCapabilities" => vec![],
                _ => panic!("unexpected CSI call {method}"),
            })
        })?;
    }
    let mut node = NodeVolumes::new(&root);
    node.kubelet = root;
    node.welcomed(true);
    let (tx, mut rx) = mpsc::channel(32);
    let link = Link::new(tx);
    link.csi_empty_repair.store(true, Ordering::Release);
    let (links, changes) = watch::channel(Some(Arc::new(link)));
    let node = Arc::new(node);
    let registry_node = node.clone();
    let task =
        tokio::spawn(async move { follow_registry(changes, Some(&registry_node), None, &registry).await });
    assert!(inventory(&mut rx).await?.is_empty());
    if installed {
        assert_eq!(inventory(&mut rx).await?[0].max_volumes, 8);
        assert_eq!(calls.take()["GetInfo"], 1);
    }
    tokio::time::sleep(window()).await;
    let mut reports = 0;
    while let Ok(frame) = rx.try_recv() {
        let Frame::Control(Message::CsiNode { drivers }) = frame else {
            bail!("unexpected frame")
        };
        assert_eq!(drivers.len(), usize::from(installed));
        reports += 1;
    }
    let methods = calls.take();
    if !installed {
        assert_eq!(reports, 0);
    } else if window() >= Duration::from_secs(31) {
        let refreshes = methods["NodeGetInfo"];
        assert!(refreshes >= 6);
        assert!(methods["GetPluginInfo"] < refreshes);
        assert_eq!(methods["NodeGetCapabilities"], methods["GetPluginInfo"]);
    }
    assert!(!methods.contains_key("GetInfo"));
    println!(
        "spec18-quiet {}",
        serde_json::json!({"case":if installed {"registered"} else {"empty"}, "reports":reports, "rpc":methods})
    );
    let (new_tx, mut new_rx) = mpsc::channel(32);
    links.send_replace(Some(Arc::new(Link::new(new_tx))));
    assert_eq!(inventory(&mut new_rx).await?.len(), usize::from(installed));
    if installed {
        limit.store(12, Ordering::Relaxed);
        let changed = tokio::time::timeout(Duration::from_secs(7), new_rx.recv()).await?;
        let Some(Frame::Control(Message::CsiNode { drivers })) = changed else {
            bail!("missing changed CSI limit")
        };
        assert_eq!(drivers[0].max_volumes, 12);
        // A failed attachment requests another NodeGetInfo ahead of the
        // next five-second health pass, without changing either socket.
        limit.store(7, Ordering::Relaxed);
        node.refresh_limits.notify_one();
        assert_eq!(inventory(&mut new_rx).await?[0].max_volumes, 7);
        std::fs::remove_file(&registrar)?;
        assert!(inventory(&mut new_rx).await?.is_empty());
    }
    task.abort();
    Ok(())
}
