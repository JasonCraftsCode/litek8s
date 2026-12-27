//! The node agent's part of observability: sample this node every interval
//! and send the samples to the API server ([`crate::obs::node`]), keep the
//! log archive within its limits, and answer log searches
//! ([`crate::obs::logs`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Weak};
use std::time::Duration;

use futures_util::StreamExt;
use hyper::body::Bytes;

use super::protocol::{Frame, Message};
use super::runtime::{LogOptions, PodRuntime};
use super::{Agent, Link, finish};
use crate::obs::ObsSettings;
use crate::obs::logs::{Compiled, Follower, LogLine, LogQuery, Source, merge, normalize_ts};
use crate::obs::node::{ClaimRef, Collector, ContainerRef, PodRef, SeriesIds};

/// Every (re)connection's `Welcome` says whether to send metrics; the
/// sampler runs once per agent, following the current connection.
pub(super) fn configure<R: PodRuntime>(agent: &Arc<Agent<R>>, settings: Option<ObsSettings>) {
    let mut obs = agent.obs.lock().unwrap();
    obs.0 = settings.clone();
    match (settings, &obs.1) {
        (Some(_), None) => obs.1 = Some(tokio::spawn(sample_loop(agent.clone()))),
        (None, Some(task)) => {
            task.abort();
            obs.1 = None;
        }
        _ => {}
    }
}

fn settings<R: PodRuntime>(agent: &Agent<R>) -> Option<ObsSettings> {
    agent.obs.lock().unwrap().0.clone()
}

/// What the sampler needs to know about the pods running here.
async fn pods<R: PodRuntime>(agent: &Arc<Agent<R>>) -> Vec<PodRef> {
    let views: Vec<(String, super::PodView)> = agent.views.lock().unwrap().iter().map(|(u, v)| (u.clone(), v.clone())).collect();
    let rt = agent.runtime();
    let mut out = Vec::with_capacity(views.len());
    for (uid, v) in views {
        let mut containers = Vec::new();
        for (name, (id, _)) in &v.containers {
            let Some(id) = id else { continue };
            let cgroup = rt.container_cgroup(id);
            let runtime_stats = if cgroup.is_none() { rt.stats(id).await.ok().flatten() } else { None };
            containers.push(ContainerRef { name: name.clone(), image: v.images.get(name).cloned().unwrap_or_default(), cgroup, runtime_stats });
        }
        let host_if = v.sandbox.as_deref().and_then(|s| rt.sandbox_netdev(s));
        out.push(PodRef { namespace: v.namespace, name: v.name, uid, containers, host_if });
    }
    out
}

async fn sample_loop<R: PodRuntime>(agent: Arc<Agent<R>>) {
    let root = agent.config().root_dir.clone();
    let node = agent.config().node_name.clone();
    let mut collector = Some(Collector::new(&node, &root));
    let mut ids = SeriesIds::default();
    let mut last_link = Weak::<Link>::new();
    let mut last_sweep: Option<std::time::Instant> = None;
    loop {
        let Some(s) = settings(&agent) else { return };
        let interval = Duration::from_millis(s.interval_ms.max(1000));
        // Sample on the interval's grid, so timestamps are regular (they
        // then compress to a bit each).
        let now = crate::obs::tsdb::now_ms();
        let next = (now / interval.as_millis() as i64 + 1) * interval.as_millis() as i64;
        tokio::time::sleep(Duration::from_millis((next - now) as u64)).await;
        if agent.link().is_none() {
            continue;
        }
        let pods = pods(&agent).await;
        let claims: Vec<ClaimRef> = agent.claims.lock().unwrap().values().flatten().cloned().collect();
        let runtime = agent.clone();
        let Some(mut c) = collector.take() else { return };
        let Ok((c, samples)) = tokio::task::spawn_blocking(move || {
            let mut samples = c.sample(&pods, &claims);
            c.microvm_metrics(&runtime.rt.microvm_cgroups(), &mut samples);
            (c, samples)
        })
        .await
        else {
            return;
        };
        collector = Some(c);
        let mut samples = samples;
        if let Some(overlay) = &agent.overlay {
            samples.extend(overlay.metrics(&node));
        }
        // Sampling may span a reconnect. Send on the current session and
        // retain only its identity between samples.
        let Some(link) = agent.link() else { continue };
        let current = Arc::downgrade(&link);
        if !last_link.ptr_eq(&current) {
            ids.reset_sent();
            last_link = current;
        }
        let (series, values) = ids.encode(samples);
        let _ = link.send(Message::Metrics { ts: next, series, values }).await;
        drop(link);

        if last_sweep.is_none_or(|t| t.elapsed() > Duration::from_secs(600)) {
            last_sweep = Some(std::time::Instant::now());
            let archive = root.join("logs");
            let (retention, max) = (Duration::from_secs(s.log_retention_secs), s.log_max_bytes);
            let _ = tokio::task::spawn_blocking(move || crate::obs::logs::sweep(&archive, retention, max)).await;
        }
    }
}

