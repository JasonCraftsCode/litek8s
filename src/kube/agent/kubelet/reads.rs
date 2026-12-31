//! Bounded, on-demand reads. No new sampling loop or connection to a node.
use super::super::{obs, runtime::RuntimeContainerState};
use super::*;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

pub(in crate::kube::agent) type ProbeCounts =
    BTreeMap<String, BTreeMap<(String, &'static str, &'static str), u64>>;

fn probes<R: PodRuntime>(agent: &Agent<R>) -> String {
    let mut out = String::from("# TYPE prober_probe_total counter\n");
    let views = agent.views.lock().unwrap();
    for (uid, counts) in agent.probe_counts.lock().unwrap().iter() {
        let Some(view) = views.get(uid) else { continue };
        for ((container, kind, result), count) in counts {
            let labels = vec![
                ("__name__".into(), "prober_probe_total".into()),
                ("probe_type".into(), (*kind).into()),
                ("result".into(), (*result).into()),
                ("namespace".into(), view.namespace.clone()),
                ("pod".into(), view.name.clone()),
                ("pod_uid".into(), uid.clone()),
                ("container".into(), container.clone()),
            ];
            crate::obs::expo::write_sample(&mut out, &labels, *count as f64, None);
        }
    }
    out
}

async fn cadvisor<R: PodRuntime>(agent: &Arc<Agent<R>>) -> Option<String> {
    let pods = obs::pods(agent).await;
    let mut collector =
        crate::obs::node::Collector::new(&agent.config().node_name, &agent.config().root_dir);
    tokio::task::spawn_blocking(move || {
        let mut out = String::new();
        for (mut labels, v) in collector.resource_samples(&pods) {
            if labels.iter().any(|(k, v)| {
                k == "__name__" && (v.starts_with("container_") || v.starts_with("machine_"))
            }) {
                labels.retain(|(k, _)| {
                    !matches!(k.as_str(), "job" | "metrics_path" | "instance" | "node")
                });
                crate::obs::expo::write_sample(&mut out, &labels, v, None);
            }
        }
        out
    })
    .await
    .ok()
}

fn usage(time: &str, cpu: u64, memory: u64) -> Value {
    json!({"cpu":{"time":time,"usageCoreNanoSeconds":cpu}, "memory":{"time":time,"workingSetBytes":memory}})
}

fn node_summary(node: String, root: std::path::PathBuf, time: String) -> Value {
    let mut v = json!({"nodeName":node, "startTime":chrono::DateTime::from_timestamp(System::boot_time() as i64,0).map(|t|t.to_rfc3339())});
    if let Some((cpu, mem)) = crate::obs::node::node_usage(
        std::path::Path::new("/sys/fs/cgroup"),
        std::fs::read_to_string("/proc/stat").ok().as_deref(),
        std::fs::read_to_string("/proc/meminfo").ok().as_deref(),
    ) {
        v.as_object_mut().unwrap().extend(
            usage(&time, (cpu * 1e9) as u64, mem as u64)
                .as_object()
                .unwrap()
                .clone(),
        );
    }
    if let Some((size, free, avail)) = crate::obs::node::statvfs(&root) {
        v["fs"] = json!({"time":time,"capacityBytes":size,"usedBytes":size.saturating_sub(free),"availableBytes":avail});
    }
    v
}

