//! Request auditing for the Kubernetes HTTP frontend. One local writer per
//! enabled server, with stock v1 policies and JSON Lines v1 events.

mod file;
mod policy;

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::net::IpAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use http_body_util::BodyExt;
use hyper::body::{Body as HttpBody, Bytes, Frame, SizeHint};
use hyper::header::{CONTENT_TYPE, HeaderValue, USER_AGENT};
use hyper::{Request, Response, StatusCode};
use serde::Serialize;
use serde_json::{Value, json};
use serde_json::value::RawValue;
use tokio::sync::{mpsc, oneshot};

use super::rbac::{Attributes, UserInfo, attributes_of};
use super::server::{ApiError, Body, MAX_BODY_BYTES, full, random_uid};
use file::LogFile;
use policy::{Level, Policy, Selection, Stage};

pub(crate) const ID_HEADER: &str = "audit-id";
const BUFFER: usize = 128;

pub(super) fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "InternalError",
        "failed to store audit event",
    )
}

#[derive(clap::Args, Clone, Debug, Default)]
pub struct Options {
    #[arg(long, conflicts_with_all = ["audit_policy_file", "disable_audit"], help = "Use the bounded built-in metadata audit policy")]
    pub default_audit: bool,
    #[arg(long, conflicts_with = "audit_policy_file", help = "Disable installation's built-in audit policy")]
    pub disable_audit: bool,
    #[arg(
        long,
        value_name = "FILE",
        requires = "audit_log_path",
        help = "Audit policy (audit.k8s.io/v1 Policy)"
    )]
    pub audit_policy_file: Option<PathBuf>,
    #[arg(
        long,
        value_name = "FILE",
        requires = "audit_policy_file",
        help = "Local audit event log (JSON Lines)"
    )]
    pub audit_log_path: Option<PathBuf>,
    #[arg(
        long,
        default_value_t = 0,
        help = "Rotate the audit log at this size in MiB (0 uses 100 MiB)"
    )]
    pub audit_log_maxsize: u64,
    #[arg(
        long,
        default_value_t = 0,
        help = "Keep at most this many rotated audit logs (0 is unlimited)"
    )]
    pub audit_log_maxbackup: usize,
    #[arg(
        long,
        default_value_t = 0,
        help = "Keep rotated audit logs for this many days (0 is unlimited)"
    )]
    pub audit_log_maxage: u64,
    #[arg(
        long,
        value_enum,
        default_value = "blocking",
        help = "Audit file failure mode"
    )]
    pub audit_log_mode: Mode,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Wait for the file write and allow the request if the sink fails.
    #[default]
    Blocking,
    /// Reject the request if the selected RequestReceived event cannot be written.
    BlockingStrict,
}

pub(crate) struct Audit {
    policy: Policy,
    mode: Mode,
    writer: mpsc::Sender<WriteEvent>,
    stats: Arc<Stats>,
    max_response_bytes: u64,
    /// Test hook: after the sink accepts an event from `finish`, wait here
    /// before its write acknowledgement. Production builds leave this unset.
    #[cfg(test)]
    after_accept: Mutex<Option<Arc<tokio::sync::Notify>>>,
}

#[derive(Default)]
struct Stats {
    events: AtomicU64,
    errors: AtomicU64,
    dropped: AtomicU64,
    rejected: AtomicU64,
    last_error: Mutex<Option<Instant>>,
    last_logged: Mutex<Option<Instant>>,
    agent_denials: Mutex<AgentDenials>,
    agent_denials_suppressed: AtomicU64,
}

#[derive(Default)]
struct AgentDenials {
    started: Option<Instant>,
    total: u8,
    by_node: HashMap<String, u8>,
}

impl AgentDenials {
    fn admit(&mut self, node: &str) -> bool {
        if self.started.is_none_or(|started| started.elapsed() >= Duration::from_secs(10)) {
            self.started = Some(Instant::now());
            self.total = 0;
            self.by_node.clear();
        }
        if self.total >= 64 {
            return false;
        }
        let count = self.by_node.entry(node.to_owned()).or_default();
        if *count >= 4 {
            return false;
        }
        *count += 1;
        self.total += 1;
        true
    }
}

impl Stats {
    fn error(&self, error: impl std::fmt::Display) {
        self.errors.fetch_add(1, Relaxed);
        *self.last_error.lock().unwrap() = Some(Instant::now());
        let mut last = self.last_logged.lock().unwrap();
        if last.is_none_or(|time| time.elapsed() >= Duration::from_secs(60)) {
            *last = Some(Instant::now());
            eprintln!("apiserver: audit log: {error}");
        }
    }
}

struct WriteEvent {
    event: Event,
    written: Option<oneshot::Sender<bool>>,
}

impl Audit {
    pub fn open(options: &Options) -> Result<Option<Arc<Self>>> {
        Self::open_at(options, None)
    }

    pub(super) fn open_at(options: &Options, data_dir: Option<&std::path::Path>) -> Result<Option<Arc<Self>>> {
        let default = options.default_audit && !options.disable_audit;
        let (policy, path) = match (&options.audit_policy_file, &options.audit_log_path) {
            (None, None) if default => {
                let dir = data_dir.context("--default-audit requires --data-dir")?;
                (Policy::builtin()?, dir.join("audit.jsonl"))
            }
            (None, None) => return Ok(None),
            (Some(policy), Some(path)) if !default && !options.disable_audit => (Policy::load(policy)?, path.clone()),
            _ => {
                anyhow::bail!("configure the built-in audit policy or supply both --audit-policy-file and --audit-log-path")
            }
        };
        ensure!(
            path != std::path::Path::new("-"),
            "--audit-log-path requires a local file path"
        );
        let size = if default && options.audit_log_maxsize == 0 {
            16
        } else if options.audit_log_maxsize == 0 {
            file::DEFAULT_MAX_SIZE_MIB
        } else {
            options.audit_log_maxsize
        };
        let max_record_bytes = size
            .checked_mul(1024 * 1024)
            .context("audit log size is too large")?;
        let backup = if default && options.audit_log_maxbackup == 0 { 3 } else { options.audit_log_maxbackup };
        let max_age = if default && options.audit_log_maxage == 0 {
            Some(chrono::Duration::days(7))
        } else if options.audit_log_maxage == 0 {
            None
        } else {
            Some(
                chrono::Duration::try_days(options.audit_log_maxage.try_into()?)
                    .context("audit log age is too large")?,
            )
        };
        let stats = Arc::new(Stats::default());
        let (mut log, prune_error) =
            LogFile::open(&path, max_record_bytes, backup, max_age)
                .with_context(|| format!("open audit log {}", path.display()))?;
        if let Some(error) = prune_error {
            stats.error(format!("retention: {error}"));
        }
        let (writer, mut pending) = mpsc::channel::<WriteEvent>(BUFFER);
        let writer_stats = stats.clone();
        std::thread::Builder::new()
            .name("litek8s-audit".into())
            .spawn(move || {
                let mut line = Vec::new();
                while let Some(WriteEvent { mut event, written }) = pending.blocking_recv() {
                    let result = encode_event(&mut event, &mut line, max_record_bytes)
                        .and_then(|()| log.write(&line));
                    // Drop the event's allocation before notifying its caller.
                    drop(event);
                    let success = match result {
                        Ok(prune_error) => {
                            if let Some(error) = prune_error {
                                writer_stats.error(format!("retention: {error}"));
                            }
                            true
                        }
                        Err(error) => {
                            writer_stats.error(error);
                            false
                        }
                    };
                    if let Some(written) = written {
                        let _ = written.send(success);
                    }
                    if line.capacity() > 64 * 1024 {
                        line = Vec::new();
                    }
                }
            })
            .context("start audit log writer")?;
        let max_response_bytes = max_record_bytes.min(MAX_BODY_BYTES as u64);
        Ok(Some(Arc::new(Self {
            policy,
            mode: options.audit_log_mode,
            writer,
            stats,
            max_response_bytes,
            #[cfg(test)]
            after_accept: Mutex::new(None),
        })))
    }

