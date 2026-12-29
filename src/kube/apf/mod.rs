//! API Priority and Fairness. A seat represents one HTTP handler or the
//! initialization of one watch. Bundled controllers use the store directly.
mod config;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Bound::{Excluded, Included, Unbounded};
use std::sync::{Arc, LazyLock, Mutex, Once};
use std::time::Duration;

use hyper::header::{HeaderMap, HeaderValue};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use super::rbac::{Attributes, UserInfo};
use super::store::Store;
use config::{Flow, Mode, Priority, Queuing};

pub(crate) use config::{GROUP, LEVELS, SCHEMAS, bootstrap_objects, default_kind, validate};

const NOMINAL_SEATS: u64 = 64;
const MAX_WAITING: usize = 4096;
const MAX_WAITING_PER_LEVEL: usize = 1024;
pub(super) const WAIT_LIMIT: Duration = Duration::from_secs(10);

static ANONYMOUS: LazyLock<UserInfo> = LazyLock::new(UserInfo::anonymous);

/// Check the stored reference before applying the in-memory recovery defaults.
pub(super) fn reconcile_schema(
    api: &super::server::ApiState,
    name: &str,
) -> Result<super::controllers::Requeue, super::server::ApiError> {
    use super::controllers::util;
    use serde_json::json;

    let Some(schema) = api.get_object(GROUP, SCHEMAS, "", name) else {
        return Ok(None);
    };
    let level = util::s(&schema, "/spec/priorityLevelConfiguration/name");
    let found = api.get_object(GROUP, LEVELS, "", level).is_some_and(|mut obj| {
        default_kind("PriorityLevelConfiguration", &mut obj);
        Priority::parse(&obj).is_ok()
    });
    let (status, reason, detail) = if found {
        ("False", "Found", "and it exists")
    } else {
        ("True", "NotFound", "but there is no such object")
    };
    let message = format!("This FlowSchema references the PriorityLevelConfiguration object named {level:?} {detail}");
    let mut conditions = util::conditions_of(&schema);
    let current = conditions.iter_mut().find(|c| c["type"] == "Dangling");
    if current.as_ref().is_some_and(|c| {
        c["status"] == status && c["reason"] == reason && c["message"] == message
    }) {
        return Ok(None);
    }
    let condition = json!({
        "type": "Dangling", "status": status, "reason": reason, "message": message,
        "lastTransitionTime": util::rfc3339(util::now())
    });
    if let Some(existing) = current {
        *existing = condition;
    } else {
        conditions.push(condition);
    }
    util::write_status(api, GROUP, SCHEMAS, &schema, json!({"conditions": conditions}))?;
    Ok(None)
}

pub(crate) struct Apf {
    state: Arc<Mutex<State>>,
    following: Once,
}

impl Default for Apf {
    fn default() -> Self {
        Self {
            state: Default::default(),
            following: Once::new(),
        }
    }
}

#[derive(Default)]
struct State {
    generation: Option<u64>,
    flows: Vec<Flow>,
    levels: BTreeMap<Arc<str>, Level>,
    seats: SeatPool,
    waiting: usize,
    waiting_levels: BTreeSet<Arc<str>>,
    last_dispatch_level: Option<Arc<str>>,
    next_id: u64,
    rejected: [u64; 5],
}

#[derive(Default)]
struct SeatPool {
    budget: usize,
    // Sum of max(protected, executing) across levels. An idle protected seat
    // costs as much as an occupied seat, so loans cannot consume it.
    used: usize,
    executing: usize,
}

impl SeatPool {
    fn can_start(&self, level: &Level) -> bool {
        level.executing < level.maximum
            && self.executing < self.budget
            && (level.executing < level.protected || self.used < self.budget)
    }

    fn acquire(&mut self, level: &mut Level) {
        self.used += usize::from(level.executing >= level.protected);
        self.executing += 1;
        level.executing += 1;
    }

    fn release(&mut self, level: &mut Level) {
        self.used -= usize::from(level.executing > level.protected);
        self.executing -= 1;
        level.executing -= 1;
    }
}

struct Level {
    uid: String,
    mode: Mode,
    configured: bool,
    nominal: usize,
    protected: usize,
    maximum: usize,
    executing: usize,
    waiting: usize,
    queues: BTreeMap<usize, VecDeque<Entry>>,
    next_hand_offset: usize,
    last_dispatch: usize,
}

struct Entry {
    id: u64,
    send: oneshot::Sender<Seat>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Rejection {
    ConcurrencyLimit,
    QueueFull,
    WaitingLimit,
    Timeout,
    Reconfigured,
}

impl Rejection {
    fn label(self) -> &'static str {
        match self {
            Self::ConcurrencyLimit => "concurrency-limit",
            Self::QueueFull => "queue-full",
            Self::WaitingLimit => "waiting-limit",
            Self::Timeout => "time-out",
            Self::Reconfigured => "reconfigured",
        }
    }

