//! `/metrics`: what the API server itself costs over time, in the
//! Prometheus text format. Request counts and latency per verb, open
//! watches, object-log size and compactions, connected node agents. The
//! soak test (bench/soak.sh) samples it to find leaks and unbounded growth.
//! Also `apiserver_request_total` and `apiserver_longrunning_requests` with
//! kube-apiserver's names and labels, so the request load a client puts on
//! litek8s compares directly with a real cluster's (bench/ argocd phases).

mod slis;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use hyper::Method;
use hyper::body::{Body as HttpBody, Bytes, Frame, SizeHint};

use super::registry::Registry;
use super::server::Body;

const VERBS: [&str; 8] = ["get", "list", "watch", "create", "update", "patch", "delete", "other"];
/// Upper bounds of the latency buckets, in seconds.
const BUCKETS: [f64; 10] = [0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 1.0, 5.0];

/// Preserve integer precision on the wire while collecting TSDB samples
/// directly as doubles.
pub(super) trait MetricValue: std::fmt::Display {
    fn number(self) -> f64;
}

impl MetricValue for u64 {
    fn number(self) -> f64 { self as f64 }
}

impl MetricValue for usize {
    fn number(self) -> f64 { self as f64 }
}

impl MetricValue for i64 {
    fn number(self) -> f64 { self as f64 }
}

impl MetricValue for f64 {
    fn number(self) -> f64 { self }
}

/// Both destinations consume the same definitions and ordered labels.
/// Label values here are fixed strings, numbers or validated URI segments.
pub(super) trait Sink {
    fn metadata(&mut self, name: &str, kind: &str, help: &str);
    fn sample<'a>(&mut self, name: &str, labels: impl IntoIterator<Item = (&'a str, &'a str)>, value: impl MetricValue);
    fn text_only(&mut self, render: impl FnOnce(&mut String));

    fn gauge(&mut self, name: &str, value: impl MetricValue) {
        self.metadata(name, "gauge", "");
        self.sample(name, [], value);
    }
}

impl Sink for String {
    fn metadata(&mut self, name: &str, kind: &str, help: &str) {
        if !help.is_empty() {
            let _ = writeln!(self, "# HELP {name} {help}");
        }
        let _ = writeln!(self, "# TYPE {name} {kind}");
    }

    fn sample<'a>(&mut self, name: &str, labels: impl IntoIterator<Item = (&'a str, &'a str)>, value: impl MetricValue) {
        self.push_str(name);
        let mut labels = labels.into_iter();
        if let Some((key, label)) = labels.next() {
            let _ = write!(self, "{{{key}=\"{label}\"");
            for (key, label) in labels {
                let _ = write!(self, ",{key}=\"{label}\"");
            }
            self.push('}');
        }
        let _ = writeln!(self, " {value}");
    }

    fn text_only(&mut self, render: impl FnOnce(&mut String)) {
        render(self);
    }
}

impl Sink for crate::obs::expo::Parsed {
    fn metadata(&mut self, name: &str, kind: &str, help: &str) {
        self.metadata.push((name.into(), kind.into(), help.into()));
    }

    fn sample<'a>(&mut self, name: &str, labels: impl IntoIterator<Item = (&'a str, &'a str)>, value: impl MetricValue) {
        let labels = labels.into_iter();
        // __name__ now, job and instance at ingestion.
        let mut row = Vec::with_capacity(labels.size_hint().0 + 3);
        row.push(("__name__".into(), name.into()));
        row.extend(labels.map(|(k, v)| (k.into(), v.into())));
        self.samples.push((row, value.number()));
    }

    fn text_only(&mut self, render: impl FnOnce(&mut String)) {
        let mut text = String::new();
        render(&mut text);
        let extra = crate::obs::expo::parse(&text);
        self.metadata.extend(extra.metadata);
        self.samples.extend(extra.samples);
    }
}

#[derive(Default)]
struct Histogram {
    buckets: [AtomicU64; BUCKETS.len()],
    count: AtomicU64,
    /// Microseconds.
    sum: AtomicU64,
}

#[derive(Default)]
pub struct Metrics {
    health: slis::Health,
    requests: [Histogram; VERBS.len()],
    watches: Arc<AtomicI64>,
    relists: AtomicU64,
    queue_depth: AtomicU64,
    queue_age: Histogram,
    reconcile: Histogram,
}

/// Counts one open watch while alive.
pub struct WatchGuard(Arc<AtomicI64>);