    async fn emit(&self, event: Event) -> bool {
        self.stats.events.fetch_add(1, Relaxed);
        let (written, wait) = oneshot::channel();
        if self
            .writer
            .send(WriteEvent {
                event,
                written: Some(written),
            })
            .await
            .is_err()
        {
            self.stats.error("writer stopped");
            return false;
        }
        wait.await.unwrap_or_else(|_| {
            self.stats.error("writer stopped");
            false
        })
    }

    fn emit_on_drop(&self, event: Event) {
        self.stats.events.fetch_add(1, Relaxed);
        if let Err(error) = self.writer.try_send(WriteEvent {
            event,
            written: None,
        }) {
            self.stats.dropped.fetch_add(1, Relaxed);
            self.stats.error(error);
        }
    }

    #[cfg(test)]
    async fn pause_after_accept(&self) {
        let gate = self.after_accept.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.notified().await;
        }
    }

    pub(super) fn sink_unhealthy(&self) -> bool {
        self.writer.is_closed() || self.stats.last_error.lock().unwrap()
            .is_some_and(|time| time.elapsed() < Duration::from_secs(60))
    }

    pub(super) fn agent_denial(&self, node: &str, reason: &'static str) {
        if !self.stats.agent_denials.lock().unwrap().admit(node) {
            self.stats.agent_denials_suppressed.fetch_add(1, Relaxed);
            return;
        }
        let time = timestamp(Utc::now());
        self.emit_on_drop(Event {
            kind: "Event",
            api_version: "audit.k8s.io/v1",
            id: random_uid(),
            level: Level::Metadata,
            stage: Stage::ResponseComplete,
            request_uri: "/apis/agent.litek8s.dev/v1/connect".into(),
            verb: "agent-message".into(),
            user: UserInfo { username: format!("system:node:{node}"), ..Default::default() },
            impersonated_user: None,
            source_ips: Vec::new(),
            user_agent: String::new(),
            object_ref: None,
            response_status: Some(json!({"code": 403, "reason": "Forbidden"})),
            request_object: None,
            response_object: None,
            request_received_timestamp: time.clone(),
            stage_timestamp: time,
            annotations: BTreeMap::from([("litek8s.dev/agent-denial", reason.into())]),
        });
    }

    pub fn render_metrics(&self, out: &mut String) {
        use std::fmt::Write;
        for (name, value) in [
            (
                "apiserver_audit_event_total",
                self.stats.events.load(Relaxed),
            ),
            (
                "apiserver_audit_requests_rejected_total",
                self.stats.rejected.load(Relaxed),
            ),
            (
                "litek8s_audit_log_queue_dropped_total",
                self.stats.dropped.load(Relaxed),
            ),
            (
                "litek8s_audit_agent_denials_suppressed_total",
                self.stats.agent_denials_suppressed.load(Relaxed),
            ),
        ] {
            let _ = writeln!(out, "# TYPE {name} counter\n{name} {value}");
        }
        let _ = writeln!(
            out,
            "# TYPE apiserver_audit_error_total counter\napiserver_audit_error_total{{plugin=\"log\"}} {}",
            self.stats.errors.load(Relaxed)
        );
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    kind: &'static str,
    api_version: &'static str,
    #[serde(rename = "auditID")]
    id: String,
    level: Level,
    stage: Stage,
    #[serde(rename = "requestURI")]
    request_uri: String,
    verb: String,
    user: UserInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    impersonated_user: Option<UserInfo>,
    #[serde(rename = "sourceIPs")]
    source_ips: Vec<IpAddr>,
    user_agent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    object_ref: Option<ObjectRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_status: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_object: Option<RequestObject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_object: Option<Value>,
    request_received_timestamp: String,
    stage_timestamp: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    annotations: BTreeMap<&'static str, String>,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct ObjectRef {
    #[serde(skip_serializing_if = "String::is_empty")]
    resource: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    subresource: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    namespace: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    api_group: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    api_version: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    uid: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    resource_version: String,
}

pub(crate) struct RequestAudit {
    audit: Arc<Audit>,
    id: HeaderValue,
    received: DateTime<Utc>,
    uri: String,
    source_ips: Vec<IpAddr>,
    user_agent: String,
    classified: bool,
    record: Option<Record>,
}

struct Record {
    audit: Arc<Audit>,
    selection: Selection,
    event: Event,
    long_running: bool,
    failed_authentication: bool,
    capture: Option<Arc<Mutex<Capture>>>,
    capture_applied: bool,
    upgrade: Option<Arc<Mutex<UpgradeState>>>,
}

#[derive(Default)]
struct Capture {
    annotations: BTreeMap<&'static str, String>,
    metadata: ObjectRef,
    request_object: Option<RequestObject>,
    skip_response_object: bool,
}

#[derive(Clone, Serialize)]
#[serde(untagged)]
enum RequestObject {
    Object(Value),
    Json(Box<RawValue>),
}

#[derive(Clone)]
pub(crate) struct CaptureRequest {
    selection: Selection,
    capture: Arc<Mutex<Capture>>,
}

impl CaptureRequest {
    fn captures_body(&self) -> bool {
        self.selection.level >= Level::Request
    }

    pub fn object(&self, value: &Value) {
        let mut capture = self.capture.lock().unwrap();
        let metadata = &mut capture.metadata;
        for (field, target) in [
            ("name", &mut metadata.name),
            ("namespace", &mut metadata.namespace),
            ("uid", &mut metadata.uid),
            ("resourceVersion", &mut metadata.resource_version),
        ] {
            if let Some(value) = value
                .get("metadata")
                .and_then(|m| m.get(field))
                .and_then(Value::as_str)
            {
                value.clone_into(target);
            }
        }
        self.capture_body(&mut capture, value, true);
    }

    pub fn patch(&self, value: &Value) {
        if self.captures_body() {
            self.capture_body(&mut self.capture.lock().unwrap(), value, false);
        }
    }

    pub fn json_patch(&self, bytes: &[u8]) {
        if !self.captures_body() {
            return;
        }
        let Ok(raw) = serde_json::from_slice::<&RawValue>(bytes) else { return };
        // RawValue validates the JSON without parsing its numbers. Literal
        // CR and LF can only be outside validated strings. Remove them so the
        // submitted document occupies one physical audit log line.
        let raw = if raw.get().contains(['\r', '\n']) {
            let Ok(compact) = RawValue::from_string(raw.get().replace(['\r', '\n'], "")) else { return };
            compact
        } else {
            raw.to_owned()
        };
        let mut capture = self.capture.lock().unwrap();
        if capture.request_object.is_none() {
            capture.request_object = Some(RequestObject::Json(raw));
        }
    }

