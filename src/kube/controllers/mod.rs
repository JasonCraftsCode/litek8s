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
mod daemonset;
mod deployment;
mod gc;
mod history;
pub(crate) mod hpa;
mod job;
pub(crate) mod local_volume;
mod misc;
mod node_lifecycle;
mod replicaset;
pub(crate) mod rollout;
mod scheduler;
mod statefulset;
pub(crate) mod util;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::time::Instant;

use super::server::ApiState;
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
    CronJob,
    /// Bind a pending pod to a node.
    Schedule,
    /// LoadBalancer status and Endpoints of a Service.
    Service,
    /// Per-namespace bootstrap objects (`kube-root-ca.crt`).
    Namespace,
    LocalClaim,
    LocalVolume,
    CsiClaim,
    CsiVolume,
    /// Node health: heartbeats, taints, evictions.
    Node,
    /// Delete Events older than the event TTL (as kube-apiserver does).
    EventTtl,
    /// `status.used` of a ResourceQuota.
    Quota,
    /// Status of a PodDisruptionBudget.
    Pdb,
    /// Evict pods a node's NoExecute taints no longer let run.
    Taints,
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

pub(crate) struct Manager {
    pub(crate) api: Arc<ApiState>,
    queue: BTreeSet<WorkKey>,
    timers: BTreeMap<Instant, Vec<WorkKey>>,
    /// uids of objects deleted since the last garbage collection pass, by
    /// the namespace they lived in.
    deleted: BTreeMap<String, HashSet<String>>,
    /// Pods the scheduler could not place; retried when nodes or pods change.
    unschedulable: BTreeSet<(String, String)>,
    /// When each node's Lease was last seen changing.
    health: HashMap<String, node_lifecycle::Health>,
    /// The pending timer of each key: one at a time, the earliest (the
    /// reconcile it runs asks for the next), so periodic reconciles started
    /// by many events do not multiply.
    pending: HashMap<WorkKey, Instant>,
    /// The resync's garbage collection pass, on a blocking thread: over a
    /// big store it takes long enough that the loop would fall behind the
    /// change feed again (and hold a runtime worker) if it ran inline.
    gc_scan: Option<tokio::task::JoinHandle<Vec<(String, String)>>>,
    /// Another resync came while it ran: scan again when it is done.
    gc_rescan: bool,
    hpa: hpa::Controller,
}

/// Run the controllers until the store goes away.
pub async fn run(api: Arc<ApiState>) {
    api.adopt();
    let mut manager = Manager {
        api,
        queue: BTreeSet::new(),
        timers: BTreeMap::new(),
        deleted: BTreeMap::new(),
        unschedulable: BTreeSet::new(),
        health: HashMap::new(),
        pending: HashMap::new(),
        gc_scan: None,
        gc_rescan: false,
        hpa: Default::default(),
    };
    loop {
        // Read before subscribing: an event between the two is seen twice at
        // worst, and observing is idempotent.
        let mut last_rv = manager.api.store().current_rv();
        let mut live = match manager.api.store().subscribe(None) {
            Ok(sub) => sub.live,
            Err(_) => return,
        };
        manager.resync();
        'feed: loop {
            let next_timer = if manager.api.storage_ready() {
                manager.process();
                manager.timers.keys().next().copied()
            } else {
                Some(Instant::now() + Duration::from_secs(1))
            };
            let mut scanned = None;
            let received = tokio::select! {
                r = live.recv() => Some(r),
                _ = sleep_until(next_timer) => None,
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
                Some(Ok(event)) => manager.observe_at(&event, &mut last_rv),
                Some(Err(RecvError::Lagged(_))) => lagged = true,
                Some(Err(RecvError::Closed)) => break 'feed,
                None => {}
            }
            // Batch whatever else is already queued before reconciling.
            while !lagged {
                match live.try_recv() {
                    Ok(event) => manager.observe_at(&event, &mut last_rv),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Lagged(_)) => lagged = true,
                    Err(TryRecvError::Closed) => break 'feed,
                }
            }
            // Fell behind the live feed (a burst of writes): catch up from
            // the store's history, as watches do. Only when the history no
            // longer reaches back does it take a full resync.
            if lagged {
                let Ok(caught_up) = manager.api.store().subscribe(Some(last_rv)) else { break 'feed };
                live = caught_up.live;
                for event in &caught_up.backlog {
                    manager.observe_at(event, &mut last_rv);
                }
            }
        }
        // Fell behind the change feed: start over from a full resync.
        eprintln!("controllers: fell behind the change feed, resyncing");
    }
}

