//! The node agent's part of observability: sample this node every interval
//! and send the samples to the API server ([`crate::obs::node`]), keep the
//! log archive within its limits, and answer log searches
//! ([`crate::obs::logs`]).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::Duration;

use futures_util::StreamExt;
use hyper::body::Bytes;

use super::protocol::{Frame, Message};
use super::runtime::{LogOptions, PodRuntime};
use super::{Agent, Link, finish};
use crate::obs::ObsSettings;
use crate::obs::logs::{Compiled, Follower, LogLine, LogQuery, MAX_LINE_BYTES, MAX_RECORD_BYTES, Newest, Source, normalize_ts};
use crate::obs::node::{Collector, ContainerRef, PodRef, SeriesIds};
use crate::obs::tsdb::Labels;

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
pub(super) async fn pods<R: PodRuntime>(agent: &Arc<Agent<R>>) -> Vec<PodRef> {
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

#[derive(Default)]
pub(super) struct MetricSender {
    ids: SeriesIds,
    last_link: Weak<Link>,
}

impl MetricSender {
    pub(super) async fn send(&mut self, link: Arc<Link>, ts: i64, samples: Vec<(Labels, f64)>) {
        let current = Arc::downgrade(&link);
        if !self.last_link.ptr_eq(&current) {
            self.ids.reset_sent();
            self.last_link = current;
        }
        // Even an empty batch marks the previous samples stale. It can
        // also retire IDs when the last pods disappear.
        let (series, values, retired) = self.ids.encode_with_retired(samples);
        if !link.send(Message::Metrics { ts, series, values, retired }).await {
            // The writer closed. Its ID map dies with the connection, so
            // reannounce labels on the next send without retrying retirements.
            self.ids.reset_sent();
        }
    }
}

#[tokio::test]
async fn metrics_reannounce_on_reconnect_and_send_empty_ticks() {
    let mut metrics = MetricSender::default();
    let sample = |i| (vec![("__name__".into(), format!("m{i}"))], 1.);
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let link = Arc::new(Link::new(tx));
    metrics.send(link.clone(), 1, vec![sample(0)]).await;
    assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::Metrics { series, .. }) if series.len() == 1));
    metrics.send(link.clone(), 2, vec![sample(0)]).await;
    assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::Metrics { series, .. }) if series.is_empty()));
    drop(link);
    assert!(rx.is_closed());

    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let link = Arc::new(Link::new(tx));
    metrics.send(link.clone(), 3, vec![sample(0)]).await;
    assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::Metrics { series, .. }) if series.len() == 1));
    drop(rx);
    metrics.send(link, 4, vec![sample(0), sample(1)]).await;

    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let link = Arc::new(Link::new(tx));
    metrics.send(link.clone(), 5, (0..128).map(sample).collect()).await;
    assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::Metrics { series, .. }) if series.len() == 128));

    metrics.send(link.clone(), 6, vec![]).await;
    assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::Metrics { series, values, retired, .. })
        if series.is_empty() && values.is_empty() && retired.len() == 128));
    metrics.send(link, 7, vec![]).await;
    assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::Metrics { series, values, retired, .. })
        if series.is_empty() && values.is_empty() && retired.is_empty()));
}

/// Count each verified CSI publish target once, even when Pods share a PVC.
pub(super) fn volume_manager_metrics<R: PodRuntime>(agent: &Agent<R>) -> Vec<(Labels, f64)> {
    let Some(csi) = &agent.csi else { return Vec::new() };
    let counts = csi.selinux_counts.lock().unwrap();
    csi.published_counts().into_iter().map(|(driver, count)| {
        let labels = vec![
            ("__name__".into(), "volume_manager_total_volumes".into()),
            ("plugin_name".into(), format!("kubernetes.io/csi:{driver}")),
            ("state".into(), "actual_state_of_world".into()),
        ];
        (labels, count as f64)
    }).chain(counts.iter().map(|(k,v)| (k.clone(), *v as f64))).collect()
}

