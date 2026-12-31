//! CRI v1 diagnostics for attempts still managed by this native Pod worker.
//! There is intentionally no create, image management, exec or remove RPC.
use super::super::{
    cri::api::*,
    runtime::{self, RuntimeContainerState as State},
};
use super::{Agent, Error, PodRuntime, Reply, decode};
use prost::Message;
use std::{collections::HashMap, time::Duration};
type Labels = HashMap<String, String>;

fn nanos(time: Option<&str>) -> i64 {
    time.and_then(|s| {
        chrono::DateTime::parse_from_rfc3339(s.trim())
            .ok()?
            .timestamp_nanos_opt()
    })
    .unwrap_or_default()
}
fn matches(labels: &Labels, selector: &Labels) -> bool {
    selector.iter().all(|(k, v)| labels.get(k) == Some(v))
}
fn state(s: State) -> i32 {
    (match s {
        State::Created => ContainerState::ContainerCreated,
        State::Running => ContainerState::ContainerRunning,
        State::Exited => ContainerState::ContainerExited,
        State::Unknown => ContainerState::ContainerUnknown,
    }) as i32
}

#[derive(Default)]
struct Inventory {
    pods: Vec<(PodSandbox, Option<String>)>,
    containers: Vec<Container>,
}

impl Inventory {
    async fn load<R: PodRuntime>(agent: &Agent<R>) -> Result<Self, Error> {
        use runtime::{
            LABEL_ATTEMPT, LABEL_CONTAINER, LABEL_NODE, LABEL_POD_NAME, LABEL_POD_NAMESPACE,
            LABEL_POD_UID, LABEL_ROLE,
        };
        let listed = agent
            .runtime()
            .list()
            .await
            .map_err(|_| Error::Unavailable)?;
        let views = agent.views.lock().unwrap();
        let mut result = Self::default();
        for c in listed {
            let tag = |key: &str| c.labels.get(key).map(String::as_str).unwrap_or_default();
            let uid = tag(LABEL_POD_UID);
            let Some(v) = views.get(uid) else { continue };
            let Some(sb) = v.sandbox.as_ref() else {
                continue;
            };
            if uid.is_empty()
                || tag(LABEL_NODE) != agent.config().node_name
                || tag(LABEL_POD_NAME) != v.name
                || tag(LABEL_POD_NAMESPACE) != v.namespace
                || c.id.len() != 32
                || !c.id.bytes().all(|b| b.is_ascii_hexdigit())
            {
                continue;
            }
            let mut labels: Labels = v.labels.clone().into_iter().collect();
            labels.insert("io.kubernetes.pod.uid".into(), uid.into());
            labels.insert("io.kubernetes.pod.name".into(), v.name.clone());
            labels.insert("io.kubernetes.pod.namespace".into(), v.namespace.clone());
            let attempt = tag(LABEL_ATTEMPT).parse().unwrap_or_default();
            let created_at = nanos(Some(&v.start_time));
            match tag(LABEL_ROLE) {
                "sandbox" if &c.id == sb => {
                    result.pods.push((
                        PodSandbox {
                            id: c.id,
                            metadata: Some(PodSandboxMetadata {
                                name: v.name.clone(),
                                namespace: v.namespace.clone(),
                                uid: uid.into(),
                                attempt,
                            }),
                            labels,
                            created_at,
                            state: if c.state == State::Running {
                                PodSandboxState::SandboxReady
                            } else {
                                PodSandboxState::SandboxNotready
                            } as i32,
                            ..Default::default()
                        },
                        v.ip.clone(),
                    ));
                }
                "container" | "init" => {
                    let name = tag(LABEL_CONTAINER);
                    let Some((current, previous)) = v.containers.get(name) else {
                        continue;
                    };
                    if current.as_ref() != Some(&c.id)
                        && !(c.state == State::Exited && previous.as_ref() == Some(&c.id))
                    {
                        continue;
                    }
                    let image = v.images.get(name).cloned().unwrap_or_default();
                    labels.insert("io.kubernetes.container.name".into(), name.into());
                    let created_at = if current.as_ref() == Some(&c.id) {
                        v.started
                            .get(name)
                            .map(|s| nanos(Some(s)))
                            .unwrap_or(created_at)
                    } else {
                        created_at
                    };
                    result.containers.push(Container {
                        id: c.id,
                        pod_sandbox_id: sb.clone(),
                        metadata: Some(ContainerMetadata {
                            name: name.into(),
                            attempt,
                        }),
                        image: Some(ImageSpec {
                            image,
                            ..Default::default()
                        }),
                        created_at,
                        state: state(c.state),
                        labels,
                        ..Default::default()
                    });
                }
                _ => {}
            }
        }
        Ok(result)
    }
    fn find(self, id: &str) -> Result<Container, Error> {
        self.containers
            .into_iter()
            .find(|c| c.id == id)
            .ok_or(Error::Missing)
    }
}