/// A container the query wants, and where its logs are.
struct Live {
    source: Source,
    /// The runtime keeps no files we can read (Docker): its log API.
    runtime_id: Option<String>,
}

fn live_sources<R: PodRuntime>(agent: &Agent<R>, q: &Compiled) -> Vec<Live> {
    let views: Vec<super::PodView> = agent.views.lock().unwrap().values().cloned().collect();
    let rt = agent.runtime();
    let mut out = Vec::new();
    for v in views {
        for (container, (current, previous)) in &v.containers {
            if !q.wants(&v.namespace, &v.name, container, &v.labels) {
                continue;
            }
            for (id, live) in [(previous, false), (current, true)] {
                let Some(id) = id else { continue };
                let files = rt.log_files(id);
                let runtime_id = files.is_empty().then(|| id.clone());
                // A terminal pod still exposes its history. Opening a runtime
                // follow on it would return EOF on every poll.
                let live = live && !(v.terminal && runtime_id.is_some());
                let source = Source { namespace: v.namespace.clone(), pod: v.name.clone(), container: container.clone(), labels: v.labels.clone(), files, live };
                out.push(Live { source, runtime_id });
            }
        }
    }
    out
}

/// Lines from a runtime's log API (`<RFC 3339 time> <text>` with
/// timestamps on).
async fn runtime_lines<R: PodRuntime>(agent: &Agent<R>, id: &str, src: &Source, q: &Compiled, node: &str) -> VecDeque<LogLine> {
    let since = q.q.since_ms.map(|ms| ((crate::obs::tsdb::now_ms() - ms) / 1000).max(1));
    let mut logs = agent.runtime().logs(id, LogOptions { follow: false, tail_lines: None, timestamps: true, since_seconds: since });
    let mut out = VecDeque::new();
    let mut pending: Vec<u8> = Vec::new();
    while let Some(Ok((channel, bytes))) = logs.next().await {
        pending.extend_from_slice(&bytes);
        while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&line[..line.len() - 1]).to_string();
            let Some((ts, rest)) = text.split_once(' ') else { continue };
            let Some(ts) = normalize_ts(ts) else { continue };
            if !q.wants_line(&ts, rest) {
                continue;
            }
            if out.len() == q.limit {
                out.pop_front();
            }
            out.push_back(LogLine {
                ts,
                namespace: src.namespace.clone(),
                pod: src.pod.clone(),
                container: src.container.clone(),
                node: node.to_string(),
                stream: if channel == 2 { "stderr" } else { "stdout" }.into(),
                line: rest.to_string(),
            });
        }
    }
    out
}

async fn send_lines(link: &Link, stream: u32, lines: &[LogLine]) -> bool {
    let mut buf = Vec::new();
    for l in lines {
        if serde_json::to_writer(&mut buf, l).is_err() {
            continue;
        }
        buf.push(b'\n');
        if buf.len() > 64 * 1024 {
            if link.tx.send(Frame::Data { stream, channel: 1, bytes: Bytes::from(std::mem::take(&mut buf)) }).await.is_err() {
                return false;
            }
        }
    }
    buf.is_empty() || link.tx.send(Frame::Data { stream, channel: 1, bytes: Bytes::from(buf) }).await.is_ok()
}

/// This node's CPU counters, memory or disk (cached: a walk at most once a
/// minute), measured only when asked (the UI's Home, while on screen).
pub(super) async fn machine_report<R: PodRuntime>(agent: Arc<Agent<R>>, link: Arc<Link>, stream: u32, what: String) {
    let node = agent.config().node_name.clone();
    let value = match what.as_str() {
        "cpu" => tokio::task::spawn_blocking(move || serde_json::to_vec(&crate::dev::cpu::this_node(&node))).await.ok(),
        "memory" => tokio::task::spawn_blocking(move || serde_json::to_vec(&crate::dev::memory::this_node(&node))).await.ok(),
        "disk" => Some(serde_json::to_vec(&crate::dev::disk::cached(agent.config().root_dir.clone(), node).await)),
        other => return finish(&link, stream, None, Some(format!("no machine report {other:?}"))).await,
    };
    match value {
        Some(Ok(bytes)) => {
            if link.tx.send(Frame::Data { stream, channel: 1, bytes: Bytes::from(bytes) }).await.is_ok() {
                finish(&link, stream, None, None).await;
            }
        }
        _ => finish(&link, stream, None, Some(format!("could not measure {what}"))).await,
    }
}

