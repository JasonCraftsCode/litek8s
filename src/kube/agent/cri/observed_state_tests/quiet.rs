use super::*;
use crate::kube::agent::quiet_tests::{Calls, window};
use std::sync::atomic::{AtomicBool, Ordering};

#[tokio::test]
async fn spec18_quiet_cri() -> Result<()> {
    let dir = tempfile::tempdir_in("/tmp")?;
    let socket = dir.path().join("runtime");
    let pods = test_pods(dir.path(), socket.clone());
    let mut child = tokio::process::Command::new("sleep")
        .arg("3600")
        .kill_on_drop(true)
        .spawn()?;
    let pid = child.id().unwrap();
    let mut labels = pods.selector();
    labels.insert(LABEL_POD_UID.into(), "pod".into());
    let mut sandbox = labels.clone();
    sandbox.insert(LABEL_ROLE.into(), "sandbox".into());
    let stopped = Arc::new(AtomicBool::new(false));
    let exited = stopped.clone();
    let calls = Calls::default();
    calls.serve(&socket, move |method| {
        let done = exited.load(Ordering::Acquire);
        let state = if done {
            api::ContainerState::ContainerExited
        } else {
            api::ContainerState::ContainerRunning
        } as i32;
        let info = |pid| HashMap::from([("info".into(), format!(r#"{{"pid":{pid}}}"#))]);
        Some(match method {
            "ListContainers" => api::ListContainersResponse {
                containers: vec![api::Container {
                    id: "app".into(),
                    labels: labels.clone(),
                    state,
                    ..Default::default()
                }],
            }
            .encode_to_vec(),
            "ListPodSandbox" => api::ListPodSandboxResponse {
                items: vec![api::PodSandbox {
                    id: "sandbox".into(),
                    labels: sandbox.clone(),
                    ..Default::default()
                }],
            }
            .encode_to_vec(),
            "ContainerStatus" => api::ContainerStatusResponse {
                status: Some(api::ContainerStatus {
                    id: "app".into(),
                    labels: labels.clone(),
                    state,
                    ..Default::default()
                }),
                info: info(pid),
            }
            .encode_to_vec(),
            "PodSandboxStatus" => api::PodSandboxStatusResponse {
                status: Some(api::PodSandboxStatus {
                    id: "sandbox".into(),
                    labels: sandbox.clone(),
                    ..Default::default()
                }),
                info: info(std::process::id()),
                ..Default::default()
            }
            .encode_to_vec(),
            "GetContainerEvents" => return None,
            _ => panic!("unexpected CRI method {method}"),
        })
    })?;
    let mut exits = pods.exits();
    let exit = tokio::spawn(async move { exits.next().await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while pods.inner.known.lock().unwrap().len() != 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let startup = calls.take();
    assert_eq!(startup["GetContainerEvents"], 1);
    assert!(startup["ListContainers"] >= 1 && startup["ListPodSandbox"] >= 1);
    tokio::time::sleep(window()).await;
    let quiet = calls.take();
    let start = std::time::Instant::now();
    stopped.store(true, Ordering::Release);
    child.kill().await?;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(4), exit)
            .await??
            .as_deref(),
        Some("app")
    );
    println!(
        "spec18-quiet {}",
        serde_json::json!({"case":"cri","startup":startup,"rpc":quiet,"missed_exit_us":start.elapsed().as_micros(),"recovery":calls.take()})
    );
    Ok(())
}