async fn stats<R: PodRuntime>(agent: &Agent<R>, c: Container) -> Result<ContainerStats, Error> {
    let (cpu, mem) = agent
        .runtime()
        .stats(&c.id)
        .await
        .map_err(|_| Error::Unavailable)?
        .ok_or(Error::Missing)?;
    let timestamp = chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default();
    Ok(ContainerStats {
        attributes: Some(ContainerAttributes {
            id: c.id,
            metadata: c.metadata,
            labels: c.labels,
            ..Default::default()
        }),
        cpu: Some(CpuUsage {
            timestamp,
            usage_core_nano_seconds: Some(UInt64Value { value: cpu }),
            ..Default::default()
        }),
        memory: Some(MemoryUsage {
            timestamp,
            working_set_bytes: Some(UInt64Value { value: mem }),
            ..Default::default()
        }),
        ..Default::default()
    })
}

pub(super) async fn call<R: PodRuntime>(agent: &Agent<R>, path: &str, data: &[u8]) -> Reply {
    let method = path
        .strip_prefix("/runtime.v1.RuntimeService/")
        .ok_or(Error::Unsupported)?;
    match method {
        "Version" => {
            decode::<VersionRequest>(data)?;
            Ok(VersionResponse {
                version: "0.1.0".into(),
                runtime_name: "litek8s-crun".into(),
                runtime_version: env!("CARGO_PKG_VERSION").into(),
                runtime_api_version: "v1".into(),
            }
            .encode_to_vec())
        }
        "Status" => {
            decode::<StatusRequest>(data)?;
            let conditions = ["RuntimeReady", "NetworkReady"]
                .into_iter()
                .map(|k| RuntimeCondition {
                    r#type: k.into(),
                    status: false,
                    reason: "InspectionOnly".into(),
                    message: "This endpoint cannot launch Pods".into(),
                })
                .collect();
            Ok(StatusResponse {
                status: Some(RuntimeStatus { conditions }),
                ..Default::default()
            }
            .encode_to_vec())
        }
        "ListPodSandbox" => {
            let f = decode::<ListPodSandboxRequest>(data)?
                .filter
                .unwrap_or_default();
            let items = Inventory::load(agent)
                .await?
                .pods
                .into_iter()
                .map(|(p, _)| p)
                .filter(|p| {
                    p.id.starts_with(&f.id)
                        && f.state.as_ref().is_none_or(|s| p.state == s.state)
                        && matches(&p.labels, &f.label_selector)
                })
                .collect();
            Ok(ListPodSandboxResponse { items }.encode_to_vec())
        }
        "PodSandboxStatus" => {
            let q = decode::<PodSandboxStatusRequest>(data)?;
            let (p, ip) = Inventory::load(agent)
                .await?
                .pods
                .into_iter()
                .find(|(p, _)| p.id == q.pod_sandbox_id)
                .ok_or(Error::Missing)?;
            let status = PodSandboxStatus {
                id: p.id,
                metadata: p.metadata,
                labels: p.labels,
                state: p.state,
                created_at: p.created_at,
                network: ip.map(|ip| PodSandboxNetworkStatus {
                    ip,
                    ..Default::default()
                }),
                ..Default::default()
            };
            Ok(PodSandboxStatusResponse {
                status: Some(status),
                ..Default::default()
            }
            .encode_to_vec())
        }
        "ListContainers" => {
            let f = decode::<ListContainersRequest>(data)?
                .filter
                .unwrap_or_default();
            let mut containers = vec![];
            for mut c in Inventory::load(agent).await?.containers {
                if c.id.starts_with(&f.id)
                    && c.pod_sandbox_id.starts_with(&f.pod_sandbox_id)
                    && f.state.as_ref().is_none_or(|s| s.state == c.state)
                    && matches(&c.labels, &f.label_selector)
                {
                    let Some(info) = agent
                        .runtime()
                        .inspect(&c.id)
                        .await
                        .map_err(|_| Error::Unavailable)?
                    else {
                        continue;
                    };
                    if state(info.state) != c.state {
                        continue;
                    }
                    c.image_ref = info.image_id.clone();
                    c.image_id = info.image_id;
                    containers.push(c);
                }
            }
            Ok(ListContainersResponse { containers }.encode_to_vec())
        }
        "ContainerStatus" => {
            let id = decode::<ContainerStatusRequest>(data)?.container_id;
            let c = Inventory::load(agent).await?.find(&id)?;
            let info = agent
                .runtime()
                .inspect(&id)
                .await
                .map_err(|_| Error::Unavailable)?
                .ok_or(Error::Missing)?;
            let started_at = nanos(info.started_at.as_deref());
            let status = ContainerStatus {
                id,
                metadata: c.metadata,
                image: c.image,
                image_ref: info.image_id.clone(),
                image_id: info.image_id,
                labels: c.labels,
                state: state(info.state),
                created_at: if started_at > 0 {
                    started_at
                } else {
                    c.created_at
                },
                started_at,
                finished_at: nanos(info.finished_at.as_deref()),
                exit_code: info.exit_code.unwrap_or_default() as i32,
                reason: if info.oom_killed {
                    "OOMKilled".into()
                } else {
                    String::new()
                },
                message: info.error.unwrap_or_default(),
                ..Default::default()
            };
            Ok(ContainerStatusResponse {
                status: Some(status),
                ..Default::default()
            }
            .encode_to_vec())
        }
        "ContainerStats" => {
            let id = decode::<ContainerStatsRequest>(data)?.container_id;
            let c = Inventory::load(agent).await?.find(&id)?;
            Ok(ContainerStatsResponse {
                stats: Some(stats(agent, c).await?),
            }
            .encode_to_vec())
        }
        "ListContainerStats" => {
            let f = decode::<ListContainerStatsRequest>(data)?
                .filter
                .unwrap_or_default();
            let mut samples = vec![];
            for c in Inventory::load(agent).await?.containers {
                if c.state == ContainerState::ContainerRunning as i32
                    && c.id.starts_with(&f.id)
                    && c.pod_sandbox_id.starts_with(&f.pod_sandbox_id)
                    && matches(&c.labels, &f.label_selector)
                {
                    match stats(agent, c).await {
                        Ok(sample) => samples.push(sample),
                        Err(Error::Missing) => continue,
                        Err(e) => return Err(e),
                    }
                }
            }
            Ok(ListContainerStatsResponse { stats: samples }.encode_to_vec())
        }
        "StopContainer" => {
            let q = decode::<StopContainerRequest>(data)?;
            if !(0..=60).contains(&q.timeout) {
                return Err(Error::Invalid);
            }
            let c = Inventory::load(agent).await?.find(&q.container_id)?;
            if c.state != ContainerState::ContainerExited as i32 {
                agent
                    .runtime()
                    .stop(&c.id, Duration::from_secs(q.timeout as u64))
                    .await
                    .map_err(|_| Error::Unavailable)?;
            }
            Ok(StopContainerResponse {}.encode_to_vec())
        }
        _ => Err(Error::Unsupported),
    }
}