async fn sample_loop<R: PodRuntime>(agent: Arc<Agent<R>>) {
    let root = agent.config().root_dir.clone();
    let node = agent.config().node_name.clone();
    let mut collector = Collector::new(&node, &root);
    collector.volume_stats = agent.volume_stats.clone();
    let mut collector = Some(collector);
    let mut metrics = MetricSender::default();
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
        let claims = agent.metric_claims();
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
        for (mut labels, count) in volume_manager_metrics(&agent) {
            labels.extend([
                ("job".into(), "kubelet".into()), ("metrics_path".into(), "/metrics".into()),
                ("instance".into(), node.clone()), ("node".into(), node.clone()),
            ]);
            samples.push((labels, count));
        }
        if let Some(overlay) = &agent.overlay {
            samples.extend(overlay.metrics(&node));
        }
        // Sampling may span a reconnect. Send on the current session and
        // retain only its identity between samples.
        let Some(link) = agent.link() else { continue };
        metrics.send(link, next, samples).await;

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

/// Timestamped runtime records can span any number of API frames. Keep
/// only the same prefix as CRI history and discard the rest up to newline.
fn runtime_records<'a>(pending: &'a mut Vec<u8>, bytes: &'a [u8]) -> impl Iterator<Item = (String, String)> + 'a {
    bytes.split_inclusive(|b| *b == b'\n').filter_map(move |part| {
        let complete = part.strip_suffix(b"\n");
        let bytes = complete.unwrap_or(part);
        pending.extend_from_slice(&bytes[..bytes.len().min(MAX_RECORD_BYTES - pending.len())]);
        complete?;
        let record = pending.iter().position(|b| *b == b' ').and_then(|pos| {
            let (ts, text) = (&pending[..pos], &pending[pos + 1..]);
            let ts = normalize_ts(std::str::from_utf8(ts).ok()?)?;
            Some((ts, String::from_utf8_lossy(&text[..text.len().min(MAX_LINE_BYTES)]).into_owned()))
        });
        pending.clear();
        record
    })
}

#[test]
fn runtime_records_bound_unterminated_frames_and_resume_after_newline() {
    let mut pending = Vec::new();
    let ts = "2026-10-19T10:00:00Z";
    assert_eq!(runtime_records(&mut pending, format!("{ts} ").as_bytes()).count(), 0);
    let chunk = vec![b'x'; MAX_LINE_BYTES * 2];
    for _ in 0..32 {
        assert_eq!(runtime_records(&mut pending, &chunk).count(), 0);
        assert!(pending.len() <= MAX_RECORD_BYTES);
    }
    let got: Vec<_> = runtime_records(&mut pending, format!("discard\n{ts} next\n").as_bytes()).collect();
    let ts = normalize_ts(ts).unwrap();
    assert_eq!(got, [(ts.clone(), "x".repeat(MAX_LINE_BYTES)), (ts, "next".into())]);
    assert!(pending.is_empty());
}

/// Lines from a runtime's log API (`<RFC 3339 time> <text>` with
/// timestamps on).
async fn runtime_lines<R: PodRuntime>(agent: &Agent<R>, id: &str, src: &Source, q: &Compiled, node: &str, out: &mut Newest) {
    let since = q.q.since_ms.map(|ms| ((crate::obs::tsdb::now_ms() - ms) / 1000).max(1));
    let mut logs = agent.runtime().logs(id, LogOptions { follow: false, tail_lines: None, timestamps: true, since_seconds: since });
    let mut pending = Vec::new();
    while let Some(Ok((channel, bytes))) = logs.next().await {
        let matches = runtime_records(&mut pending, &bytes)
            .filter(|(ts, text)| q.wants_line(ts, text))
            .map(|(ts, line)| LogLine {
                ts,
                namespace: src.namespace.clone(),
                pod: src.pod.clone(),
                container: src.container.clone(),
                node: node.to_string(),
                stream: if channel == 2 { "stderr" } else { "stdout" }.into(),
                line,
            });
        out.extend(matches, q.limit);
    }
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
    let mut history = {
        let (q, node, sources) = (q.clone(), node.clone(), file_sources.clone());
        tokio::task::spawn_blocking(move || {
            let mut history = Newest::default();
            for s in sources {
                history.extend(s.search(&q, &node), q.limit);
            }
            if !q.q.live_only {
                for s in crate::obs::logs::archived(&archive) {
                    if q.wants(&s.namespace, &s.pod, &s.container, &s.labels) {
                        history.extend(s.search(&q, &node), q.limit);
                    }
                }
            }
            history
        })
        .await
        .unwrap_or_default()
    };
    for r in runtime {
        if let Some(id) = r.runtime_id {
            runtime_lines(&agent, &id, &r.source, &q, &node, &mut history).await;
        }
    }
    if !send_lines(&link, stream, &history.finish()).await {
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
    let mut membership = agent.view_changes.subscribe();
    let mut changes = crate::changes::Changes::default();
    let mut first = true;
    loop {
        tokio::select! {
            _ = async {
                if !first {
                    tokio::select! {
                        _ = membership.changed() => {},
                        _ = changes.wait(Duration::from_millis(500), Duration::from_secs(10)) => {},
                    }
                }
            } => {
                first = false;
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
                changes = crate::changes::Changes::files(sources.iter().filter_map(|s| s.files.last().map(|p|p.as_path())));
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
        for (ts, line) in runtime_records(&mut pending, &bytes) {
            if !q.grep_matches(&line) {
                continue;
            }
            let l = LogLine {
                ts,
                namespace: src.namespace.clone(),
                pod: src.pod.clone(),
                container: src.container.clone(),
                node: node.clone(),
                stream: if channel == 2 { "stderr" } else { "stdout" }.into(),
                line,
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