    fn all() -> [Self; 5] {
        [
            Self::ConcurrencyLimit,
            Self::QueueFull,
            Self::WaitingLimit,
            Self::Timeout,
            Self::Reconfigured,
        ]
    }
}

pub(crate) struct Classification {
    flow_uid: String,
    priority_uid: String,
}

impl Classification {
    pub fn set_headers(&self, headers: &mut HeaderMap) {
        for (name, value) in [
            ("x-kubernetes-pf-flowschema-uid", &self.flow_uid),
            ("x-kubernetes-pf-prioritylevel-uid", &self.priority_uid),
        ] {
            if !value.is_empty()
                && let Ok(value) = HeaderValue::from_str(value)
            {
                headers.insert(name, value);
            }
        }
    }
}

/// A dispatched seat, including a grant sent to a waiter that has not
/// polled its receiver yet. Dropping either returns the seat.
pub(crate) struct Seat {
    state: Option<Arc<Mutex<State>>>,
    level: Arc<str>,
}

impl Seat {
    fn new(state: &Arc<Mutex<State>>, level: Arc<str>) -> Self {
        Self {
            state: Some(state.clone()),
            level,
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let Some(shared) = self.state.take() else {
            return;
        };
        let mut state = shared.lock().unwrap();
        let State { levels, seats, .. } = &mut *state;
        let level = levels.get_mut(&self.level).unwrap();
        seats.release(level);
        if !level.configured && level.executing == 0 {
            levels.remove(&self.level);
        }
        if state.waiting != 0 {
            state.dispatch_one(&shared);
        }
    }
}

struct Waiter {
    state: Arc<Mutex<State>>,
    level: Arc<str>,
    queue: usize,
    id: u64,
}

impl Drop for Waiter {
    fn drop(&mut self) {
        let mut state = self.state.lock().unwrap();
        let Some(level) = state.levels.get_mut(&self.level) else {
            return;
        };
        let Some(queue) = level.queues.get_mut(&self.queue) else {
            return;
        };
        let Some(index) = queue.iter().position(|e| e.id == self.id) else {
            return;
        };
        queue.remove(index);
        if queue.is_empty() {
            level.queues.remove(&self.queue);
        }
        level.waiting -= 1;
        if level.waiting == 0 {
            state.waiting_levels.remove(&self.level);
        }
        state.waiting -= 1;
        if state.waiting == 0 {
            state.last_dispatch_level = None;
        }
    }
}

enum Admission {
    Execute(Option<Seat>),
    Wait(Waiter, oneshot::Receiver<Seat>),
    Reject(Rejection),
}

impl Apf {
    /// Apply replicated and local config changes even if every APF client
    /// is waiting. The request path also checks the generation so a request
    /// after a completed write sees that write without waiting for this task.
    pub fn follow(&self, store: &Arc<Store>) {
        self.following.call_once(|| {
            let mut changes = store.apf_changes();
            let store = Arc::downgrade(store);
            let shared = Arc::downgrade(&self.state);
            tokio::spawn(async move {
                while changes.changed().await.is_ok() {
                    let (Some(store), Some(shared)) = (store.upgrade(), shared.upgrade()) else {
                        return;
                    };
                    shared.lock().unwrap().refresh(&store, &shared);
                }
            });
        });
    }

    pub async fn admit(
        &self,
        store: &Store,
        user: Option<&UserInfo>,
        attrs: &Attributes,
        wait_until: Option<tokio::time::Instant>,
    ) -> (Classification, Result<Option<Seat>, Rejection>) {
        let (classification, admission) = {
            let mut state = self.state.lock().unwrap();
            state.refresh(store, &self.state);
            state.start(&self.state, user.unwrap_or(&ANONYMOUS), attrs)
        };
        let result = match admission {
            Admission::Execute(seat) => Ok(seat),
            Admission::Reject(reason) => Err(reason),
            Admission::Wait(_waiter, receiver) => {
                let wait_until = wait_until.unwrap_or_else(|| tokio::time::Instant::now() + WAIT_LIMIT);
                match tokio::time::timeout_at(wait_until, receiver).await {
                    Ok(Ok(seat)) => Ok(Some(seat)),
                    Ok(Err(_)) => Err(Rejection::Reconfigured),
                    Err(_) => Err(Rejection::Timeout),
                }
            }
        };
        if let Err(reason) = result {
            self.state.lock().unwrap().rejected[reason as usize] += 1;
        }
        (classification, result)
    }

