//! The Docker Engine API side: containers, images and volumes kept current
//! from the engine's event stream (no polling), actions, and logs.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use hyper::Method;
use serde_json::Value;
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedSender;

use super::app::{ContainerOp, Msg};
use super::client::{Endpoint, Lines, enc};
use super::model;

/// While the Containers view is shown, compose projects' use against their
/// budgets is sampled every 2 s (litek8s's Docker API only).
#[derive(Clone, Default)]
pub struct Budgets {
    pub visible: Arc<AtomicBool>,
    pub wake: Arc<Notify>,
}

const BUDGET_EVERY: Duration = Duration::from_secs(2);

/// Lists everything, then re-lists after engine events; `refresh` forces
/// a re-list.
pub fn spawn(ep: Endpoint, tx: UnboundedSender<Msg>, refresh: Arc<Notify>, budgets: Budgets) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut backoff = Duration::from_secs(1);
        loop {
            match ep.json(Method::GET, "/info", None).await {
                Ok(info) => {
                    backoff = Duration::from_secs(1);
                    let version = ep.json(Method::GET, "/version", None).await.unwrap_or(Value::Null);
                    let _ = tx.send(Msg::DockerInfo {
                        version: format!("API {}", version["Version"].as_str().or(info["ServerVersion"].as_str()).unwrap_or("?")),
                        cpus: info["NCPU"].as_u64(),
                        memory: info["MemTotal"].as_u64(),
                        os: info["Architecture"].as_str().unwrap_or_default().to_string(),
                    });
                }
                Err(e) => {
                    if tx.send(Msg::DockerDown(format!("{e:#}"))).is_err() {
                        return;
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(backoff) => {}
                        _ = refresh.notified() => {}
                    }
                    backoff = (backoff * 2).min(Duration::from_secs(10));
                    continue;
                }
            }
            // Subscribe before listing so nothing between the two is missed.
            let filters = enc(r#"{"type":["container","image","volume"]}"#);
            let events = ep.send(Method::GET, &format!("/events?filters={filters}"), None, Vec::new()).await;
            if list_all(&ep, &tx, true).await.is_err() {
                continue;
            }
            let Ok(events) = events else { continue };
            let mut lines = Lines::new(events.into_body());
            // Re-list shortly after a burst of events; sizes (system df walks
            // directories) at most every 2 s, and only after events that
            // change them.
            let mut list_at: Option<Instant> = None;
            let mut sizes_at: Option<Instant> = None;
            let mut last_sizes = Instant::now();
            // Engines without budgets (Docker, OrbStack) are not asked again.
            let mut has_budgets = project_use(&ep, &tx).await;
            let mut budget_at = Instant::now() + BUDGET_EVERY;
            loop {
                let sample = has_budgets && budgets.visible.load(Ordering::Relaxed);
                let next = [list_at, sizes_at, sample.then_some(budget_at)].into_iter().flatten().min();
                tokio::select! {
                    line = lines.next() => match line {
                        Some(l) => {
                            let soon = Instant::now() + Duration::from_millis(150);
                            list_at.get_or_insert(soon);
                            if let Ok(ev) = serde_json::from_slice::<Value>(&l) {
                                let a = ev["Action"].as_str().unwrap_or_default();
                                if a == "oom" {
                                    let attrs = &ev["Actor"]["Attributes"];
                                    let s = |k: &str| attrs[k].as_str().unwrap_or_default().to_string();
                                    let _ = tx.send(Msg::Oom { name: s("name"), project: attrs["com.docker.compose.project"].as_str().map(str::to_string), scope: s("litek8s.oom"), memory: s("litek8s.project.memory") });
                                }
                                if matches!(a, "destroy" | "delete" | "create" | "die" | "pull" | "tag" | "untag" | "prune" | "load" | "import" | "mount" | "unmount") {
                                    sizes_at.get_or_insert(soon.max(last_sizes + Duration::from_secs(2)));
                                }
                            }
                        }
                        None => break,
                    },
                    _ = tokio::time::sleep_until(next.unwrap_or_else(Instant::now).into()), if next.is_some() => {
                        let now = Instant::now();
                        if list_at.is_some_and(|t| t <= now) {
                            list_at = None;
                            if list_all(&ep, &tx, false).await.is_err() {
                                break;
                            }
                        }
                        if sizes_at.is_some_and(|t| t <= now) {
                            sizes_at = None;
                            last_sizes = now;
                            sizes(&ep, &tx).await;
                        }
                        if sample && budget_at <= now {
                            budget_at = now + BUDGET_EVERY;
                            has_budgets = project_use(&ep, &tx).await;
                        }
                    }
                    _ = budgets.wake.notified() => {
                        budget_at = Instant::now();
                    }
                    _ = refresh.notified() => {
                        let _ = list_all(&ep, &tx, true).await;
                        last_sizes = Instant::now();
                    }
                }
            }
        }
    })
}

/// Compose projects' use and budgets; false when the engine has none.
async fn project_use(ep: &Endpoint, tx: &UnboundedSender<Msg>) -> bool {
    match ep.json(Method::GET, "/litek8s/v1/docker/projects", None).await {
        Ok(v) => {
            let (projects, oom_killed) = model::projects(&v);
            let _ = tx.send(Msg::Projects { at: Instant::now(), projects, oom_killed });
            true
        }
        Err(_) => false,
    }
}

