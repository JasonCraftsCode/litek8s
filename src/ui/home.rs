//! The Home view's numbers: the shown cluster's state (its state file and
//! API), CPU and memory of the VM or sandbox the clusters share, the disk
//! use, and where the user's tools point. Sampled every 2 s while Home or Free space
//! is on screen, every 10 s on Settings (its restart note), every 60 s
//! otherwise (to notice the cluster's API port moving).

use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedSender;

use super::app::{DevStatus, HomeSample, Msg, SecuritySample};

/// Seconds between samples, by what is on screen.
pub const VISIBLE: u64 = 2;
pub const SETTINGS: u64 = 10;
pub const HIDDEN: u64 = 60;

pub fn spawn(
    tx: UnboundedSender<Msg>,
    local: bool,
    pace: Arc<AtomicU64>,
    wake: Arc<Notify>,
    active: Arc<Mutex<String>>,
    remote: Option<super::client::Endpoint>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut cpu_prev: Option<(u64, Instant)> = None;
        let mut disk: Option<(u64, Instant, String)> = None;
        let mut disk_node: Option<(crate::dev::disk::NodeDisk, u64, Option<u64>)> = None;
        // A remote litek8s: every node's disk from the last walk.
        let mut node_disks: Option<Reports<crate::dev::disk::NodeDisk>> = None;
        let dev_home = crate::dev::dev_home().unwrap_or_default();
        // A remote cluster that is not litek8s (its `/version` says so): its
        // figures come from the public API instead (see generic.rs).
        let mut generic: Option<super::generic::Cluster> = None;
        let mut remote_litek8s = false;
        let (mut nodes_at, mut disk_at): (Option<Instant>, Option<Instant>) = (None, None);
        let mut disk_refused = false;
        let mut last_security: Option<(String, u64, Instant, SecuritySample)> = None;
        loop {
            let name = active.lock().unwrap().clone();
            let cluster = crate::dev::cluster::Cluster { name: name.clone() };
            if let Some(ep) = remote.as_ref().filter(|_| !remote_litek8s && generic.is_none()) {
                // Unanswered: the litek8s path below, as before, until it answers.
                if let Some(v) = version(ep).await {
                    match super::generic::distro(&v) {
                        "litek8s" => remote_litek8s = true,
                        d => generic = Some(super::generic::Cluster { distro: d.to_string(), version: v, ..Default::default() }),
                    }
                }
            }
            if let (Some(ep), Some(g)) = (&remote, generic.as_mut()) {
                let every = pace.load(Ordering::Relaxed);
                sample_generic(ep, g, every == VISIBLE, &mut nodes_at, (&mut disk_at, &mut disk_refused)).await;
                let s = HomeSample { status: DevStatus::Remote, contexts: super::ctx::detect(&cluster, None), generic: Some(g.clone()), ..Default::default() };
                if tx.send(Msg::Home(Box::new(s))).is_err() {
                    return;
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(every)) => {}
                    _ = wake.notified() => {}
                }
                continue;
            }
            // macOS: the clusters' data is in the VM's disk, in the dev data
            // directory; Linux: each cluster's own directory.
            let home = if cfg!(target_os = "macos") { dev_home.clone() } else { cluster.data_dir(&dev_home) };
            // A remote litek8s (`--context`): its nodes are the numbers; a dev
            // cluster that happens to run on this machine must not stand in
            // for it (its VM's CPU, memory, uptime and Docker socket).
            let state = if remote.is_some() { None } else { crate::dev::cluster_state(&name) };
            let env = crate::dev::env_state();
            let mut s = HomeSample { data_dir: home.display().to_string(), ..Default::default() };
            match &state {
                None => s.status = if local { DevStatus::Down } else { DevStatus::Remote },
                Some(st) => {
                    s.status = if crate::dev::ready(st).await { DevStatus::Up } else { DevStatus::Starting };
                    s.mode = st.mode.clone();
                    s.uptime_s = crate::dev::now_ms().saturating_sub(st.started_unix_ms) / 1000;
                    s.api = st.server();
                    s.vm_ip = st.vm_ip.clone();
                    // The VM's size, or the sandbox's machine (its limits,
                    // when set, are in the cluster's state).
                    s.env_cpus = env.as_ref().and_then(|e| e.cpus).map(|c| c as f64).or_else(|| (st.mode != "vm").then(|| std::thread::available_parallelism().map(|n| n.get() as f64).unwrap_or(1.0)));
                    s.env_memory = env.as_ref().and_then(|e| e.memory_mib).map(|m| m << 20);
                    s.mem_used = env.as_ref().and_then(crate::dev::env_memory).or_else(|| crate::dev::memory_used(st));
                    if let Some(ns) = env.as_ref().and_then(crate::dev::env_cpu_time_ns).or_else(|| crate::dev::cpu_time_ns(st)) {
                        let now = Instant::now();
                        if let Some((prev, at)) = cpu_prev.filter(|(p, _)| *p <= ns) {
                            let wall = now.duration_since(at).as_nanos().max(1) as f64;
                            s.cpu_pct = Some((ns - prev) as f64 / wall * 100.0);
                        }
                        cpu_prev = Some((ns, now));
                    }
                }
            }
            if state.is_none() {
                cpu_prev = None;
            }
            let every = pace.load(Ordering::Relaxed);
            // Walking the data directory is not free: every 30 s, and only
            // while its number is on screen.
            let fresh = if remote.is_some() {
                disk_at.is_some_and(|at| at.elapsed() < Duration::from_secs(DISK_EVERY))
            } else {
                disk.as_ref().is_some_and(|(_, at, n)| *n == name && at.elapsed() < Duration::from_secs(DISK_EVERY))
            };
            if every == VISIBLE && !fresh {
                // The node's own account (by category) when its API server
                // gives one; else a walk of the data directory.
                let node = match (&remote, &state) {
                    (Some(ep), _) => {
                        node_disks = all_nodes(ep, crate::kube::server::DISK_PATH, 40).await;
                        if !disk_refused && let Some((reports, _)) = node_disks.as_mut() {
                            disk_refused = tokio::time::timeout(Duration::from_secs(6), refresh_filesystems(ep, reports))
                                .await.unwrap_or(false);
                        }
                        disk_at = Some(Instant::now());
                        None
                    }
                    (None, Some(st)) => local_disk(st).await,
                    (None, None) => None,
                };
                let own = if remote.is_some() { 0 } else { crate::dev::disk::litek8s_files(&dev_home) };
                let image = if remote.is_none() && cfg!(target_os = "macos") { crate::dev::disk::vm_disk(&dev_home).map(|(alloc, _)| alloc) } else { None };
                match node {
                    Some(n) => disk_node = Some((n, own, image)),
                    None => disk_node = None,
                }
                let total = match &disk_node {
                    Some((n, own, Some(img))) => Some(own + img.max(&n.fs_used)),
                    Some((n, own, None)) => Some(own + n.total()),
                    // A remote litek8s's disk is its nodes' (the App's).
                    None if remote.is_none() && home.is_dir() => {
                        let h = home.clone();
                        tokio::task::spawn_blocking(move || crate::dev::data_size(&h)).await.ok()
                    }
                    None => None,
                };
                if let Some(n) = total {
                    disk = Some((n, Instant::now(), name.clone()));
                }
            }
            s.disk_used = disk.as_ref().filter(|(_, _, n)| *n == name).map(|(n, _, _)| *n);
            // The VM's data disk: cheap (one stat), every sample.
            if remote.is_none() && cfg!(target_os = "macos") {
                s.vm_disk = crate::dev::disk::vm_disk(&dev_home);
            }
            s.disk_node = disk_node.clone();
            s.disk_free = crate::dev::disk::free_space(if home.is_dir() { &home } else if dev_home.is_dir() { &dev_home } else { std::path::Path::new("/") });
            s.contexts = super::ctx::detect(&cluster, state.as_ref().map(|st| st.port));
            // Where the memory goes: only while it is on screen.
            if every == VISIBLE {
                (s.memory, s.cpu_sample) = match (&remote, &state) {
                    // Every node, in one request each (the API server asks
                    // its nodes in parallel); the App adds them up or picks one.
                    (Some(ep), _) => {
                        let (memory, cpu) = tokio::join!(all_nodes(ep, crate::kube::server::MEMORY_PATH, 5), all_nodes(ep, crate::kube::server::CPU_PATH, 5));
                        let mut r = super::app::NodeReports::default();
                        if let Some((m, e)) = memory {
                            r.memory = m;
                            r.errors = e;
                        }
                        if let Some((c, _)) = cpu {
                            r.cpu = c;
                        }
                        if let Some((d, e)) = &node_disks {
                            r.disk = d.clone();
                            for (n, why) in e {
                                if !r.errors.iter().any(|(x, _)| x == n) {
                                    r.errors.push((n.clone(), why.clone()));
                                }
                            }
                        }
                        s.nodes = Some(r);
                        (None, None)
                    }
                    (None, Some(_)) => crate::dev::resources(&name).await,
                    (None, None) => (None, None),
                };
            }
            let generation = state.as_ref().map(|state| state.started_unix_ms).unwrap_or(0);
            if remote_litek8s || state.is_some() {
                if let Some((key, started, at, result)) = &last_security
                    && key == &name && *started == generation && at.elapsed() < Duration::from_secs(10)
                {
                    s.security = Some(result.clone());
                } else {
                    let endpoint = remote.clone().or_else(|| state.as_ref().and_then(|state| crate::dev::security_endpoint(state).ok()));
                    let report = match endpoint {
                        Some(endpoint) => security_sample(&endpoint).await,
                        None => SecuritySample::Unavailable,
                    };
                    last_security = Some((name.clone(), generation, Instant::now(), report.clone()));
                    s.security = Some(report);
                }
            }
            s.running = state;
            if tx.send(Msg::Home(Box::new(s))).is_err() {
                return;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(every)) => {}
                _ = wake.notified() => {}
            }
        }
    })
}