impl Drop for WatchGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Histogram {
    fn observe(&self, elapsed: Duration) {
        let secs = elapsed.as_secs_f64();
        for (b, bound) in self.buckets.iter().zip(BUCKETS) {
            if secs <= bound {
                b.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.count.fetch_add(1, Ordering::Relaxed);
        self.sum.fetch_add(elapsed.as_micros() as u64, Ordering::Relaxed);
    }

    fn emit(&self, out: &mut impl Sink, name: &str, verb: Option<&str>) {
        let count = self.count.load(Ordering::Relaxed);
        if verb.is_some() && count == 0 {
            return;
        }
        let labels = verb.map(|v| ("verb", v));
        let bucket = format!("{name}_bucket");
        for (b, bound) in self.buckets.iter().zip(BUCKETS) {
            let le = bound.to_string();
            out.sample(&bucket, labels.into_iter().chain([("le", le.as_str())]), b.load(Ordering::Relaxed));
        }
        out.sample(&bucket, labels.into_iter().chain([("le", "+Inf")]), count);
        out.sample(&format!("{name}_sum"), labels, self.sum.load(Ordering::Relaxed) as f64 / 1e6);
        out.sample(&format!("{name}_count"), labels, count);
    }
}

impl Metrics {
    pub(super) fn controller_relist(&self) {
        self.relists.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn controller_depth(&self, depth: usize) {
        self.queue_depth.store(depth as u64, Ordering::Relaxed);
    }

    pub(super) fn controller_reconciled(&self, queued: Duration, elapsed: Duration) {
        self.queue_age.observe(queued);
        self.reconcile.observe(elapsed);
    }

    /// The verb class of a request, as Kubernetes names them.
    pub fn verb(method: &hyper::Method, watch: bool, named: bool) -> &'static str {
        match *method {
            _ if watch => "watch",
            hyper::Method::GET if named => "get",
            hyper::Method::GET => "list",
            hyper::Method::POST => "create",
            hyper::Method::PUT => "update",
            hyper::Method::PATCH => "patch",
            hyper::Method::DELETE => "delete",
            _ => "other",
        }
    }

    /// Record a finished request (watches are counted when they end).
    pub fn observe(&self, verb: &str, elapsed: Duration) {
        let i = VERBS.iter().position(|v| *v == verb).unwrap_or(VERBS.len() - 1);
        self.requests[i].observe(elapsed);
    }

    pub fn watch_started(&self) -> WatchGuard {
        self.watches.fetch_add(1, Ordering::Relaxed);
        WatchGuard(self.watches.clone())
    }

    pub fn open_watches(&self) -> i64 {
        self.watches.load(Ordering::Relaxed)
    }

    pub fn render(&self, out: &mut String) {
        self.emit(out);
    }

    pub(super) fn emit(&self, out: &mut impl Sink) {
        let relists = "litek8s_controller_relists_total";
        out.metadata(relists, "counter", "");
        out.sample(relists, [], self.relists.load(Ordering::Relaxed));
        out.gauge("litek8s_controller_queue_depth", self.queue_depth.load(Ordering::Relaxed));
        for (name, histogram) in [
            ("litek8s_controller_queue_age_seconds", &self.queue_age),
            ("litek8s_controller_reconcile_seconds", &self.reconcile),
        ] {
            out.metadata(name, "histogram", "");
            histogram.emit(out, name, None);
        }
        let duration = "litek8s_apiserver_request_duration_seconds";
        out.metadata(duration, "histogram", "");
        for (verb, h) in VERBS.iter().zip(&self.requests) {
            h.emit(out, duration, Some(verb));
        }
        out.gauge("litek8s_apiserver_watches", self.open_watches());
    }
}

/// A gauge line.
pub fn gauge(out: &mut String, name: &str, value: impl std::fmt::Display) {
    let _ = writeln!(out, "# TYPE {name} gauge\n{name} {value}");
}

/// Give freed heap back to the OS now and then. glibc keeps what a burst
/// (a Helm chart's CRDs, a big list) allocated; on a 1 GiB node that is the
/// difference between ~40 MB and ~400 MB resident after an install.
pub fn spawn_memory_trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    tokio::spawn(async {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            tick.tick().await;
            // SAFETY: malloc_trim has no preconditions.
            let _ = tokio::task::spawn_blocking(|| unsafe { libc::malloc_trim(0) }).await;
        }
    });
}

/// This process's resident set size in bytes (Linux), else 0.
pub fn rss_bytes() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()))
        .map(|kb| kb * 1024)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// kube-apiserver's request metrics