    pub fn render(&self, out: &mut String) {
        use std::fmt::Write;
        let state = self.state.lock().unwrap();
        // A removed level may still own seats while requests drain. Only
        // advertise nominal allocations for the current configuration.
        out.push_str("# TYPE apiserver_flowcontrol_nominal_limit_seats gauge\n");
        for (name, level) in &state.levels {
            if level.configured {
                let _ = writeln!(out, "apiserver_flowcontrol_nominal_limit_seats{{priority_level={name:?}}} {}", level.nominal);
            }
        }
        for (name, level) in &state.levels {
            if level.mode == Mode::Exempt {
                continue;
            }
            // Use debug formatting to quote legacy names in Prometheus labels.
            for (metric, value) in [
                ("queued_requests", level.waiting),
                ("executing_requests", level.executing),
                ("nominal_seats", level.nominal),
                (
                    "queue_entry_bytes",
                    level
                        .queues
                        .values()
                        .map(|queue| queue.capacity() * std::mem::size_of::<Entry>())
                        .sum(),
                ),
            ] {
                let _ = writeln!(
                    out,
                    "litek8s_apf_{metric}{{priority_level={name:?}}} {value}"
                );
            }
        }
        let _ = writeln!(out, "litek8s_apf_waiting_limit {MAX_WAITING}");
        let _ = writeln!(out, "litek8s_apf_waiting_requests {}", state.waiting);
        let _ = writeln!(
            out,
            "litek8s_apf_active_queues {}",
            state.levels.values().map(|l| l.queues.len()).sum::<usize>()
        );
        for reason in Rejection::all() {
            let _ = writeln!(
                out,
                "litek8s_apf_rejected_requests_total{{reason=\"{}\"}} {}",
                reason.label(),
                state.rejected[reason as usize]
            );
        }
    }
}

impl State {
    fn refresh(&mut self, store: &Store, shared: &Arc<Mutex<Self>>) {
        if self.generation == Some(store.apf_generation()) {
            return;
        }
        let snapshot = store.apf_snapshot();
        let mut priorities = BTreeMap::new();
        let mut flows = Vec::new();
        for (kind, raw) in snapshot.objects {
            let Ok(mut obj) = serde_json::from_slice::<Value>(&raw) else {
                continue;
            };
            config::default_kind(kind, &mut obj);
            if kind == "PriorityLevelConfiguration" {
                if let Ok(priority) = Priority::parse(&obj) {
                    priorities.insert(priority.name.clone(), priority);
                }
            } else if let Ok(flow) = Flow::parse(&obj) {
                flows.push(flow);
            }
        }
        for name in ["exempt", "catch-all"] {
            priorities
                .entry(name.to_string())
                .or_insert_with(|| Priority::parse(&config::mandatory_level(name)).unwrap());
            if !flows.iter().any(|f| f.name == name) {
                flows.push(Flow::parse(&config::mandatory_flow(name)).unwrap());
            }
        }
        flows.retain(|flow| priorities.contains_key(flow.level()));
        flows.sort_unstable_by(|a, b| a.order().cmp(&b.order()));
        self.flows = flows;
        self.generation = Some(snapshot.generation);

        self.levels.retain(|name, level| {
            level.configured = priorities.contains_key(&**name);
            if !level.configured {
                self.waiting -= level.clear_queues();
                level.nominal = 0;
                level.protected = 0;
                level.maximum = 0;
            }
            level.configured || level.executing > 0
        });
        let shares = priorities.values().map(|p| p.shares).sum::<u64>();
        for (_, priority) in priorities {
            let level = self
                .levels
                .entry(priority.name.into())
                .or_insert_with(|| Level::new(priority.mode));
            if level.mode != priority.mode || level.uid != priority.uid {
                self.waiting -= level.clear_queues();
            }
            level.uid = priority.uid;
            level.mode = priority.mode;
            level.nominal = (NOMINAL_SEATS * priority.shares).div_ceil(shares) as usize;
            level.protected =
                level.nominal - rounded_percent(level.nominal, priority.lendable_percent);
            level.maximum = priority
                .borrowing_limit_percent
                .map_or(usize::MAX, |percent| {
                    level
                        .nominal
                        .saturating_add(rounded_percent(level.nominal, percent))
                });
        }
        // Per-level rounding defines the same total capacity as nominal-only APF.
        self.seats.budget = self.levels.values().map(|level| level.nominal).sum();
        // Deleted levels contribute their outstanding executions until they drain.
        self.seats.used = self
            .levels
            .values()
            .map(|level| level.protected.max(level.executing))
            .sum();
        self.waiting_levels.retain(|name| {
            self.levels
                .get(name)
                .is_some_and(|level| level.waiting != 0)
        });
        // Dispatch against the complete new allocation. A policy change can
        // create room for several requests even if the changed level is idle.
        while self.dispatch_one(shared) {}
    }