    pub(super) fn annotation(&self, key: &'static str, mut value: String) {
        if value.len() > 4_096 {
            let mut end = 4_096;
            while !value.is_char_boundary(end) {
                end -= 1;
            }
            value.truncate(end);
        }
        self.capture.lock().unwrap().annotations.insert(key, value);
    }

    pub fn skip_response(&self) {
        self.capture.lock().unwrap().skip_response_object = true;
    }

    fn capture_body(&self, capture: &mut Capture, value: &Value, remove_managed_fields: bool) {
        if self.selection.level >= Level::Request && capture.request_object.is_none() {
            let mut value = value.clone();
            if remove_managed_fields && self.selection.omit_managed_fields {
                omit_managed_fields(&mut value);
            }
            capture.request_object = Some(RequestObject::Object(value));
        }
    }
}

impl RequestAudit {
    pub fn new<B>(audit: Arc<Audit>, req: &Request<B>, peer: IpAddr) -> Self {
        let received = Utc::now();
        let id = req
            .headers()
            .get(ID_HEADER)
            .filter(|id| !id.is_empty())
            .cloned()
            .unwrap_or_else(new_id);
        let uri = req
            .uri()
            .path_and_query()
            .map_or("/", |uri| uri.as_str())
            .to_owned();
        let mut user_agent = req
            .headers()
            .get(USER_AGENT)
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .unwrap_or_default();
        if user_agent.len() > 1024 {
            let mut end = 1024;
            while !user_agent.is_char_boundary(end) {
                end -= 1;
            }
            user_agent.truncate(end);
            user_agent.push_str("...TRUNCATED");
        }
        let mut source_ips: Vec<IpAddr> = req
            .headers()
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .into_iter()
            .flat_map(|v| v.split(','))
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        if let Some(real) = req
            .headers()
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse().ok())
            && !source_ips.contains(&real)
        {
            source_ips.push(real);
        }
        if source_ips.last() != Some(&peer) {
            source_ips.push(peer);
        }
        Self {
            audit,
            id,
            received,
            uri,
            source_ips,
            user_agent,
            classified: false,
            record: None,
        }
    }

    pub fn id(&self) -> &HeaderValue {
        &self.id
    }

    pub fn classified(&self) -> bool {
        self.classified
    }

    pub async fn begin(
        &mut self,
        method: &str,
        path: &str,
        query: &HashMap<String, String>,
        user: Option<&UserInfo>,
        auth_failure: Option<String>,
    ) -> bool {
        self.classified = true;
        let raw_query = self.uri.split_once('?').map(|(_, query)| query).unwrap_or("");
        let attrs = audit_attributes(method, path, query);
        let Some(selection) = self.audit.policy.select(&attrs, user) else {
            return true;
        };
        let failed_authentication = auth_failure.is_some();
        // The same first-nonempty query rule as the log handler. The collapsed
        // query map keeps the last value, so `follow=true&follow=false` would
        // otherwise record ResponseComplete while the stream stays open. A form
        // body is not available yet; `observe_parsed_log_follow` applies it
        // once the handler's parser has seen the bounded body.
        let builtin_log_follow = path == "/litek8s/v1/logs"
            && crate::obs::api::Params::parse(raw_query, b"", "").is_follow();
        let long_running = !failed_authentication
            && (builtin_log_follow
                || matches!(attrs.verb.as_str(), "watch" | "proxy")
                || matches!(
                    attrs.subresource.as_str(),
                    "attach" | "exec" | "log" | "portforward" | "proxy"
                ));
        let object_ref = attrs.resource_request.then_some(ObjectRef {
            namespace: attrs.namespace,
            name: attrs.name,
            resource: attrs.resource,
            subresource: attrs.subresource,
            api_group: attrs.api_group,
            api_version: attrs.api_version,
            ..Default::default()
        });
        let received = timestamp(self.received);
        let event = Event {
            kind: "Event",
            api_version: "audit.k8s.io/v1",
            id: String::from_utf8_lossy(self.id.as_bytes()).into_owned(),
            level: selection.level,
            stage: Stage::RequestReceived,
            verb: attrs.verb,
            request_uri: std::mem::take(&mut self.uri),
            user: user.cloned().unwrap_or_default(),
            source_ips: std::mem::take(&mut self.source_ips),
            user_agent: std::mem::take(&mut self.user_agent),
            object_ref,
            request_received_timestamp: received.clone(),
            stage_timestamp: received,
            response_status: auth_failure.map(|message| json!({"message": message})),
            impersonated_user: None,
            request_object: None,
            response_object: None,
            annotations: BTreeMap::new(),
        };
        self.record = Some(Record {
            audit: self.audit.clone(),
            selection,
            event,
            long_running,
            failed_authentication,
            capture: None,
            capture_applied: false,
            upgrade: None,
        });
        if !failed_authentication
            && !selection.omits(Stage::RequestReceived)
            && !self
                .audit
                .emit(self.record.as_ref().unwrap().event.clone())
                .await
            && self.audit.mode == Mode::BlockingStrict
        {
            self.record = None;
            self.audit.stats.rejected.fetch_add(1, Relaxed);
            return false;
        }
        true
    }

    pub fn impersonated(&mut self, user: &UserInfo) {
        if let Some(record) = &mut self.record {
            record.event.impersonated_user = Some(user.clone());
        }
    }

    pub fn authorize(&mut self, decision: &'static str, reason: &str) {
        if let Some(record) = &mut self.record {
            record
                .event
                .annotations
                .insert("authorization.k8s.io/decision", decision.into());
            record
                .event
                .annotations
                .insert("authorization.k8s.io/reason", reason.into());
        }
    }

    pub fn capture(&mut self) -> Option<CaptureRequest> {
        let record = self.record.as_mut()?;
        record.event.object_ref.as_ref()?;
        let capture = record.capture.get_or_insert_with(Default::default).clone();
        Some(CaptureRequest {
            selection: record.selection,
            capture,
        })
    }

    /// Builtin `/litek8s/v1/logs` follow, from the same parse the handler uses
    /// (query first, then a form body; the first nonempty `follow` wins).
    /// Called after that parse and before ResponseStarted or ResponseComplete.
    /// The body is not copied onto the event.
    pub fn observe_parsed_log_follow(&mut self, follow: bool) {
        if let Some(record) = &mut self.record
            && !record.failed_authentication
        {
            record.long_running = follow;
        }
    }

    pub fn upgrade(&mut self) -> Option<UpgradeAudit> {
        let record = self.record.as_mut()?;
        if !record.long_running || record.selection.omits(Stage::ResponseComplete) {
            return None;
        }
        let state = Arc::new(Mutex::new(UpgradeState::Waiting));
        record.upgrade = Some(state.clone());
        Some(UpgradeAudit(state))
    }

    pub async fn finish(mut self, response: Response<Body>) -> Response<Body> {
        let Some(record) = self.record.take() else {
            return response;
        };
        // The record stays in `done` across every await. Cancelling `finish`
        // before the sink accepts ResponseStarted, or after it has accepted
        // that item and is waiting for acknowledgement, still emits a terminal
        // event. Streaming and upgrade responses take the record only when
        // they own the rest of the lifetime. Failed authentication still ends
        // at ResponseStarted.
        let audit = self.audit.clone();
        let max_response_bytes = audit.max_response_bytes;
        let mut done = Completion {
            record: Some(record),
            started_accepted: false,
            settled: false,
        };
        let code = response.status();
        if done.record.as_ref().unwrap().failed_authentication {
            let status = code.as_u16();
            done.record.as_mut().unwrap().event.response_status.as_mut().unwrap()["code"] =
                json!(status);
            if done
                .record
                .as_ref()
                .unwrap()
                .selection
                .omits(Stage::ResponseStarted)
            {
                done.settle();
            } else {
                done.deliver(&audit, Stage::ResponseStarted, true).await;
            }
            return response;
        }
        done.record.as_mut().unwrap().apply_capture();
        let (parts, mut body) = response.into_parts();
        done.record.as_mut().unwrap().event.response_status = Some(json!({"code": code.as_u16()}));
        let record = done.record.as_ref().unwrap();
        let local_response = !record
            .capture
            .as_ref()
            .is_some_and(|c| c.lock().unwrap().skip_response_object);
        let wants_response_object = record.event.object_ref.is_some()
            && record.selection.level == Level::RequestResponse
            && (!record.long_running || code.is_client_error() || code.is_server_error())
            && local_response;
        let may_be_status = code.is_client_error() || code.is_server_error();
        let json = parts
            .headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("application/json"));
        if (wants_response_object || (may_be_status && local_response))
            && json
            && body
                .size_hint()
                .exact()
                .is_some_and(|size| size <= max_response_bytes)
        {
            // Locally produced JSON replies are already buffered. This keeps
            // all streaming and arbitrary upstream bodies on their normal path.
            body = match body.collect().await {
                Ok(data) => {
                    let data = data.to_bytes();
                    if let Ok(mut value) = serde_json::from_slice::<Value>(&data) {
                        let record = done.record.as_mut().unwrap();
                        if value["kind"] == "Status" {
                            for field in ["status", "reason"] {
                                if let Some(field_value) = value.get(field).and_then(Value::as_str)
                                {
                                    record.event.response_status.as_mut().unwrap()[field] =
                                        json!(field_value);
                                }
                            }
                        }
                        if wants_response_object {
                            if record.selection.omit_managed_fields {
                                omit_managed_fields(&mut value);
                            }
                            record.event.response_object = Some(value);
                        }
                    }
                    full(data)
                }
                Err(error) => StreamError(Some(error)).boxed_unsync(),
            };
        } else if wants_response_object
            && json
            && body.size_hint().lower() > max_response_bytes
        {
            done.record.as_mut().unwrap().event.annotations.insert(
                "audit.litek8s.dev/response-object",
                "omitted: size limit".into(),
            );
        }
        let emit_started = {
            let record = done.record.as_ref().unwrap();
            record.long_running && !record.selection.omits(Stage::ResponseStarted)
        };
        if emit_started {
            done.deliver(&audit, Stage::ResponseStarted, false).await;
        }
        let (omit_complete, upgrade, stream) = {
            let record = done.record.as_ref().unwrap();
            (
                record.selection.omits(Stage::ResponseComplete),
                code == StatusCode::SWITCHING_PROTOCOLS && record.upgrade.is_some(),
                (!local_response
                    || (record.long_running && !code.is_client_error() && !code.is_server_error()))
                    && !body.is_end_stream(),
            )
        };
        let body = if omit_complete {
            done.settle();
            body
        } else if upgrade {
            let mut record = done.record.take().unwrap();
            done.settled = true;
            let upgrade = record.upgrade.take().unwrap();
            let mut state = upgrade.lock().unwrap();
            if matches!(*state, UpgradeState::Waiting) {
                *state = UpgradeState::Ready(Box::new(record));
            } else {
                record.finish_on_drop(Stage::ResponseComplete);
            }
            body
        } else if stream {
            let record = done.record.take().unwrap();
            done.settled = true;
            StreamBody {
                inner: body,
                record: Some(record),
            }
            .boxed_unsync()
        } else {
            done.deliver(&audit, Stage::ResponseComplete, true).await;
            body
        };
        Response::from_parts(parts, body)
    }

    pub async fn panic(mut self) {
        if let Some(mut record) = self.record.take() {
            record.apply_capture();
            record.event.response_status = Some(panic_status());
            record.emit(Stage::Panic).await;
        }
    }
}