/// After 4,096 named (request, status) series, new non-builtin paths
/// share `resource="<other>"` counters. Existing counters stay monotonic
/// and built-in routes can still acquire their own labels. Overflow
/// buckets themselves do not consume this budget.
const REQUEST_SERIES_LIMIT: usize = 4096;

/// What a request does, in kube-apiserver's terms (its `RequestInfo`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RequestInfo {
    pub verb: &'static str,
    pub group: String,
    pub version: String,
    pub resource: String,
    pub subresource: String,
    /// `cluster`, `namespace` or `resource` (one named object); empty for
    /// non-resource paths such as discovery.
    pub scope: &'static str,
}

impl RequestInfo {
    pub fn is_long_running(&self) -> bool {
        matches!(self.verb, "WATCH" | "CONNECT")
    }

    fn builtin(&self, registry: &Registry) -> bool {
        if self.scope.is_empty() {
            return true;
        }
        matches!(self.subresource.as_str(),
            "" | "status" | "scale" | "finalize" | "approval" | "token" | "log" | "proxy"
                | "exec" | "attach" | "portforward" | "binding" | "eviction" | "ephemeralcontainers" | "resize")
            && (registry.find(&self.group, &self.version, &self.resource).is_some_and(|rt| !rt.custom && !rt.aggregated)
                || matches!((self.group.as_str(), self.version.as_str(), self.resource.as_str()),
                    ("metrics.k8s.io", "v1beta1", "nodes" | "pods")))
    }

    /// Drop all path-derived labels, preserving verb and scope. The status
    /// code remains a separate part of the request counter key.
    fn overflow(&mut self) {
        self.group = String::new();
        self.version = String::new();
        self.resource = "<other>".into();
        self.subresource = String::new();
    }
}

/// Classifies a request like kube-apiserver does for its metrics.
pub fn request_info(method: &Method, path: &str, query: &HashMap<String, String>, content_type: &str, upgrade: bool) -> RequestInfo {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let (group, version, rest) = match segs.as_slice() {
        ["api", version, rest @ ..] if !rest.is_empty() => ("", *version, rest),
        ["apis", group, version, rest @ ..] if !rest.is_empty() => (*group, *version, rest),
        _ => {
            return RequestInfo {
                verb: non_resource_verb(method),
                group: String::new(),
                version: String::new(),
                resource: String::new(),
                subresource: String::new(),
                scope: "",
            };
        }
    };
    let (legacy_watch, rest) = match rest {
        ["watch", tail @ ..] => (true, tail),
        other => (false, other),
    };
    // `namespaces/<ns>/<resource>...` is namespaced, except the namespace's
    // own subresources (`namespaces/<ns>/status`, `/finalize`).
    let (namespaced, rest) = match rest {
        ["namespaces", _, resource, tail @ ..] if !matches!(*resource, "status" | "finalize") => {
            (true, [&[*resource][..], tail].concat())
        }
        other => (false, other.to_vec()),
    };
    let resource = rest.first().copied().unwrap_or_default();
    let name = rest.get(1).copied();
    let subresource = rest.get(2).copied().unwrap_or_default();
    let watch = legacy_watch || (matches!(*method, Method::GET | Method::HEAD) && name.is_none() && super::rbac::watch_query_enabled(query));
    let verb = match *method {
        _ if upgrade => "CONNECT",
        Method::GET | Method::HEAD if watch => "WATCH",
        Method::GET | Method::HEAD if name.is_none() => "LIST",
        Method::GET | Method::HEAD => "GET",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::PATCH if content_type.starts_with("application/apply-patch") => "APPLY",
        Method::PATCH => "PATCH",
        Method::DELETE if name.is_none() => "DELETECOLLECTION",
        Method::DELETE => "DELETE",
        _ => non_resource_verb(method),
    };
    let scope = if name.is_some() {
        "resource"
    } else if namespaced {
        "namespace"
    } else {
        "cluster"
    };
    let mut info = RequestInfo {
        verb,
        group: group.to_string(),
        version: version.to_string(),
        resource: resource.to_string(),
        subresource: subresource.to_string(),
        scope,
    };
    // These segments come straight from the URI, including on 404s.
    if [group, version, resource, subresource].iter().any(|segment| {
        segment.len() > 253 || !segment.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    }) {
        info.overflow();
    }
    info
}

