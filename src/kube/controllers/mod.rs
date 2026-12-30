//! Workload controllers, the scheduler and the garbage collector, running
//! in-process with the API server.
//!
//! One task owns them all. It subscribes to the object store's change feed
//! (no HTTP, no polling), maps each change to the objects that must be
//! reconciled, and runs those reconciles one at a time against the in-memory
//! store. A reconcile reads current state, writes the difference through the
//! same in-process API the HTTP handlers use (so defaulting and invariants
//! apply), and may ask to run again after a delay (cron schedules,
//! minReadySeconds, back-off). Writes that change nothing are skipped, so the
//! loop settles instead of feeding on its own events.

mod cronjob;
pub(crate) mod csi;
pub(crate) mod dra;
mod daemonset;
mod deployment;
pub(crate) mod ephemeral_volume;
mod gc;
mod history;
pub(crate) mod hpa;
mod job;
pub(crate) mod local_volume;
mod misc;
mod node_lifecycle;
mod policy_status;
mod pvc_usage;
mod replicaset;
pub(crate) mod rollout;
pub(crate) mod scheduler;
mod statefulset;
pub(crate) mod util;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::time::Instant;

use super::apf;
use super::server::{ApiState, CRD_GROUP, CRD_RESOURCE, EVENT_GROUPS};
use super::store::{EventType, WatchEvent};