impl Drop for RequestAudit {
    fn drop(&mut self) {
        if let Some(mut record) = self.record.take()
            && !record.failed_authentication
        {
            record.apply_capture();
            record.event.response_status = Some(
                json!({"code": 200, "status": "Success", "message": "Connection closed early"}),
            );
            if record.long_running && !record.selection.omits(Stage::ResponseStarted) {
                record.event.set_stage(Stage::ResponseStarted);
                record.audit.emit_on_drop(record.event.clone());
            }
            record.finish_on_drop(Stage::ResponseComplete);
        }
    }
}

impl Event {
    fn set_stage(&mut self, stage: Stage) {
        self.stage = stage;
        self.stage_timestamp = timestamp(Utc::now());
    }
}

impl Record {
    fn apply_capture(&mut self) {
        if self.capture_applied {
            return;
        }
        self.capture_applied = true;
        let (Some(capture), Some(object_ref)) = (&self.capture, self.event.object_ref.as_mut())
        else {
            return;
        };
        let mut capture = capture.lock().unwrap();
        self.event.annotations.append(&mut capture.annotations);
        let metadata = std::mem::take(&mut capture.metadata);
        if object_ref.name.is_empty() {
            object_ref.name = metadata.name;
        }
        if object_ref.namespace.is_empty() {
            object_ref.namespace = metadata.namespace;
        }
        object_ref.uid = metadata.uid;
        object_ref.resource_version = metadata.resource_version;
        self.event.request_object = capture.request_object.take();
    }

    async fn emit(mut self, stage: Stage) {
        if !self.selection.omits(stage) {
            self.event.set_stage(stage);
            self.audit.emit(self.event).await;
        }
    }

    fn finish_on_drop(mut self, stage: Stage) {
        if !self.selection.omits(stage) {
            self.event.set_stage(stage);
            self.audit.emit_on_drop(self.event);
        }
    }
}

fn panic_status() -> Value {
    json!({"code": 500, "status": "Failure", "reason": "InternalError", "message": "APIServer panicked"})
}

fn finish_stream(mut record: Record) {
    if std::thread::panicking() {
        record.event.response_status = Some(panic_status());
        record.finish_on_drop(Stage::Panic);
    } else {
        record.finish_on_drop(Stage::ResponseComplete);
    }
}

enum UpgradeState {
    Waiting,
    Ready(Box<Record>),
    Closed,
}

pub(crate) struct UpgradeAudit(Arc<Mutex<UpgradeState>>);