/// The API server's gitVersion (`v1.35.0+k3s1`).
async fn version(ep: &super::client::Endpoint) -> Option<String> {
    let (status, v) = get(ep, "/version", 5).await.ok()?;
    (status == 200).then(|| v["gitVersion"].as_str().unwrap_or_default().to_string())
}

/// A GET's status and JSON body (`null` when it is not JSON).
async fn get(ep: &super::client::Endpoint, path: &str, secs: u64) -> anyhow::Result<(u16, serde_json::Value)> {
    use http_body_util::BodyExt;
    let resp = tokio::time::timeout(Duration::from_secs(secs), ep.send(hyper::Method::GET, path, None, Vec::new())).await??;
    let status = resp.status().as_u16();
    let data = tokio::time::timeout(Duration::from_secs(secs), resp.into_body().collect()).await??.to_bytes();
    Ok((status, serde_json::from_slice(&data).unwrap_or(serde_json::Value::Null)))
}

/// Seconds between lists of the Node objects (they change rarely, and
/// carry their image lists) and between walks of the kubelets' stats.
const NODES_EVERY: u64 = 30;
const DISK_EVERY: u64 = 30;

/// A cluster that is not litek8s: its Nodes every 30 s; while Home is on
/// screen, their use from `metrics.k8s.io` every sample and their root
/// filesystems from the kubelets' `/stats/summary` every 30 s (not again
/// once refused: RBAC does not change under a running UI often).
async fn sample_generic(ep: &super::client::Endpoint, g: &mut super::generic::Cluster, visible: bool, nodes_at: &mut Option<Instant>, (disk_at, refused): (&mut Option<Instant>, &mut bool)) {
    use super::generic::{self, Source};
    if nodes_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(NODES_EVERY)) {
        if let Ok((200, list)) = get(ep, "/api/v1/nodes", 15).await {
            let mut fresh = generic::nodes(&list);
            // Keep the last use and disk of nodes still there.
            for n in &mut fresh {
                if let Some(old) = g.nodes.iter().find(|o| o.name == n.name) {
                    (n.cpu_used, n.mem_used, n.fs) = (old.cpu_used, old.mem_used, old.fs);
                }
            }
            g.nodes = fresh;
            *nodes_at = Some(Instant::now());
        }
    }
    if !visible {
        return;
    }
    match get(ep, "/apis/metrics.k8s.io/v1beta1/nodes", 5).await {
        Ok((200, list)) => {
            generic::apply_metrics(&mut g.nodes, &list);
            g.metrics = Source::Served;
        }
        Ok((status, v)) => {
            generic::apply_metrics(&mut g.nodes, &serde_json::Value::Null);
            g.metrics = Source::Missing(generic::missing("metrics.k8s.io", status, v["message"].as_str().unwrap_or_default()));
        }
        // Unreachable for a moment: keep the last figures.
        Err(_) => {}
    }
    if *refused || g.nodes.is_empty() || disk_at.is_some_and(|at| at.elapsed() < Duration::from_secs(DISK_EVERY)) {
        return;
    }
    *disk_at = Some(Instant::now());
    let asks = g.nodes.iter().map(|n| {
        let path = format!("/api/v1/nodes/{}/proxy/stats/summary", super::client::enc(&n.name));
        async move { get(ep, &path, 5).await }
    });
    let answers = futures_util::future::join_all(asks).await;
    let mut any = false;
    for (n, a) in g.nodes.iter_mut().zip(answers) {
        match a {
            Ok((200, v)) => {
                n.fs = generic::summary_fs(&v);
                any |= n.fs.is_some();
            }
            Ok((403, v)) => {
                *refused = true;
                g.disk = Source::Missing(generic::missing("kubelet stats", 403, v["message"].as_str().unwrap_or_default()));
                return;
            }
            _ => n.fs = None,
        }
    }
    g.disk = if any { Source::Served } else { Source::Missing("kubelet stats unavailable".into()) };
}