pub use node_lifecycle::NodeLifecycle;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Kind {
    Deployment,
    Hpa,
    Rollout,
    ReplicaSet,
    ReplicationController,
    StatefulSet,
    DaemonSet,
    Job,
    JobTracking,
    CronJob,
    /// Bind a pending pod to a node.
    Schedule,
    /// LoadBalancer status and Endpoints of a Service.
    Service,
    /// Per-namespace bootstrap objects (`kube-root-ca.crt`).
    Namespace,
    EphemeralVolume,
    LocalClaim,
    LocalVolume,
    VolumeAttributesClass,
    /// Clean up the instances of a terminating CRD.
    CrdCleanup,
    DraClaim,
    CsiClaim,
    CsiVolume,
    ClaimUsage,
    /// Node health: heartbeats, taints, evictions.
    Node,
    /// Delete Events older than the event TTL (as kube-apiserver does).
    EventTtl,
    /// Resume deletion of both API representations of an Event.
    EventCleanup,
    /// `status.used` of a ResourceQuota.
    Quota,
    FlowSchema,
    PolicyStatus,
    /// Status of a PodDisruptionBudget.
    Pdb,
    /// Evict pods a node's NoExecute taints no longer let run.
    Taints,
    /// Enforce the configured cluster-wide Pod history limit.
    TerminatedPods,
    /// Retry a conflicted background delete or owner reference update.
    GarbageCollect,
    /// Foreground deletion (`group|resource|name`).
    Foreground,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct WorkKey {
    pub kind: Kind,
    pub namespace: String,
    pub name: String,
}

impl WorkKey {
    fn new(kind: Kind, namespace: &str, name: &str) -> Self {
        Self {
            kind,
            namespace: namespace.to_string(),
            name: name.to_string(),
        }
    }
}

/// What a reconcile asks for next.
pub(crate) type Requeue = Option<Duration>;

/// The PVC references to enqueue when a PV vanishes or changes its reservation.
/// Kept with the controller's change feed and rebuilt on a full resync.
#[derive(Default)]
struct BoundClaims {
    volume_by_claim: HashMap<WorkKey, String>,
    claims_by_volume: HashMap<String, BTreeSet<WorkKey>>,
}

impl BoundClaims {
    fn set(&mut self, claim: WorkKey, volume: &str) {
        if self.volume_by_claim.get(&claim).map_or("", String::as_str) == volume {
            return;
        }
        if let Some(old) = self.volume_by_claim.remove(&claim)
            && let std::collections::hash_map::Entry::Occupied(mut entry) = self.claims_by_volume.entry(old)
        {
            entry.get_mut().remove(&claim);
            if entry.get().is_empty() {
                entry.remove();
            }
        }
        if !volume.is_empty() {
            self.volume_by_claim.insert(claim.clone(), volume.to_owned());
            self.claims_by_volume.entry(volume.to_owned()).or_default().insert(claim);
        }
    }
}

/// Preserve the first enqueue time across duplicate notifications. Retain
/// deterministic kind ordering (e.g. owners before their dependents).
#[derive(Default)]
struct WorkQueue(BTreeMap<WorkKey, Instant>);

impl WorkQueue {
    fn insert(&mut self, key: WorkKey) {
        self.0.entry(key).or_insert_with(Instant::now);
    }

    fn extend(&mut self, keys: impl IntoIterator<Item = WorkKey>) {
        for key in keys {
            self.insert(key);
        }
    }

    #[cfg(test)]
    fn contains(&self, key: &WorkKey) -> bool {
        self.0.contains_key(key)
    }

    #[cfg(test)]
    fn clear(&mut self) {
        self.0.clear();
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn len(&self) -> usize {
        self.0.len()
    }
}

pub(crate) struct Manager {
    pub(crate) api: Arc<ApiState>,
    queue: WorkQueue,
    timers: BTreeMap<Instant, Vec<WorkKey>>,
    /// uids of objects deleted since the last garbage collection pass, by
    /// the namespace they lived in.
    deleted: BTreeMap<String, HashSet<String>>,
    /// Pods the scheduler could not place; retried when scheduling inputs change.
    unschedulable: BTreeSet<(String, String)>,
    /// Hard spread can become feasible when an assigned peer in the same
    /// namespace changes its labels or gains a deletion timestamp.
    topology_blocked: BTreeSet<(String, String)>,
    /// Pods blocked by pod affinity or anti-affinity need additional retries
    /// when an assigned peer or its namespace changes labels.
    affinity_blocked: BTreeSet<(String, String)>,
    /// When each node's Lease was last seen changing.
    health: HashMap<String, node_lifecycle::Health>,
    /// Last observed Node labels for CSI attachment topology checks.
    csi_node_labels: HashMap<String, Value>,
    /// The pending timer of each key: one at a time, the earliest (the
    /// reconcile it runs asks for the next), so periodic reconciles started
    /// by many events do not multiply.
    pending: HashMap<WorkKey, Instant>,
    bound_claims: BoundClaims,
    claim_usage: pvc_usage::Usage,
    /// The resync's garbage collection pass, on a blocking thread: over a
    /// big store it takes long enough that the loop would fall behind the
    /// change feed again (and hold a runtime worker) if it ran inline.
    gc_scan: Option<tokio::task::JoinHandle<Vec<WorkKey>>>,
    /// Another resync came while it ran: scan again when it is done.
    gc_rescan: bool,
    hpa: hpa::Controller,
    rollout_jobs: rollout::Jobs,
}

/// Run the controllers until the store goes away.
pub async fn run(api: Arc<ApiState>) {
    api.adopt();
    let mut manager = Manager::new(api);
    loop {
        // Read before subscribing: an event between the two is seen twice at
        // worst, and observing is idempotent.
        let mut skip_through = manager.api.store().current_rv();
        let mut completed_rv = skip_through;
        let mut pending_rv = skip_through;
        let mut live = match manager.api.store().subscribe(None) {
            Ok(sub) => sub.live,
            Err(_) => return,
        };
        manager.resync();
        'feed: loop {
            // While fenced, let the bounded feed buffer changes. Unbounded
            // observation here would accumulate distinct keys we can't run.
            if !manager.api.storage_ready() {
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
            manager.process().await;
            let next_timer = manager.timers.keys().next().copied();
            let mut scanned = None;
            let received = tokio::select! {
                r = live.recv() => Some(r),
                _ = sleep_until(next_timer) => None,
                keys = manager.hpa.completions() => {
                    for (ns,name) in keys { manager.enqueue(Kind::Hpa,&ns,&name); }
                    None
                }
                pending = gc_scan_done(&mut manager.gc_scan) => {
                    scanned = Some(pending);
                    None
                }
            };
            if let Some(pending) = scanned {
                manager.gc_scanned(pending);
            }
            let mut lagged = false;
            match received {
                Some(Ok(event)) => manager.observe_at(&event, skip_through, &mut completed_rv, &mut pending_rv),
                Some(Err(RecvError::Lagged(_))) => lagged = true,
                Some(Err(RecvError::Closed)) => break 'feed,
                None => {}
            }
            // Batch whatever else is already queued before reconciling.
            // An empty channel does not close the open revision: its sibling
            // may not have been broadcast yet. Only a quiescent receiver,
            // checked under the store lock, has consumed that revision.
            // A continuously writable namespace must not prevent us from
            // ever reaching process(). Leave the revision open at the cap.
            for _ in 1..256 {
                if lagged {
                    break;
                }
                match live.try_recv() {
                    Ok(event) => manager.observe_at(&event, skip_through, &mut completed_rv, &mut pending_rv),
                    Err(TryRecvError::Empty) => {
                        match manager.api.store().bookmark_progress(&live) {
                            Ok(quiescent) => note_feed_idle(&mut completed_rv, &mut pending_rv, &mut skip_through, quiescent),
                            Err(_) => break 'feed,
                        }
                        break;
                    }
                    Err(TryRecvError::Lagged(_)) => lagged = true,
                    Err(TryRecvError::Closed) => break 'feed,
                }
            }
            // Fell behind the live feed (a burst of writes): catch up from
            // the store's history, as watches do. Only when the history no
            // longer reaches back does it take a full resync. Resume from the
            // last closed revision so a same-revision event still in flight
            // is replayed, and do not close the open revision unless the new
            // receiver is quiescent.
            if lagged {
                let Ok(caught_up) = manager.api.store().subscribe(Some(completed_rv)) else { break 'feed };
                live = caught_up.live;
                for event in &caught_up.backlog {
                    manager.observe_at(event, skip_through, &mut completed_rv, &mut pending_rv);
                }
                match manager.api.store().bookmark_progress(&live) {
                    Ok(quiescent) => note_feed_idle(&mut completed_rv, &mut pending_rv, &mut skip_through, quiescent),
                    Err(_) => break 'feed,
                }
            }
        }
        // Fell behind the change feed: start over from a full resync.
        eprintln!("controllers: fell behind the change feed, resyncing");
    }
}

/// Close the feed cursor through `quiescent` only when the store lock proved
/// the receiver has every event published through that revision. `None` means
/// a same-revision sibling may still be unpublished or queued, so the open
/// revision stays open and catch-up will replay it.
fn note_feed_idle(completed_rv: &mut u64, pending_rv: &mut u64, skip_through: &mut u64, quiescent: Option<u64>) {
    let Some(rv) = quiescent.filter(|rv| *rv >= *pending_rv) else { return };
    *completed_rv = rv;
    *pending_rv = rv;
    *skip_through = (*skip_through).max(rv);
}

async fn gc_scan_done(scan: &mut Option<tokio::task::JoinHandle<Vec<WorkKey>>>) -> Vec<WorkKey> {
    match scan {
        Some(scan) => scan.await.unwrap_or_default(),
        None => std::future::pending().await,
    }
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

impl Manager {
    fn new(api: Arc<ApiState>) -> Self {
        Self {
            api,
            queue: WorkQueue::default(),
            timers: BTreeMap::new(),
            deleted: BTreeMap::new(),
            unschedulable: BTreeSet::new(),
            topology_blocked: BTreeSet::new(),
            affinity_blocked: BTreeSet::new(),
            health: HashMap::new(),
            csi_node_labels: HashMap::new(),
            pending: HashMap::new(),
            bound_claims: BoundClaims::default(),
            claim_usage: pvc_usage::Usage::default(),
            gc_scan: None,
            gc_rescan: false,
            hpa: Default::default(),
            rollout_jobs: Default::default(),
        }
    }

    fn enqueue(&mut self, kind: Kind, namespace: &str, name: &str) {
        self.queue.insert(WorkKey::new(kind, namespace, name));
    }

    fn cancel_timer(&mut self, key: &WorkKey) {
        if let Some(at) = self.pending.remove(key)
            && let Some(keys) = self.timers.get_mut(&at)
        {
            keys.retain(|k| k != key);
            if keys.is_empty() {
                self.timers.remove(&at);
            }
        }
    }

    fn after(&mut self, delay: Duration, key: WorkKey) {
        let at = Instant::now() + delay;
        if self.pending.get(&key).is_some_and(|pending| *pending <= at) {
            return;
        }
        self.cancel_timer(&key);
        self.pending.insert(key.clone(), at);
        self.timers.entry(at).or_default().push(key);
    }

    fn schedule_pod_gc(&mut self) {
        if self.api.terminated_pod_gc_threshold > 0 {
            // Coalesce bursts of completions without postponing an earlier sweep.
            self.after(Duration::from_secs(20), WorkKey::new(Kind::TerminatedPods, "", ""));
        }
    }

    fn lease_renewed(&mut self, name: &str, lease: &Value) {
        let renew = util::s(lease, "/spec/renewTime");
        let changed = self.health.get(name).is_none_or(|h| h.renew_time != renew);
        if changed && let Some(node) = self.api.get_object("", "nodes", "", name) {
            self.health.insert(name.to_string(), node_lifecycle::Health { renew_time: renew.to_owned(), seen: Instant::now() });
            if util::condition_true(&node, "Ready") {
                self.after(self.api.lifecycle.grace, WorkKey::new(Kind::Node, "", name));
            } else {
                self.enqueue(Kind::Node, "", name);
            }
        }
    }

    /// Queue every object a controller owns, and garbage-collect anything
    /// whose owners vanished while we were not looking.
    fn resync(&mut self) {
        self.api.metrics.controller_relist();
        self.unschedulable.clear();
        self.affinity_blocked.clear();
        // A missed deletion has no object to list. Reconcile delayed keys
        // against current state too, so only live work keeps its timer.
        self.queue.extend(self.pending.keys().cloned());
        let api = self.api.clone();
        let store = api.store();
        for (group, plural, kind) in [
            ("apps", "deployments", Kind::Deployment),
            ("apps", "replicasets", Kind::ReplicaSet),
            ("", "replicationcontrollers", Kind::ReplicationController),
            ("apps", "statefulsets", Kind::StatefulSet),
            ("apps", "daemonsets", Kind::DaemonSet),
            ("batch", "jobs", Kind::Job),
            ("batch", "cronjobs", Kind::CronJob),
            ("", "services", Kind::Service),
            (CRD_GROUP, CRD_RESOURCE, Kind::CrdCleanup),
            ("", "resourcequotas", Kind::Quota),
            (apf::GROUP, apf::SCHEMAS, Kind::FlowSchema),
            (policy_status::GROUP, policy_status::POLICIES, Kind::PolicyStatus),
            ("policy", "poddisruptionbudgets", Kind::Pdb),
        ] {
            for key in store.keys_of_resource(group, plural) {
                self.enqueue(kind, &key.namespace, &key.name);
            }
        }
        for key in store.keys_of_resource("", "namespaces") {
            self.enqueue(Kind::Namespace, "", &key.name);
        }
        if api.integrations().hpa_controller == crate::integrations::HpaController::Builtin {
            for key in store.keys_of_resource("autoscaling", "horizontalpodautoscalers") {
                self.enqueue(Kind::Hpa, &key.namespace, &key.name);
            }
        }
        if api.integrations().enable_rollout_policy {
            for deployment in store.list("apps", "deployments", None).0 {
                if rollout::policy_name(&deployment).is_some() {
                    let (ns, name) = util::ns_name(&deployment);
                    self.enqueue(Kind::Rollout, &ns, &name);
                }
            }
        }
        for key in store.keys_of_resource(csi::GROUP, csi::ATTRIBUTES_CLASSES) {
            self.enqueue(Kind::VolumeAttributesClass, "", &key.name);
        }
        self.bound_claims = BoundClaims::default();
        for claim in store.list("", "persistentvolumeclaims", None).0 {
            let (namespace, name) = util::ns_name(&claim);
            let key = WorkKey::new(Kind::LocalClaim, &namespace, &name);
            self.bound_claims.set(key.clone(), util::s(&claim, "/spec/volumeName"));
            self.queue.insert(key);
            self.enqueue(Kind::ClaimUsage, &namespace, &name);
            if api.integrations().enable_csi {
                self.enqueue(Kind::CsiClaim, &namespace, &name);
            }
        }
        for key in store.keys_of_resource("", "persistentvolumes") {
            self.enqueue(Kind::LocalVolume, "", &key.name);
            if api.integrations().enable_csi {
                self.enqueue(Kind::CsiVolume, "", &key.name);
            }
        }
        if api.integrations().enable_dra {
            for key in store.keys_of_resource(dra::GROUP, dra::CLAIMS) {
                self.enqueue(Kind::DraClaim, &key.namespace, &key.name);
            }
        }
        let old: Vec<_> = self.pending.keys().filter(|key| key.kind==Kind::EventTtl).cloned().collect();
        for key in old { self.cancel_timer(&key); }
        if api.integrations().enable_csi {
            self.csi_node_labels = store.list("", "nodes", None).0.into_iter()
                .map(|node| (util::name(&node), node["metadata"]["labels"].clone())).collect();
        }
        for group in EVENT_GROUPS {
            let (events, _) = store.list(group, "events", None);
            for event in &events {
                let (ns, name) = util::ns_name(event);
                self.enqueue(if util::is_deleting(event) {Kind::EventCleanup} else {Kind::EventTtl}, &ns, &name);
            }
        }
        // Catch up on missed renewals without treating a relist or a
        // missing Lease as a heartbeat. Drop clocks for deleted nodes.
        let mut previous = std::mem::take(&mut self.health);
        for key in store.keys_of_resource("", "nodes") {
            let mut health = previous.remove(&key.name).unwrap_or_else(|| {
                node_lifecycle::Health { renew_time: String::new(), seen: Instant::now() }
            });
            if let Some(lease) = api.get_object("coordination.k8s.io", "leases", "kube-node-lease", &key.name)
                && let Some(renew) = lease.pointer("/spec/renewTime").and_then(Value::as_str)
                && renew != health.renew_time
            {
                health.renew_time = renew.to_owned();
                health.seen = Instant::now();
            }
            self.health.insert(key.name.clone(), health);
            self.enqueue(Kind::Node, "", &key.name);
        }
        for pod in store.values("", "pods", None).0 {
            if job::tracked(&pod) {
                self.enqueue(Kind::JobTracking, util::s(&pod, "/metadata/namespace"), util::s(&pod, "/metadata/name"));
            }
            if ephemeral_volume::requested(&pod) {
                self.enqueue(Kind::EphemeralVolume, util::s(&pod, "/metadata/namespace"), util::s(&pod, "/metadata/name"));
            }
            if api.integrations().scheduler == crate::integrations::Scheduler::Builtin && scheduler::needs_scheduling(&api, &pod) {
                let (ns, name) = util::ns_name(&pod);
                self.enqueue(Kind::Schedule, &ns, &name);
            }
        }
        if api.terminated_pod_gc_threshold > 0 {
            self.enqueue(Kind::TerminatedPods, "", "");
        }
        self.start_gc_scan();
    }

    fn start_gc_scan(&mut self) {
        if self.gc_scan.is_some() {
            self.gc_rescan = true;
            return;
        }
        let api = self.api.clone();
        self.gc_scan = Some(tokio::task::spawn_blocking(move || gc::resync_scan(&api)));
    }

    fn gc_scanned(&mut self, pending: Vec<WorkKey>) {
        self.gc_scan = None;
        self.queue.extend(pending);
        if std::mem::take(&mut self.gc_rescan) {
            self.start_gc_scan();
        }
    }

    /// [`observe`](Self::observe) a feed event once: skip what `skip_through`
    /// already covers, keep observing multiple keys that share a revision, and
    /// advance `completed_rv` once a higher revision starts. The open revision
    /// stays incomplete until [`note_feed_idle`] sees a quiescent receiver.
    fn observe_at(&mut self, event: &WatchEvent, skip_through: u64, completed_rv: &mut u64, pending_rv: &mut u64) {
        if event.rv <= skip_through {
            return;
        }
        if event.rv > *pending_rv {
            *completed_rv = *pending_rv;
            *pending_rv = event.rv;
        }
        self.observe(event);
    }

    /// Map one change to the reconciles it calls for.
    fn observe(&mut self, event: &WatchEvent) {
        let key = &event.key;
        if key.resource == super::events::WATCH_RESOURCE {
            return;
        }
        let obj = &event.object;
        let (ns, name) = (key.namespace.as_str(), key.name.as_str());
        if event.event == EventType::Deleted {
            if let Some(uid) = obj.pointer("/metadata/uid").and_then(Value::as_str) {
                self.deleted.entry(ns.to_string()).or_default().insert(uid.to_string());
            }
        }
        if event.event != EventType::Deleted
            && util::is_deleting(obj)
            && obj.pointer("/metadata/finalizers").and_then(Value::as_array).is_some_and(|f| f.iter().any(|x| x == "foregroundDeletion" || x == "orphan"))
        {
            self.enqueue(Kind::Foreground, ns, &format!("{}|{}|{}", key.group, key.resource, name));
        }
        if key.group == policy_status::GROUP && key.resource == policy_status::POLICIES
            && event.event != EventType::Deleted && self.changed(event, &["/spec"])
        {
            self.enqueue(Kind::PolicyStatus, "", name);
        }
        // A policy change can unblock placement without changing the Pod.
        if !self.unschedulable.is_empty() && key.group.is_empty()
            && matches!(key.resource.as_str(), "namespaces" | "resourcequotas" | "secrets" | "configmaps")
        {
            let scope = if key.resource == "namespaces" { name } else { ns };
            if self.api.store().isolated(Some(scope)) {
                for (namespace, pod) in self.unschedulable.range((scope.to_owned(), String::new())..) {
                    if namespace != scope {
                        break;
                    }
                    self.queue.insert(WorkKey::new(Kind::Schedule, namespace, pod));
                }
            }
        }
        if !ns.is_empty() && key.resource != "events" {
            if key.group.is_empty() && key.resource == "resourcequotas" {
                if event.event != EventType::Deleted {
                    self.enqueue(Kind::Quota, ns, name);
                }
            } else {
                for q in self.api.store().list("", "resourcequotas", Some(ns)).0 {
                    let qname = util::name(&q);
                    self.enqueue(Kind::Quota, ns, &qname);
                }
            }
        }
        // A scale-up can raise a budget's target even if quota prevents
        // every new Pod from being created. Ignore status-only updates.
        if matches!((key.group.as_str(), key.resource.as_str()),
            ("apps", "deployments" | "replicasets" | "statefulsets") | ("", "replicationcontrollers"))
            && self.api.store().has_resource_in_namespace("policy", "poddisruptionbudgets", ns)
            && (event.event != EventType::Modified || self.api.store().previous_object(event).is_none_or(|old| {
                old["spec"]["replicas"] != obj["spec"]["replicas"]
                    || old["metadata"]["ownerReferences"] != obj["metadata"]["ownerReferences"]
            }))
        {
            for pdb in self.api.store().values("policy", "poddisruptionbudgets", Some(ns)).0 {
                if misc::pdb_uses_scale(&pdb) {
                    self.enqueue(Kind::Pdb, ns, &util::name(&pdb));
                }
            }
        }
        match (key.group.as_str(), key.resource.as_str()) {
            (apf::GROUP, apf::SCHEMAS) if event.event != EventType::Deleted => {
                self.enqueue(Kind::FlowSchema, "", name);
            }
            (apf::GROUP, apf::LEVELS) if event.event != EventType::Modified || self.changed(event, &["/spec"]) => {
                for schema in self.api.store().values(apf::GROUP, apf::SCHEMAS, None).0 {
                    if util::s(&schema, "/spec/priorityLevelConfiguration/name") == name {
                        self.enqueue(Kind::FlowSchema, "", &util::name(&schema));
                    }
                }
            }
            (CRD_GROUP, CRD_RESOURCE) if event.event != EventType::Deleted && util::is_deleting(obj) => {
                self.enqueue(Kind::CrdCleanup, "", name);
            }
            ("" | "events.k8s.io", "events") => {
                self.cancel_timer(&WorkKey::new(Kind::EventTtl, ns, name));
                self.enqueue(Kind::EventTtl, ns, name);
                if event.event != EventType::Deleted && util::is_deleting(obj) {
                    self.enqueue(Kind::EventCleanup, ns, name);
                }
            }
            ("apps", "deployments") => {
                self.enqueue(Kind::Deployment, ns, name);
                if self.api.integrations().enable_rollout_policy && rollout::policy_name(obj).is_some() {
                    self.enqueue(Kind::Rollout, ns, name);
                }
            }
            ("autoscaling", "horizontalpodautoscalers") if self.api.integrations().hpa_controller == crate::integrations::HpaController::Builtin => {
                if event.event == EventType::Deleted {
                    self.hpa.forget(ns, name);
                    if self.api.store().resource_version_of(key).is_none() {
                        self.cancel_timer(&WorkKey::new(Kind::Hpa, ns, name));
                    }
                } else if obj.pointer("/status/observedGeneration") != obj.pointer("/metadata/generation")
                    || !self.pending.contains_key(&WorkKey::new(Kind::Hpa, ns, name))
                {
                    self.enqueue(Kind::Hpa, ns, name);
                }
            }
            ("rollouts.litek8s.dev", "rolloutpolicies") if self.api.integrations().enable_rollout_policy => {
                if event.event != EventType::Deleted {
                    let deployment = util::s(obj, "/spec/deploymentName");
                    if !deployment.is_empty() {
                        self.enqueue(Kind::Rollout, ns, deployment);
                    }
                }
            }
            ("apps", "replicasets") => {
                self.enqueue(Kind::ReplicaSet, ns, name);
                self.enqueue_owner(ns, obj);
            }
            ("", "replicationcontrollers") => self.enqueue(Kind::ReplicationController, ns, name),
            ("apps", "statefulsets") => self.enqueue(Kind::StatefulSet, ns, name),
            ("apps", "daemonsets") => self.enqueue(Kind::DaemonSet, ns, name),
            ("batch", "jobs" | "cronjobs") => {
                let kind = if key.resource == "jobs" { Kind::Job } else { Kind::CronJob };
                let work = WorkKey::new(kind, ns, name);
                if event.event == EventType::Deleted && self.api.store().resource_version_of(key).is_none() {
                    self.cancel_timer(&work);
                }
                self.queue.insert(work);
                if kind == Kind::Job && (event.event == EventType::Deleted || job::finished(obj)) {
                    self.schedule_pod_gc();
                }
                if kind == Kind::Job {
                    self.enqueue_owner(ns, obj);
                }
            }
            ("policy", "poddisruptionbudgets") if event.event != EventType::Deleted => self.enqueue(Kind::Pdb, ns, name),
            ("", "pods") => {
                if self.api.integrations().enable_dra {
                    for name in dra::claim_names(obj) {
                        self.enqueue(Kind::DraClaim, ns, name);
                    }
                }
                if event.event != EventType::Deleted && ephemeral_volume::requested(obj) {
                    self.enqueue(Kind::EphemeralVolume, ns, name);
                }
                if event.event != EventType::Deleted && util::is_terminal(obj) && !util::is_deleting(obj) {
                    self.schedule_pod_gc();
                }
                if event.event != EventType::Deleted && job::tracked(obj) {
                    self.enqueue(Kind::JobTracking, ns, name);
                }
                for name in csi::claims(obj) {
                    self.enqueue(Kind::LocalClaim, ns, &name);
                    self.enqueue(Kind::ClaimUsage, ns, &name);
                    if self.api.integrations().enable_csi {
                        self.enqueue_csi_claim(ns, &name);
                    }
                }
                let node = util::s(obj, "/spec/nodeName").to_string();
                if !node.is_empty() && event.event != EventType::Deleted {
                    self.enqueue(Kind::Taints, "", &node);
                }
                self.enqueue_pod_consumers(event);
                self.enqueue_owner(ns, obj);
                if util::controller_of(obj).is_none() {
                    self.enqueue_adopters(ns, name);
                }
                if event.event != EventType::Deleted && scheduler::needs_scheduling(&self.api, obj) {
                    self.enqueue(Kind::Schedule, ns, name);
                } else if !self.affinity_blocked.is_empty() || !self.topology_blocked.is_empty() {
                    let key = (ns.to_string(), name.to_string());
                    self.affinity_blocked.remove(&key);
                    self.topology_blocked.remove(&key);
                }
                // A previous nomination can release room when the Pod moves,
                // binds, or stops waiting for a node.
                let freed = event.event == EventType::Deleted || util::is_terminal(obj)
                    || (event.event == EventType::Modified
                        && !(self.unschedulable.is_empty() && self.topology_blocked.is_empty() && self.affinity_blocked.is_empty())
                        && self.api.store().previous_object(event).is_none_or(|old| {
                            (!node.is_empty() && scheduler::released_resources(&old, obj))
                                || scheduler::nominated_node(&self.api, &old).is_some_and(|node| {
                                    Some(node) != scheduler::nominated_node(&self.api, obj)
                                })
                        }));
                if freed {
                    self.retry_unschedulable();
                } else if !node.is_empty() {
                    if !self.topology_blocked.is_empty()
                        && self.changed(event, &["/spec/nodeName", "/metadata/labels", "/metadata/deletionTimestamp"])
                    {
                        for (namespace, name) in self.topology_blocked.range((ns.to_string(), String::new())..) {
                            if namespace != ns {
                                break;
                            }
                            self.queue.insert(WorkKey::new(Kind::Schedule, namespace, name));
                        }
                    }
                    if !self.affinity_blocked.is_empty()
                        && self.changed(event, &["/spec/nodeName", "/metadata/labels", "/spec/affinity"])
                    {
                        self.retry_affinity_blocked();
                    }
                }
            }
            ("coordination.k8s.io", "leases") if ns == "kube-node-lease" && event.event != EventType::Deleted => {
                self.lease_renewed(name, obj);
            }
            ("", "nodes") => {
                if event.event == EventType::Deleted {
                    self.health.remove(name);
                } else {
                    self.health.entry(name.to_string()).or_insert_with(|| node_lifecycle::Health { renew_time: String::new(), seen: Instant::now() });
                }
                self.enqueue(Kind::Node, "", name);
                self.enqueue(Kind::Taints, "", name);
                for ds in self.api.store().keys_of_resource("apps", "daemonsets") {
                    self.enqueue(Kind::DaemonSet, &ds.namespace, &ds.name);
                }
                self.retry_unschedulable();
                for svc in self.api.store().keys_of_resource("", "services") {
                    self.enqueue(Kind::Service, &svc.namespace, &svc.name);
                }
                if self.api.integrations().enable_csi {
                    self.observe_csi_node_topology(name, obj, event.event);
                }
            }
            ("", "services") => self.enqueue(Kind::Service, ns, name),
            // Hand-written Endpoints of selector-less Services are mirrored.
            ("", "endpoints") => self.enqueue(Kind::Service, ns, name),
            // A deleted or edited slice of ours is put back.
            ("discovery.k8s.io", "endpointslices") => {
                let svc = obj.pointer("/metadata/labels/kubernetes.io~1service-name").and_then(Value::as_str).unwrap_or_default().to_string();
                if !svc.is_empty() && util::s(obj, "/metadata/labels/endpointslice.kubernetes.io~1managed-by") == "endpointslice-controller.k8s.io" {
                    self.enqueue(Kind::Service, ns, &svc);
                }
            }
            ("", "namespaces") => {
                if event.event != EventType::Deleted {
                    self.enqueue(Kind::Namespace, "", name);
                }
                if !self.affinity_blocked.is_empty() && self.changed(event, &["/metadata/labels"]) {
                    self.retry_affinity_blocked();
                }
            }
            ("node.k8s.io", "runtimeclasses") if super::microvm_shared::is_shared(obj)
                && (event.event != EventType::Modified || self.changed(event, &["/scheduling/nodeSelector", "/metadata/deletionTimestamp"])) =>
            {
                for (namespace, pod) in self.unschedulable.iter().chain(&self.topology_blocked).chain(&self.affinity_blocked) {
                    if self.api.get_object("", "pods", namespace, pod).is_some_and(|pod| {
                        util::s(&pod, "/spec/runtimeClassName") == name && scheduler::needs_scheduling(&self.api, &pod)
                    }) {
                        self.queue.insert(WorkKey::new(Kind::Schedule, namespace, pod));
                    }
                }
            }
            // Deleted or edited: put the CA bundle back.
            ("", "configmaps") if name == super::defaults::ROOT_CA_CONFIGMAP => self.enqueue(Kind::Namespace, "", ns),
            ("", "persistentvolumeclaims") => {
                let volume = util::s(obj, "/spec/volumeName");
                let claim = WorkKey::new(Kind::LocalClaim, ns, name);
                if event.event == EventType::Deleted {
                    if let Some((kind, owner)) = util::controller_of(obj) && kind == "Pod" {
                        self.enqueue(Kind::EphemeralVolume, ns, &owner);
                    }
                    self.bound_claims.set(claim, "");
                    let pv_name = if volume.is_empty() { format!("pvc-{}", util::uid(obj)) } else { volume.to_owned() };
                    self.enqueue(Kind::LocalVolume, "", &pv_name);
                } else {
                    self.bound_claims.set(claim.clone(), volume);
                    self.queue.insert(claim);
                    if util::s(obj, "/status/phase") == "Bound" && util::condition(obj, "Unused").is_none() {
                        self.enqueue(Kind::ClaimUsage, ns, name);
                    }
                    if !volume.is_empty() {
                        self.enqueue(Kind::LocalVolume, "", volume);
                    }
                }
                if self.api.integrations().enable_csi {
                    self.enqueue_csi_claim(ns, name);
                    if !volume.is_empty() {
                        self.enqueue(Kind::CsiVolume, "", volume);
                    }
                }
                self.retry_unschedulable();
            }
            ("", "persistentvolumes") => {
                let csi_enabled = self.api.integrations().enable_csi;
                if event.event != EventType::Deleted {
                    self.enqueue(Kind::LocalVolume, "", name);
                }
                let claim_name = util::s(obj, "/spec/claimRef/name");
                if !claim_name.is_empty() {
                    self.enqueue(Kind::LocalClaim, util::s(obj, "/spec/claimRef/namespace"), claim_name);
                }
                if event.event != EventType::Deleted && local_volume::available_static_volume(obj) {
                    // The claim may have arrived before the PV or its matching labels.
                    self.retry_static_claims(util::s(obj, "/spec/storageClassName"));
                }
                // The PV can vanish or its reservation can be cleared or moved.
                if let Some(claims) = self.bound_claims.claims_by_volume.get(name) {
                    self.queue.extend(claims.iter().cloned());
                    if csi_enabled {
                        self.queue.extend(claims.iter().cloned().map(|claim| WorkKey { kind: Kind::CsiClaim, ..claim }));
                    }
                }
                if csi_enabled {
                    self.enqueue(Kind::CsiVolume, "", name);
                    let claim = util::s(obj, "/spec/claimRef/name");
                    if claim.is_empty() && !csi::driver(obj).is_empty() {
                        for key in self.api.store().keys_of_resource("", "persistentvolumeclaims") {
                            self.enqueue(Kind::CsiClaim, &key.namespace, &key.name);
                        }
                    } else if !claim.is_empty() {
                        self.enqueue(Kind::CsiClaim, util::s(obj, "/spec/claimRef/namespace"), claim);
                    }
                }
                self.retry_unschedulable();
            }
            (csi::GROUP, csi::ATTRIBUTES_CLASSES) => self.enqueue(Kind::VolumeAttributesClass, "", name),
            (csi::GROUP, "storageclasses") if event.event != EventType::Deleted => {
                if local_volume::is_default_class(obj) {
                    for claim in self.api.store().values("", "persistentvolumeclaims", None).0 {
                        if local_volume::needs_default_class(&claim) {
                            let (ns, name) = util::ns_name(&claim);
                            self.enqueue(Kind::LocalClaim, &ns, &name);
                        }
                    }
                }
                if util::s(obj, "/provisioner") == local_volume::NO_PROVISIONER {
                    self.retry_static_claims(name);
                }
                self.retry_storage_class(name);
            }
            (dra::GROUP, plural) if self.api.integrations().enable_dra => {
                if plural == dra::CLAIMS && event.event != EventType::Deleted {
                    self.enqueue(Kind::DraClaim, ns, name);
                }
                self.retry_unschedulable();
            }
            (csi::GROUP, "volumeattachments") if self.api.integrations().enable_csi => {
                let volume = util::s(obj, "/spec/source/persistentVolumeName");
                if !volume.is_empty() {
                    self.enqueue(Kind::CsiVolume, "", volume);
                }
                // The Pod may have gone away before its driver released
                // the final attachment slot on this node.
                if event.event == EventType::Deleted {
                    self.retry_unschedulable();
                }
            }
            (csi::GROUP, "csidrivers" | "csinodes") if self.api.integrations().enable_csi => {
                self.enqueue_csi_volumes();
                self.retry_unschedulable();
            }
            (csi::GROUP, "csistoragecapacities") if self.api.integrations().enable_csi
                && event.event != EventType::Deleted
                && (event.event == EventType::Added || self.changed(event, &[
                    "/capacity", "/maximumVolumeSize", "/nodeTopology", "/storageClassName",
                ])) => {
                // A driver's namespace need not match the pending claim's.
                let class = util::s(obj, "/storageClassName");
                if !class.is_empty() {
                    self.retry_storage_class(class);
                }
            }
            _ => {}
        }
    }

    fn enqueue_owner(&mut self, ns: &str, obj: &Value) {
        let Some((kind, name)) = util::controller_of(obj) else { return };
        let kind = match kind.as_str() {
            "ReplicaSet" => Kind::ReplicaSet,
            "ReplicationController" => Kind::ReplicationController,
            "Deployment" => Kind::Deployment,
            "StatefulSet" => Kind::StatefulSet,
            "DaemonSet" => Kind::DaemonSet,
            "Job" => Kind::Job,
            "CronJob" => Kind::CronJob,
            _ => return,
        };
        self.enqueue(kind, ns, &name);
    }

    fn enqueue_adopters(&mut self, ns: &str, pod: &str) {
        // Only one StatefulSet can own this ordinal. Reconciliation checks
        // the selector and storage before claiming an orphan.
        if let Some((set, _)) = statefulset::member_identity(pod)
            && self.api.store().resource_version_of(&super::store::ObjectKey::new("apps", "statefulsets", ns, set)).is_some()
        {
            self.enqueue(Kind::StatefulSet, ns, set);
        }
        for (group, plural, kind) in [
            ("apps", "replicasets", Kind::ReplicaSet),
            ("", "replicationcontrollers", Kind::ReplicationController),
            ("batch", "jobs", Kind::Job),
        ] {
            let (items, _) = self.api.store().list(group, plural, Some(ns));
            for o in items {
                self.enqueue(kind, ns, &util::name(&o));
            }
        }
    }

    /// Both controllers scan the namespace's Pods when queued. A restart
    /// count or an image ID alone cannot affect either controller. Use the
    /// existing watch history so no second copy of Pod labels is retained.
    fn enqueue_pod_consumers(&mut self, event: &WatchEvent) {
        let ns = &event.key.namespace;
        let store = self.api.store();
        let services = store.has_resource_in_namespace("", "services", ns);
        let budgets = store.has_resource_in_namespace("policy", "poddisruptionbudgets", ns);
        if !services && !budgets {
            return;
        }
        let old = (event.event == EventType::Modified).then(|| store.previous_object(event)).flatten();
        self.enqueue_selected(ns, &event.object, old.as_ref(), event.event, services, budgets);
    }

    fn enqueue_selected(&mut self, ns: &str, pod: &Value, old: Option<&Value>, event: EventType, services: bool, budgets: bool) {
        // A relabel must also remove the Pod from its previous selections.
        // If eviction has discarded that version, reconcile all selectors.
        let unknown = event == EventType::Modified && old.is_none();
        let membership = old.is_none_or(|p| {
            p["metadata"]["labels"] != pod["metadata"]["labels"]
                || util::is_deleting(p) != util::is_deleting(pod)
                || util::is_terminal(p) != util::is_terminal(pod)
                || util::condition_true(p, "Ready") != util::condition_true(pod, "Ready")
        });
        let ownership_changed = old.is_some_and(|p| p["metadata"]["ownerReferences"] != pod["metadata"]["ownerReferences"]);
        if budgets && (membership || ownership_changed) {
            for pdb in self.api.store().values("policy", "poddisruptionbudgets", Some(ns)).0 {
                if (membership || misc::pdb_uses_scale(&pdb))
                    && let Some(selector) = super::selector::LabelSelector::from_object(pdb.pointer("/spec/selector"))
                    && (unknown || selector.matches(pod) || old.is_some_and(|p| selector.matches(p)))
                {
                    self.enqueue(Kind::Pdb, ns, &util::name(&pdb));
                }
            }
        }
        if !services || !membership && old.is_some_and(|p| {
            p["spec"] == pod["spec"] && p["status"]["podIP"] == pod["status"]["podIP"]
                && p["status"]["podIPs"] == pod["status"]["podIPs"]
        }) {
            return;
        }
        for svc in self.api.store().values("", "services", Some(ns)).0 {
            let Some(selector) = svc["spec"]["selector"].as_object().filter(|m| !m.is_empty()) else { continue };
            let selects = |p: &Value| selector.iter().all(|(k, v)| {
                p["metadata"]["labels"].get(k).and_then(Value::as_str) == Some(v.as_str().unwrap_or_default())
            });
            if unknown || selects(pod) || old.is_some_and(selects) {
                self.enqueue(Kind::Service, ns, &util::name(&svc));
            }
        }
    }

    fn retry_unschedulable(&mut self) {
        let pending = std::mem::take(&mut self.unschedulable);
        let topology_blocked = std::mem::take(&mut self.topology_blocked);
        for (ns, name) in pending.into_iter().chain(topology_blocked) {
            self.enqueue(Kind::Schedule, &ns, &name);
        }
        self.retry_affinity_blocked();
    }

    fn retry_affinity_blocked(&mut self) {
        for (ns, name) in std::mem::take(&mut self.affinity_blocked) {
            self.enqueue(Kind::Schedule, &ns, &name);
        }
    }

    /// Skip status-only updates. The prior version may have aged out of
    /// history or predate a resync, in which case retry conservatively.
    fn changed(&self, event: &WatchEvent, fields: &[&str]) -> bool {
        self.api.store().previous_object(event)
            .is_none_or(|old| fields.iter().any(|field| old.pointer(field) != event.object.pointer(field)))
    }

    fn retry_static_claims(&mut self, class: &str) {
        // Delayed claims are considered together by the Pod scheduler.
        if self.api.get_object(csi::GROUP, "storageclasses", "", class)
            .as_ref().is_some_and(local_volume::delayed_class)
        {
            return;
        }
        for claim in self.api.store().values("", "persistentvolumeclaims", None).0 {
            if util::s(&claim, "/spec/storageClassName") == class && local_volume::selects_static_volume(&claim) {
                let (ns, name) = util::ns_name(&claim);
                self.enqueue(Kind::LocalClaim, &ns, &name);
            }
        }
    }

    fn retry_storage_class(&mut self, class: &str) {
        let mut still_waiting = |(ns, name): &(String, String)| {
            let Some(pod) = self.api.get_object("", "pods", ns, name).filter(|pod| scheduler::needs_scheduling(&self.api, pod)) else {
                return false;
            };
            let affected = csi::claims(&pod).any(|name| {
                self.api.get_object("", "persistentvolumeclaims", ns, &name).is_some_and(|claim| {
                    util::s(&claim, "/spec/storageClassName") == class && !local_volume::binding_completed(&claim)
                })
            });
            if affected {
                self.queue.insert(WorkKey::new(Kind::Schedule, ns, name));
            }
            !affected
        };
        self.unschedulable.retain(&mut still_waiting);
        self.topology_blocked.retain(&mut still_waiting);
        self.affinity_blocked.retain(still_waiting);
    }

    fn enqueue_csi_claim(&mut self, ns: &str, name: &str) {
        self.enqueue(Kind::CsiClaim, ns, name);
        if self.api.integrations().enable_csi
            && let Some(claim) = self.api.get_object("", "persistentvolumeclaims", ns, name)
        {
            let volume = util::s(&claim, "/spec/volumeName");
            if !volume.is_empty() {
                self.enqueue(Kind::CsiVolume, "", volume);
            }
        }
    }

    fn enqueue_csi_volumes(&mut self) {
        for key in self.api.store().keys_of_resource("", "persistentvolumes") {
            self.enqueue(Kind::CsiVolume, "", &key.name);
        }
    }

    fn observe_csi_node_topology(&mut self, name: &str, node: &Value, event: EventType) {
        if event == EventType::Deleted {
            self.csi_node_labels.remove(name);
        } else {
            let labels = &node["metadata"]["labels"];
            if self.csi_node_labels.get(name) == Some(labels) {
                return;
            }
            self.csi_node_labels.insert(name.to_owned(), labels.clone());
        }
        for pod in self.api.store().list("", "pods", None).0 {
            if util::s(&pod, "/spec/nodeName") == name {
                let namespace = util::s(&pod, "/metadata/namespace");
                for claim in csi::claims(&pod) {
                    self.enqueue_csi_claim(namespace, &claim);
                }
            }
        }
    }

    /// Run due timers, the garbage collector and every queued reconcile,
    /// until nothing is left to do right now.
    async fn process(&mut self) {
        let now = Instant::now();
        let due: Vec<Instant> = self.timers.range(..=now).map(|(t, _)| *t).collect();
        for t in due {
            for key in self.timers.remove(&t).unwrap_or_default() {
                if self.pending.get(&key) == Some(&t) {
                    self.pending.remove(&key);
                }
                self.queue.insert(key);
            }
        }
        if !self.deleted.is_empty() {
            let deleted = std::mem::take(&mut self.deleted);
            self.queue.extend(gc::collect(&self.api, &deleted));
        }
        self.api.metrics.controller_depth(self.queue.len());
        let mut processed = 0;
        while let Some((key, queued)) = self.queue.0.pop_first() {
            self.api.metrics.controller_depth(self.queue.len());
            let started = Instant::now();
            let requeue = self.reconcile(&key).await;
            self.api.metrics.controller_reconciled(started - queued, started.elapsed());
            processed += 1;
            if processed == 64 {
                tokio::task::yield_now().await;
                processed = 0;
            }
            if let Some(delay) = requeue {
                self.after(delay, key);
            } else {
                self.cancel_timer(&key);
            }
        }
        self.claim_usage = pvc_usage::Usage::default();
    }

    async fn reconcile(&mut self, key: &WorkKey) -> Requeue {
        let (ns, name) = (key.namespace.as_str(), key.name.as_str());
        let api = self.api.clone();
        let result = match key.kind {
            Kind::Deployment => deployment::reconcile(&api, ns, name),
            Kind::Hpa => self.hpa.reconcile(&api, ns, name).await,
            Kind::Rollout => self.rollout_jobs.reconcile(&api, ns, name),
            Kind::ReplicaSet => replicaset::reconcile(&api, ns, name),
            Kind::ReplicationController => replicaset::reconcile_rc(&api, ns, name),
            Kind::StatefulSet => statefulset::reconcile(&api, ns, name),
            Kind::DaemonSet => daemonset::reconcile(&api, ns, name),
            Kind::Job => job::reconcile(&api, ns, name),
            Kind::JobTracking => job::reconcile_tracking(&api, ns, name),
            Kind::CronJob => cronjob::reconcile(&api, ns, name),
            Kind::Schedule => match scheduler::schedule(&api, ns, name) {
                Ok(scheduler::Outcome::Unschedulable) => {
                    let key = (ns.to_string(), name.to_string());
                    self.topology_blocked.remove(&key);
                    self.affinity_blocked.remove(&key);
                    self.unschedulable.insert(key);
                    Ok(None)
                }
                Ok(scheduler::Outcome::PlacementBlocked { topology, affinity }) => {
                    let key = (ns.to_string(), name.to_string());
                    self.unschedulable.remove(&key);
                    if topology {
                        self.topology_blocked.insert(key.clone());
                    } else {
                        self.topology_blocked.remove(&key);
                    }
                    if affinity {
                        self.affinity_blocked.insert(key);
                    } else {
                        self.affinity_blocked.remove(&key);
                    }
                    Ok(None)
                }
                Ok(scheduler::Outcome::Done) => {
                    if !self.topology_blocked.is_empty() || !self.affinity_blocked.is_empty() {
                        let key = (ns.to_string(), name.to_string());
                        self.topology_blocked.remove(&key);
                        self.affinity_blocked.remove(&key);
                    }
                    Ok(None)
                }
                Err(e) => Err(e),
            },
            Kind::Service => misc::reconcile_service(&api, ns, name),
            Kind::Namespace if api.get_object("", "namespaces", "", name).is_some_and(|ns| {
                    util::is_deleting(&ns) && ns.pointer("/metadata/finalizers").and_then(Value::as_array).is_some_and(|finalizers| {
                        finalizers.iter().any(|entry| entry == csi::NAMESPACE_PROTECTION || entry == local_volume::NAMESPACE_PROTECTION || entry == dra::NAMESPACE_PROTECTION)
                    })
                }) => csi::reconcile_namespace(&api, name),
            Kind::Namespace => misc::reconcile_namespace(&api, name),
            Kind::CrdCleanup => api.reconcile_crd_cleanup(name),
            Kind::EphemeralVolume => ephemeral_volume::reconcile(&api, ns, name),
            Kind::LocalClaim => local_volume::reconcile_claim(&api, ns, name),
            Kind::LocalVolume => local_volume::reconcile_volume(&api, name),
            Kind::VolumeAttributesClass => csi::reconcile_attributes_class(&api, name),
            Kind::CsiClaim => csi::reconcile_claim(&api, ns, name, true),
            Kind::DraClaim => dra::reconcile_claim(&api, ns, name),
            Kind::CsiVolume => csi::reconcile_volume(&api, name),
            Kind::ClaimUsage => self.claim_usage.reconcile(&api, ns, name),
            Kind::Node => node_lifecycle::reconcile(&api, name, self.health.get(name)),
            Kind::EventTtl => api.expire_event(ns, name),
            Kind::EventCleanup => api.reconcile_event_delete(ns, name),
            Kind::Quota => misc::reconcile_quota(&api, ns, name),
            Kind::FlowSchema => apf::reconcile_schema(&api, name),
            Kind::PolicyStatus => policy_status::reconcile(&api, name),
            Kind::Pdb => misc::reconcile_pdb(&api, ns, name),
            Kind::Taints => scheduler::evict_for_taints(&api, name),
            Kind::TerminatedPods => Ok(gc::terminated_pods(&api)),
            Kind::GarbageCollect => Ok(gc::retry_dependent(&api, ns, name)),
            Kind::Foreground => gc::foreground(&api, ns, name),
        };
        match result {
            Ok(requeue) => requeue,
            // Lost a race with another writer: try again with fresh state.
            Err(e) if e.is_conflict() || e.is_already_exists() => Some(Duration::from_millis(50)),
            Err(e) if e.is_not_found() => {
                // A failed victim status update can return 404 while the
                // Pod being scheduled still needs a new placement attempt.
                let pending = key.kind == Kind::Schedule
                    && api.get_object("", "pods", ns, name).is_some_and(|pod| scheduler::needs_scheduling(&api, &pod));
                pending.then_some(Duration::from_millis(50))
            }
            Err(e) => {
                eprintln!("controllers: {:?} {ns}/{name}: {e}", key.kind);
                Some(Duration::from_secs(5))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::kube::store::ObjectKey;

    #[tokio::test]
    async fn apf_reconciles_dangling_references_on_resync_and_level_changes() -> anyhow::Result<()> {
        use crate::kube::apf::GROUP;
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let mut manager = Manager::new(api.clone());
        let mut schema = api.create_object(GROUP, "flowschemas", None, json!({
            "metadata":{"name":"sample"},
            "spec":{"matchingPrecedence":1000, "priorityLevelConfiguration":{"name":"test"},
                "rules":[{"subjects":[{"kind":"User","user":{"name":"noxu"}}],
                    "nonResourceRules":[{"verbs":["*"],"nonResourceURLs":["*"]}]}]}
        }))?;
        schema["status"] = json!({"conditions":[{"type":"Other","status":"True"}]});
        api.update_status(GROUP, "flowschemas", schema)?;
        let get = || api.get_object(GROUP, "flowschemas", "", "sample").unwrap();
        manager.resync();
        manager.process().await;
        let missing = get();
        let condition = util::condition(&missing, "Dangling").expect("missing Dangling condition");
        assert_eq!(condition["status"], "True");
        assert_eq!(condition["reason"], "NotFound");
        assert!(condition["lastTransitionTime"].is_string());
        assert!(condition.get("lastUpdateTime").is_none());
        let mut events = api.store().subscribe(None).unwrap().live;
        api.create_object(GROUP, "prioritylevelconfigurations", None, json!({
            "metadata":{"name":"test"},
            "spec":{"type":"Limited","limited":{"nominalConcurrencyShares":1,"limitResponse":{"type":"Reject"}}}
        }))?;
        while let Ok(event) = events.try_recv() { manager.observe(&event); }
        manager.process().await;
        let found = get();
        let condition = util::condition(&found, "Dangling").unwrap();
        assert_eq!(condition["status"], "False");
        assert_eq!(condition["reason"], "Found");
        assert!(util::condition_true(&found, "Other"));
        while let Ok(event) = events.try_recv() { manager.observe(&event); }
        manager.process().await;
        assert_eq!(get(), found, "status must converge without additional writes");

        api.delete_named(GROUP, "prioritylevelconfigurations", "", "test")?;
        while let Ok(event) = events.try_recv() { manager.observe(&event); }
        manager.process().await;
        assert!(util::condition_true(&get(), "Dangling"));
        let mut changed = get();
        changed["spec"]["priorityLevelConfiguration"]["name"] = json!("global-default");
        api.update_object(GROUP, "flowschemas", changed)?;
        while let Ok(event) = events.try_recv() { manager.observe(&event); }
        manager.process().await;
        assert_eq!(util::condition(&get(), "Dangling").unwrap()["status"], "False");
        Ok(())
    }

    #[tokio::test]
    async fn generic_ephemeral_claim_follows_pod_creation_resync_and_deletion() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let mut manager = Manager::new(api.clone());
        let mut events = api.store().subscribe(None).unwrap().live;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata":{"name":"consumer"},
            "spec":{"schedulerName":"external","containers":[{"name":"app","image":"busybox"}],
                "volumes":[{"name":"scratch","ephemeral":{"volumeClaimTemplate":{
                    "metadata":{"labels":{"kind":"temporary"},"annotations":{"example.org/source":"pod"}},
                    "spec":{"accessModes":["ReadWriteOnce"], "storageClassName":"test-csi",
                        "resources":{"requests":{"storage":"1Gi"}}}
                }}}]}
        }))?;
        while let Ok(event) = events.try_recv() { manager.observe(&event); }
        manager.process().await;
        let get = || api.get_object("", "persistentvolumeclaims", "default", "consumer-scratch");
        let claim = get().expect("missing generated claim");
        assert!(util::controlled_by(&claim, &util::uid(&pod)));
        assert_eq!(claim["metadata"]["labels"]["kind"], "temporary");
        assert_eq!(claim["metadata"]["annotations"]["example.org/source"], "pod");
        assert_eq!(claim["spec"]["storageClassName"], "test-csi");
        assert_eq!(claim["spec"]["resources"]["requests"]["storage"], "1Gi");
        manager.resync();
        manager.process().await;
        assert_eq!(util::uid(&claim), util::uid(&get().unwrap()));
        api.delete_named("", "pods", "default", "consumer")?;
        while let Ok(event) = events.try_recv() { manager.observe(&event); }
        manager.process().await;
        assert!(get().is_none());
        Ok(())
    }

    #[tokio::test]
    async fn volume_attributes_class_protection_survives_claim_and_retained_volume() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let classes = "volumeattributesclasses";
        let protection = "kubernetes.io/vac-protection";
        let class = api.create_object(csi::GROUP, classes, None, json!({
            "metadata":{"name":"fast"}, "driverName":"example.csi.test", "parameters":{"tier":"fast"}
        }))?;
        assert!(local_volume::has_finalizer(&class, protection));
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata":{"name":"data"}, "spec":{"storageClassName":"manual","volumeAttributesClassName":"fast",
                "accessModes":["ReadWriteOnce"],"resources":{"requests":{"storage":"1Gi"}}}
        }))?;
        assert_eq!(claim["spec"]["volumeAttributesClassName"], "fast");
        let mut events = api.store().subscribe(None).unwrap().live;
        api.delete_named(csi::GROUP, classes, "", "fast")?;
        let held = || {
            let class = api.get_object(csi::GROUP, classes, "", "fast").unwrap();
            assert!(util::is_deleting(&class) && local_volume::has_finalizer(&class, protection));
        };
        let mut manager = Manager::new(api.clone());
        manager.observe(&events.try_recv().unwrap());
        manager.process().await;
        assert!(manager.pending.contains_key(&WorkKey::new(Kind::VolumeAttributesClass, "", "fast")));
        held();
        api.create_object("", "persistentvolumes", None, json!({
            "metadata":{"name":"disk"}, "spec":{"volumeAttributesClassName":"fast",
                "capacity":{"storage":"1Gi"}, "accessModes":["ReadWriteOnce"],
                "persistentVolumeReclaimPolicy":"Retain",
                "csi":{"driver":"example.csi.test","volumeHandle":"disk"}}
        }))?;
        api.delete_named("", "persistentvolumeclaims", "default", "data")?;
        manager.resync();
        manager.process().await;
        assert!(api.get_object("", "persistentvolumeclaims", "default", "data").is_none());
        held();
        api.delete_named("", "persistentvolumes", "", "disk")?;
        manager.resync();
        manager.process().await;
        assert!(api.get_object("", "persistentvolumes", "", "disk").is_none());
        assert!(api.get_object(csi::GROUP, classes, "", "fast").is_none());
        Ok(())
    }

    #[tokio::test]
    async fn batch_timers_follow_current_objects_after_deletion() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let mut manager = Manager::new(api.clone());
        let job = WorkKey::new(Kind::Job, "default", "run");
        let cron = WorkKey::new(Kind::CronJob, "default", "run");
        let at = Instant::now() + Duration::from_secs(3600);
        manager.timers.insert(at, vec![job.clone(), cron.clone()]);
        manager.pending.extend([(job.clone(), at), (cron.clone(), at)]);
        let deleted = |resource| WatchEvent {
            rv: 1, key: ObjectKey::new("batch", resource, "default", "run"),
            event: EventType::Deleted, object: json!({}),
        };
        manager.observe(&deleted("jobs"));
        assert!(!manager.pending.contains_key(&job));
        assert_eq!(manager.timers[&at], [cron.clone()]);

        // A late deletion of a previous incarnation must not stop a new schedule.
        let event = deleted("cronjobs");
        api.store().create(event.key.clone(), json!({
            "metadata":{"name":"run","namespace":"default","uid":"new"},
            "spec":{"schedule":"* * * * *","suspend":true}
        })).unwrap();
        manager.observe(&event);
        assert_eq!(manager.pending[&cron], at);
        manager.process().await;
        let next = manager.pending[&cron];
        assert!(next < at);
        assert_eq!(manager.timers.len(), 1);
        assert_eq!(manager.timers[&next], [cron.clone()]);
        api.store().delete(&event.key, None).unwrap();
        manager.queue.insert(cron);
        manager.process().await;
        assert!(manager.pending.is_empty() && manager.timers.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn resync_keeps_only_live_node_clocks_and_rechecks_missed_deletes() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let mut manager = Manager::new(api.clone());
        let lease = json!({"spec":{"renewTime":"now"}});
        manager.lease_renewed("orphan", &lease);
        assert!(manager.health.is_empty() && manager.queue.is_empty());
        for name in ["live", "gone"] {
            api.store().create(ObjectKey::new("", "nodes", "", name), json!({"metadata":{"name":name}})).unwrap();
            manager.lease_renewed(name, &lease);
        }
        let seen = manager.health["live"].seen;
        api.store().delete(&ObjectKey::new("", "nodes", "", "gone"), None).unwrap();
        let missed = WorkKey::new(Kind::Job, "default", "missed");
        manager.after(Duration::from_secs(3600), missed.clone());
        manager.resync();
        assert_eq!(manager.health.len(), 1);
        assert_eq!(manager.health["live"].seen, seen);
        assert_eq!(manager.health["live"].renew_time, "now");
        manager.process().await;
        assert!(!manager.pending.contains_key(&missed));
        assert!(manager.timers.values().all(|keys| !keys.contains(&missed)));
        Ok(())
    }

    #[tokio::test]
    async fn resync_refreshes_node_clock_only_on_a_new_lease_renewal() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let mut manager = Manager::new(api.clone());
        let key = ObjectKey::new("coordination.k8s.io", "leases", "kube-node-lease", "live");
        let lease = |renew| json!({"spec":{"renewTime":renew}});
        api.store().create(ObjectKey::new("", "nodes", "", "live"), json!({"metadata":{"name":"live"}})).unwrap();
        api.store().create(key.clone(), lease("first")).unwrap();
        manager.resync();
        assert_eq!(manager.health["live"].renew_time, "first");
        let stale = Instant::now() - Duration::from_secs(120);
        manager.health.get_mut("live").unwrap().seen = stale;
        manager.resync();
        assert_eq!(manager.health["live"].seen, stale);

        api.store().update(key, lease("next"), None).unwrap();
        let before = Instant::now();
        manager.resync();
        assert_eq!(manager.health["live"].renew_time, "next");
        assert!(manager.health["live"].seen >= before);
        Ok(())
    }

    #[tokio::test]
    async fn noisy_namespace_overflows_history_but_both_namespaces_converge() {
        use crate::kube::defaults::ROOT_CA_CONFIGMAP;
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let ca = api.tls().unwrap().ca_pem().to_string();
        let controllers = tokio::spawn(run(api.clone()));
        let key = |ns| ObjectKey::new("", "configmaps", ns, ROOT_CA_CONFIGMAP);
        let wait = |ns: &'static str| {
            let api = api.clone();
            let ca = ca.clone();
            async move {
                tokio::time::timeout(Duration::from_secs(10), async {
                    while !api.store().get(&key(ns)).is_some_and(|cm| cm["data"]["ca.crt"] == ca) {
                        tokio::task::yield_now().await;
                    }
                }).await.expect("namespace bootstrap stalled");
            }
        };
        for ns in ["busy", "quiet"] {
            api.create_object("", "namespaces", None, json!({"metadata":{"name":ns}})).unwrap();
            wait(ns).await;
        }
        // One runtime thread makes this burst deterministic: the controller
        // cannot drain its channel until both the feed and history overflow.
        api.store().delete(&key("quiet"), None).unwrap();
        let mut cm = api.store().get(&key("busy")).unwrap();
        for i in 0..4200 {
            cm["data"] = json!({"n": i.to_string()});
            api.store().update(key("busy"), cm.clone(), None).unwrap();
        }
        let writer = tokio::spawn({
            let api = api.clone();
            async move {
                loop {
                    api.store().update(key("busy"), cm.clone(), None).unwrap();
                    tokio::task::yield_now().await;
                }
            }
        });
        wait("quiet").await;
        assert!(!writer.is_finished());
        writer.abort();
        assert!(writer.await.unwrap_err().is_cancelled());
        wait("busy").await;
        for ns in ["busy", "quiet"] {
            let (fresh, _) = api.store().list("", "configmaps", Some(ns));
            assert_eq!(fresh, [api.store().get(&key(ns)).unwrap()]);
            assert_eq!(fresh[0]["data"], json!({"ca.crt":ca}));
        }
        let metrics = api.render_metrics();
        assert!(metrics.contains("litek8s_controller_relists_total 2\n"), "{metrics}");
        assert!(metrics.contains("litek8s_controller_queue_age_seconds_count "));
        assert!(metrics.contains("litek8s_controller_reconcile_seconds_count "));
        controllers.abort();
    }

    #[test]
    fn pvc_volume_index_removes_only_the_departed_claim() {
        let mut index = BoundClaims::default();
        let a = WorkKey::new(Kind::LocalClaim, "a", "data");
        let b = WorkKey::new(Kind::LocalClaim, "b", "data");
        index.set(a.clone(), "disk");
        index.set(b.clone(), "disk");
        index.set(a.clone(), "disk");
        assert_eq!(index.claims_by_volume["disk"], BTreeSet::from([a.clone(), b.clone()]));

        index.set(a.clone(), "");
        assert_eq!(index.claims_by_volume["disk"], BTreeSet::from([b.clone()]));
        assert!(!index.volume_by_claim.contains_key(&a));

        index.set(b.clone(), "new-disk");
        assert!(!index.claims_by_volume.contains_key("disk"));
        assert_eq!(index.claims_by_volume["new-disk"], BTreeSet::from([b]));
    }

    #[tokio::test]
    async fn default_storage_class_requeues_only_unassigned_claims() {
        const KEY: &str = "storageclass.kubernetes.io/is-default-class";
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let mut local = api.get_object(csi::GROUP, "storageclasses", "", "local-path").unwrap();
        local["metadata"]["annotations"][KEY] = json!("false");
        api.update_object(csi::GROUP, "storageclasses", local).unwrap();
        for (name, spec) in [
            ("pending", json!({})),
            ("opt-out", json!({"storageClassName": ""})),
            ("chosen", json!({"storageClassName": "other"})),
            ("prebound", json!({"volumeName": "reserved"})),
            ("legacy", json!({})),
        ] {
            let mut obj = json!({"metadata": {"name": name}, "spec": spec});
            obj["spec"]["accessModes"] = json!(["ReadWriteOnce"]);
            obj["spec"]["resources"] = json!({"requests":{"storage":"1Gi"}});
            if name == "legacy" {
                obj["metadata"]["annotations"] = json!({"volume.beta.kubernetes.io/storage-class":"other"});
            }
            api.create_object("", "persistentvolumeclaims", Some("default"), obj).unwrap();
        }
        let get = |name| api.get_object("", "persistentvolumeclaims", "default", name).unwrap();
        let before = get("pending");
        assert!(before["spec"]["storageClassName"].is_null());
        let class = api.create_object(csi::GROUP, "storageclasses", None, json!({
            "metadata": {"name":"new-default", "annotations":{(KEY):"true"}}, "provisioner":"fake-1"
        })).unwrap();
        let mut manager = Manager::new(api.clone());
        manager.observe(&WatchEvent {
            rv: 1, key: ObjectKey::new(csi::GROUP, "storageclasses", "", "new-default"),
            event: EventType::Added, object: class,
        });
        manager.process().await;
        let after = get("pending");
        assert_eq!(after["spec"]["storageClassName"], "new-default");
        assert_eq!(before["metadata"]["uid"], after["metadata"]["uid"]);
        assert_eq!(after["status"]["phase"], "Pending");
        assert_eq!(get("opt-out")["spec"]["storageClassName"], "");
        assert_eq!(get("chosen")["spec"]["storageClassName"], "other");
        for name in ["prebound", "legacy"] {
            assert!(get(name)["spec"]["storageClassName"].is_null());
        }
    }

    #[tokio::test]
    async fn restart_drops_pending_restores_that_block_snapshot_cleanup() {
        const SNAPSHOTS: &str = "volumesnapshots";
        const SNAPSHOT_GROUP: &str = "snapshot.storage.k8s.io";
        let data = tempfile::tempdir().unwrap();
        let open = || {
            let mut api = ApiState::open(Some(data.path()), "127.0.0.1:0".into(), false).unwrap();
            api.test_enable_csi();
            Arc::new(api)
        };
        let api = open();
        api.create_object("apiextensions.k8s.io", "customresourcedefinitions", None, json!({
            "apiVersion": "apiextensions.k8s.io/v1",
            "kind": "CustomResourceDefinition",
            "metadata": {"name": format!("{SNAPSHOTS}.{SNAPSHOT_GROUP}")},
            "spec": {
                "group": SNAPSHOT_GROUP,
                "scope": "Namespaced",
                "names": {"plural": SNAPSHOTS, "singular": "volumesnapshot", "kind": "VolumeSnapshot"},
                "versions": [{
                    "name": "v1",
                    "served": true,
                    "storage": true,
                    "schema": {"openAPIV3Schema": {"type": "object", "properties": {"spec": {"type": "object", "x-kubernetes-preserve-unknown-fields": true}}}}
                }]
            }
        })).unwrap();
        let namespace = "snap-restore";
        api.create_object("", "namespaces", None, json!({"metadata": {"name": namespace}})).unwrap();
        api.create_object(SNAPSHOT_GROUP, SNAPSHOTS, Some(namespace), json!({
            "metadata": {"name": "backup", "finalizers": ["snapshot.storage.kubernetes.io/volumesnapshot-bound-protection"]},
            "spec": {"source": {"persistentVolumeClaimName": "source"}},
        })).unwrap();
        let claim = api.create_object("", "persistentvolumeclaims", Some(namespace), json!({
            "metadata": {"name": "pending-restore"},
            "spec": {
                "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "1Gi"}},
                "storageClassName": "",
                "dataSource": {"apiGroup": SNAPSHOT_GROUP, "kind": "VolumeSnapshot", "name": "backup"},
            }
        })).unwrap();
        assert_eq!(claim["spec"]["storageClassName"], "");
        assert_eq!(claim["status"]["phase"], "Pending");
        assert!(claim.pointer("/metadata/finalizers").is_none());
        // An older server could persist namespace protection without
        // processing the dependent restore claim.
        let key = crate::kube::store::ObjectKey::new("", "namespaces", "", namespace);
        let mut before = api.store().get(&key).unwrap();
        before["metadata"]["deletionTimestamp"] = json!(util::rfc3339(util::now()));
        before["metadata"]["finalizers"] = json!([csi::NAMESPACE_PROTECTION]);
        before["status"]["phase"] = json!("Terminating");
        let rv = api.store().resource_version_of(&key);
        api.store().update(key, before, rv).unwrap();
        drop(api);
        let api = open();
        assert!(api.get_object("", "persistentvolumeclaims", namespace, "pending-restore").is_some());
        assert!(api.get_object(SNAPSHOT_GROUP, SNAPSHOTS, namespace, "backup").unwrap()["metadata"].get("deletionTimestamp").is_none());

        let mut started = Manager::new(api.clone());
        started.resync();
        started.process().await;
        assert!(api.get_object("", "persistentvolumeclaims", namespace, "pending-restore").is_none());
        let snapshot = api.get_object(SNAPSHOT_GROUP, SNAPSHOTS, namespace, "backup").unwrap();
        assert!(snapshot["metadata"].get("deletionTimestamp").is_some());
        assert!(!snapshot["metadata"]["finalizers"].as_array().unwrap().is_empty());
        assert!(api.get_object("", "namespaces", "", namespace).is_some());
        // The background scan holds the store open until it finishes.
        if let Some(scan) = started.gc_scan.take() {
            scan.await.unwrap();
        }
        drop(started);
        drop(api);

        let api = open();
        let mut restarted = Manager::new(api.clone());
        restarted.resync();
        restarted.process().await;
        assert!(api.get_object("", "persistentvolumeclaims", namespace, "pending-restore").is_none());
        assert!(api.get_object(SNAPSHOT_GROUP, SNAPSHOTS, namespace, "backup").is_some());
        assert!(api.get_object("", "namespaces", "", namespace).is_some());
        drop(restarted);

        let mut finished = api.get_object(SNAPSHOT_GROUP, SNAPSHOTS, namespace, "backup").unwrap();
        finished["metadata"]["finalizers"] = json!([]);
        api.update_object(SNAPSHOT_GROUP, SNAPSHOTS, finished).unwrap();
        assert!(api.get_object(SNAPSHOT_GROUP, SNAPSHOTS, namespace, "backup").is_none());
        assert!(csi::reconcile_namespace(&api, namespace).unwrap().is_none());
        assert!(api.get_object("", "namespaces", "", namespace).is_none());
    }

    #[test]
    fn pending_restores_are_deleted_with_protected_holders() {
        const SNAPSHOTS: &str = "volumesnapshots";
        const SNAPSHOT_GROUP: &str = "snapshot.storage.k8s.io";
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.test_enable_csi();
        let api = Arc::new(api);
        api.create_object("apiextensions.k8s.io", "customresourcedefinitions", None, json!({
            "apiVersion": "apiextensions.k8s.io/v1",
            "kind": "CustomResourceDefinition",
            "metadata": {"name": format!("{SNAPSHOTS}.{SNAPSHOT_GROUP}")},
            "spec": {
                "group": SNAPSHOT_GROUP,
                "scope": "Namespaced",
                "names": {"plural": SNAPSHOTS, "singular": "volumesnapshot", "kind": "VolumeSnapshot"},
                "versions": [{
                    "name": "v1",
                    "served": true,
                    "storage": true,
                    "schema": {"openAPIV3Schema": {"type": "object", "properties": {"spec": {"type": "object", "x-kubernetes-preserve-unknown-fields": true}}}}
                }]
            }
        })).unwrap();
        let namespace = "snap-reserved";
        api.create_object(
            "",
            "namespaces",
            None,
            json!({"metadata": {"name": namespace}}),
        )
        .unwrap();
        api.create_object(
            "",
            "namespaces",
            None,
            json!({"metadata": {"name": "holders"}}),
        )
        .unwrap();
        let owner = api
            .create_object(
                "",
                "persistentvolumeclaims",
                Some("holders"),
                json!({
                    "metadata": {"name": "owner"},
                    "spec": {
                        "accessModes": ["ReadWriteOnce"],
                        "resources": {"requests": {"storage": "1Gi"}},
                        "storageClassName": "",
                        "volumeName": "taken",
                    }
                }),
            )
            .unwrap();
        let source =
            json!({"apiGroup": SNAPSHOT_GROUP, "kind": "VolumeSnapshot", "name": "backup"});
        let claim = |name: &str, volume: &str| {
            json!({
                "metadata": {"name": name},
                "spec": {
                    "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": "1Gi"}},
                    "storageClassName": "",
                    "volumeName": volume,
                    "dataSource": source.clone(),
                }
            })
        };
        api.create_object(SNAPSHOT_GROUP, SNAPSHOTS, Some(namespace), json!({
            "metadata": {"name": "backup", "finalizers": ["snapshot.storage.kubernetes.io/volumesnapshot-bound-protection"]},
            "spec": {"source": {"persistentVolumeClaimName": "source"}},
        })).unwrap();
        api.create_object(
            "",
            "persistentvolumes",
            None,
            json!({
                "metadata": {"name": "taken"},
                "spec": {
                    "capacity": {"storage": "1Gi"},
                    "accessModes": ["ReadWriteOnce"],
                    "persistentVolumeReclaimPolicy": "Retain",
                    "storageClassName": "",
                    "hostPath": {"path": "/mnt/taken"},
                    "claimRef": {"namespace": "holders", "name": "owner", "uid": util::uid(&owner)},
                }
            }),
        )
        .unwrap();
        api.create_object(
            "",
            "persistentvolumes",
            None,
            json!({
                "metadata": {"name": "free"},
                "spec": {
                    "capacity": {"storage": "1Gi"},
                    "accessModes": ["ReadWriteOnce"],
                    "persistentVolumeReclaimPolicy": "Retain",
                    "storageClassName": "",
                    "hostPath": {"path": "/mnt/free"},
                }
            }),
        )
        .unwrap();
        let taken = api
            .create_object(
                "",
                "persistentvolumeclaims",
                Some(namespace),
                claim("pending-taken", "taken"),
            )
            .unwrap();
        let free = api
            .create_object(
                "",
                "persistentvolumeclaims",
                Some(namespace),
                claim("pending-free", "free"),
            )
            .unwrap();
        let mine = api
            .create_object(
                "",
                "persistentvolumeclaims",
                Some(namespace),
                claim("pending-mine", "mine"),
            )
            .unwrap();
        api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name": "mine"},
            "spec": {
                "capacity": {"storage": "1Gi"},
                "accessModes": ["ReadWriteOnce"],
                "persistentVolumeReclaimPolicy": "Retain",
                "storageClassName": "",
                "hostPath": {"path": "/mnt/mine"},
                "claimRef": {"namespace": namespace, "name": "pending-mine", "uid": util::uid(&mine)},
            }
        })).unwrap();
        let missing = api
            .create_object(
                "",
                "persistentvolumeclaims",
                Some(namespace),
                claim("pending-missing", "missing-disk"),
            )
            .unwrap();
        let mut held = api
            .create_object(
                "",
                "persistentvolumeclaims",
                Some(namespace),
                json!({
                    "metadata": {"name": "held", "finalizers": [csi::CLAIM_PROTECTION]},
                    "spec": {
                        "accessModes": ["ReadWriteOnce"],
                        "resources": {"requests": {"storage": "1Gi"}},
                        "storageClassName": "",
                    }
                }),
            )
            .unwrap();
        held["status"] = json!({"phase": "Bound"});
        let held = api
            .update_status("", "persistentvolumeclaims", held)
            .unwrap();
        assert_eq!(taken["metadata"]["finalizers"], json!([csi::CLAIM_PROTECTION]));
        assert!(missing.pointer("/metadata/finalizers").is_none());
        assert_eq!(taken["status"]["phase"], "Pending");
        assert_eq!(free["status"]["phase"], "Pending");
        assert_eq!(missing["status"]["phase"], "Pending");
        assert_eq!(
            held["metadata"]["finalizers"],
            json!([csi::CLAIM_PROTECTION])
        );
        let mut externally_held = claim("externally-held", "missing-disk");
        externally_held["metadata"]["finalizers"] = json!(["example.com/restore"]);
        api.create_object("", "persistentvolumeclaims", Some(namespace), externally_held)
            .unwrap();
        let pod = |name: &str, claim_name: &str| {
            api.create_object("", "pods", Some(namespace), json!({
                "metadata": {"name": name},
                "spec": {
                    "containers": [{"name": "app", "image": "busybox"}],
                    "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": claim_name}}]
                }
            })).unwrap();
        };
        pod("using-taken", "pending-taken");
        pod("using-free", "pending-free");
        api.delete_named("", "namespaces", "", namespace).unwrap();

        let claim_of = |name: &str| api.get_object("", "persistentvolumeclaims", namespace, name);
        assert!(csi::reconcile_namespace(&api, namespace).unwrap().is_some());
        for local_restore in ["pending-taken", "pending-free", "pending-mine"] {
            let deleting = claim_of(local_restore).unwrap();
            assert!(util::is_deleting(&deleting));
            assert_eq!(deleting["metadata"]["finalizers"], json!([csi::CLAIM_PROTECTION]));
            local_volume::reconcile_claim(&api, namespace, local_restore).unwrap();
        }
        for _ in 0..2 {
            assert!(csi::reconcile_namespace(&api, namespace).unwrap().is_some());
            assert!(claim_of("pending-taken").is_none());
            assert!(claim_of("pending-missing").is_none());
            assert!(
                api.get_object("", "pods", namespace, "using-taken")
                    .is_none()
            );
            assert!(claim_of("pending-free").is_none());
            assert!(claim_of("pending-mine").is_none());
            assert!(
                api.get_object("", "pods", namespace, "using-free")
                    .is_none()
            );
            let held_claim = claim_of("held").unwrap();
            assert!(held_claim["metadata"].get("deletionTimestamp").is_some());
            assert_eq!(
                held_claim["metadata"]["finalizers"],
                json!([csi::CLAIM_PROTECTION])
            );
            let snapshot = api
                .get_object(SNAPSHOT_GROUP, SNAPSHOTS, namespace, "backup")
                .unwrap();
            assert!(snapshot["metadata"].get("deletionTimestamp").is_some());
            assert_eq!(
                snapshot["metadata"]["finalizers"],
                json!(["snapshot.storage.kubernetes.io/volumesnapshot-bound-protection"])
            );
            let volume = api
                .get_object("", "persistentvolumes", "", "taken")
                .unwrap();
            assert_eq!(volume["spec"]["claimRef"]["name"], "owner");
            assert_eq!(volume["spec"]["claimRef"]["uid"], util::uid(&owner));
            assert!(
                api.get_object("", "persistentvolumeclaims", "holders", "owner")
                    .is_some()
            );
            assert!(api.get_object("", "namespaces", "", namespace).is_some());
        }

        let mut snapshot = api.get_object(SNAPSHOT_GROUP, SNAPSHOTS, namespace, "backup").unwrap();
        snapshot["metadata"]["finalizers"] = json!([]);
        api.update_object(SNAPSHOT_GROUP, SNAPSHOTS, snapshot).unwrap();
        let mut held = claim_of("held").unwrap();
        held["metadata"]["finalizers"] = json!([]);
        api.update_object("", "persistentvolumeclaims", held).unwrap();
        assert!(csi::reconcile_namespace(&api, namespace).unwrap().is_some());
        let restore = claim_of("externally-held").unwrap();
        assert!(restore["metadata"].get("deletionTimestamp").is_some());
        assert_eq!(restore["metadata"]["finalizers"], json!(["example.com/restore"]));
        assert!(api.get_object("", "namespaces", "", namespace).is_some());
    }

    #[test]
    fn only_attachment_deletion_releases_a_scheduler_slot() {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.test_enable_csi();
        let mut manager = Manager::new(Arc::new(api));
        manager.unschedulable.insert(("tenant".into(), "pending".into()));
        for event in [EventType::Added, EventType::Modified, EventType::Deleted] {
            manager.queue.clear();
            manager.observe(&WatchEvent {
                rv: 1, key: ObjectKey::new(csi::GROUP, "volumeattachments", "", "attachment"),
                event, object: json!({"spec":{"attacher":"example.org","nodeName":"worker",
                    "source":{"persistentVolumeName":"disk"}}}),
            });
            assert!(manager.queue.contains(&WorkKey::new(Kind::CsiVolume, "", "disk")));
            assert_eq!(manager.queue.contains(&WorkKey::new(Kind::Schedule, "tenant", "pending")),
                       event == EventType::Deleted);
        }
    }

    #[test]
    fn csi_capacity_events_retry_pending_claims_only_for_the_advertised_class() {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.test_enable_csi();
        let mut manager = Manager::new(Arc::new(api));
        for class in ["fast", "slow"] {
            for (plural, spec) in [
                ("persistentvolumeclaims", json!({"storageClassName":class})),
                ("pods", json!({"volumes":[{"name":"data","persistentVolumeClaim":{"claimName":class}}]})),
            ] {
                manager.api.store().create(ObjectKey::new("", plural, "tenant", class), json!({
                    "metadata":{"name":class,"namespace":"tenant"},"spec":spec
                })).unwrap();
            }
        }
        let fast = WorkKey::new(Kind::Schedule, "tenant", "fast");
        let slow = WorkKey::new(Kind::Schedule, "tenant", "slow");
        for event in [EventType::Added, EventType::Modified, EventType::Deleted] {
            manager.queue.clear();
            manager.unschedulable.insert(("tenant".into(), "fast".into()));
            manager.unschedulable.insert(("tenant".into(), "slow".into()));
            manager.observe(&WatchEvent {
                rv: 1, key: ObjectKey::new(csi::GROUP, "csistoragecapacities", "driver", "pool"),
                event, object: json!({"storageClassName":"fast","capacity":"2Gi","nodeTopology":{}}),
            });
            assert_eq!(manager.queue.contains(&fast), event != EventType::Deleted);
            assert!(!manager.queue.contains(&slow));
        }
    }

    #[test]
    fn pod_consumer_fanout_tracks_selectors_and_handles_evicted_history() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        for n in 0..100 {
            let name = format!("app-{n}");
            let labels = json!({"app": name});
            for (group, resource, selector) in [
                ("", "services", labels.clone()),
                ("policy", "poddisruptionbudgets", json!({"matchLabels":labels})),
            ] {
                api.store().create(ObjectKey::new(group, resource, "web", &name),
                    json!({"metadata":{"name":name,"namespace":"web"},"spec":{"selector":selector}})).unwrap();
            }
        }
        let mut manager = Manager::new(api);
        let before = json!({"metadata":{"labels":{"app":"app-1"}}});
        let mut after = before.clone();
        after["status"] = json!({"containerStatuses":[{"restartCount": 1}]});
        let mut queued = |pod: &Value, old: Option<&Value>, event| {
            manager.enqueue_selected("web", pod, old, event, true, true);
            std::mem::take(&mut manager.queue.0).into_keys().collect::<BTreeSet<_>>()
        };
        assert!(queued(&after, Some(&before), EventType::Modified).is_empty());
        after["status"]["podIP"] = json!("10.0.0.5");
        let service = WorkKey::new(Kind::Service, "web", "app-1");
        assert_eq!(queued(&after, Some(&before), EventType::Modified), BTreeSet::from([service.clone()]));
        after["metadata"]["labels"]["app"] = json!("app-2");
        let both = |name| [WorkKey::new(Kind::Service, "web", name), WorkKey::new(Kind::Pdb, "web", name)];
        assert_eq!(queued(&after, Some(&before), EventType::Modified),
            both("app-1").into_iter().chain(both("app-2")).collect());
        assert_eq!(queued(&after, None, EventType::Deleted), BTreeSet::from(both("app-2")));
        assert_eq!(queued(&after, None, EventType::Modified).len(), 200);
    }

    #[test]
    fn scale_and_adoption_requeue_percentage_budgets_without_a_readiness_change() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        for (name, min) in [("relative", json!("75%")), ("absolute", json!(2))] {
            api.store().create(ObjectKey::new("policy", "poddisruptionbudgets", "web", name),
                json!({"metadata":{"name":name}, "spec":{"selector":{}, "minAvailable":min}})).unwrap();
        }
        let mut manager = Manager::new(api);
        let relative = WorkKey::new(Kind::Pdb, "web", "relative");
        let absolute = WorkKey::new(Kind::Pdb, "web", "absolute");
        let before = json!({"metadata":{"name":"app-0"}});
        let mut after = before.clone();
        after["metadata"]["ownerReferences"] = json!([{"controller":true, "kind":"ReplicaSet","uid":"rs"}]);
        manager.enqueue_selected("web", &after, Some(&before), EventType::Modified, false, true);
        assert!(manager.queue.contains(&relative));
        manager.queue.clear();
        manager.observe(&WatchEvent {
            rv: 7, key: ObjectKey::new("apps", "replicasets", "web", "app"),
            event: EventType::Modified, object: json!({"spec":{"replicas":4}}),
        });
        assert!(manager.queue.contains(&relative));
        assert!(!manager.queue.contains(&absolute));
    }

    #[test]
    fn observe_at_keeps_every_event_at_the_same_revision() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let mut manager = Manager::new(api);
        let first = WatchEvent {
            rv: 5,
            key: ObjectKey::new("", "events", "default", "first"),
            event: EventType::Modified,
            object: json!({"metadata":{"name":"first","namespace":"default","deletionTimestamp":"2026-01-01T00:00:00Z"}}),
        };
        let second = WatchEvent {
            rv: 5,
            key: ObjectKey::new("events.k8s.io", "events", "default", "second"),
            event: EventType::Modified,
            object: json!({"metadata":{"name":"second","namespace":"default","deletionTimestamp":"2026-01-01T00:00:00Z"}}),
        };
        let mut completed_rv = 4;
        let mut pending_rv = 4;
        manager.observe_at(&first, 4, &mut completed_rv, &mut pending_rv);
        manager.observe_at(&second, 4, &mut completed_rv, &mut pending_rv);
        assert_eq!(completed_rv, 4);
        assert_eq!(pending_rv, 5);
        assert!(manager.queue.contains(&WorkKey { kind: Kind::EventCleanup, namespace: "default".into(), name: "first".into() }));
        assert!(manager.queue.contains(&WorkKey { kind: Kind::EventCleanup, namespace: "default".into(), name: "second".into() }));
    }

    #[test]
    fn same_revision_catch_up_does_not_pass_an_unbroadcast_sibling() {
        let mut completed_rv = 4;
        let mut pending_rv = 4;
        let mut skip_through = 4;
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let mut manager = Manager::new(api);
        let event = |name: &str| WatchEvent {
            rv: 5,
            key: ObjectKey::new("", "configmaps", "default", name),
            event: EventType::Deleted,
            object: json!({"metadata":{"name":name,"namespace":"default"}}),
        };
        let first = event("first");
        manager.observe_at(&first, skip_through, &mut completed_rv, &mut pending_rv);
        // Empty channel, sibling not yet broadcast.
        note_feed_idle(&mut completed_rv, &mut pending_rv, &mut skip_through, None);
        assert_eq!((completed_rv, pending_rv, skip_through), (4, 5, 4));
        assert_eq!(completed_rv, 4, "catch-up resumes where the sibling is still visible");
        let second = event("second");
        manager.observe_at(&second, skip_through, &mut completed_rv, &mut pending_rv);
        assert_eq!(skip_through, 4, "the open revision is still delivered");
        note_feed_idle(&mut completed_rv, &mut pending_rv, &mut skip_through, Some(5));
        assert_eq!((completed_rv, pending_rv, skip_through), (5, 5, 5));
        let queued = manager.queue.len();
        manager.observe_at(&second, skip_through, &mut completed_rv, &mut pending_rv);
        assert_eq!(manager.queue.len(), queued);
    }
}