impl Drop for UpgradeAudit {
    fn drop(&mut self) {
        let state = std::mem::replace(&mut *self.0.lock().unwrap(), UpgradeState::Closed);
        if let UpgradeState::Ready(record) = state {
            finish_stream(*record);
        }
    }
}

struct StreamBody {
    inner: Body,
    record: Option<Record>,
}

impl HttpBody for StreamBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
        Pin::new(&mut self.inner).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }
    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for StreamBody {
    fn drop(&mut self) {
        if let Some(record) = self.record.take() {
            finish_stream(record);
        }
    }
}

struct StreamError(Option<io::Error>);

impl HttpBody for StreamError {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _cx: &mut TaskContext<'_>,
    ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
        Poll::Ready(self.0.take().map(Err))
    }
}

fn encode_event(event: &mut Event, line: &mut Vec<u8>, max_bytes: u64) -> io::Result<()> {
    let serialize = |event: &Event, line: &mut Vec<u8>| -> io::Result<()> {
        line.clear();
        serde_json::to_writer(&mut *line, event).map_err(io::Error::other)?;
        line.push(b'\n');
        Ok(())
    };
    serialize(event, line)?;
    if line.len() as u64 > max_bytes && event.response_object.take().is_some() {
        event.annotations.insert(
            "audit.litek8s.dev/response-object",
            "omitted: size limit".into(),
        );
        serialize(event, line)?;
    }
    if line.len() as u64 > max_bytes && event.request_object.take().is_some() {
        event.annotations.insert(
            "audit.litek8s.dev/request-object",
            "omitted: size limit".into(),
        );
        serialize(event, line)?;
    }
    Ok(())
}

fn timestamp(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Micros, true)
}

fn new_id() -> HeaderValue {
    HeaderValue::from_str(&random_uid()).unwrap()
}

fn audit_attributes(method: &str, path: &str, query: &HashMap<String, String>) -> Attributes {
    let mut attrs = attributes_of(method, path, query);
    if !attrs.resource_request {
        attrs.verb = method.to_ascii_lowercase();
    } else if method == "GET"
        && attrs.resource == "pods"
        && matches!(attrs.subresource.as_str(), "exec" | "attach" | "portforward")
    {
        // RBAC additionally checks create permission on WebSocket upgrades.
        attrs.verb = "get".into();
    }
    attrs
}

/// Owns the audit record for the whole of `RequestAudit::finish`.
struct Completion {
    record: Option<Record>,
    /// The sink accepted ResponseStarted.
    started_accepted: bool,
    /// A terminal stage was accepted, or a stream/upgrade owns the record.
    settled: bool,
}

impl Completion {
    fn settle(&mut self) {
        self.settled = true;
        self.record.take();
    }

    /// Queue `stage`. `terminal` settles the record once the sink accepts it,
    /// so a later cancel does not emit that stage again. The flag is set on
    /// this owner before the acknowledgement await, which is the window where
    /// the sink already has the item.
    async fn deliver(&mut self, audit: &Audit, stage: Stage, terminal: bool) {
        self.record.as_mut().unwrap().event.set_stage(stage);
        let Ok(permit) = audit.writer.reserve().await else {
            audit.stats.error("writer stopped");
            if terminal {
                self.settle();
            }
            return;
        };
        let event = if terminal {
            self.settled = true;
            self.record.take().unwrap().event
        } else {
            self.started_accepted = true;
            self.record.as_ref().unwrap().event.clone()
        };
        let (written, ack) = oneshot::channel();
        permit.send(WriteEvent { event, written: Some(written) });
        audit.stats.events.fetch_add(1, Relaxed);
        #[cfg(test)]
        audit.pause_after_accept().await;
        let _ = ack.await;
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        let Some(mut record) = self.record.take() else {
            return;
        };
        if std::thread::panicking() {
            record.apply_capture();
            record.event.response_status = Some(panic_status());
            record.finish_on_drop(Stage::Panic);
            return;
        }
        if record.failed_authentication {
            if !self.started_accepted && !record.selection.omits(Stage::ResponseStarted) {
                record.event.set_stage(Stage::ResponseStarted);
                record.audit.emit_on_drop(record.event);
            }
            return;
        }
        record.apply_capture();
        if record.event.response_status.is_none() {
            record.event.response_status = Some(
                json!({"code": 200, "status": "Success", "message": "Connection closed early"}),
            );
        }
        if record.long_running
            && !self.started_accepted
            && !record.selection.omits(Stage::ResponseStarted)
        {
            record.event.set_stage(Stage::ResponseStarted);
            record.audit.emit_on_drop(record.event.clone());
        }
        record.finish_on_drop(Stage::ResponseComplete);
    }
}

