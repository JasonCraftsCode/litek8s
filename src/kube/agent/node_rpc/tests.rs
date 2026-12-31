use super::super::{PodView, cri::api as cri, podcert_e2e::connected_agent, runtime::*};
use super::*;
use crate::kube::grpc::{GrpcClient, GrpcStatus};
use anyhow::Result;
use std::{
    collections::HashMap,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

const TIMEOUT: Duration = Duration::from_secs(3);
const STOP: &str = "/runtime.v1.RuntimeService/StopContainer";

#[tokio::test]
async fn private_socket_refuses_live_foreign_and_replaced_paths() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().canonicalize()?;
    let path = dir.join("test.sock");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))?;
    assert!(socket::bind(path.clone()).await.is_err());
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    std::fs::write(&path, "foreign")?;
    assert!(socket::bind(path.clone()).await.is_err());
    assert_eq!(std::fs::read_to_string(&path)?, "foreign");
    std::fs::remove_file(&path)?;
    let (guard, listener) = socket::bind(path.clone()).await?;
    assert_eq!(std::fs::metadata(&path)?.mode() & 0o777, 0o600);
    assert!(socket::bind(path.clone()).await.is_err());
    drop(listener);
    std::fs::remove_file(&path)?;
    std::fs::write(&path, "replacement")?;
    drop(guard);
    assert_eq!(std::fs::read_to_string(path)?, "replacement");
    Ok(())
}

#[tokio::test]
async fn unix_services_separate_resources_from_inspection_and_stop() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (_api, agent) = connected_agent(root.path()).await;
    let dir = root.path().canonicalize()?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let mut tasks = JoinSet::new();
    let mut guards = Vec::new();
    let mut client = |service, name: &str| -> Result<GrpcClient> {
        let path = dir.join(name);
        let listener = UnixListener::bind(&path)?;
        guards.push(path.clone());
        tasks.spawn(serve(
            Arc::downgrade(&agent),
            listener,
            service,
            name.to_owned(),
        ));
        Ok(GrpcClient::unix(path))
    };
    let pod = client(Service::Resources, "pod.sock")?;
    let store = super::super::crun::image::ImageStore::open(&dir.join("images"))?;
    let entry = store.register(
        &["docker.io/library/demo:latest".into()],
        br#"{"rootfs":{"diff_ids":[]}}"#,
    )?;
    let cri = client(Service::Inspection(Arc::new(store)), "cri.sock")?;
    let fs = "/runtime.v1.ImageService/ImageFsInfo";
    assert!(pod.unary(fs, Vec::new(), TIMEOUT).await.is_err());
    let usage = cri::ImageFsInfoResponse::decode(cri.unary(fs, Vec::new(), TIMEOUT).await?)?;
    assert!(usage.image_filesystems[0].timestamp > 0);
    assert!(
        usage.image_filesystems[0]
            .used_bytes
            .as_ref()
            .unwrap()
            .value
            > 0
    );
    let status = cri::ImageStatusRequest {
        image: Some(cri::ImageSpec {
            image: "demo".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let response = cri
        .unary(
            "/runtime.v1.ImageService/ImageStatus",
            status.encode_to_vec(),
            TIMEOUT,
        )
        .await?;
    assert_eq!(
        cri::ImageStatusResponse::decode(response)?
            .image
            .unwrap()
            .id,
        entry.config
    );
    assert!(
        cri.unary("/runtime.v1.ImageService/RemoveImage", Vec::new(), TIMEOUT)
            .await
            .is_err()
    );
    let id = "a".repeat(32);
    let sandbox = "b".repeat(32);
    let foreign = "c".repeat(32);
    let labels: HashMap<String, String> = [
        (LABEL_NODE, "n1"),
        (LABEL_ROLE, "container"),
        (LABEL_CONTAINER, "app"),
        (LABEL_POD_NAME, "p"),
        (LABEL_POD_NAMESPACE, "ns"),
        (LABEL_POD_UID, "u"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect();
    for (id, role) in [
        (&id, "container"),
        (&sandbox, "sandbox"),
        (&foreign, "container"),
    ] {
        let mut labels = labels.clone();
        labels.insert(LABEL_ROLE.into(), role.into());
        agent.rt.listed.lock().unwrap().push(RuntimeContainer {
            id: id.clone(),
            labels,
            state: RuntimeContainerState::Running,
        });
    }
    agent.views.lock().unwrap().insert(
        "u".into(),
        PodView {
            name: "p".into(),
            namespace: "ns".into(),
            sandbox: Some(sandbox.clone()),
            containers: HashMap::from([("app".into(), (Some(id.clone()), None))]),
            resource_containers: std::collections::BTreeMap::from([("app".into(), vec![])]),
            ..Default::default()
        },
    );
    let list = pod
        .unary(resources::METHODS[0], Vec::new(), TIMEOUT)
        .await?;
    let list = api::ListPodResourcesResponse::decode(list)?;
    assert_eq!(list.pod_resources[0].containers[0].name, "app");
    let get = api::GetPodResourcesRequest {
        pod_name: "p".into(),
        pod_namespace: "ns".into(),
    };
    let one = pod
        .unary(resources::METHODS[1], get.encode_to_vec(), TIMEOUT)
        .await?;
    assert_eq!(
        api::GetPodResourcesResponse::decode(one)?
            .pod_resources
            .unwrap(),
        list.pod_resources[0]
    );
    pod.unary(resources::METHODS[2], Vec::new(), TIMEOUT)
        .await?;
    let list = cri::ListContainersRequest {
        filter: Some(cri::ContainerFilter {
            label_selector: HashMap::from([("io.kubernetes.pod.uid".into(), "u".into())]),
            state: Some(cri::ContainerStateValue { state: 1 }),
            ..Default::default()
        }),
    };
    let items = cri
        .unary(
            "/runtime.v1.RuntimeService/ListContainers",
            list.encode_to_vec(),
            TIMEOUT,
        )
        .await?;
    let items = cri::ListContainersResponse::decode(items)?.containers;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, id);
    let stop = |container_id: String, timeout| {
        cri::StopContainerRequest {
            container_id,
            timeout,
        }
        .encode_to_vec()
    };
    let denied = pod
        .unary(STOP, stop(id.clone(), 0), TIMEOUT)
        .await
        .unwrap_err();
    assert_eq!(denied.downcast_ref::<GrpcStatus>().unwrap().code, 12);
    for bad in [
        stop(sandbox, 0),
        stop(foreign, 0),
        stop(id[..12].into(), 0),
        stop(id.clone(), -1),
        stop(id.clone(), 61),
        vec![255],
    ] {
        assert!(cri.unary(STOP, bad, TIMEOUT).await.is_err());
    }
    assert!(agent.rt.stop_calls.lock().unwrap().is_empty());
    cri.unary(STOP, stop(id.clone(), 1), TIMEOUT).await?;
    assert_eq!(*agent.rt.stop_calls.lock().unwrap(), vec![id]);
    tasks.shutdown().await;
    Ok(())
}
