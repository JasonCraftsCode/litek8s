//! API Priority and Fairness. A seat represents one HTTP handler or the
//! initialization of one watch. Bundled controllers use the store directly.
mod config;

use std::collections::{BTreeMap, VecDeque};
use std::ops::Bound::{Excluded, Unbounded};
use std::sync::{Arc, LazyLock, Mutex, Once};
use std::time::Duration;

use hyper::header::{HeaderMap, HeaderValue};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use super::rbac::{Attributes, UserInfo};
use super::store::Store;
use config::{Flow, Mode, Priority, Queuing};

pub(crate) use config::{GROUP, bootstrap_objects, default_kind, validate};

const NOMINAL_SEATS: u64 = 64;
const MAX_WAITING: usize = 4096;
const MAX_WAITING_PER_LEVEL: usize = 1024;
const WAIT_LIMIT: Duration = Duration::from_secs(10);

static ANONYMOUS: LazyLock<UserInfo> = LazyLock::new(UserInfo::anonymous);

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
    waiting: usize,
    next_id: u64,
    rejected: [u64; 5],
}

struct Level {
    uid: String,
    mode: Mode,
    configured: bool,
    limit: usize,
    executing: usize,
    waiting: usize,
    queues: BTreeMap<usize, VecDeque<Entry>>,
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
    fn new(state: &Arc<Mutex<State>>, level: &Arc<str>) -> Self {
        Self {
            state: Some(state.clone()),
            level: level.clone(),
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let Some(shared) = self.state.take() else {
            return;
        };
        let mut state = shared.lock().unwrap();
        let level = state.levels.get_mut(&self.level).unwrap();
        level.executing -= 1;
        if !level.configured && level.executing == 0 {
            state.levels.remove(&self.level);
        } else {
            state.dispatch(&shared, &self.level);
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
        state.waiting -= 1;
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
                match tokio::time::timeout(WAIT_LIMIT, receiver).await {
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
        for (name, level) in &state.levels {
            if level.mode == Mode::Exempt {
                continue;
            }
            // Use debug formatting to quote legacy names in Prometheus labels.
            for (metric, value) in [
                ("queued_requests", level.waiting),
                ("executing_requests", level.executing),
                ("nominal_seats", level.limit),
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
                level.limit = 0;
            }
            level.configured || level.executing > 0
        });
        let shares = priorities.values().map(|p| p.shares).sum::<u64>();
        for (_, priority) in priorities {
            let name: Arc<str> = priority.name.into();
            let level = self
                .levels
                .entry(name.clone())
                .or_insert_with(|| Level::new(priority.mode));
            if level.mode != priority.mode {
                self.waiting -= level.clear_queues();
            }
            level.uid = priority.uid;
            level.mode = priority.mode;
            level.configured = true;
            level.limit = (NOMINAL_SEATS * priority.shares).div_ceil(shares) as usize;
            self.dispatch(shared, &name);
        }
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
        let name = name.clone();
        let classification = Classification {
            flow_uid: schema.uid.clone(),
            priority_uid: level.uid.clone(),
        };
        if level.mode == Mode::Exempt {
            return (classification, Admission::Execute(None));
        }
        let distinguisher = schema.distinguisher(user, attrs);
        let hash = match level.mode {
            Mode::Queue(q)
                if q.queues > 1 && (level.executing >= level.limit || level.waiting > 0) =>
            {
                flow_hash(&schema.name, distinguisher)
            }
            _ => 0,
        };
        let level = self.levels.get_mut(&name).unwrap();
        if level.executing < level.limit && level.waiting == 0 {
            level.executing += 1;
            return (
                classification,
                Admission::Execute(Some(Seat::new(shared, &name))),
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
        let index = choose_queue(config, hash, &level.queues);
        let queue = level.queues.entry(index).or_default();
        if queue.len() >= config.queue_length_limit {
            return (classification, Admission::Reject(Rejection::QueueFull));
        }
        let id = self.next_id;
        self.next_id += 1;
        let (send, receiver) = oneshot::channel();
        queue.push_back(Entry { id, send });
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

    fn dispatch(&mut self, shared: &Arc<Mutex<Self>>, name: &Arc<str>) {
        let level = self.levels.get_mut(name).unwrap();
        if !level.configured || level.mode == Mode::Exempt {
            return;
        }
        while level.executing < level.limit {
            let Some((&index, _)) = level
                .queues
                .range((Excluded(level.last_dispatch), Unbounded))
                .next()
                .or_else(|| level.queues.first_key_value())
            else {
                break;
            };
            level.last_dispatch = index;
            let queue = level.queues.get_mut(&index).unwrap();
            let entry = queue.pop_front().unwrap();
            if queue.is_empty() {
                level.queues.remove(&index);
            }
            level.waiting -= 1;
            self.waiting -= 1;
            let seat = Seat::new(shared, name);
            match entry.send.send(seat) {
                Ok(()) => level.executing += 1,
                Err(mut seat) => {
                    // Receiver canceled just before dispatch. Disarm before
                    // dropping the seat since this lock is already held.
                    seat.state = None;
                }
            }
        }
    }
}

impl Level {
    fn new(mode: Mode) -> Self {
        Self {
            uid: String::new(),
            mode,
            configured: true,
            limit: 0,
            executing: 0,
            waiting: 0,
            queues: BTreeMap::new(),
            last_dispatch: usize::MAX,
        }
    }

    fn clear_queues(&mut self) -> usize {
        self.queues.clear();
        self.last_dispatch = usize::MAX;
        std::mem::take(&mut self.waiting)
    }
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
    for (i, &remainder) in hand.iter().enumerate() {
        let mut card = remainder;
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
            let (classification, seat) = apf.admit(&store, user, &attrs).await;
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
            apf.admit(&store, None, &attrs).await.0.flow_uid,
            "global-default"
        );
        let key = ObjectKey::new(GROUP, config::LEVELS, "", "test");
        store.create(key.clone(), json!({"metadata": {"name": "test", "uid": "test"},
            "spec": {"type": "Limited", "limited": {"nominalConcurrencyShares": 1, "limitResponse": {"type": "Reject"}}}
        })).unwrap();
        let (classification, seat) = apf.admit(&store, None, &attrs).await;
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
        let (_, rejected) = apf.admit(&store, None, &attrs).await;
        assert!(matches!(rejected, Err(Rejection::ConcurrencyLimit)));
        let cluster = rbac::attributes_of(
            "GET",
            "/api/v1/pods",
            &[("watch".into(), "true".into())].into(),
        );
        assert_eq!(
            apf.admit(&store, None, &cluster).await.0.flow_uid,
            "global-default"
        );
        store.delete(&key, None).unwrap();
        assert_eq!(
            apf.admit(&store, None, &attrs).await.0.flow_uid,
            "global-default"
        );
        drop(seat);
        assert!(!apf.state.lock().unwrap().levels.contains_key("test"));
    }

    fn queue_fixture(queues: usize, length: usize) -> Arc<Mutex<State>> {
        let mut state = State::default();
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
                limit: 1,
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
        assert!(shared.lock().unwrap().levels["catch-all"].queues.is_empty());
    }
}