/// Prefer kubelet filesystem totals while retaining native category sizes.
/// Keep the native totals on an older worker or when node proxy reads are denied.
async fn refresh_filesystems(ep: &super::client::Endpoint, reports: &mut [crate::dev::disk::NodeDisk]) -> bool {
    use futures_util::{stream, StreamExt};
    let asks = reports.iter().enumerate().map(|(i, d)| {
        let path = format!("/api/v1/nodes/{}/proxy/stats/summary", super::client::enc(&d.node));
        async move { (i, get(ep, &path, 5).await) }
    }).collect::<Vec<_>>();
    let mut reads = stream::iter(asks).buffer_unordered(8);
    let mut denied = false;
    while let Some((i, reply)) = reads.next().await {
        match reply {
            Ok((200, summary)) => apply_filesystem(&mut reports[i], &summary),
            Ok((403, _)) => denied = true,
            _ => {}
        }
    }
    denied
}

fn apply_filesystem(report: &mut crate::dev::disk::NodeDisk, summary: &serde_json::Value) {
    if summary["node"]["nodeName"] == report.node
        && let Some((used, size)) = super::generic::summary_fs(summary)
        && used <= size
    {
        (report.fs_used, report.fs_size) = (used, size);
    }
}

#[test]
fn kubelet_filesystem_preserves_native_accounting() {
    let mut d = crate::dev::disk::NodeDisk { node: "one".into(), logs: 20, fs_size: 50, ..Default::default() };
    for (name, used) in [("other", 40), ("one", 101), ("one", 32)] {
        let summary = serde_json::json!({"node":{"nodeName":name,"fs":{"capacityBytes":100,"usedBytes":used}}});
        apply_filesystem(&mut d, &summary);
        assert_eq!((d.fs_used,d.fs_size), if used == 32 { (32,100) } else { (0,50) });
        assert_eq!(d.logs, 20);
    }
}