    fn start(
        &mut self,
        shared: &Arc<Mutex<Self>>,
        user: &UserInfo,
        attrs: &Attributes,
    ) -> (Classification, Admission) {
        let schema = self
            .flows
            .iter()
            .find(|f| f.matches(user, attrs))
            .unwrap_or_else(|| self.flows.iter().find(|f| f.name == "catch-all").unwrap());
        let (name, level) = self.levels.get_key_value(schema.level()).unwrap();
        let classification = Classification {
            flow_uid: schema.uid.clone(),
            priority_uid: level.uid.clone(),
        };
        if level.mode == Mode::Exempt {
            return (classification, Admission::Execute(None));
        }
        if level.waiting == 0 && self.seats.can_start(level) {
            let name = name.clone();
            self.seats.acquire(self.levels.get_mut(&name).unwrap());
            return (
                classification,
                Admission::Execute(Some(Seat::new(shared, name))),
            );
        }
        let Mode::Queue(config) = level.mode else {
            return (
                classification,
                Admission::Reject(Rejection::ConcurrencyLimit),
            );
        };
        if self.waiting >= MAX_WAITING || level.waiting >= MAX_WAITING_PER_LEVEL {
            return (classification, Admission::Reject(Rejection::WaitingLimit));
        }
        let hash = if config.queues > 1 {
            flow_hash(&schema.name, schema.distinguisher(user, attrs))
        } else {
            0
        };
        let name = name.clone();
        let level = self.levels.get_mut(&name).unwrap();
        let index = choose_queue(config, hash, &level.queues, level.next_hand_offset);
        level.next_hand_offset = (level.next_hand_offset + 1) % config.hand_size;
        let queue = level.queues.entry(index).or_default();
        if queue.len() >= config.queue_length_limit {
            return (classification, Admission::Reject(Rejection::QueueFull));
        }
        let id = self.next_id;
        self.next_id += 1;
        let (send, receiver) = oneshot::channel();
        queue.push_back(Entry { id, send });
        if level.waiting == 0 {
            self.waiting_levels.insert(name.clone());
        }
        level.waiting += 1;
        self.waiting += 1;
        (
            classification,
            Admission::Wait(
                Waiter {
                    state: shared.clone(),
                    level: name,
                    queue: index,
                    id,
                },
                receiver,
            ),
        )
    }

    fn next_waiting_level(&self) -> Option<Arc<str>> {
        let after = self.waiting_levels.range::<Arc<str>, _>((
            self.last_dispatch_level
                .as_ref()
                .map_or(Unbounded, Excluded),
            Unbounded,
        ));
        let before = self.last_dispatch_level.iter().flat_map(|last| {
            self.waiting_levels
                .range::<Arc<str>, _>((Unbounded, Included(last)))
        });
        let mut borrower = None;
        for name in after.chain(before) {
            let level = &self.levels[name];
            if self.seats.can_start(level) {
                if level.executing < level.nominal {
                    return Some(name.clone());
                }
                borrower.get_or_insert(name);
            }
        }
        borrower.cloned()
    }

    // A completion makes room for at most one new seat. Give levels below
    // nominal first claim so a donor with demand can reclaim shared seats.
    // Rotate among eligible levels and keep each level's queue rotation.
    fn dispatch_one(&mut self, shared: &Arc<Mutex<Self>>) -> bool {
        while self.waiting != 0 {
            let Some(name) = self.next_waiting_level() else {
                return false;
            };
            let level = self.levels.get_mut(&name).unwrap();
            let (&index, _) = level
                .queues
                .range((Excluded(level.last_dispatch), Unbounded))
                .next()
                .or_else(|| level.queues.first_key_value())
                .unwrap();
            level.last_dispatch = index;
            let queue = level.queues.get_mut(&index).unwrap();
            let entry = queue.pop_front().unwrap();
            if queue.is_empty() {
                level.queues.remove(&index);
            }
            level.waiting -= 1;
            if level.waiting == 0 {
                self.waiting_levels.remove(&name);
            }
            self.waiting -= 1;
            let seat = Seat::new(shared, name.clone());
            match entry.send.send(seat) {
                Ok(()) => {
                    self.seats.acquire(level);
                    self.last_dispatch_level = (self.waiting != 0).then_some(name);
                    return true;
                }
                Err(mut seat) => {
                    // Receiver canceled just before dispatch. Disarm before
                    // dropping the seat since this lock is already held.
                    seat.state = None;
                }
            }
        }
        self.last_dispatch_level = None;
        false
    }
}

impl Level {
    fn new(mode: Mode) -> Self {
        Self {
            uid: String::new(),
            mode,
            configured: true,
            nominal: 0,
            protected: 0,
            maximum: 0,
            executing: 0,
            waiting: 0,
            queues: BTreeMap::new(),
            next_hand_offset: 0,
            last_dispatch: usize::MAX,
        }
    }

    fn clear_queues(&mut self) -> usize {
        self.queues.clear();
        self.next_hand_offset = 0;
        self.last_dispatch = usize::MAX;
        std::mem::take(&mut self.waiting)
    }
}

fn rounded_percent(seats: usize, percent: u64) -> usize {
    usize::try_from((seats as u64 * percent + 50) / 100).unwrap_or(usize::MAX)
}

fn flow_hash(schema: &str, distinguisher: &str) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(schema);
    hasher.update([0]);
    hasher.update(distinguisher);
    u64::from_le_bytes(hasher.finalize()[..8].try_into().unwrap())
}