async fn gc_scan_done(scan: &mut Option<tokio::task::JoinHandle<Vec<(String, String)>>>) -> Vec<(String, String)> {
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
    fn enqueue(&mut self, kind: Kind, namespace: &str, name: &str) {
        self.queue.insert(WorkKey::new(kind, namespace, name));
    }

    fn after(&mut self, delay: Duration, key: WorkKey) {
        let at = Instant::now() + delay;
        match self.pending.get(&key) {
            Some(pending) if *pending <= at => return,
            Some(pending) => {
                let pending = *pending;
                if let Some(keys) = self.timers.get_mut(&pending) {
                    keys.retain(|k| *k != key);
                    if keys.is_empty() {
                        self.timers.remove(&pending);
                    }
                }
            }
            None => {}
        }
        self.pending.insert(key.clone(), at);
        self.timers.entry(at).or_default().push(key);
    }

    fn lease_renewed(&mut self, name: &str, lease: &Value) {
        let renew = util::s(lease, "/spec/renewTime").to_string();
        let changed = self.health.get(name).is_none_or(|h| h.renew_time != renew);
        if changed {
            self.health.insert(name.to_string(), node_lifecycle::Health { renew_time: renew, seen: Instant::now() });
            let ready = self.api.get_object("", "nodes", "", name).is_some_and(|n| util::condition_true(&n, "Ready"));
            if ready {
                self.after(self.api.lifecycle.grace, WorkKey::new(Kind::Node, "", name));
            } else {
                self.enqueue(Kind::Node, "", name);
            }
        }
    }

    /// Queue every object a controller owns, and garbage-collect anything
    /// whose owners vanished while we were not looking.
    fn resync(&mut self) {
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
            ("", "resourcequotas", Kind::Quota),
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
        for key in store.keys_of_resource("", "persistentvolumeclaims") {
            self.enqueue(Kind::LocalClaim, &key.namespace, &key.name);
            if api.integrations().enable_csi {
                self.enqueue(Kind::CsiClaim, &key.namespace, &key.name);
            }
        }
        for key in store.keys_of_resource("", "persistentvolumes") {
            self.enqueue(Kind::LocalVolume, "", &key.name);
            if api.integrations().enable_csi {
                self.enqueue(Kind::CsiVolume, "", &key.name);
            }
        }
        self.enqueue(Kind::EventTtl, "", "");
        // Heartbeat clocks start now: a restart must not expire anyone.
        for key in store.keys_of_resource("", "nodes") {
            if !self.health.contains_key(&key.name) {
                let renew = api
                    .get_object("coordination.k8s.io", "leases", "kube-node-lease", &key.name)
                    .map(|l| util::s(&l, "/spec/renewTime").to_string())
                    .unwrap_or_default();
                self.health.insert(key.name.clone(), node_lifecycle::Health { renew_time: renew, seen: Instant::now() });
            }
            self.enqueue(Kind::Node, "", &key.name);
        }
        let (pods, _) = store.list("", "pods", None);
        for pod in &pods {
            if util::needs_scheduling(pod) {
                let (ns, name) = util::ns_name(pod);
                self.enqueue(Kind::Schedule, &ns, &name);
            }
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

    fn gc_scanned(&mut self, pending: Vec<(String, String)>) {
        self.gc_scan = None;
        for (ns, encoded) in pending {
            self.enqueue(Kind::Foreground, &ns, &encoded);
        }
        if std::mem::take(&mut self.gc_rescan) {
            self.start_gc_scan();
        }
    }

    /// [`observe`](Self::observe) a feed event once: skip what `last_rv`
    /// already covers (the history replays from it), and advance it.
    fn observe_at(&mut self, event: &WatchEvent, last_rv: &mut u64) {
        if event.rv <= *last_rv {
            return;
        }
        *last_rv = event.rv;
        self.observe(event);
    }

    /// Map one change to the reconciles it calls for.
    fn observe(&mut self, event: &WatchEvent) {
        let key = &event.key;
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
        match (key.group.as_str(), key.resource.as_str()) {
            ("apps", "deployments") => {
                self.enqueue(Kind::Deployment, ns, name);
                if self.api.integrations().enable_rollout_policy && rollout::policy_name(obj).is_some() {
                    self.enqueue(Kind::Rollout, ns, name);
                }
            }
            ("autoscaling", "horizontalpodautoscalers") if self.api.integrations().hpa_controller == crate::integrations::HpaController::Builtin => {
                if event.event == EventType::Deleted {
                    self.hpa.forget(ns, name);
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
            ("batch", "jobs") => {
                self.enqueue(Kind::Job, ns, name);
                self.enqueue_owner(ns, obj);
            }
            ("batch", "cronjobs") => self.enqueue(Kind::CronJob, ns, name),
            ("policy", "poddisruptionbudgets") if event.event != EventType::Deleted => self.enqueue(Kind::Pdb, ns, name),
            ("", "pods") => {
                for name in csi::claims(obj) {
                    self.enqueue(Kind::LocalClaim, ns, name);
                    if self.api.integrations().enable_csi {
                        self.enqueue_csi_claim(ns, name);
                    }
                }
                let node = util::s(obj, "/spec/nodeName").to_string();
                if !node.is_empty() && event.event != EventType::Deleted {
                    self.enqueue(Kind::Taints, "", &node);
                }
                for pdb in self.api.store().list("policy", "poddisruptionbudgets", Some(ns)).0 {
                    let pname = util::name(&pdb);
                    self.enqueue(Kind::Pdb, ns, &pname);
                }
                self.enqueue_owner(ns, obj);
                if util::controller_of(obj).is_none() {
                    self.enqueue_adopters(ns);
                }
                if event.event != EventType::Deleted && util::needs_scheduling(obj) {
                    self.enqueue(Kind::Schedule, ns, name);
                }
                // A pod going away or finishing frees room on its node.
                let freed = event.event == EventType::Deleted || util::is_terminal(obj);
                if freed && !self.unschedulable.is_empty() {
                    self.retry_unschedulable();
                }
                self.enqueue_services_for(ns);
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
            ("", "namespaces") if event.event != EventType::Deleted => self.enqueue(Kind::Namespace, "", name),
            // Deleted or edited: put the CA bundle back.
            ("", "configmaps") if name == super::defaults::ROOT_CA_CONFIGMAP => self.enqueue(Kind::Namespace, "", ns),
            ("", "persistentvolumeclaims") => {
                let volume = util::s(obj, "/spec/volumeName");
                if event.event == EventType::Deleted {
                    let pv_name = if volume.is_empty() { format!("pvc-{}", util::uid(obj)) } else { volume.to_owned() };
                    self.enqueue(Kind::LocalVolume, "", &pv_name);
                } else {
                    self.enqueue(Kind::LocalClaim, ns, name);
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
                if event.event != EventType::Deleted {
                    self.enqueue(Kind::LocalVolume, "", name);
                }
                // A claim can request a free PV before an operator creates it.
                if event.event == EventType::Added && local_volume::is_local(obj)
                    && obj.pointer("/spec/claimRef").is_none_or(Value::is_null)
                {
                    for claim in self.api.store().list("", "persistentvolumeclaims", None).0 {
                        if util::s(&claim, "/spec/volumeName") == name {
                            let (ns, claim_name) = util::ns_name(&claim);
                            self.enqueue(Kind::LocalClaim, &ns, &claim_name);
                        }
                    }
                }
                if self.api.integrations().enable_csi {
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
            (csi::GROUP, "volumeattachments") if self.api.integrations().enable_csi => {
                let volume = util::s(obj, "/spec/source/persistentVolumeName");
                if !volume.is_empty() {
                    self.enqueue(Kind::CsiVolume, "", volume);
                }
            }
            (csi::GROUP, "csidrivers" | "csinodes") if self.api.integrations().enable_csi => {
                self.enqueue_csi_volumes();
                self.retry_unschedulable();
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

    /// An orphan pod may be adopted by a ReplicaSet or ReplicationController.
    fn enqueue_adopters(&mut self, ns: &str) {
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

    fn enqueue_services_for(&mut self, ns: &str) {
        let (services, _) = self.api.store().list("", "services", Some(ns));
        for svc in services {
            if svc.pointer("/spec/selector").is_some_and(|s| s.as_object().is_some_and(|m| !m.is_empty())) {
                let name = util::name(&svc);
                self.enqueue(Kind::Service, ns, &name);
            }
        }
    }

    fn retry_unschedulable(&mut self) {
        for (ns, name) in std::mem::take(&mut self.unschedulable) {
            self.enqueue(Kind::Schedule, &ns, &name);
        }
    }

    fn enqueue_csi_claim(&mut self, ns: &str, name: &str) {
        self.enqueue(Kind::CsiClaim, ns, name);
        if let Some(claim) = self.api.get_object("", "persistentvolumeclaims", ns, name) {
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

    /// Run due timers, the garbage collector and every queued reconcile,
    /// until nothing is left to do right now.
    fn process(&mut self) {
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
            gc::collect(&self.api, &deleted);
        }
        while let Some(key) = self.queue.pop_first() {
            let requeue = self.reconcile(&key);
            if let Some(delay) = requeue {
                self.after(delay, key);
            }
        }
    }

    fn reconcile(&mut self, key: &WorkKey) -> Requeue {
        let (ns, name) = (key.namespace.as_str(), key.name.as_str());
        let api = self.api.clone();
        let result = match key.kind {
            Kind::Deployment => deployment::reconcile(&api, ns, name),
            Kind::Hpa => self.hpa.reconcile(&api, ns, name),
            Kind::Rollout => rollout::reconcile(&api, ns, name),
            Kind::ReplicaSet => replicaset::reconcile(&api, ns, name),
            Kind::ReplicationController => replicaset::reconcile_rc(&api, ns, name),
            Kind::StatefulSet => statefulset::reconcile(&api, ns, name),
            Kind::DaemonSet => daemonset::reconcile(&api, ns, name),
            Kind::Job => job::reconcile(&api, ns, name),
            Kind::CronJob => cronjob::reconcile(&api, ns, name),
            Kind::Schedule => match scheduler::schedule(&api, ns, name) {
                Ok(scheduler::Outcome::Unschedulable) => {
                    self.unschedulable.insert((ns.to_string(), name.to_string()));
                    Ok(None)
                }
                Ok(scheduler::Outcome::Done) => Ok(None),
                Err(e) => Err(e),
            },
            Kind::Service => misc::reconcile_service(&api, ns, name),
            Kind::Namespace if api.get_object("", "namespaces", "", name).is_some_and(|ns| {
                    util::is_deleting(&ns) && ns.pointer("/metadata/finalizers").and_then(Value::as_array).is_some_and(|finalizers| {
                        finalizers.iter().any(|entry| entry == csi::NAMESPACE_PROTECTION || entry == local_volume::NAMESPACE_PROTECTION)
                    })
                }) => csi::reconcile_namespace(&api, name),
            Kind::Namespace => misc::reconcile_namespace(&api, name),
            Kind::LocalClaim => local_volume::reconcile_claim(&api, ns, name),
            Kind::LocalVolume => local_volume::reconcile_volume(&api, name),
            Kind::CsiClaim => csi::reconcile_claim(&api, ns, name),
            Kind::CsiVolume => csi::reconcile_volume(&api, name),
            Kind::Node => node_lifecycle::reconcile(&api, name, self.health.get(name)),
            Kind::EventTtl => misc::expire_events(&api),
            Kind::Quota => misc::reconcile_quota(&api, ns, name),
            Kind::Pdb => misc::reconcile_pdb(&api, ns, name),
            Kind::Taints => scheduler::evict_for_taints(&api, name),
            Kind::Foreground => gc::foreground(&api, ns, name),
        };
        match result {
            Ok(requeue) => requeue,
            // Lost a race with another writer: try again with fresh state.
            Err(e) if e.is_conflict() || e.is_already_exists() => Some(Duration::from_millis(50)),
            Err(e) if e.is_not_found() => None,
            Err(e) => {
                eprintln!("controllers: {:?} {ns}/{name}: {e}", key.kind);
                Some(Duration::from_secs(5))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;

    fn manager(api: Arc<ApiState>) -> Manager {
        Manager {
            api,
            queue: BTreeSet::new(),
            timers: BTreeMap::new(),
            deleted: BTreeMap::new(),
            unschedulable: BTreeSet::new(),
            health: HashMap::new(),
            pending: HashMap::new(),
            gc_scan: None,
            gc_rescan: false,
            hpa: Default::default(),
        }
    }

    #[tokio::test]
    async fn restart_drops_pending_restores_that_block_snapshot_cleanup() {
        const SNAPSHOTS: &str = "volumesnapshots";
        const SNAPSHOT_GROUP: &str = "snapshot.storage.k8s.io";
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.set_enable_csi(true);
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
        api.delete_named("", "namespaces", "", namespace).unwrap();
        assert!(api.get_object("", "persistentvolumeclaims", namespace, "pending-restore").is_some());
        assert!(api.get_object(SNAPSHOT_GROUP, SNAPSHOTS, namespace, "backup").unwrap()["metadata"].get("deletionTimestamp").is_none());

        let mut started = manager(api.clone());
        started.resync();
        started.process();
        assert!(api.get_object("", "persistentvolumeclaims", namespace, "pending-restore").is_none());
        let snapshot = api.get_object(SNAPSHOT_GROUP, SNAPSHOTS, namespace, "backup").unwrap();
        assert!(snapshot["metadata"].get("deletionTimestamp").is_some());
        assert!(!snapshot["metadata"]["finalizers"].as_array().unwrap().is_empty());
        assert!(api.get_object("", "namespaces", "", namespace).is_some());
        drop(started);

        let mut restarted = manager(api.clone());
        restarted.resync();
        restarted.process();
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
        api.set_enable_csi(true);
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
        assert!(taken.pointer("/metadata/finalizers").is_none());
        assert_eq!(taken["status"]["phase"], "Pending");
        assert_eq!(free["status"]["phase"], "Pending");
        assert_eq!(missing["status"]["phase"], "Pending");
        assert_eq!(
            held["metadata"]["finalizers"],
            json!([csi::CLAIM_PROTECTION])
        );
        let mut externally_held = claim("externally-held", "free");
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
}