async fn summary<R: PodRuntime>(agent: &Agent<R>) -> Option<String> {
    let now = chrono::Utc::now().to_rfc3339();
    let node = agent.config().node_name.clone();
    let root = agent.config().root_dir.clone();
    let time = now.clone();
    let node = tokio::task::spawn_blocking(move || node_summary(node, root, time))
        .await
        .ok()?;
    let views = agent.views.lock().unwrap().clone();
    let mut pods = Vec::new();
    for (uid, v) in views {
        if v.sandbox.is_none() || v.terminal {
            continue;
        }
        let mut containers = Vec::new();
        let (mut cpu, mut memory) = (0u64, 0u64);
        for (name, start) in &v.started {
            let Some((Some(id), _)) = v.containers.get(name) else {
                continue;
            };
            let Some((ns, bytes)) = agent.runtime().stats(id).await.ok().flatten() else {
                continue;
            };
            cpu = cpu.saturating_add(ns);
            memory = memory.saturating_add(bytes);
            let mut c = usage(&now, ns, bytes);
            c["name"] = json!(name);
            c["startTime"] = json!(start);
            containers.push(c);
        }
        let mut pod = if containers.is_empty() || containers.len() != v.started.len() {
            json!({})
        } else {
            usage(&now, cpu, memory)
        };
        pod["podRef"] = json!({"namespace":v.namespace,"name":v.name,"uid":uid});
        pod["startTime"] = json!(v.start_time);
        pod["containers"] = Value::Array(containers);
        pods.push(pod);
    }
    Some(json!({"node":node,"pods":pods}).to_string())
}

async fn logs(query: &str) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let (name, lines) = protocol::log_query(query)?;
    let unit = std::env::var("LITEK8S_NODE_LOG_UNIT").ok()?;
    if !cfg!(target_os = "linux") || name != unit {
        return None;
    }
    let mut child = tokio::process::Command::new("/usr/bin/journalctl")
        .args([
            "--no-pager",
            "--quiet",
            "--boot",
            "--output=short-iso-precise",
            "--unit",
            &format!("{unit}.service"),
            "--lines",
            &lines.to_string(),
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    if bytes.len() > 1024 * 1024 || !child.wait().await.ok()?.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

async fn read<R: PodRuntime>(
    agent: &Arc<Agent<R>>,
    endpoint: NodeRead,
    query: &str,
    proxy: bool,
) -> Option<String> {
    match endpoint {
        NodeRead::RunningPods => {
            let running: HashSet<_> = agent
                .runtime()
                .list()
                .await
                .ok()?
                .into_iter()
                .filter(|c| c.state == RuntimeContainerState::Running)
                .map(|c| c.id)
                .collect();
            let mut pods = pod_views(agent)?;
            let views = agent.views.lock().unwrap();
            pods.retain(|p| {
                views
                    .get(&p.metadata.uid)
                    .is_some_and(|v| v.sandbox.as_ref().is_some_and(|id| running.contains(id)))
            });
            if proxy {
                serde_json::to_string(&pods).ok()
            } else {
                Some(protocol::kubelet_pod_list(pods).to_string())
            }
        }
        NodeRead::Summary => summary(agent).await,
        NodeRead::Cadvisor => cadvisor(agent).await,
        NodeRead::Probes => Some(probes(agent)),
        NodeRead::Logs => logs(query).await,
    }
}
pub(super) async fn render<R: PodRuntime>(
    agent: &Arc<Agent<R>>,
    endpoint: NodeRead,
    query: &str,
) -> Option<String> {
    tokio::time::timeout(Duration::from_secs(4), read(agent, endpoint, query, false))
        .await
        .ok()
        .flatten()
        .filter(|v| v.len() <= protocol::MAX_KUBELET_METRICS_BYTES)
}

pub(in crate::kube::agent) async fn read_stream<R: PodRuntime>(
    agent: Arc<Agent<R>>,
    link: Arc<super::super::Link>,
    stream: u32,
    endpoint: NodeRead,
    query: String,
) {
    let data = tokio::time::timeout(Duration::from_secs(4), read(&agent, endpoint, &query, true))
        .await
        .ok()
        .flatten();
    let Some(bytes) = data.filter(|v| v.len() <= protocol::MAX_KUBELET_METRICS_BYTES) else {
        return super::super::finish(&link, stream, None, Some("node read unavailable".into()))
            .await;
    };
    if link
        .tx
        .send(Frame::Data {
            stream,
            channel: 1,
            bytes: bytes.into(),
        })
        .await
        .is_ok()
    {
        super::super::finish(&link, stream, None, None).await;
    }
}