/// The stream task can itself be aborted when the client disconnects.
#[derive(Default)]
struct RuntimeFollowers {
    // An exited container can stay in a running pod's view. Remember EOF
    // without retaining the task or reopening its log on every tick.
    tasks: HashMap<String, Option<tokio::task::JoinHandle<()>>>,
}

impl RuntimeFollowers {
    fn reap(&mut self, active: &HashSet<&str>) {
        self.tasks.retain(|id, task| {
            if !active.contains(id.as_str()) {
                if let Some(task) = task {
                    task.abort();
                }
                return false;
            }
            if task.as_ref().is_some_and(|t| t.is_finished()) {
                *task = None;
            }
            true
        });
    }

    fn follow(&mut self, id: String, spawn: impl FnOnce(&str) -> tokio::task::JoinHandle<()>) {
        self.tasks.entry(id).or_insert_with_key(|id| Some(spawn(id)));
    }
}

impl Drop for RuntimeFollowers {
    fn drop(&mut self) {
        for task in self.tasks.values().flatten() {
            task.abort();
        }
    }
}

#[tokio::test]
async fn runtime_followers_remember_eof_until_removed_and_abort_quiet_tasks() {
    let mut followers = RuntimeFollowers::default();
    followers.follow("done".into(), |_| tokio::spawn(async {}));
    let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(1);
    followers.follow("quiet".into(), |_| tokio::spawn(async move { rx.recv().await; }));
    tokio::time::timeout(Duration::from_secs(1), async {
        while !followers.tasks["done"].as_ref().unwrap().is_finished() {
            tokio::task::yield_now().await;
        }
        for _ in 0..2 {
            followers.reap(&HashSet::from(["done", "quiet"]));
            followers.follow("done".into(), |_| panic!("reopened an exited container"));
            assert!(followers.tasks["done"].is_none());
        }
        followers.reap(&HashSet::from(["quiet"]));
        assert_eq!(followers.tasks.len(), 1);
        assert!(followers.tasks["quiet"].is_some());
        drop(followers);
        tx.closed().await;
    }).await.unwrap();
}

pub(super) async fn log_query_stream<R: PodRuntime>(agent: Arc<Agent<R>>, link: Arc<Link>, stream: u32, query: LogQuery) {
    let q = match Compiled::new(query) {
        Ok(q) => Arc::new(q),
        Err(e) => return finish(&link, stream, None, Some(format!("{e:#}"))).await,
    };
    let node = agent.config().node_name.clone();
    let archive = agent.config().root_dir.join("logs");
    let live = live_sources(&agent, &q);
    let (files, runtime): (Vec<Live>, Vec<Live>) = live.into_iter().partition(|l| l.runtime_id.is_none());
    let file_sources: Vec<Source> = files.into_iter().map(|l| l.source).collect();
    let history = {
        let (q, node, sources) = (q.clone(), node.clone(), file_sources.clone());
        tokio::task::spawn_blocking(move || {
            let mut parts: Vec<VecDeque<LogLine>> = sources.iter().map(|s| s.search(&q, &node)).collect();
            if !q.q.live_only {
                for s in crate::obs::logs::archived(&archive) {
                    if q.wants(&s.namespace, &s.pod, &s.container, &s.labels) {
                        parts.push(s.search(&q, &node));
                    }
                }
            }
            parts
        })
        .await
        .unwrap_or_default()
    };
    let mut parts = history;
    for r in runtime {
        if let Some(id) = r.runtime_id {
            parts.push(runtime_lines(&agent, &id, &r.source, &q, &node).await);
        }
    }
    if !send_lines(&link, stream, &merge(parts, q.limit)).await {
        return;
    }
    if !q.q.follow {
        return finish(&link, stream, None, None).await;
    }
    // Follow: tail files; runtime-only containers through their log API.
    let mut follower = Follower::default();
    follower.start(&file_sources);
    drop(file_sources);
    let (tx, mut rx) = tokio::sync::mpsc::channel::<LogLine>(1024);
    let mut followers = RuntimeFollowers::default();
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let live = live_sources(&agent, &q);
                followers.reap(&live.iter().filter_map(|l| l.runtime_id.as_deref()).collect());
                let mut sources = Vec::new();
                for l in live {
                    match l.runtime_id {
                        None => sources.push(l.source),
                        Some(id) if l.source.live => {
                            followers.follow(id, |id| {
                                tokio::spawn(follow_runtime(agent.clone(), id.to_owned(), l.source, q.clone(), node.clone(), tx.clone()))
                            });
                        }
                        Some(_) => {}
                    }
                }
                let (q2, node2) = (q.clone(), node.clone());
                let Ok((f, lines)) = tokio::task::spawn_blocking(move || {
                    let lines = follower.poll(&sources, &q2, &node2);
                    (follower, lines)
                }).await else { break };
                follower = f;
                if !send_lines(&link, stream, &lines).await {
                    break;
                }
            }
            Some(line) = rx.recv() => {
                if !send_lines(&link, stream, &[line]).await {
                    break;
                }
            }
        }
    }
}