/// Nodes' reports, and the nodes that gave none (with why).
type Reports<T> = (Vec<T>, Vec<(String, String)>);

/// Every node's report at `path` (`?node=*`): the reports, and the nodes
/// that could not give one. An API server from before per-node reports
/// answers with its own node only.
async fn all_nodes<T: serde::de::DeserializeOwned>(ep: &super::client::Endpoint, path: &str, secs: u64) -> Option<Reports<T>> {
    let v = tokio::time::timeout(Duration::from_secs(secs), ep.json(hyper::Method::GET, &format!("{path}?node=*"), None)).await.ok()?.ok()?;
    let items = match v {
        serde_json::Value::Array(items) => items,
        one => vec![one],
    };
    let (mut ok, mut failed) = (Vec::new(), Vec::new());
    for item in items {
        match item.get("error").and_then(|e| e.as_str()) {
            Some(e) => failed.push((item.get("node").and_then(|n| n.as_str()).unwrap_or_default().to_string(), e.to_string())),
            None => ok.extend(serde_json::from_value::<T>(item).ok()),
        }
    }
    Some((ok, failed))
}

async fn security_sample(endpoint: &super::client::Endpoint) -> SecuritySample {
    use http_body_util::BodyExt;
    use serde_json::Value;
    let read = async {
        let resp = endpoint.send(hyper::Method::GET, "/litek8s/v1/security", None, Vec::new()).await?;
        if matches!(resp.status(), hyper::StatusCode::FORBIDDEN | hyper::StatusCode::UNAUTHORIZED) {
            return anyhow::Ok(SecuritySample::Forbidden);
        }
        anyhow::ensure!(resp.status().is_success());
        let body = http_body_util::Limited::new(resp.into_body(), 128 * 1024).collect().await
            .map_err(|error| anyhow::anyhow!("read security status: {error}"))?;
        let value: Value = serde_json::from_slice(&body.to_bytes())?;
        let mut details = Vec::new();
        let mut count = 0;
        let mut collect = |name: &str, warning: &Value| {
            if let (Some(reason), Some(message), Some(remediation)) = (
                warning["reason"].as_str(), warning["message"].as_str(), warning["remediation"].as_str(),
            ) {
                let scope = if name.is_empty() { String::new() } else { format!("{name} · ") };
                details.push(format!("{scope}{reason} — {message} {remediation}"));
                count += 1;
            }
        };
        if let Some(members) = value["members"].as_array().filter(|members| !members.is_empty()) {
            for member in members.iter().filter(|member| member["available"] == true) {
                for warning in member["status"]["warnings"].as_array().into_iter().flatten() {
                    collect(member["name"].as_str().unwrap_or_default(), warning);
                }
            }
            for member in members.iter().filter(|member| member["available"] != true) {
                details.push(format!("{} · status unavailable", member["name"].as_str().unwrap_or("API server")));
            }
        } else {
            let warnings = value["warnings"].as_array().ok_or_else(|| anyhow::anyhow!("security status is missing warnings"))?;
            for warning in warnings {
                collect("", warning);
            }
        }
        anyhow::Ok(SecuritySample::Active(details, count))
    };
    tokio::time::timeout(Duration::from_secs(3), read).await.ok().and_then(Result::ok).unwrap_or(SecuritySample::Unavailable)
}

/// The local cluster's node's disk, from its API server.
async fn local_disk(state: &crate::dev::DevState) -> Option<crate::dev::disk::NodeDisk> {
    let (status, body) = tokio::time::timeout(Duration::from_secs(60), crate::dev::http(state, hyper::Method::GET, crate::kube::server::DISK_PATH, None)).await.ok()?.ok()?;
    if !status.is_success() {
        return None;
    }
    serde_json::from_slice(&body).ok()
}