fn omit_managed_fields(value: &mut Value) {
    if let Some(metadata) = value.get_mut("metadata").and_then(Value::as_object_mut) {
        metadata.remove("managedFields");
    }
    if let Some(items) = value.get_mut("items").and_then(Value::as_array_mut) {
        for item in items {
            omit_managed_fields(item);
        }
    }
    if value["kind"] == "Table"
        && let Some(rows) = value.get_mut("rows").and_then(Value::as_array_mut)
    {
        for row in rows {
            if let Some(object) = row.get_mut("object") {
                omit_managed_fields(object);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn sample_event(request_object: Option<Value>, response_object: Option<Value>) -> Event {
        Event {
            kind: "Event",
            api_version: "audit.k8s.io/v1",
            id: "test-id".into(),
            level: Level::RequestResponse,
            stage: Stage::ResponseComplete,
            request_uri: "/api/v1/namespaces/default/configmaps".into(),
            verb: "create".into(),
            user: UserInfo {
                username: "alice".into(),
                ..Default::default()
            },
            impersonated_user: None,
            source_ips: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            user_agent: "unit-test".into(),
            object_ref: Some(ObjectRef {
                resource: "configmaps".into(),
                namespace: "default".into(),
                name: "big".into(),
                api_version: "v1".into(),
                ..Default::default()
            }),
            response_status: Some(json!({"code": 201})),
            request_object: request_object.map(RequestObject::Object),
            response_object,
            request_received_timestamp: "2026-12-02T00:00:00.000000Z".into(),
            stage_timestamp: "2026-12-02T00:00:00.000001Z".into(),
            annotations: BTreeMap::new(),
        }
    }

    #[test]
    fn audit_attributes_extracts_exact_name_from_valid_multi_term_selector() {
        let path = "/api/v1/namespaces/default/pods";
        let resolve = |path: &str, selector: &str| {
            let query = super::super::server::parse_query(Some(&format!("fieldSelector={selector}")));
            audit_attributes("GET", path, &query)
        };

        let multi = resolve(path, "metadata.name=target,status.phase=Running");
        assert_eq!(multi.name, "target");


        let reordered = resolve(path, "status.phase=Running,metadata.name==target");
        assert_eq!(reordered.name, "target");

        let invalid = resolve(path, "metadata.name=target,not-a-selector");
        assert_eq!(invalid.name, "");

        let negated = resolve(path, "metadata.name!=target,status.phase=Running");
        assert_eq!(negated.name, "");

        let escaped = resolve(path, r"metadata.name=target,status.phase=a\,b");
        assert_eq!(escaped.name, "target");
        let escaped_name = resolve(path, r"status.phase=Running,metadata.name=a\,b");
        assert_eq!(escaped_name.name, "a,b");
        let bad_escape = resolve(path, r"metadata.name=target,status.phase=a\x");
        assert_eq!(bad_escape.name, "");

        let escaped_equals = resolve(path, r"metadata.name=a\=b");
        assert_eq!(escaped_equals.name, "a=b");
        assert_eq!(
            resolve(path, "metadata.name=名前").name,
            "名前"
        );
        for bad in [".", "..", "a/b", "a%b"] {
            assert_eq!(
                resolve(path, &format!("metadata.name={bad}")).name,
                "",
                "{bad}"
            );
        }
        let named = "/api/v1/watch/namespaces/default/pods/web";
        let kept = resolve(named, "metadata.name=other");
        assert_eq!(kept.verb, "watch");
        assert_eq!(kept.name, "web");

        let legacy = resolve("/api/v1/watch/pods", r"metadata.name=a\=b");
        assert_eq!(legacy.verb, "watch");
        assert!(legacy.name.is_empty());

        let query = super::super::server::parse_query(Some(
            "watch=true&watch=false&fieldSelector=metadata.name%3Dfirst&fieldSelector=metadata.name%3Dwrong",
        ));
        let first = audit_attributes("GET", path, &query);
        assert_eq!(first.verb, "watch");
        assert_eq!(first.name, "first");

        let query = super::super::server::parse_query(Some("watch=true&fieldSelector=metadata.name%3Dfirst&timeoutSeconds=bad"));
        let invalid_option = audit_attributes("GET", path, &query);
        assert_eq!(invalid_option.verb, "watch");
        assert!(invalid_option.name.is_empty());
    }

    #[test]
    fn encode_event_omits_oversized_objects_and_retains_outcome() {
        let big = json!({"data": {"payload": "x".repeat(600)}});
        let mut event = sample_event(Some(big.clone()), Some(big.clone()));
        let mut line = Vec::new();

        // Fits requestObject once responseObject is omitted.
        encode_event(&mut event, &mut line, 1400).unwrap();
        let parsed: Value = serde_json::from_slice(&line).unwrap();
        assert!(line.len() <= 1400);
        assert!(parsed.get("requestObject").is_some());
        assert!(parsed.get("responseObject").is_none());
        assert_eq!(
            parsed["annotations"]["audit.litek8s.dev/response-object"],
            "omitted: size limit"
        );
        assert_eq!(parsed["responseStatus"]["code"], 201);

        // Neither object fits; both are omitted while the audit outcome is retained.
        let mut event = sample_event(Some(big.clone()), Some(big));
        encode_event(&mut event, &mut line, 900).unwrap();
        let parsed: Value = serde_json::from_slice(&line).unwrap();
        assert!(line.len() <= 900);
        assert!(parsed.get("requestObject").is_none());
        assert!(parsed.get("responseObject").is_none());
        assert_eq!(
            parsed["annotations"]["audit.litek8s.dev/response-object"],
            "omitted: size limit"
        );
        assert_eq!(
            parsed["annotations"]["audit.litek8s.dev/request-object"],
            "omitted: size limit"
        );
        assert_eq!(parsed["auditID"], "test-id");
        assert_eq!(parsed["objectRef"]["name"], "big");
        assert_eq!(parsed["responseStatus"]["code"], 201);
    }

    struct FiniteStream {
        chunks: Vec<Bytes>,
        remaining: u64,
    }

    impl HttpBody for FiniteStream {
        type Data = Bytes;
        type Error = io::Error;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            _cx: &mut TaskContext<'_>,
        ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
            if self.chunks.is_empty() {
                Poll::Ready(None)
            } else {
                let chunk = self.chunks.remove(0);
                self.remaining -= chunk.len() as u64;
                Poll::Ready(Some(Ok(Frame::data(chunk))))
            }
        }

        fn is_end_stream(&self) -> bool {
            self.chunks.is_empty()
        }

        fn size_hint(&self) -> SizeHint {
            SizeHint::with_exact(self.remaining)
        }
    }

    #[tokio::test]
    async fn streaming_completion_waits_for_finite_advertised_body() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let policy_path = dir.path().join("policy.yaml");
        let log_path = dir.path().join("audit.jsonl");
        std::fs::write(
            &policy_path,
            "apiVersion: audit.k8s.io/v1\nkind: Policy\nrules:\n- level: Metadata\n",
        )?;
        let audit = Audit::open(&Options {
            audit_policy_file: Some(policy_path),
            audit_log_path: Some(log_path.clone()),
            ..Default::default()
        })?
        .unwrap();

        let make_audit = |id: &str, uri: &str| RequestAudit {
            audit: audit.clone(),
            id: HeaderValue::from_str(id).unwrap(),
            received: Utc::now(),
            uri: uri.into(),
            source_ips: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            user_agent: "unit-test".into(),
            classified: false,
            record: None,
        };
        let stages = |id: &str| -> Vec<String> {
            std::fs::read_to_string(&log_path)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter(|e| e["auditID"] == id)
                .map(|e| e["stage"].as_str().unwrap().to_owned())
                .collect()
        };

        // Long-running request with a finite advertised body length.
        let mut req_audit = make_audit("finite-long", "/api/v1/namespaces/default/pods/web/log");
        assert!(
            req_audit
                .begin("GET", "/api/v1/namespaces/default/pods/web/log", &HashMap::new(), None, None)
                .await
        );
        let stream = FiniteStream {
            chunks: vec![Bytes::from_static(b"hello"), Bytes::from_static(b"world")],
            remaining: 10,
        };
        assert_eq!(stream.size_hint().exact(), Some(10));
        let response = req_audit
            .finish(Response::new(stream.boxed_unsync()))
            .await;
        assert_eq!(stages("finite-long"), ["RequestReceived", "ResponseStarted"]);
        let collected = response.into_body().collect().await?.to_bytes();
        assert_eq!(collected.as_ref(), b"helloworld");
        tokio::time::timeout(Duration::from_secs(2), async {
            while stages("finite-long").len() != 3 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        assert_eq!(
            stages("finite-long"),
            ["RequestReceived", "ResponseStarted", "ResponseComplete"]
        );

        // Non-long-running proxied response with a finite advertised body length.
        let mut req_audit = make_audit("finite-proxied", "/apis/custom.example.com/v1/items");
        assert!(
            req_audit
                .begin("GET", "/apis/custom.example.com/v1/items", &HashMap::new(), None, None)
                .await
        );
        req_audit.capture().unwrap().skip_response();
        let stream = FiniteStream {
            chunks: vec![Bytes::from_static(b"{\"items\":[]}")],
            remaining: 12,
        };
        let response = req_audit
            .finish(Response::new(stream.boxed_unsync()))
            .await;
        assert_eq!(stages("finite-proxied"), ["RequestReceived"]);
        let _ = response.into_body().collect().await?;
        tokio::time::timeout(Duration::from_secs(2), async {
            while stages("finite-proxied").len() != 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        assert_eq!(
            stages("finite-proxied"),
            ["RequestReceived", "ResponseComplete"]
        );
        Ok(())
    }

    struct OpenFollow {
        chunk: Option<Bytes>,
    }

    impl HttpBody for OpenFollow {
        type Data = Bytes;
        type Error = io::Error;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            _cx: &mut TaskContext<'_>,
        ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
            match self.chunk.take() {
                Some(chunk) => Poll::Ready(Some(Ok(Frame::data(chunk)))),
                None => Poll::Pending,
            }
        }

        fn is_end_stream(&self) -> bool {
            false
        }
    }

    #[tokio::test]
    async fn builtin_log_follow_completion_waits_for_the_body() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let policy_path = dir.path().join("policy.yaml");
        let log_path = dir.path().join("audit.jsonl");
        std::fs::write(
            &policy_path,
            "apiVersion: audit.k8s.io/v1\nkind: Policy\nrules:\n- level: Metadata\n  nonResourceURLs: [\"/litek8s/v1/logs*\"]\n",
        )?;
        let audit = Audit::open(&Options {
            audit_policy_file: Some(policy_path),
            audit_log_path: Some(log_path.clone()),
            ..Default::default()
        })?
        .unwrap();
        let stages = |id: &str| -> Vec<String> {
            std::fs::read_to_string(&log_path)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter(|e| e["auditID"] == id)
                .map(|e| e["stage"].as_str().unwrap().to_owned())
                .collect()
        };
        let path = "/litek8s/v1/logs";
        let follow = HashMap::from([("follow".into(), "true".into())]);
        let mut req_audit = RequestAudit {
            audit: audit.clone(),
            id: HeaderValue::from_str("logs-follow").unwrap(),
            received: Utc::now(),
            uri: format!("{path}?follow=true"),
            source_ips: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            user_agent: "unit-test".into(),
            classified: false,
            record: None,
        };
        assert!(req_audit.begin("GET", path, &follow, None, None).await);
        let response = req_audit
            .finish(Response::new(
                OpenFollow { chunk: Some(Bytes::from_static(b"{}\n")) }.boxed_unsync(),
            ))
            .await;
        assert_eq!(stages("logs-follow"), ["RequestReceived", "ResponseStarted"]);
        drop(response);
        tokio::time::timeout(Duration::from_secs(2), async {
            while stages("logs-follow").len() != 3 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        assert_eq!(
            stages("logs-follow"),
            ["RequestReceived", "ResponseStarted", "ResponseComplete"]
        );

        let mut once = RequestAudit {
            audit,
            id: HeaderValue::from_str("logs-once").unwrap(),
            received: Utc::now(),
            uri: path.into(),
            source_ips: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            user_agent: "unit-test".into(),
            classified: false,
            record: None,
        };
        assert!(once.begin("GET", path, &HashMap::new(), None, None).await);
        let _response = once.finish(Response::new(super::full(Bytes::from_static(b"{}\n")))).await;
        assert_eq!(stages("logs-once"), ["RequestReceived", "ResponseComplete"]);
        Ok(())
    }

    #[tokio::test]
    async fn repeated_follow_parameters_use_the_log_handlers_first_value() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let policy_path = dir.path().join("policy.yaml");
        let log_path = dir.path().join("audit.jsonl");
        std::fs::write(
            &policy_path,
            "apiVersion: audit.k8s.io/v1\nkind: Policy\nrules:\n- level: Metadata\n  nonResourceURLs: [\"/litek8s/v1/logs*\"]\n",
        )?;
        let audit = Audit::open(&Options {
            audit_policy_file: Some(policy_path),
            audit_log_path: Some(log_path.clone()),
            ..Default::default()
        })?
        .unwrap();
        let stages = |id: &str| -> Vec<String> {
            std::fs::read_to_string(&log_path)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter(|event| event["auditID"] == id)
                .map(|event| event["stage"].as_str().unwrap().to_owned())
                .collect()
        };
        let path = "/litek8s/v1/logs";
        // Last value is what a HashMap query keeps. The handler follows the first.
        let mut collapsed = HashMap::new();
        collapsed.insert("follow".into(), "false".into());
        let mut following = RequestAudit {
            audit: audit.clone(),
            id: HeaderValue::from_str("logs-repeated-follow").unwrap(),
            received: Utc::now(),
            uri: format!("{path}?follow=true&follow=false"),
            source_ips: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            user_agent: "unit-test".into(),
            classified: false,
            record: None,
        };
        assert!(following.begin("GET", path, &collapsed, None, None).await);
        let response = following
            .finish(Response::new(
                OpenFollow { chunk: Some(Bytes::from_static(b"{}\n")) }.boxed_unsync(),
            ))
            .await;
        assert_eq!(
            stages("logs-repeated-follow"),
            ["RequestReceived", "ResponseStarted"]
        );
        drop(response);
        tokio::time::timeout(Duration::from_secs(2), async {
            while stages("logs-repeated-follow").len() != 3 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        assert_eq!(
            stages("logs-repeated-follow"),
            ["RequestReceived", "ResponseStarted", "ResponseComplete"]
        );

        collapsed.insert("follow".into(), "true".into());
        let mut once = RequestAudit {
            audit,
            id: HeaderValue::from_str("logs-repeated-once").unwrap(),
            received: Utc::now(),
            uri: format!("{path}?follow=false&follow=true"),
            source_ips: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            user_agent: "unit-test".into(),
            classified: false,
            record: None,
        };
        assert!(once.begin("GET", path, &collapsed, None, None).await);
        let _response = once.finish(Response::new(super::full(Bytes::from_static(b"{}\n")))).await;
        assert_eq!(
            stages("logs-repeated-once"),
            ["RequestReceived", "ResponseComplete"]
        );
        Ok(())
    }

    #[tokio::test]
    async fn form_follow_waits_for_the_body_and_query_still_wins() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let policy_path = dir.path().join("policy.yaml");
        let log_path = dir.path().join("audit.jsonl");
        std::fs::write(
            &policy_path,
            "apiVersion: audit.k8s.io/v1\nkind: Policy\nrules:\n- level: Metadata\n  nonResourceURLs: [\"/litek8s/v1/logs*\"]\n",
        )?;
        let audit = Audit::open(&Options {
            audit_policy_file: Some(policy_path),
            audit_log_path: Some(log_path.clone()),
            ..Default::default()
        })?
        .unwrap();
        let stages = |id: &str| -> Vec<String> {
            std::fs::read_to_string(&log_path)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter(|event| event["auditID"] == id)
                .map(|event| event["stage"].as_str().unwrap().to_owned())
                .collect()
        };
        let path = "/litek8s/v1/logs";
        let secret = "synthetic-log-secret";
        let mut following = RequestAudit {
            audit: audit.clone(),
            id: HeaderValue::from_str("logs-form-follow").unwrap(),
            received: Utc::now(),
            uri: format!("{path}?follow="),
            source_ips: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            user_agent: "unit-test".into(),
            classified: false,
            record: None,
        };
        assert!(
            following
                .begin("POST", path, &HashMap::new(), None, None)
                .await
        );
        let parsed = crate::obs::api::Params::parse(
            "follow=",
            format!("follow=true&grep={secret}").as_bytes(),
            "application/x-www-form-urlencoded",
        );
        assert!(parsed.is_follow());
        following.observe_parsed_log_follow(parsed.is_follow());
        let response = following
            .finish(Response::new(
                OpenFollow { chunk: Some(Bytes::from_static(b"{}\n")) }.boxed_unsync(),
            ))
            .await;
        assert_eq!(
            stages("logs-form-follow"),
            ["RequestReceived", "ResponseStarted"]
        );
        assert!(!std::fs::read_to_string(&log_path)?.contains(secret));
        drop(response);
        tokio::time::timeout(Duration::from_secs(2), async {
            while stages("logs-form-follow").len() != 3 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        assert_eq!(
            stages("logs-form-follow"),
            ["RequestReceived", "ResponseStarted", "ResponseComplete"]
        );

        let mut query_wins = RequestAudit {
            audit,
            id: HeaderValue::from_str("logs-query-wins").unwrap(),
            received: Utc::now(),
            uri: format!("{path}?follow=false"),
            source_ips: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            user_agent: "unit-test".into(),
            classified: false,
            record: None,
        };
        assert!(
            query_wins
                .begin("POST", path, &HashMap::new(), None, None)
                .await
        );
        let parsed = crate::obs::api::Params::parse(
            "follow=false",
            b"follow=true",
            "application/x-www-form-urlencoded",
        );
        assert!(!parsed.is_follow());
        query_wins.observe_parsed_log_follow(parsed.is_follow());
        let _response = query_wins
            .finish(Response::new(super::full(Bytes::from_static(b"{}\n"))))
            .await;
        assert_eq!(
            stages("logs-query-wins"),
            ["RequestReceived", "ResponseComplete"]
        );
        Ok(())
    }

    struct HeldBody {
        started: Option<oneshot::Sender<()>>,
    }

    impl HttpBody for HeldBody {
        type Data = Bytes;
        type Error = io::Error;

        fn poll_frame(
            self: Pin<&mut Self>,
            _cx: &mut TaskContext<'_>,
        ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
            if let Some(started) = self.get_mut().started.take() {
                let _ = started.send(());
            }
            Poll::Pending
        }

        fn is_end_stream(&self) -> bool {
            false
        }

        fn size_hint(&self) -> SizeHint {
            SizeHint::with_exact(2)
        }
    }

    fn hold_after_accept(audit: &Audit) {
        *audit.after_accept.lock().unwrap() = Some(Arc::new(tokio::sync::Notify::new()));
    }

    #[tokio::test]
    async fn cancelling_finish_before_response_started_is_accepted_emits_terminal() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let policy_path = dir.path().join("policy.yaml");
        let log_path = dir.path().join("audit.jsonl");
        std::fs::write(
            &policy_path,
            "apiVersion: audit.k8s.io/v1\nkind: Policy\nrules:\n- level: RequestResponse\n",
        )?;
        let audit = Audit::open(&Options {
            audit_policy_file: Some(policy_path),
            audit_log_path: Some(log_path.clone()),
            ..Default::default()
        })?
        .unwrap();
        let stages = || -> Vec<Value> {
            std::fs::read_to_string(&log_path)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .filter(|event: &Value| event["auditID"] == "cancel-before")
                .collect()
        };
        let mut req = RequestAudit {
            audit,
            id: HeaderValue::from_str("cancel-before").unwrap(),
            received: Utc::now(),
            uri: "/api/v1/namespaces/default/pods/web/log".into(),
            source_ips: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            user_agent: "unit-test".into(),
            classified: false,
            record: None,
        };
        assert!(
            req.begin(
                "GET",
                "/api/v1/namespaces/default/pods/web/log",
                &HashMap::new(),
                None,
                None,
            )
            .await
        );
        let (started, started_rx) = oneshot::channel();
        let response = Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .header(CONTENT_TYPE, "application/json")
            .body(
                HeldBody {
                    started: Some(started),
                }
                .boxed_unsync(),
            )
            .unwrap();
        let task = tokio::spawn(async move {
            let _response = req.finish(response).await;
        });
        tokio::time::timeout(Duration::from_secs(2), started_rx).await??;
        task.abort();
        let _ = task.await;
        tokio::time::timeout(Duration::from_secs(2), async {
            while stages().len() < 3 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        let logged = stages();
        assert_eq!(
            logged
                .iter()
                .map(|event| event["stage"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["RequestReceived", "ResponseStarted", "ResponseComplete"]
        );
        assert_eq!(logged[2]["responseStatus"]["code"], 400);
        Ok(())
    }

    #[tokio::test]
    async fn cancelling_finish_after_response_started_is_accepted_emits_completion() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let policy_path = dir.path().join("policy.yaml");
        let log_path = dir.path().join("audit.jsonl");
        std::fs::write(
            &policy_path,
            "apiVersion: audit.k8s.io/v1\nkind: Policy\nrules:\n- level: Metadata\n",
        )?;
        let audit = Audit::open(&Options {
            audit_policy_file: Some(policy_path),
            audit_log_path: Some(log_path.clone()),
            ..Default::default()
        })?
        .unwrap();
        hold_after_accept(&audit);
        let stages = |id: &str| -> Vec<String> {
            std::fs::read_to_string(&log_path)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter(|event| event["auditID"] == id)
                .map(|event| event["stage"].as_str().unwrap().to_owned())
                .collect()
        };
        let mut req = RequestAudit {
            audit: audit.clone(),
            id: HeaderValue::from_str("cancel-after").unwrap(),
            received: Utc::now(),
            uri: "/api/v1/namespaces/default/pods/web/log".into(),
            source_ips: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            user_agent: "unit-test".into(),
            classified: false,
            record: None,
        };
        assert!(
            req.begin(
                "GET",
                "/api/v1/namespaces/default/pods/web/log",
                &HashMap::new(),
                None,
                None,
            )
            .await
        );
        let response = Response::builder()
            .status(StatusCode::OK)
            .body(OpenFollow { chunk: None }.boxed_unsync())
            .unwrap();
        let task = tokio::spawn(async move {
            let _response = req.finish(response).await;
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while stages("cancel-after") != ["RequestReceived", "ResponseStarted"] {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        task.abort();
        let _ = task.await;
        tokio::time::timeout(Duration::from_secs(2), async {
            while stages("cancel-after").len() != 3 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        assert_eq!(
            stages("cancel-after"),
            ["RequestReceived", "ResponseStarted", "ResponseComplete"]
        );

        let mut failed = RequestAudit {
            audit,
            id: HeaderValue::from_str("cancel-auth").unwrap(),
            received: Utc::now(),
            uri: "/api/v1/namespaces/default/secrets".into(),
            source_ips: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            user_agent: "unit-test".into(),
            classified: false,
            record: None,
        };
        assert!(
            failed
                .begin(
                    "GET",
                    "/api/v1/namespaces/default/secrets",
                    &HashMap::new(),
                    None,
                    Some("Authentication failed".into()),
                )
                .await
        );
        let response = Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .body(super::full(Bytes::from_static(b"{}")))
            .unwrap();
        let task = tokio::spawn(async move {
            let _response = failed.finish(response).await;
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while stages("cancel-auth") != ["ResponseStarted"] {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        task.abort();
        let _ = task.await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        let logged = stages("cancel-auth");
        assert_eq!(logged, ["ResponseStarted"]);
        Ok(())
    }
}