async fn follow_runtime<R: PodRuntime>(agent: Arc<Agent<R>>, id: String, src: Source, q: Arc<Compiled>, node: String, tx: tokio::sync::mpsc::Sender<LogLine>) {
    let mut logs = agent.runtime().logs(&id, LogOptions { follow: true, tail_lines: Some(0), timestamps: true, since_seconds: None });
    let mut pending: Vec<u8> = Vec::new();
    while let Some(Ok((channel, bytes))) = logs.next().await {
        pending.extend_from_slice(&bytes);
        while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&line[..line.len() - 1]).to_string();
            let Some((ts, rest)) = text.split_once(' ') else { continue };
            let Some(ts) = normalize_ts(ts) else { continue };
            if !q.grep_matches(rest) {
                continue;
            }
            let l = LogLine {
                ts,
                namespace: src.namespace.clone(),
                pod: src.pod.clone(),
                container: src.container.clone(),
                node: node.clone(),
                stream: if channel == 2 { "stderr" } else { "stdout" }.into(),
                line: rest.to_string(),
            };
            if tx.send(l).await.is_err() {
                return;
            }
        }
    }
}

/// Only use the sandbox's private loopback. In particular, a runtime
/// without network namespace support cannot fall back to dialing a Pod IP.
pub(super) async fn rollout_sample<R: PodRuntime>(
    agent: Arc<Agent<R>>, link: Arc<Link>, stream: u32, uid: String, port: u16, signal: crate::obs::application::Signal,
) {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let sample = async {
        let _slot = SLOTS.acquire().await.ok()?;
        let sandbox = agent.views.lock().unwrap().get(&uid)?.sandbox.clone()?;
        let check = || super::check_port_forward_sandbox(&agent, &uid, &sandbox);
        check().await.ok()?;
        let socket = agent.rt.connect(&sandbox, port).await.ok()??;
        let value = read_application(socket, &signal).await?;
        check().await.ok()?;
        serde_json::to_vec(&value).ok()
    };
    if let Ok(Some(bytes)) = tokio::time::timeout(Duration::from_secs(2), sample).await {
        if link.tx.send(Frame::Data { stream, channel: 1, bytes: Bytes::from(bytes) }).await.is_ok() {
            finish(&link, stream, None, None).await;
        }
    } else {
        finish(&link, stream, None, Some("application sample unavailable".into())).await;
    }
}

async fn read_application(
    socket: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    signal: &crate::obs::application::Signal,
) -> Option<crate::obs::application::Reading> {
    use crate::obs::application::MAX_BYTES;
    use http_body_util::{BodyExt, Empty, Limited};
    use hyper::client::conn::http1;
    let (mut client, connection) = http1::Builder::new().max_buf_size(8192)
        .handshake(hyper_util::rt::TokioIo::new(socket)).await.ok()?;
    let request = hyper::Request::get("/metrics").header("Host", "localhost")
        .header("Connection", "close").body(Empty::<Bytes>::new()).ok()?;
    // Drive the connection in this task so cancellation also closes the
    // socket. Never follow redirects or decompress a response.
    let read = async {
        let response = client.send_request(request).await.ok()?;
        if response.status() != hyper::StatusCode::OK || response.headers().contains_key("content-encoding") {
            return None;
        }
        let body = Limited::new(response.into_body(), MAX_BYTES).collect().await.ok()?.to_bytes();
        signal.parse(&body)
    };
    tokio::pin!(read);
    tokio::select! {
        result = &mut read => result,
        _ = connection => read.await,
    }
}

#[tokio::test]
async fn application_scrape_is_fixed_bounded_and_never_redirects() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use crate::obs::application::{Reading, Signal};
    for (head, expected) in [
        ("200 OK\r\nContent-Length: 8", Some(Reading::Gauge(4.))),
        ("302 Found\r\nLocation: http://localhost/", None),
        ("200 OK\r\nContent-Encoding: gzip", None),
        ("200 OK\r\nContent-Length: 65537", None),
    ] {
        let (client, mut server) = tokio::io::duplex(1024);
        let signal = Signal { metric: "queue".into(), total: None, bucket_le: None };
        let respond = async move {
            let mut buf = [0; 256];
            let n = server.read(&mut buf).await.unwrap();
            assert!(buf[..n].starts_with(b"GET /metrics HTTP/1.1\r\n"));
            server.write_all(format!("HTTP/1.1 {head}\r\n\r\nqueue 4\n").as_bytes()).await.unwrap();
        };
        let (_, got) = tokio::join!(respond, read_application(client, &signal));
        assert_eq!(got, expected);
    }
}