fn non_resource_verb(method: &Method) -> &'static str {
    match *method {
        Method::GET => "GET",
        Method::HEAD => "HEAD",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::PATCH => "PATCH",
        Method::DELETE => "DELETE",
        _ => "OTHER",
    }
}

#[derive(Default)]
struct RequestTotals {
    counts: HashMap<(RequestInfo, u16), u64>,
    // Fixed <other> buckets do not consume the path label budget.
    paths: usize,
}

#[derive(Default)]
pub struct RequestMetrics {
    total: Mutex<RequestTotals>,
    long_running: Arc<Mutex<HashMap<RequestInfo, i64>>>,
}

impl RequestMetrics {
    /// Counts a finished request; a long-running one (a watch, an exec)
    /// also counts as in flight until `body` is dropped.
    pub fn observe(&self, registry: &Registry, info: RequestInfo, code: u16, body: Body) -> Body {
        let mut key = (info, code);
        let mut total = self.total.lock().unwrap();
        // Rejected and missing paths can contain arbitrary resource names.
        // Reserve new labels for built-ins and requests that reached a resource.
        if (matches!(code, 403 | 404) || total.paths >= REQUEST_SERIES_LIMIT)
            && !total.counts.contains_key(&key) && !key.0.builtin(registry)
        {
            key.0.overflow();
        }
        let running = (key.0.is_long_running() && code < 300).then(|| key.0.clone());
        let named = key.0.resource != "<other>";
        let count = total.counts.entry(key).or_default();
        *count += 1;
        if *count == 1 && named {
            total.paths += 1;
        }
        drop(total);
        let Some(info) = running else { return body };
        *self.long_running.lock().unwrap().entry(info.clone()).or_default() += 1;
        let guard = InFlight { info, gauge: self.long_running.clone() };
        http_body_util::BodyExt::boxed_unsync(Tracked { inner: body, _guard: guard })
    }

    /// The Prometheus text exposition.
    pub fn render(&self) -> String {
        let mut out = String::new();
        self.emit(&mut out);
        out
    }

    pub(super) fn emit(&self, out: &mut impl Sink) {
        let requests = "apiserver_request_total";
        out.metadata(requests, "counter", "Counter of apiserver requests broken out for each verb, dry run value, group, version, resource, scope, component, and HTTP response code.");
        let total: BTreeMap<_, _> = self.total.lock().unwrap().counts.iter().map(|(k, v)| (k.clone(), *v)).collect();
        for ((info, code), n) in total {
            let code = code.to_string();
            out.sample(requests, [("code", code.as_str())].into_iter().chain(labels(&info)), n);
        }
        let active = "apiserver_longrunning_requests";
        out.metadata(active, "gauge", "Gauge of all active long-running apiserver requests broken out by verb, group, version, resource, scope and component.");
        let running: BTreeMap<_, _> = self.long_running.lock().unwrap().iter().map(|(k, v)| (k.clone(), *v)).collect();
        for (info, n) in running {
            out.sample(active, labels(&info), n);
        }
    }
}

fn labels(info: &RequestInfo) -> [(&str, &str); 8] {
    [
        ("component", "apiserver"),
        ("dry_run", ""),
        ("group", &info.group),
        ("resource", &info.resource),
        ("scope", info.scope),
        ("subresource", &info.subresource),
        ("verb", info.verb),
        ("version", &info.version),
    ]
}

struct InFlight {
    info: RequestInfo,
    gauge: Arc<Mutex<HashMap<RequestInfo, i64>>>,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut gauge = self.gauge.lock().unwrap();
        if let Some(n) = gauge.get_mut(&self.info) {
            *n -= 1;
            if *n == 0 {
                gauge.remove(&self.info);
            }
        }
    }
}

/// A response body that keeps its request counted as in flight.
struct Tracked {
    inner: Body,
    _guard: InFlight,
}

impl HttpBody for Tracked {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        Pin::new(&mut self.inner).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_histograms_and_watches() {
        let m = Metrics::default();
        m.observe("get", Duration::from_millis(3));
        m.observe("get", Duration::from_millis(30));
        let guard = m.watch_started();
        let mut out = String::new();
        m.render(&mut out);
        assert!(out.contains("litek8s_apiserver_request_duration_seconds_bucket{verb=\"get\",le=\"0.005\"} 1\n"));
        assert!(out.contains("litek8s_apiserver_request_duration_seconds_bucket{verb=\"get\",le=\"0.05\"} 2\n"));
        assert!(out.contains("litek8s_apiserver_request_duration_seconds_count{verb=\"get\"} 2\n"));
        assert!(!out.contains("verb=\"list\""));
        assert!(out.contains("litek8s_apiserver_watches 1\n"));
        drop(guard);
        assert_eq!(m.open_watches(), 0);
    }
}