/// The upstream shuffle-sharding deal. With single-seat requests, the
/// minimum queued seat count is the shortest queue in the dealt hand.
fn choose_queue(
    config: Queuing,
    mut hash: u64,
    queues: &BTreeMap<usize, VecDeque<Entry>>,
    offset: usize,
) -> usize {
    if config.queues == 1 {
        return 0;
    }
    let mut remainders = [0; 60]; // Entropy validation bounds handSize to 60.
    let hand = &mut remainders[..config.hand_size];
    for (i, remainder) in hand.iter_mut().enumerate() {
        let divisor = (config.queues - i) as u64;
        *remainder = (hash % divisor) as usize;
        hash /= divisor;
    }
    let mut best = (usize::MAX, 0);
    // A priority level rotates the first card to avoid favoring shared
    // queues when different flows deal overlapping hands.
    for step in 0..hand.len() {
        let i = (offset + step) % hand.len();
        let mut card = hand[i];
        for &prior in hand[..i].iter().rev() {
            if card >= prior {
                card += 1;
            }
        }
        let length = queues.get(&card).map_or(0, VecDeque::len);
        if length < best.0 {
            best = (length, card);
        }
        if length == 0 {
            break;
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::rbac::{self, Attributes};
    use crate::kube::store::ObjectKey;
    use serde_json::json;

    fn configured() -> (Apf, Store) {
        let store = Store::open(None).unwrap();
        for (plural, mut obj) in bootstrap_objects() {
            let name = obj["metadata"]["name"].as_str().unwrap().to_string();
            obj["metadata"]["uid"] = json!(name);
            store
                .create(ObjectKey::new(GROUP, plural, "", &name), obj)
                .unwrap();
        }
        (Apf::default(), store)
    }

    #[tokio::test]
    async fn apf_nominal_metric_tracks_configured_levels_and_version_classification() {
        let (apf, store) = configured();
        let level = ObjectKey::new(GROUP, config::LEVELS, "", "test");
        store.create(level.clone(), json!({
            "metadata": {"name": "test", "uid": "test-uid"},
            "spec": {"type": "Limited", "limited": {"nominalConcurrencyShares": 1,
                "limitResponse": {"type": "Reject"}}}
        })).unwrap();
        store.create(ObjectKey::new(GROUP, config::SCHEMAS, "", "sample"), json!({
            "metadata": {"name": "sample", "uid": "sample-uid"},
            "spec": {"matchingPrecedence": 1000, "priorityLevelConfiguration": {"name": "test"},
                "distinguisherMethod": {"type": "ByUser"},
                "rules": [{"subjects": [{"kind": "User", "user": {"name": "noxu"}}],
                    "nonResourceRules": [{"verbs": ["*"], "nonResourceURLs": ["*"]}]}]}
        })).unwrap();
        let attrs = rbac::attributes_of("GET", "/version", &Default::default());
        let user = UserInfo { username: "noxu".into(), ..Default::default() }.authenticated();
        let (matched, seat) = apf.admit(&store, Some(&user), &attrs, None).await;
        let _active = seat.unwrap().unwrap();
        let mut headers = HeaderMap::new();
        matched.set_headers(&mut headers);
        assert_eq!(headers["x-kubernetes-pf-flowschema-uid"], "sample-uid");
        assert_eq!(headers["x-kubernetes-pf-prioritylevel-uid"], "test-uid");
        let metrics = || {
            let mut text = String::new();
            apf.render(&mut text);
            text
        };
        let sample = r#"apiserver_flowcontrol_nominal_limit_seats{priority_level="test"}"#;
        let text = metrics();
        assert!(text.contains(&format!("{sample} 1\n")), "{text}");
        assert!(text.contains("litek8s_apf_nominal_seats{priority_level=\"test\"} 1\n"));

        let mut policy = store.get(&level).unwrap();
        policy["spec"]["limited"]["nominalConcurrencyShares"] = json!(100);
        store.update(level.clone(), policy, None).unwrap();
        refresh(&apf, &store);
        let nominal = apf.state.lock().unwrap().levels["test"].nominal;
        assert!(nominal > 1);
        assert!(metrics().contains(&format!("{sample} {nominal}\n")));

        // The outstanding seat keeps the deleted level alive until it drains.
        store.delete(&level, None).unwrap();
        let (fallback, _) = apf.admit(&store, Some(&user), &attrs, None).await;
        assert!(!fallback.flow_uid.is_empty() && fallback.flow_uid != "sample-uid");
        assert!(!fallback.priority_uid.is_empty() && fallback.priority_uid != "test-uid");
        assert!(!metrics().contains(sample));
    }

    #[tokio::test]
    async fn apf_classifies_node_leases_controllers_probes_and_cluster_lists() {
        let (apf, store) = configured();
        let node = UserInfo {
            username: "system:node:alpha".into(),
            groups: vec!["system:nodes".into()],
            ..Default::default()
        }
        .authenticated();
        let controller = UserInfo {
            username: "system:kube-controller-manager".into(),
            ..Default::default()
        }
        .authenticated();
        let admin = UserInfo {
            groups: vec!["system:masters".into()],
            ..Default::default()
        }
        .authenticated();
        let user = UserInfo {
            username: "system:serviceaccount:kube-system:apf-check".into(),
            ..Default::default()
        }
        .authenticated();
        let lease = "/apis/coordination.k8s.io/v1/namespaces/kube-node-lease/leases/alpha";
        for (user, method, path, flow, level) in [
            (Some(&node), "PATCH", lease, "system-node-high", "node-high"),
            (
                Some(&controller),
                "PUT",
                lease,
                "system-leader-election",
                "leader-election",
            ),
            (
                Some(&controller),
                "PATCH",
                "/api/v1/namespaces/default/pods/web/status",
                "kube-controller-manager",
                "workload-high",
            ),
            (
                Some(&user),
                "GET",
                "/api/v1/pods",
                "kube-system-service-accounts",
                "workload-high",
            ),
            (None, "GET", "/readyz/verbose", "probes", "exempt"),
            (
                None,
                "GET",
                "/readyz-other",
                "global-default",
                "global-default",
            ),
            (Some(&admin), "GET", "/api/v1/pods", "exempt", "exempt"),
        ] {
            let attrs = rbac::attributes_of(method, path, &Default::default());
            let (classification, seat) = apf.admit(&store, user, &attrs, None).await;
            assert_eq!(classification.flow_uid, flow, "{method} {path}");
            assert_eq!(classification.priority_uid, level);
            assert_eq!(seat.unwrap().is_none(), level == "exempt");
        }
    }

    #[tokio::test]
    async fn apf_switches_policy_on_storage_updates_and_ignores_dangling_schemas() {
        let (apf, store) = configured();
        for name in ["z", "a"] {
            store.create(ObjectKey::new(GROUP, config::SCHEMAS, "", name), json!({
                "metadata": {"name": name, "uid": name},
                "spec": {"matchingPrecedence": 100, "priorityLevelConfiguration": {"name": "test"},
                    "distinguisherMethod": {"type": "ByNamespace"},
                    "rules": [{"subjects": [{"kind": "User", "user": {"name": "*"}}],
                        "resourceRules": [{"apiGroups": [""], "verbs": ["watch"], "resources": ["pods"], "namespaces": ["*"]}]}]}
            })).unwrap();
        }
        let attrs = rbac::attributes_of(
            "GET",
            "/api/v1/namespaces/default/pods",
            &[("watch".into(), "true".into())].into(),
        );
        assert_eq!(
            apf.admit(&store, None, &attrs, None).await.0.flow_uid,
            "global-default"
        );
        let key = ObjectKey::new(GROUP, config::LEVELS, "", "test");
        store.create(key.clone(), json!({"metadata": {"name": "test", "uid": "test"},
            "spec": {"type": "Limited", "limited": {"nominalConcurrencyShares": 1, "borrowingLimitPercent": 0,
                "limitResponse": {"type": "Reject"}}}
        })).unwrap();
        let (classification, seat) = apf.admit(&store, None, &attrs, None).await;
        assert_eq!(classification.flow_uid, "a");
        assert_eq!(
            apf.state
                .lock()
                .unwrap()
                .flows
                .iter()
                .find(|f| f.name == "a")
                .unwrap()
                .distinguisher(&ANONYMOUS, &attrs),
            "default"
        );
        let (_, rejected) = apf.admit(&store, None, &attrs, None).await;
        assert!(matches!(rejected, Err(Rejection::ConcurrencyLimit)));
        let cluster = rbac::attributes_of(
            "GET",
            "/api/v1/pods",
            &[("watch".into(), "true".into())].into(),
        );
        assert_eq!(
            apf.admit(&store, None, &cluster, None).await.0.flow_uid,
            "global-default"
        );
        store.delete(&key, None).unwrap();
        assert_eq!(
            apf.admit(&store, None, &attrs, None).await.0.flow_uid,
            "global-default"
        );
        drop(seat);
        assert!(!apf.state.lock().unwrap().levels.contains_key("test"));
    }

    #[test]
    fn apf_shares_idle_default_seats_and_prioritizes_donors_below_nominal() {
        let (apf, store) = configured();
        refresh(&apf, &store);
        let shared = &apf.state;
        // Six nominal seats and 36 lendable seats from the other levels.
        let mut ordinary: Vec<_> = (0..42)
            .map(|_| executing(take(shared, &ANONYMOUS)))
            .collect();
        let node = UserInfo {
            username: "system:node:alpha".into(),
            groups: vec!["system:nodes".into()],
            ..Default::default()
        }
        .authenticated();
        let attrs = rbac::attributes_of("GET", "/api/v1/nodes", &Default::default());
        let node_request = || shared.lock().unwrap().start(shared, &node, &attrs).1;
        // The donor can still use all eight of its non-lendable seats.
        let _reserved: Vec<_> = (0..8).map(|_| executing(node_request())).collect();
        let (_ordinary_wait, mut ordinary_receiver) = waiting(take(shared, &ANONYMOUS));
        let (_node_wait, mut node_receiver) = waiting(node_request());

        drop(ordinary.pop());
        let node_seat = node_receiver.try_recv().unwrap();
        assert!(matches!(
            ordinary_receiver.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        drop(node_seat);
        assert!(ordinary_receiver.try_recv().is_ok());
    }

    #[test]
    fn apf_policy_changes_apply_rounded_caps_and_wake_other_levels() {
        let (apf, store) = configured();
        let shared = &apf.state;
        let borrower = ObjectKey::new(GROUP, config::LEVELS, "", "global-default");
        let donor = ObjectKey::new(GROUP, config::LEVELS, "", "workload-low");
        for name in ["system", "node-high", "workload-high", "workload-low"] {
            let key = ObjectKey::new(GROUP, config::LEVELS, "", name);
            let mut policy = store.get(&key).unwrap();
            policy["spec"]["limited"]["lendablePercent"] = json!(0);
            store.update(key, policy, None).unwrap();
        }
        let mut policy = store.get(&borrower).unwrap();
        policy["spec"]["limited"]["borrowingLimitPercent"] = json!(25);
        store
            .update(borrower.clone(), policy.clone(), None)
            .unwrap();
        refresh(&apf, &store);

        let request = || take(shared, &ANONYMOUS);
        let mut active: Vec<_> = (0..6).map(|_| executing(request())).collect();
        let (_first, mut first) = waiting(request());
        let (_second, mut second) = waiting(request());
        let (_third, mut third) = waiting(request());

        let mut donor_policy = store.get(&donor).unwrap();
        donor_policy["spec"]["limited"]["lendablePercent"] = json!(50);
        store.update(donor, donor_policy, None).unwrap();
        refresh(&apf, &store);
        assert_eq!(shared.lock().unwrap().levels["workload-low"].protected, 13);
        // 25% of six rounds to two seats, even though the donor offers more.
        active.push(first.try_recv().unwrap());
        active.push(second.try_recv().unwrap());
        assert!(matches!(
            third.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));

        policy["spec"]["limited"]["borrowingLimitPercent"] = json!(0);
        store.update(borrower, policy, None).unwrap();
        refresh(&apf, &store);
        for _ in 0..2 {
            drop(active.pop());
            assert!(matches!(
                third.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
        }
        drop(active.pop());
        assert!(third.try_recv().is_ok());
    }

    #[test]
    fn apf_mode_changes_and_deletion_keep_started_seats_accounted_until_cleanup() {
        let (apf, store) = configured();
        let shared = &apf.state;
        let key = ObjectKey::new(GROUP, config::LEVELS, "", "global-default");
        refresh(&apf, &store);
        let active: Vec<_> = (0..42)
            .map(|_| executing(take(shared, &ANONYMOUS)))
            .collect();
        let (_wait, mut receiver) = waiting(take(shared, &ANONYMOUS));
        let mut policy = store.get(&key).unwrap();
        policy["spec"]["limited"]["limitResponse"] = json!({"type": "Reject"});
        policy["spec"]["limited"]["borrowingLimitPercent"] = json!(0);
        store.update(key.clone(), policy, None).unwrap();
        refresh(&apf, &store);
        assert!(matches!(
            receiver.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert!(matches!(
            take(shared, &ANONYMOUS),
            Admission::Reject(Rejection::ConcurrencyLimit)
        ));

        store.delete(&key, None).unwrap();
        refresh(&apf, &store);
        {
            let state = shared.lock().unwrap();
            assert!(!state.levels["global-default"].configured);
            assert!(state.seats.used > state.seats.budget);
            assert!(state.waiting_levels.is_empty());
        }
        let fallback = UserInfo::default();
        let fallback_request = || take(shared, &fallback);
        let reserved: Vec<_> = (0..2).map(|_| executing(fallback_request())).collect();
        assert!(matches!(
            fallback_request(),
            Admission::Reject(Rejection::ConcurrencyLimit)
        ));
        drop(active);
        drop(executing(fallback_request()));
        drop(reserved);
        let state = shared.lock().unwrap();
        assert!(!state.levels.contains_key("global-default"));
        assert_eq!(state.seats.executing, 0);
        assert_eq!(
            state.seats.used,
            state
                .levels
                .values()
                .map(|level| level.protected)
                .sum::<usize>()
        );
    }

    fn refresh(apf: &Apf, store: &Store) {
        apf.state.lock().unwrap().refresh(store, &apf.state);
    }

    fn executing(admission: Admission) -> Seat {
        let Admission::Execute(Some(seat)) = admission else {
            panic!("expected dispatch")
        };
        seat
    }

    fn waiting(admission: Admission) -> (Waiter, oneshot::Receiver<Seat>) {
        let Admission::Wait(waiter, receiver) = admission else {
            panic!("expected queue")
        };
        (waiter, receiver)
    }

    fn queue_fixture(queues: usize, length: usize) -> Arc<Mutex<State>> {
        let mut state = State {
            seats: SeatPool {
                budget: 1,
                used: 1,
                executing: 0,
            },
            ..State::default()
        };
        let flow = config::mandatory_flow("catch-all");
        let mode = Mode::Queue(Queuing {
            queues,
            hand_size: 1,
            queue_length_limit: length,
        });
        state.flows.push(Flow::parse(&flow).unwrap());
        state.levels.insert(
            "catch-all".into(),
            Level {
                nominal: 1,
                protected: 1,
                maximum: 1,
                ..Level::new(mode)
            },
        );
        Arc::new(Mutex::new(state))
    }

    fn take(shared: &Arc<Mutex<State>>, user: &UserInfo) -> Admission {
        shared
            .lock()
            .unwrap()
            .start(shared, user, &Attributes::non_resource("get", "/test"))
            .1
    }

    #[test]
    fn apf_rotates_queue_ties_for_an_unchanged_hand() {
        let shared = queue_fixture(8, 1);
        shared
            .lock()
            .unwrap()
            .levels
            .get_mut("catch-all")
            .unwrap()
            .mode = Mode::Queue(Queuing {
            queues: 8,
            hand_size: 3,
            queue_length_limit: 1,
        });
        let _seat = executing(take(&shared, &ANONYMOUS));
        let queues: Vec<_> = (0..4)
            .map(|_| {
                let (waiter, _receiver) = waiting(take(&shared, &ANONYMOUS));
                waiter.queue
            })
            .collect();
        let first_rotation: std::collections::BTreeSet<_> = queues[..3].iter().collect();
        assert_eq!(first_rotation.len(), 3);
        assert_eq!(queues[0], queues[3]);
    }

    #[test]
    fn apf_cancellation_returns_queued_slots_and_granted_seats() {
        let shared = queue_fixture(1, 1);
        let Admission::Execute(Some(initial)) = take(&shared, &ANONYMOUS) else {
            panic!("expected dispatch")
        };
        let Admission::Wait(waiter, receiver) = take(&shared, &ANONYMOUS) else {
            panic!("expected queue")
        };
        assert!(matches!(
            take(&shared, &ANONYMOUS),
            Admission::Reject(Rejection::QueueFull)
        ));
        drop((waiter, receiver));
        assert_eq!(shared.lock().unwrap().waiting, 0);

        let Admission::Wait(waiter, receiver) = take(&shared, &ANONYMOUS) else {
            panic!("expected queue again")
        };
        drop(initial);
        assert_eq!(shared.lock().unwrap().levels["catch-all"].executing, 1);
        drop((waiter, receiver));
        let state = shared.lock().unwrap();
        assert_eq!(state.levels["catch-all"].executing, 0);
        assert!(state.levels["catch-all"].queues.is_empty());
        assert!(state.waiting_levels.is_empty());
    }

    #[test]
    fn apf_fifo_and_round_robin_when_a_busy_flow_has_a_separate_shard() {
        let shared = queue_fixture(8, 4);
        let flow = |i| {
            UserInfo {
                username: format!("user-{i}"),
                ..Default::default()
            }
            .authenticated()
        };
        let busy = flow(0);
        let quiet = (1..)
            .map(flow)
            .find(|user| {
                flow_hash("catch-all", &user.username) % 8
                    != flow_hash("catch-all", &busy.username) % 8
            })
            .unwrap();
        let Admission::Execute(Some(initial)) = take(&shared, &busy) else {
            panic!("expected dispatch")
        };
        let Admission::Wait(_w0, mut r0) = take(&shared, &busy) else {
            panic!("expected queue")
        };
        let Admission::Wait(_w1, mut r1) = take(&shared, &busy) else {
            panic!("expected queue")
        };
        let Admission::Wait(_w2, mut r2) = take(&shared, &quiet) else {
            panic!("expected queue")
        };
        {
            let mut state = shared.lock().unwrap();
            // Start before the busy queue so it has the first turn.
            state.levels.get_mut("catch-all").unwrap().last_dispatch =
                ((flow_hash("catch-all", &busy.username) as usize % 8) + 7) % 8;
        }
        drop(initial);
        let first = r0.try_recv().unwrap();
        assert!(r1.try_recv().is_err());
        drop(first);
        let other = r2.try_recv().unwrap();
        assert!(r1.try_recv().is_err());
        drop(other);
        assert!(r1.try_recv().is_ok());
    }

    #[test]
    fn apf_queue_memory_is_capped_even_with_large_queue_settings() {
        let shared = queue_fixture(10_000_000, i32::MAX as usize);
        let Admission::Execute(Some(_initial)) = take(&shared, &ANONYMOUS) else {
            panic!("expected dispatch")
        };
        let waiting: Vec<_> = (0..MAX_WAITING_PER_LEVEL)
            .map(|i| {
                let user = UserInfo {
                    username: format!("user-{i}"),
                    ..Default::default()
                }
                .authenticated();
                let admission = take(&shared, &user);
                assert!(matches!(admission, Admission::Wait(..)));
                admission
            })
            .collect();
        assert!(matches!(
            take(&shared, &ANONYMOUS),
            Admission::Reject(Rejection::WaitingLimit)
        ));
        drop(waiting);
        let state = shared.lock().unwrap();
        assert!(state.levels["catch-all"].queues.is_empty());
        assert!(state.waiting_levels.is_empty());
    }
}