async fn list_all(ep: &Endpoint, tx: &UnboundedSender<Msg>, with_sizes: bool) -> Result<()> {
    let containers = ep.json(Method::GET, "/containers/json?all=1", None).await?;
    let _ = tx.send(Msg::Containers(model::containers(&containers)));
    project_use(ep, tx).await;
    let images = ep.json(Method::GET, "/images/json", None).await?;
    let _ = tx.send(Msg::Images(model::images(&images)));
    let volumes = ep.json(Method::GET, "/volumes", None).await?;
    let _ = tx.send(Msg::Volumes(model::volumes(&volumes)));
    if with_sizes {
        sizes(ep, tx).await;
    }
    Ok(())
}

async fn sizes(ep: &Endpoint, tx: &UnboundedSender<Msg>) {
    if let Ok(df) = ep.json(Method::GET, "/system/df", None).await {
        let _ = tx.send(Msg::Disk(model::disk_usage(&df)));
    }
}

pub async fn containers(ep: &Endpoint, op: &ContainerOp, ids: &[String]) -> Result<String> {
    let mut failed = Vec::new();
    for id in ids {
        let r = match op {
            ContainerOp::Start => ep.json(Method::POST, &format!("/containers/{id}/start"), None).await,
            ContainerOp::Stop => ep.json(Method::POST, &format!("/containers/{id}/stop"), None).await,
            ContainerOp::Restart => ep.json(Method::POST, &format!("/containers/{id}/restart"), None).await,
            ContainerOp::Remove => ep.json(Method::DELETE, &format!("/containers/{id}?force=1"), None).await,
        };
        if let Err(e) = r {
            failed.push(format!("{}: {e:#}", &id[..id.len().min(12)]));
        }
    }
    if !failed.is_empty() {
        bail!("{} failed: {}", op.verb(), failed.join("; "));
    }
    Ok(format!("{} {} container(s): done", op.verb(), ids.len()))
}

pub async fn remove_images(ep: &Endpoint, ids: &[String]) -> Result<String> {
    let mut failed = Vec::new();
    for id in ids {
        if let Err(e) = ep.json(Method::DELETE, &format!("/images/{}", enc(id)), None).await {
            failed.push(format!("{e:#}"));
        }
    }
    if !failed.is_empty() {
        bail!("{} of {} image(s) not removed: {}", failed.len(), ids.len(), failed.join("; "));
    }
    Ok(format!("removed {} image(s)", ids.len()))
}

pub async fn remove_volumes(ep: &Endpoint, names: &[String]) -> Result<String> {
    let mut failed = Vec::new();
    for n in names {
        if let Err(e) = ep.json(Method::DELETE, &format!("/volumes/{}", enc(n)), None).await {
            failed.push(format!("{n}: {e:#}"));
        }
    }
    if !failed.is_empty() {
        bail!("{} of {} volume(s) not removed: {}", failed.len(), names.len(), failed.join("; "));
    }
    Ok(format!("removed {} volume(s)", names.len()))
}

pub async fn prune_containers(ep: &Endpoint) -> Result<String> {
    let r = ep.json(Method::POST, "/containers/prune", None).await?;
    let n = r["ContainersDeleted"].as_array().map(Vec::len).unwrap_or(0);
    Ok(format!("removed {n} stopped container(s), {}", model::bytes(r["SpaceReclaimed"].as_u64().unwrap_or(0))))
}

pub async fn prune_build_cache(ep: &Endpoint) -> Result<String> {
    let r = ep.json(Method::POST, "/build/prune?all=1", None).await?;
    Ok(format!("build cache pruned, {}", model::bytes(r["SpaceReclaimed"].as_u64().unwrap_or(0))))
}

/// Follow a container's log (`docker logs -f --tail 1000`).
pub async fn logs(ep: Endpoint, id: String, log: u64, tx: UnboundedSender<Msg>) {
    let result: Result<()> = async {
        let inspect = ep.json(Method::GET, &format!("/containers/{id}/json"), None).await?;
        let tty = inspect.pointer("/Config/Tty").and_then(Value::as_bool).unwrap_or(false);
        let resp = ep.send(Method::GET, &format!("/containers/{id}/logs?follow=1&stdout=1&stderr=1&tail=1000"), None, Vec::new()).await?;
        if !resp.status().is_success() {
            bail!("logs: {}", resp.status());
        }
        pump_lines(Lines::new(resp.into_body()), !tty, log, &tx).await;
        Ok(())
    }
    .await;
    let _ = tx.send(Msg::LogEnd(log, result.err().map(|e| format!("{e:#}"))));
}

/// Read a log stream (Docker's multiplexed framing when `multiplexed`) and
/// send printable lines in batches.
pub async fn pump_lines(mut body: Lines, multiplexed: bool, id: u64, tx: &UnboundedSender<Msg>) {
    let mut demux = Demux::default();
    let mut text = Vec::new();
    loop {
        let Some(chunk) = body.chunk().await else { break };
        if multiplexed {
            demux.feed(&chunk, &mut text);
        } else {
            text.extend_from_slice(&chunk);
        }
        let mut lines = Vec::new();
        while let Some(pos) = text.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = text.drain(..=pos).collect();
            lines.push(printable(&line));
        }
        if !lines.is_empty() && tx.send(Msg::LogLines(id, lines)).is_err() {
            return;
        }
    }
    if !text.is_empty() {
        let _ = tx.send(Msg::LogLines(id, vec![printable(&text)]));
    }
}

pub use super::log_text::{Demux, printable};