#[cfg(test)]
mod request_tests {
    use super::*;

    fn info(method: Method, path: &str, query: &str) -> RequestInfo {
        let query = query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (k.to_string(), v.to_string())
            })
            .collect();
        request_info(&method, path, &query, "", false)
    }

    #[test]
    fn classifies_like_kube_apiserver() {
        let i = info(Method::GET, "/api/v1/pods", "");
        assert_eq!((i.verb, i.resource.as_str(), i.scope), ("LIST", "pods", "cluster"));
        let i = info(Method::GET, "/api/v1/namespaces/default/pods", "watch=true");
        assert_eq!((i.verb, i.resource.as_str(), i.scope), ("WATCH", "pods", "namespace"));
        let i = info(Method::GET, "/api/v1/watch/namespaces/default/pods", "");
        assert_eq!((i.verb, i.scope), ("WATCH", "namespace"));
        let i = info(Method::PUT, "/apis/apps/v1/namespaces/a/deployments/web/status", "");
        assert_eq!(
            (i.verb, i.group.as_str(), i.resource.as_str(), i.subresource.as_str(), i.scope),
            ("PUT", "apps", "deployments", "status", "resource")
        );
        let i = info(Method::GET, "/api/v1/namespaces/kube-system", "");
        assert_eq!((i.verb, i.resource.as_str(), i.scope), ("GET", "namespaces", "resource"));
        let i = info(Method::PUT, "/api/v1/namespaces/a/finalize", "");
        assert_eq!((i.resource.as_str(), i.subresource.as_str()), ("namespaces", "finalize"));
        let i = info(Method::DELETE, "/api/v1/namespaces/a/pods", "");
        assert_eq!(i.verb, "DELETECOLLECTION");
        let i = info(Method::GET, "/apis/apps/v1", "");
        assert_eq!((i.verb, i.resource.as_str(), i.scope), ("GET", "", ""));
    }

    #[test]
    fn structured_metrics_match_scrape_samples_and_metadata() {
        let metrics = Metrics::default();
        metrics.controller_relist();
        metrics.controller_depth(7);
        metrics.controller_reconciled(Duration::from_millis(37), Duration::from_micros(1500));
        metrics.observe("watch", Duration::from_secs(7));
        metrics.observe("list", Duration::from_millis(10));
        let _guard = metrics.watch_started();
        let requests = RequestMetrics::default();
        let registry = Registry::with_builtins();
        let watch = info(Method::GET, "/api/v1/namespaces/ns/pods", "watch=true");
        let _body = requests.observe(&registry, watch, 200, crate::kube::server::full(Bytes::new()));
        let custom = info(Method::GET, "/apis/example.test/v1/widgets", "");
        drop(requests.observe(&registry, custom, 403, crate::kube::server::full(Bytes::new())));

        let mut text = String::new();
        metrics.render(&mut text);
        text.push_str(&requests.render());
        let expected = crate::obs::expo::parse(&text);
        let mut actual = crate::obs::expo::Parsed::default();
        metrics.emit(&mut actual);
        requests.emit(&mut actual);
        assert_eq!(actual.samples, expected.samples);
        assert_eq!(actual.metadata, expected.metadata);
    }

    #[test]
    fn after_4096_named_requests_other_preserves_only_verb_scope_and_code() {
        let m = RequestMetrics::default();
        let registry = Registry::with_builtins();
        let observe = |path: &str, code| {
            let request = info(Method::GET, path, "");
            drop(m.observe(&registry, request, code, crate::kube::server::full(Bytes::new())));
        };
        for i in 0..4096 {
            observe(&format!("/apis/example.test/v1/r{i}"), 200);
        }
        assert_eq!(m.total.lock().unwrap().paths, 4096);
        observe("/apis/one.example/v1/new/name/special", 200);
        observe("/apis/two.example/v2/another/name/sub", 200);
        observe("/apis/one.example/v1/new/name/special", 409);
        observe("/apis/example.test/v1/r4095", 200);
        let text = m.render();
        assert!(text.contains(r#"resource="r4095",scope="cluster",subresource="",verb="LIST",version="v1"} 2"#));
        let extra: Vec<_> = text.lines().filter(|line| line.contains("<other>")).collect();
        assert_eq!(extra, [
            r#"apiserver_request_total{code="200",component="apiserver",dry_run="",group="",resource="<other>",scope="resource",subresource="",verb="GET",version=""} 2"#,
            r#"apiserver_request_total{code="409",component="apiserver",dry_run="",group="",resource="<other>",scope="resource",subresource="",verb="GET",version=""} 1"#,
        ]);
        assert_eq!(m.total.lock().unwrap().paths, 4096);
    }

    #[test]
    fn path_churn_overflows_without_displacing_existing_or_builtin_series() {
        let m = RequestMetrics::default();
        let registry = Registry::with_builtins();
        let observe = |path: &str| {
            let request = info(Method::GET, path, "");
            drop(m.observe(&registry, request, 200, crate::kube::server::full(Bytes::new())));
        };
        let custom = "/apis/example.test/v1/widgets";
        observe(custom);
        for i in 0..REQUEST_SERIES_LIMIT + 10 {
            observe(&format!("/apis/g{i}/v{i}/r{i}/name/s{i}"));
        }
        observe(custom);
        observe("/apis/apps/v1/namespaces/test/deployments/run/status");
        observe("/api/v1/namespaces/test/pods/run/log");
        observe("/api/v1/namespaces/test/pods/run/random");
        let total = &m.total.lock().unwrap().counts;
        assert_eq!(total.len(), REQUEST_SERIES_LIMIT + 3);
        assert_eq!(total[&(info(Method::GET, custom, ""), 200)], 2);
        let count = |sub: &str| total.iter().find(|((i, _), _)| i.subresource == sub).map(|(_, n)| *n);
        assert_eq!(count("status"), Some(1));
        assert_eq!(count("log"), Some(1));
        assert_eq!(count("random"), None);
        assert_eq!(total.iter().filter(|((i, _), _)| i.resource == "<other>").map(|(_, n)| n).sum::<u64>(), 12);
        let huge = info(Method::GET, &format!("/api/v1/{}", "a".repeat(1024)), "");
        assert_eq!(huge.resource, "<other>");
    }

    #[test]
    fn rejected_path_churn_preserves_room_for_custom_resources() {
        let m = RequestMetrics::default();
        let registry = Registry::with_builtins();
        let observe = |path: &str, code| {
            drop(m.observe(&registry, info(Method::GET, path, ""), code, crate::kube::server::full(Bytes::new())));
        };
        for i in 0..5000 {
            observe(&format!("/apis/bogus-{i}/v1/widgets"), if i % 2 == 0 { 403 } else { 404 });
        }
        assert_eq!(m.total.lock().unwrap().paths, 0);
        let custom = "/apis/example.test/v1/widgets";
        let builtin = "/api/v1/pods";
        for code in [200, 409, 422] {
            observe(custom, code);
        }
        for code in [403, 404] {
            observe(builtin, code);
        }
        let total = &m.total.lock().unwrap().counts;
        assert_eq!(total.len(), 7);
        let mut overflow = info(Method::GET, custom, "");
        overflow.overflow();
        for code in [403, 404] {
            assert_eq!(total[&(overflow.clone(), code)], 2500);
            assert_eq!(total[&(info(Method::GET, builtin, ""), code)], 1);
        }
        for code in [200, 409, 422] {
            assert_eq!(total[&(info(Method::GET, custom, ""), code)], 1);
        }
    }

    #[test]
    fn watches_are_in_flight_until_the_body_drops() {
        let m = RequestMetrics::default();
        let registry = Registry::with_builtins();
        let w = info(Method::GET, "/api/v1/pods", "watch=1");
        let body = m.observe(&registry, w.clone(), 200, crate::kube::server::full(Bytes::new()));
        let other = m.observe(&registry, w, 200, crate::kube::server::full(Bytes::new()));
        drop(other);
        assert!(m.render().contains("apiserver_longrunning_requests{component=\"apiserver\",dry_run=\"\",group=\"\",resource=\"pods\",scope=\"cluster\",subresource=\"\",verb=\"WATCH\",version=\"v1\"} 1"));
        drop(body);
        assert!(m.long_running.lock().unwrap().is_empty());
        assert!(!m.render().contains("apiserver_longrunning_requests{"));
        assert!(m.render().contains("apiserver_request_total{code=\"200\",component=\"apiserver\",dry_run=\"\",group=\"\",resource=\"pods\",scope=\"cluster\",subresource=\"\",verb=\"WATCH\",version=\"v1\"} 2"));
    }
}
