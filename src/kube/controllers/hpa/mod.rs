//! Optional horizontal autoscaling from CPU and memory resource metrics.

pub(crate) mod api;
mod metrics;
mod replicas;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::{Requeue, util};
use crate::kube::{
    selector::LabelSelector,
    server::{ApiError, ApiState, ScaleSnapshot},
};
use crate::obs::tsdb;
use metrics::PodSamples;
use replicas::History;

pub(crate) const GROUP: &str = "autoscaling";
pub(crate) const PLURAL: &str = "horizontalpodautoscalers";
const COMPONENT: &str = "horizontal-pod-autoscaler";
const INTERVAL: Duration = Duration::from_secs(15);
const AGGREGATE_POLL: Duration = Duration::from_millis(250);
const MAX_AGGREGATE_REQUESTS: usize = 4;

struct Request {
    version: Value,
    task: JoinHandle<()>,
    received: oneshot::Receiver<anyhow::Result<PodSamples>>,
}

/// HPA and scale target this async work was started for. Reads also bind
/// to the HPA revision. A successful write can outlive a metadata edit.
#[derive(Clone, PartialEq, Eq)]
struct ScaleSelection {
    hpa_uid: String,
    hpa_generation: Option<i64>,
    api_version: String,
    kind: String,
    target_name: String,
    group: String,
    version: String,
    plural: String,
    definition_rv: Option<u64>,
}

impl ScaleSelection {
    fn new(api: &ApiState, hpa: &Value, reference: &Value, resource: &crate::kube::registry::ResourceType) -> Self {
        Self {
            hpa_uid: util::uid(hpa),
            hpa_generation: util::i(hpa, "/metadata/generation"),
            api_version: reference["apiVersion"].as_str().unwrap_or("").into(),
            kind: reference["kind"].as_str().unwrap_or("").into(),
            target_name: reference["name"].as_str().unwrap_or("").into(),
            group: resource.group.clone(),
            version: resource.version.clone(),
            plural: resource.plural.clone(),
            definition_rv: api.scale_definition_rv(resource),
        }
    }
}

struct ScaleRead {
    selection: ScaleSelection,
    hpa_rv: Option<u64>,
    /// `None` after the task has been taken to be awaited. Drop aborts only
    /// a handle that is still here, so awaiting does not cancel the result.
    task: Option<JoinHandle<Result<ScaleSnapshot, ApiError>>>,
}

struct ScaleWrite {
    selection: ScaleSelection,
    hpa_rv: Option<u64>,
    target_uid: String,
    task: Option<JoinHandle<Result<(), ApiError>>>,
    from: i64,
    desired: i64,
    reason: String,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Drop for ScaleRead {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Drop for ScaleWrite {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

struct Entry {
    uid: String,
    target_uid: String,
    history: History,
    sampled_at: Option<Instant>,
}

/// Lives in the leader-owned work queue. Dropping that queue also cancels
/// its pending extension API requests.
#[derive(Default)]
pub(crate) struct Controller {
    history: HashMap<(String, String), Entry>,
    requests: HashMap<(String, String), Request>,
    /// Conversion-webhook scale reads, so a slow webhook does not hold the
    /// shared controller loop.
    scale_reads: HashMap<(String, String), ScaleRead>,
    scale_writes: HashMap<(String, String), ScaleWrite>,
}

impl Controller {
    pub(crate) fn forget(&mut self, namespace: &str, name: &str) {
        let key = (namespace.into(), name.into());
        self.history.remove(&key);
        self.requests.remove(&key);
        self.scale_reads.remove(&key);
        self.scale_writes.remove(&key);
    }

    /// Drop async scale work that belongs to a different HPA or target.
    fn retain_scale_work(&mut self, key: &(String, String), selection: &ScaleSelection, hpa_rv: Option<u64>) {
        if self.scale_reads.get(key).is_some_and(|read| &read.selection != selection || read.hpa_rv != hpa_rv) {
            self.scale_reads.remove(key);
        }
        if self.scale_writes.get(key).is_some_and(|write| &write.selection != selection) {
            self.scale_writes.remove(key);
        }
    }

    fn scale_busy(&self, key: &(String, String)) -> bool {
        self.scale_reads.get(key).is_some_and(|read| task_running(&read.task))
            || self.scale_writes.get(key).is_some_and(|write| task_running(&write.task))
    }

    /// A finished write for this subject. A different target uid is a
    /// replacement: the result is discarded and not recorded as this target's scale.
    async fn take_finished_write(
        &mut self,
        key: &(String, String),
        selection: &ScaleSelection,
        target_uid: &str,
        hpa_rv: Option<u64>,
    ) -> Option<(Result<(), ApiError>, i64, i64, String)> {
        let matches = self.scale_writes.get(key).is_some_and(|write| &write.selection == selection && write.target_uid == target_uid);
        if !matches {
            if self.scale_writes.contains_key(key) {
                self.scale_writes.remove(key);
            }
            return None;
        }
        let mut write = self.scale_writes.remove(key).unwrap();
        if !write.task.as_ref().is_some_and(|task| task.is_finished()) {
            self.scale_writes.insert(key.clone(), write);
            return None;
        }
        let task = write.task.take().unwrap();
        let result = task.await.unwrap_or_else(|error| {
            Err(ApiError::new(hyper::StatusCode::INTERNAL_SERVER_ERROR, "InternalError", error.to_string()))
        });
        // If the decision's HPA revision changed, an unsuccessful write
        // has no result to report against the latest revision.
        if result.is_err() && write.hpa_rv != hpa_rv {
            if let Some(entry) = self.history.get_mut(key) {
                entry.sampled_at = None;
            }
            return None;
        }
        Some((result, write.from, write.desired, std::mem::take(&mut write.reason)))
    }

    fn samples(
        &mut self,
        api: &Arc<ApiState>,
        namespace: &str,
        name: &str,
    ) -> Option<anyhow::Result<PodSamples>> {
        let key = (namespace.into(), name.into());
        let Some(service) = metrics::selected_api_service(api) else {
            self.requests.remove(&key);
            return Some(metrics::builtin(api, namespace));
        };
        let version = service["metadata"]["resourceVersion"].clone();
        if self
            .requests
            .get(&key)
            .is_some_and(|request| request.version != version)
        {
            self.requests.remove(&key);
        }
        if let Some(request) = self.requests.get_mut(&key) {
            let result = match request.received.try_recv() {
                Ok(result) => result,
                Err(oneshot::error::TryRecvError::Empty) => return None,
                Err(oneshot::error::TryRecvError::Closed) => Err(anyhow::anyhow!(
                    "resource metrics request ended before returning a sample"
                )),
            };
            self.requests.remove(&key);
            return Some(result);
        }
        if self.requests.len() < MAX_AGGREGATE_REQUESTS {
            let token = match metrics::credential(api, namespace) {
                Ok(token) => token,
                Err(error) => return Some(Err(error)),
            };
            let (send, received) = oneshot::channel();
            let state = api.clone();
            let namespace = namespace.to_owned();
            let task = tokio::spawn(async move {
                let _ = send.send(metrics::aggregate(state, service, namespace, token).await);
            });
            self.requests.insert(
                key,
                Request {
                    version,
                    task,
                    received,
                },
            );
        }
        None
    }

    pub(crate) async fn reconcile(
        &mut self,
        api: &Arc<ApiState>,
        namespace: &str,
        name: &str,
    ) -> Result<Requeue, ApiError> {
        let Some(hpa) = api
            .get_object(GROUP, PLURAL, namespace, name)
            .filter(|hpa| !util::is_deleting(hpa))
        else {
            self.forget(namespace, name);
            return Ok(None);
        };
        let hpa = api::canonical(hpa);
        let mut status = Status::new(&hpa);
        let key = (namespace.to_string(), name.to_string());
        let reference = &hpa["spec"]["scaleTargetRef"];
        let target_name = reference["name"].as_str().unwrap_or_default();
        let Some(resource) = api.hpa_scale_resource(reference) else {
            self.forget(namespace, name);
            return status.failed_target(
                api,
                &hpa,
                "FailedGetScale",
                "discovery has no eligible namespaced /scale endpoint for this target",
            );
        };
        let selection = ScaleSelection::new(api, &hpa, reference, &resource);
        let hpa_rv = crate::kube::store::resource_version(&hpa);
        self.retain_scale_work(&key, &selection, hpa_rv);
        if self.scale_busy(&key) {
            return Ok(Some(AGGREGATE_POLL));
        }
        let snapshot = if api.scale_read_needs_webhook(&resource, Some(namespace), target_name) {
            if let Some(mut read) = self.scale_reads.remove(&key) {
                if !read.task.as_ref().is_some_and(|task| task.is_finished()) {
                    self.scale_reads.insert(key, read);
                    return Ok(Some(AGGREGATE_POLL));
                }
                let task = read.task.take().unwrap();
                match task.await {
                    Ok(Ok(snapshot)) if !snapshot.is_deleting() && snapshot_is_current(api, &snapshot) => snapshot,
                    Ok(Ok(snapshot)) if !snapshot.is_deleting() => return Ok(Some(AGGREGATE_POLL)),
                    Ok(result) => {
                        self.forget(namespace, name);
                        let message = match result {
                            Err(error) => error.to_string(),
                            Ok(_) => "the scale target is being deleted".into(),
                        };
                        return status.failed_target(api, &hpa, "FailedGetScale", &message);
                    }
                    Err(error) => {
                        self.forget(namespace, name);
                        return status.failed_target(api, &hpa, "FailedGetScale", &error.to_string());
                    }
                }
            } else {
                let (state, rt, ns, target) = (api.clone(), resource.clone(), namespace.to_string(), target_name.to_string());
                let task = crate::kube::ha::spawn_as_leader(async move { state.load_scale(&rt, Some(&ns), &target).await });
                self.scale_reads.insert(key, ScaleRead { selection, hpa_rv, task: Some(task) });
                return Ok(Some(AGGREGATE_POLL));
            }
        } else {
            self.scale_reads.remove(&key);
            match api.load_scale(&resource, Some(namespace), target_name).await {
                Ok(snapshot) if !snapshot.is_deleting() => snapshot,
                result => {
                    self.forget(namespace, name);
                    let message = match result {
                        Err(error) => error.to_string(),
                        Ok(_) => "the scale target is being deleted".into(),
                    };
                    return status.failed_target(api, &hpa, "FailedGetScale", &message);
                }
            }
        };
        let scale = match snapshot.view() {
            Ok(scale) => scale,
            Err(error) => {
                self.forget(namespace, name);
                return status.failed_target(api, &hpa, "FailedGetScale", &error.to_string());
            }
        };
        let current = util::i(scale, "/spec/replicas").unwrap_or(0);
        status.current = current;
        // One HPA may write any given scale. Select the earliest HPA
        // deterministically on every leader.
        let order = |hpa: &Value| {
            (
                util::s(hpa, "/metadata/creationTimestamp").to_owned(),
                util::name(hpa),
            )
        };
        let ours = order(&hpa);
        let duplicate = api
            .store()
            .list(GROUP, PLURAL, Some(namespace))
            .0
            .iter()
            .any(|candidate| {
                !util::is_deleting(candidate)
                    && order(candidate) < ours
                    && candidate["spec"]["scaleTargetRef"]["name"] == target_name
                    && api
                        .hpa_scale_resource(&candidate["spec"]["scaleTargetRef"])
                        .is_some_and(|other| {
                            other.group == resource.group && other.plural == resource.plural
                        })
            });
        if duplicate {
            self.forget(namespace, name);
            return status.failed_target(
                api,
                &hpa,
                "AmbiguousSelector",
                "another HorizontalPodAutoscaler already controls this target",
            );
        }
        let min = util::i(&hpa, "/spec/minReplicas").unwrap_or(1);
        let max = util::i(&hpa, "/spec/maxReplicas").unwrap_or(0);
        status.condition(
            "AbleToScale",
            "True",
            "SucceededGetScale",
            "the target scale is available",
        );
        if max < min || min < 1 || max > i32::MAX.into() {
            self.forget(namespace, name);
            return status.failed_target(
                api,
                &hpa,
                "InvalidSpec",
                "the HPA replica limits are invalid",
            );
        }
        if current == 0 {
            self.forget(namespace, name);
            status.condition(
                "ScalingActive",
                "False",
                "ScalingDisabled",
                "the target replica count is zero",
            );
            status.condition(
                "ScalingLimited",
                "False",
                "DesiredWithinRange",
                "the target is manually scaled to zero",
            );
            return status.write(api, &hpa, current);
        }

        let now = tsdb::now_ms();
        let uid = util::s(&hpa, "/metadata/uid");
        let target_uid = util::s(scale, "/metadata/uid");
        if self
            .history
            .get(&key)
            .is_some_and(|entry| entry.uid != uid || entry.target_uid != target_uid)
        {
            self.forget(namespace, name);
        }
        self.history.entry(key.clone()).or_insert_with(|| Entry {
            uid: uid.into(),
            target_uid: target_uid.into(),
            history: History::start(&hpa, now, current),
            sampled_at: None,
        });
        // A webhook write can finish while metrics are still missing. Record
        // it before those exits so status and history show the success.
        let mut accepted = None;
        if let Some((result, from, written, written_reason)) = self.take_finished_write(&key, &selection, target_uid, hpa_rv).await {
            match result {
                Ok(()) => {
                    self.history.get_mut(&key).unwrap().history.record_scale(now, written - from);
                    status.rescaled(written, &written_reason);
                    accepted = Some(written);
                }
                Err(error) if error.is_conflict() => {
                    self.history.get_mut(&key).unwrap().sampled_at = None;
                    return Err(error);
                }
                Err(error) => {
                    status.warning(api, &hpa, "AbleToScale", "FailedRescale", &error.to_string());
                    return status.write(api, &hpa, current);
                }
            }
        }
        let update = current.clamp(min, max);
        let (desired, reason) = if update != current {
            // Explicit replica bounds take precedence over metric decisions.
            self.requests.remove(&key);
            status.condition(
                "ScalingActive",
                "True",
                "ValidScaleRange",
                "the configured replica bounds require a scale",
            );
            (
                update,
                if current < min {
                    "TooFewReplicas"
                } else {
                    "TooManyReplicas"
                },
            )
        } else {
            let Some(selector) = LabelSelector::parse(util::s(scale, "/status/selector"))
                .ok()
                .filter(|selector| !selector.is_empty())
            else {
                self.forget(namespace, name);
                status.warning(
                    api,
                    &hpa,
                    "ScalingActive",
                    "InvalidSelector",
                    "the target scale needs a valid, nonempty Pod selector",
                );
                status.condition(
                    "ScalingLimited",
                    "False",
                    "DesiredWithinRange",
                    "replicas are unchanged",
                );
                return status.write(api, &hpa, accepted.unwrap_or(current));
            };
            if let Some(previous) = self.history.get(&key).and_then(|entry| entry.sampled_at) {
                let remaining = INTERVAL.saturating_sub(previous.elapsed());
                if !remaining.is_zero() {
                    if let Some(written) = accepted {
                        return status.write(api, &hpa, written);
                    }
                    return Ok(Some(remaining));
                }
            }
            let Some(samples) = self.samples(api, namespace, name) else {
                if let Some(written) = accepted {
                    return status.write(api, &hpa, written);
                }
                return Ok(Some(AGGREGATE_POLL));
            };
            let entry = self.history.get_mut(&key).unwrap();
            entry.sampled_at = Some(Instant::now());
            let desired = match samples {
                Ok(samples) => status.metrics(api, namespace, &hpa, &selector, &samples, now),
                Err(error) => Err(format!("{error:#}")),
            };
            let desired = match desired {
                Ok(desired) => desired,
                Err(message) => {
                    status.warning(
                        api,
                        &hpa,
                        "ScalingActive",
                        "FailedGetResourceMetric",
                        &message,
                    );
                    status.condition(
                        "ScalingLimited",
                        "False",
                        "DesiredWithinRange",
                        "replicas are unchanged",
                    );
                    return status.write(api, &hpa, accepted.unwrap_or(current));
                }
            };
            status.condition(
                "ScalingActive",
                "True",
                "ValidMetricFound",
                "a valid resource metric was calculated",
            );
            entry.history.normalize(&hpa, current, desired, now)
        };
        let limiting_reason = if matches!(reason, "ScaleUpStabilized" | "ScaleDownStabilized") {
            status.condition(
                "AbleToScale",
                "True",
                reason,
                "recent recommendations constrained the scale",
            );
            "DesiredWithinRange"
        } else {
            reason
        };
        status.condition(
            "ScalingLimited",
            if limiting_reason == "DesiredWithinRange" {
                "False"
            } else {
                "True"
            },
            limiting_reason,
            match limiting_reason {
                "TooFewReplicas" => "the recommendation is below the configured minimum",
                "TooManyReplicas" => "the recommendation exceeds the configured maximum",
                "ScaleUpLimit" | "ScaleDownLimit" => "a scaling policy constrained the scale",
                _ => "the desired replica count is within the acceptable range",
            },
        );
        if let Some(written) = accepted {
            // Persist this completion before starting another scale write.
            return status.write(api, &hpa, written);
        }
        let mut next_scale = scale.clone();
        next_scale["spec"]["replicas"] = json!(desired);
        // Match conditions see the scale that would be written. Comparing the
        // current object with itself hides `object.spec.replicas > oldObject.spec.replicas`.
        let remote = desired != current && api.scale_update_is_remote(&resource, namespace, target_name, scale, &next_scale);
        let scale_result = if desired != current && remote {
            let epoch = api.leader_epoch();
            let (state, rt, snap, autoscaler) = (api.clone(), resource.clone(), snapshot.clone(), hpa.clone());
            let task = crate::kube::ha::spawn_as_leader(async move {
                state.update_hpa_scale(&rt, &snap, &autoscaler, desired, epoch).await
            });
            self.scale_writes.insert(
                key,
                ScaleWrite {
                    selection,
                    hpa_rv,
                    target_uid: target_uid.into(),
                    task: Some(task),
                    from: current,
                    desired,
                    reason: reason.to_string(),
                },
            );
            return Ok(Some(AGGREGATE_POLL));
        } else if desired != current {
            Some((api.update_hpa_scale(&resource, &snapshot, &hpa, desired, api.leader_epoch()).await, current, desired, reason.to_string()))
        } else {
            None
        };
        if let Some((result, from, written, written_reason)) = scale_result {
            match result {
                Ok(()) => {
                    self.history.get_mut(&key).unwrap().history.record_scale(now, written - from);
                    status.rescaled(written, &written_reason);
                }
                Err(error) if error.is_conflict() => {
                    self.history.get_mut(&key).unwrap().sampled_at = None;
                    return Err(error);
                }
                Err(error) => {
                    status.warning(api, &hpa, "AbleToScale", "FailedRescale", &error.to_string());
                    return status.write(api, &hpa, current);
                }
            }
        }
        status.write(api, &hpa, desired)
    }
}

fn task_running<T>(task: &Option<JoinHandle<T>>) -> bool {
    task.as_ref().is_some_and(|task| !task.is_finished())
}

fn snapshot_is_current(api: &ApiState, snapshot: &ScaleSnapshot) -> bool {
    snapshot.matches_store(api.store())
}

struct Status {
    current: i64,
    conditions: Vec<Value>,
    metrics: Vec<Value>,
    last_scale_time: Option<Value>,
    rescale_message: Option<String>,
}

impl Status {
    fn new(hpa: &Value) -> Self {
        Self {
            current: 0,
            conditions: util::conditions_of(hpa),
            metrics: Vec::new(),
            last_scale_time: hpa.pointer("/status/lastScaleTime").cloned(),
            rescale_message: None,
        }
    }

    fn condition(&mut self, kind: &str, status: &str, reason: &str, message: &str) {
        util::set_condition(&mut self.conditions, kind, status, reason, message);
    }

    fn rescaled(&mut self, replicas: i64, reason: &str) {
        self.last_scale_time = Some(json!(util::rfc3339(util::now())));
        self.rescale_message = Some(format!("New size: {replicas}; reason: {reason}"));
        self.condition("AbleToScale", "True", "SucceededRescale", "the target scale was updated");
    }

    fn warning(&mut self, api: &ApiState, hpa: &Value, kind: &str, reason: &str, message: &str) {
        if util::condition(hpa, kind)
            .is_none_or(|c| c["reason"] != reason || c["message"] != message)
        {
            util::record_event_counted(api, hpa, "Warning", reason, message, COMPONENT);
        }
        self.condition(kind, "False", reason, message);
    }

    fn failed_target(
        mut self,
        api: &ApiState,
        hpa: &Value,
        reason: &str,
        message: &str,
    ) -> Result<Requeue, ApiError> {
        self.warning(api, hpa, "AbleToScale", reason, message);
        self.condition("ScalingActive", "False", reason, message);
        self.condition(
            "ScalingLimited",
            "False",
            "DesiredWithinRange",
            "replicas are unchanged",
        );
        let desired = self.current;
        self.write(api, hpa, desired)
    }

    fn metrics(
        &mut self,
        api: &ApiState,
        namespace: &str,
        hpa: &Value,
        selector: &LabelSelector,
        samples: &PodSamples,
        now: i64,
    ) -> Result<i64, String> {
        let (mut pods, _) = api.store().list("", "pods", Some(namespace));
        pods.retain(|p| selector.matches(p));
        let builtin_age = api
            .obs
            .get()
            .map_or(0, |obs| obs.config.interval.as_millis() as i64 * 3);
        let max_age = if metrics::selected_api_service(api).is_some() {
            60_000
        } else {
            builtin_age.max(30_000)
        };
        let mut goal = None::<i64>;
        let mut failed = None;
        for metric in hpa["spec"]["metrics"].as_array().into_iter().flatten() {
            match replicas::recommendation(hpa, metric, &pods, samples, self.current, now, max_age)
            {
                Ok(result) => {
                    self.metrics.push(result.metric);
                    goal = Some(goal.map_or(result.replicas, |r| r.max(result.replicas)));
                }
                Err(error) => {
                    failed.get_or_insert(error);
                }
            }
        }
        match (goal, failed) {
            (Some(goal), None) => Ok(goal),
            (Some(goal), Some(failed)) if goal >= self.current => {
                util::record_event_counted(
                    api,
                    hpa,
                    "Warning",
                    "FailedGetResourceMetric",
                    &failed,
                    COMPONENT,
                );
                Ok(goal)
            }
            (_, Some(failed)) => Err(failed),
            (None, None) => Err("no configured resource metrics".into()),
        }
    }

    fn write(mut self, api: &ApiState, hpa: &Value, desired: i64) -> Result<Requeue, ApiError> {
        for condition in &mut self.conditions {
            if let Some(c) = condition.as_object_mut() {
                c.remove("lastUpdateTime");
            }
        }
        let mut status = json!({
            "currentReplicas": self.current,
            "desiredReplicas": desired,
            "observedGeneration": util::i(hpa, "/metadata/generation").unwrap_or(1),
            "conditions": self.conditions,
        });
        if !self.metrics.is_empty() {
            status["currentMetrics"] = json!(self.metrics);
        }
        if let Some(time) = self.last_scale_time {
            status["lastScaleTime"] = time;
        }
        if let Some(message) = self.rescale_message {
            let namespace = util::s(hpa, "/metadata/namespace");
            let name = util::name(hpa);
            // The scale write already committed. Use the latest HPA
            // revision if its identity and spec still match this action.
            for attempt in 0..64 {
                let Some(live) = api.get_object(GROUP, PLURAL, namespace, &name).map(api::canonical) else {
                    return Ok(None);
                };
                if util::is_deleting(&live)
                    || live["metadata"]["uid"] != hpa["metadata"]["uid"]
                    || live["metadata"]["generation"] != hpa["metadata"]["generation"]
                    || live["spec"] != hpa["spec"]
                {
                    return Ok(Some(AGGREGATE_POLL));
                }
                match util::write_status(api, GROUP, PLURAL, &live, status.clone()) {
                    Ok(()) => {
                        util::record_event(api, &live, "Normal", "SuccessfulRescale", &message, COMPONENT);
                        return Ok(Some(INTERVAL));
                    }
                    Err(error) if error.is_conflict() && attempt < 63 => continue,
                    Err(error) => return Err(error),
                }
            }
        } else {
            util::write_status(api, GROUP, PLURAL, hpa, status)?;
        }
        Ok(Some(INTERVAL))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::store::ObjectKey;
    use crate::obs::server::{Obs, ObsConfig};

    #[test]
    fn target_reference_resolves_removed_apps_versions() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        for (version, expected) in [
            ("", None),
            ("v1", None),
            ("apps/v1", Some("deployments")),
            ("apps/v1beta2", Some("deployments")),
            ("example.org/v1", None),
            ("apps/v1beta2/invalid", None),
        ] {
            let reference = json!({
                "apiVersion": version,
                "kind": "Deployment",
                "name": "web"
            });
            assert_eq!(api.hpa_scale_resource(&reference).map(|target| target.plural).as_deref(), expected);
        }
        Ok(())
    }

    #[tokio::test]
    async fn controller_scales_only_the_subresource_with_current_resource_metrics()
    -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let config = ObsConfig {
            interval: Duration::from_secs(1),
            ..Default::default()
        };
        api.obs.set(Arc::new(Obs::open(config)?)).ok().unwrap();
        let workload = api.create_object("apps", "deployments", Some("default"), json!({
            "metadata": {"name": "web", "annotations": {"example.dev/note": "keep"}},
            "spec": {"replicas": 1, "selector": {"matchLabels": {"app":"web"}}, "template": {
                "metadata": {"labels": {"app":"web"}},
                "spec": {"containers": [{"name": "app", "image": "nginx", "resources": {"requests": {"cpu":"100m"}}}]}
            }},
        }))?;
        let mut pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "web-0", "labels": {"app":"web"}},
            "spec": {"containers": [{"name": "app", "image": "nginx", "resources": {"requests": {"cpu":"100m"}}}]},
        }))?;
        let earlier = util::rfc3339(util::now() - chrono::Duration::seconds(10));
        pod["metadata"]["creationTimestamp"] = json!(earlier);
        pod["status"] = json!({"phase":"Running", "startTime":earlier, "conditions":[{"type":"Ready", "status":"True", "lastTransitionTime":earlier}]});
        api.store()
            .update(ObjectKey::new("", "pods", "default", "web-0"), pod, None)
            .expect("set the test Pod's creation and readiness timestamps");
        api.create_object(GROUP, PLURAL, Some("default"), json!({
            "metadata": {"name": "web"},
            "spec": {"scaleTargetRef": {"apiVersion":"apps/v1", "kind":"Deployment", "name":"web"}, "maxReplicas":4,
                "metrics": [{"type":"Resource","resource":{"name":"cpu","target":{"type":"Utilization","averageUtilization":50}}}]},
        }))?;
        let observed = tsdb::now_ms();
        let obs = api.obs.get().unwrap();
        for (at, cpu) in [(observed - 1000, 1.0), (observed, 1.1254)] {
            let labels = [
                ("__name__", "container_cpu_usage_seconds_total"),
                ("namespace", "default"),
                ("pod", "web-0"),
                ("container", "app"),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .to_vec();
            obs.db.append("hpa-test", at, vec![(labels, cpu)])?;
        }

        let mut controller = Controller::default();
        assert_eq!(
            controller.reconcile(&api, "default", "web").await?,
            Some(INTERVAL)
        );
        let scaled = api
            .get_object("apps", "deployments", "default", "web")
            .unwrap();
        assert_eq!(scaled["spec"]["replicas"], 3);
        assert_eq!(scaled["spec"]["template"], workload["spec"]["template"]);
        assert_eq!(
            scaled["metadata"]["annotations"],
            workload["metadata"]["annotations"]
        );
        assert!(
            scaled["metadata"]["managedFields"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["subresource"] == "scale")
        );
        let hpa = api.get_object(GROUP, PLURAL, "default", "web").unwrap();
        assert_eq!(hpa["status"]["desiredReplicas"], 3);
        assert_eq!(
            hpa["status"]["currentMetrics"][0]["resource"]["current"]["averageUtilization"],
            126
        );

        let resource = api.resource("apps", "deployments").unwrap();
        let snapshot = api.load_scale(&resource, Some("default"), "web").await?;
        let mut rollout = scaled.clone();
        rollout["spec"]["template"]["spec"]["containers"][0]["image"] = json!("nginx:1.27-alpine");
        api.update_object("apps", "deployments", rollout)?;
        let fresh = api.load_scale(&resource, Some("default"), "web").await?;
        let fenced = api.update_hpa_scale(&resource, &fresh, &hpa, 2, Some(1)).await;
        assert!(fenced.is_err_and(|e| e.is_conflict()));
        assert_eq!(
            api.get_object("apps", "deployments", "default", "web").unwrap()["spec"]["replicas"],
            3
        );
        let stale = api.update_hpa_scale(&resource, &snapshot, &hpa, 2, None).await;
        assert!(stale.is_err_and(|e| e.is_conflict()));
        let current = api
            .get_object("apps", "deployments", "default", "web")
            .unwrap();
        assert_eq!(
            current["spec"]["template"]["spec"]["containers"][0]["image"],
            "nginx:1.27-alpine"
        );
        drop(controller);
        let mut after_restart = Controller::default();
        after_restart.reconcile(&api, "default", "web").await?;
        assert_eq!(
            api.get_object("apps", "deployments", "default", "web")
                .unwrap()["spec"]["replicas"],
            3
        );
        Ok(())
    }

    #[tokio::test]
    async fn hpa_scales_a_discovered_custom_target_and_discards_replaced_targets()
    -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let obs = Arc::new(Obs::open(ObsConfig {
            interval: Duration::from_secs(1),
            ..Default::default()
        })?);
        api.obs.set(obs.clone()).ok().unwrap();
        const CUSTOM_GROUP: &str = "tests.example";
        const CUSTOM_PLURAL: &str = "workers";
        api.create_object("apiextensions.k8s.io", "customresourcedefinitions", None, json!({
            "metadata": {"name": "workers.tests.example"},
            "spec": {"group": CUSTOM_GROUP, "scope": "Namespaced",
                "names": {"kind": "WorkerPool", "plural": CUSTOM_PLURAL},
                "versions": [{"name": "v1", "served": true, "storage": true,
                    "schema": {"openAPIV3Schema": {"type": "object", "x-kubernetes-preserve-unknown-fields": true}},
                    "subresources": {"status": {}, "scale": {
                        "specReplicasPath": ".spec.capacity.wanted",
                        "statusReplicasPath": ".status.capacity.ready",
                        "labelSelectorPath": ".status.workloadSelector"
                    }}
                }]
            }
        }))?;
        let create_target = || -> anyhow::Result<Value> {
            Ok(api.create_object(CUSTOM_GROUP, CUSTOM_PLURAL, Some("default"), json!({
                "metadata": {"name": "web"},
                "spec": {"capacity": {"wanted": 1}, "replicas": 4, "selector": {"matchLabels": {"role": "noise"}}}
            }))?)
        };
        let mut target = create_target()?;
        target["status"] =
            json!({"capacity": {"ready": 1}, "workloadSelector": "role in (selected),!disabled"});
        api.update_status(CUSTOM_GROUP, CUSTOM_PLURAL, target)?;
        let hpa = api.create_object(GROUP, PLURAL, Some("default"), json!({
            "metadata": {"name": "web"},
            "spec": {"scaleTargetRef": {"apiVersion": "tests.example/v1beta1", "kind": "WorkerPool", "name": "web"},
                "maxReplicas": 3, "metrics": [{"type": "Resource", "resource": {
                    "name": "memory", "target": {"type": "Utilization", "averageUtilization": 50}
                }}]
            }
        }))?;
        let earlier = util::rfc3339(util::now() - chrono::Duration::seconds(30));
        for (role, requests) in [
            ("selected", json!({"memory": "16Mi"})),
            ("noise", json!({})),
        ] {
            let mut pod = api.create_object("", "pods", Some("default"), json!({
                "metadata": {"name": role, "labels": {"role": role}},
                "spec": {"containers": [{"name": "app", "image": "nginx", "resources": {"requests": requests}}]}
            }))?;
            pod["metadata"]["creationTimestamp"] = json!(earlier);
            pod["status"] = json!({"phase": "Running"});
            api.store()
                .update(ObjectKey::new("", "pods", "default", role), pod, None)
                .expect("set the test Pod's creation timestamp");
            let labels = |metric: &str| {
                [
                    ("__name__", metric),
                    ("namespace", "default"),
                    ("pod", role),
                    ("container", "app"),
                ]
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .to_vec()
            };
            let now = tsdb::now_ms();
            for at in [now - 1000, now] {
                obs.db.append(
                    role,
                    at,
                    vec![
                        (labels("container_cpu_usage_seconds_total"), 1.0),
                        (
                            labels("container_memory_working_set_bytes"),
                            16.0 * 1024.0 * 1024.0,
                        ),
                    ],
                )?;
            }
        }

        let mut controller = Controller::default();
        controller.reconcile(&api, "default", "web").await?;
        let resource = api
            .hpa_scale_resource(&hpa["spec"]["scaleTargetRef"])
            .unwrap();
        assert_eq!(resource.plural, CUSTOM_PLURAL);
        let snapshot = api.load_scale(&resource, Some("default"), "web").await?;
        assert_eq!(snapshot.view()?["spec"]["replicas"], 2);
        assert_eq!(snapshot.view()?["status"]["replicas"], 1);
        assert_eq!(
            api.get_object(CUSTOM_GROUP, CUSTOM_PLURAL, "default", "web")
                .unwrap()["spec"]["replicas"],
            4
        );
        let hpa = api.get_object(GROUP, PLURAL, "default", "web").unwrap();
        assert_eq!(hpa["status"]["desiredReplicas"], 2);

        api.delete_named(CUSTOM_GROUP, CUSTOM_PLURAL, "default", "web")?;
        let replacement = create_target()?;
        assert_ne!(
            snapshot.view()?["metadata"]["uid"],
            replacement["metadata"]["uid"]
        );
        let stale = api.update_hpa_scale(&resource, &snapshot, &hpa, 3, None).await;
        assert!(stale.is_err_and(|e| e.is_conflict()));
        controller.reconcile(&api, "default", "web").await?;
        let replacement = api
            .get_object(CUSTOM_GROUP, CUSTOM_PLURAL, "default", "web")
            .unwrap();
        assert_eq!(replacement["spec"]["capacity"]["wanted"], 1);
        let hpa = api.get_object(GROUP, PLURAL, "default", "web").unwrap();
        assert_eq!(
            util::condition(&hpa, "ScalingActive").unwrap()["reason"],
            "InvalidSelector"
        );
        assert!(controller.history.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn bundled_cpu_and_memory_scale_in_after_stale_and_missing_samples_recover()
    -> anyhow::Result<()> {
        for resource in ["cpu", "memory"] {
            let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
            let obs = Arc::new(Obs::open(ObsConfig::default())?);
            api.obs.set(obs.clone()).ok().unwrap();
            let containers = json!([{"name":"app", "image":"nginx", "resources":{
                "requests":{"cpu":"100m", "memory":"16Mi"}
            }}]);
            api.create_object(
                "apps",
                "deployments",
                Some("default"),
                json!({
                    "metadata":{"name":"web"},
                    "spec":{"replicas":1, "selector":{"matchLabels":{"app":"web"}}, "template":{
                        "metadata":{"labels":{"app":"web"}}, "spec":{"containers":containers}
                    }}
                }),
            )?;
            api.create_object(GROUP, PLURAL, Some("default"), json!({
                "metadata":{"name":"web"},
                "spec":{"scaleTargetRef":{"apiVersion":"apps/v1", "kind":"Deployment", "name":"web"},
                    "minReplicas":1, "maxReplicas":2,
                    "metrics":[{"type":"Resource", "resource":{"name":resource,
                        "target":{"type":"Utilization", "averageUtilization":50}}}],
                    "behavior":{"scaleDown":{"stabilizationWindowSeconds":0}}
                }
            }))?;
            let earlier = util::rfc3339(util::now() - chrono::Duration::seconds(120));
            let add_pod = |name| -> anyhow::Result<()> {
                let mut pod = api.create_object(
                    "",
                    "pods",
                    Some("default"),
                    json!({
                        "metadata":{"name":name, "labels":{"app":"web"}},
                        "spec":{"containers":containers}
                    }),
                )?;
                pod["metadata"]["creationTimestamp"] = json!(earlier);
                pod["status"] = json!({"phase":"Running", "startTime":earlier, "conditions":[{
                    "type":"Ready", "status":"True", "lastTransitionTime":earlier
                }]});
                api.store()
                    .update(ObjectKey::new("", "pods", "default", name), pod, None)
                    .expect("set the test Pod's creation and readiness timestamps");
                Ok(())
            };
            let sample = |pod: &str, at, cpu, memory| {
                let labels = |metric: &str| {
                    [
                        ("__name__", metric),
                        ("namespace", "default"),
                        ("pod", pod),
                        ("container", "app"),
                    ]
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
                    .to_vec()
                };
                let samples = [
                    ("container_cpu_usage_seconds_total", cpu),
                    ("container_memory_working_set_bytes", memory),
                ]
                .into_iter()
                .filter_map(|(metric, value): (_, Option<f64>)| Some((labels(metric), value?)))
                .collect();
                obs.db.append(pod, at, samples)
            };
            let now = tsdb::now_ms();
            let mib = 1024.0 * 1024.0;
            let mut controller = Controller::default();
            let mut scale = async |expected| -> anyhow::Result<()> {
                // Drive each reconcile directly without waiting for the work queue timer.
                if let Some(entry) = controller
                    .history
                    .get_mut(&("default".into(), "web".into()))
                {
                    entry.sampled_at = None;
                }
                assert_eq!(
                    controller.reconcile(&api, "default", "web").await?,
                    Some(INTERVAL)
                );
                let deployment = api
                    .get_object("apps", "deployments", "default", "web")
                    .unwrap();
                let hpa = api.get_object(GROUP, PLURAL, "default", "web").unwrap();
                assert_eq!(
                    deployment["spec"]["replicas"], expected,
                    "{resource}: {hpa}"
                );
                assert_eq!(
                    hpa["status"]["desiredReplicas"], expected,
                    "{resource}: {hpa}"
                );
                assert_eq!(
                    util::condition(&hpa, "ScalingActive").unwrap()["reason"],
                    "ValidMetricFound"
                );
                Ok(())
            };

            add_pod("web-0")?;
            sample("web-0", now - 8_000, Some(1.0), Some(16.0 * mib))?;
            sample("web-0", now - 7_000, Some(1.125), Some(16.0 * mib))?;
            scale(2).await?;

            add_pod("web-1")?;
            sample("web-0", now - 6_000, Some(1.125), Some(mib))?;
            sample("web-1", now - 46_000, Some(1.0), Some(mib))?;
            sample("web-1", now - 45_000, Some(1.0), Some(mib))?;
            scale(2).await?;

            // Omitting the selected resource produces a stale marker even
            // when the other resource is still reported by the same source.
            let cpu = (resource != "cpu").then_some(1.0);
            let memory = (resource != "memory").then_some(mib);
            sample("web-1", now - 5_000, cpu, memory)?;
            sample("web-1", now - 4_000, cpu, memory)?;
            scale(2).await?;

            sample("web-1", now - 3_000, Some(1.0), Some(mib))?;
            sample("web-1", now - 2_000, Some(1.0), Some(mib))?;
            scale(1).await?;
        }
        Ok(())
    }

    fn deployment(api: &ApiState, name: &str) -> anyhow::Result<()> {
        api.create_object("apps", "deployments", Some("default"), json!({
            "metadata": {"name": name},
            "spec": {"replicas": 1, "selector": {"matchLabels": {"app": name}}, "template": {
                "metadata": {"labels": {"app": name}},
                "spec": {"containers": [{"name": "app", "image": "nginx"}]}
            }},
        }))?;
        Ok(())
    }

    fn autoscaler(api: &ApiState, target: &str) -> anyhow::Result<Value> {
        Ok(api.create_object(GROUP, PLURAL, Some("default"), json!({
            "metadata": {"name": "web"},
            "spec": {"scaleTargetRef": {"apiVersion":"apps/v1", "kind":"Deployment", "name":target},
                "minReplicas": 1, "maxReplicas": 4,
                "metrics": [{"type":"Resource","resource":{"name":"cpu","target":{"type":"Utilization","averageUtilization":50}}}]}
        }))?)
    }

    async fn completed_scale(api: &Arc<ApiState>) -> anyhow::Result<Controller> {
        let hpa = api::canonical(api.get_object(GROUP, PLURAL, "default", "web").unwrap());
        let reference = &hpa["spec"]["scaleTargetRef"];
        let resource = api.hpa_scale_resource(reference).unwrap();
        let selection = ScaleSelection::new(api, &hpa, reference, &resource);
        let snapshot = api.load_scale(&resource, Some("default"), "web").await?;
        let target_uid = util::uid(snapshot.view()?);
        let hpa_rv = crate::kube::store::resource_version(&hpa);
        let state = api.clone();
        let task = crate::kube::ha::spawn_as_leader(async move {
            state.update_hpa_scale(&resource, &snapshot, &hpa, 3, None).await
        });
        let key = ("default".to_string(), "web".to_string());
        let mut controller = Controller::default();
        controller.scale_writes.insert(key, ScaleWrite {
            selection,
            hpa_rv,
            target_uid,
            task: Some(task),
            from: 1,
            desired: 3,
            reason: "TooFewReplicas".into(),
        });
        let rt = api.resource("apps", "deployments").unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            while controller.scale_writes.values().any(|write| task_running(&write.task)) {
                tokio::task::yield_now().await;
            }
        }).await?;
        assert_eq!(api.load_scale(&rt, Some("default"), "web").await?.view()?["spec"]["replicas"], 3);
        Ok(controller)
    }

    #[tokio::test]
    async fn completed_scale_is_recorded_after_hpa_metadata_changes_with_metrics_missing() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        deployment(&api, "web")?;
        let original = autoscaler(&api, "web")?;
        let mut controller = completed_scale(&api).await?;
        let mut live = api.get_object(GROUP, PLURAL, "default", "web").unwrap();
        live["metadata"]["annotations"]["test.example/note"] = json!("edited after the scale commit");
        let edited = api.update_object(GROUP, PLURAL, live)?;
        assert_ne!(crate::kube::store::resource_version(&edited), crate::kube::store::resource_version(&original));
        assert_eq!(controller.reconcile(&api, "default", "web").await?, Some(INTERVAL));
        let hpa = api.get_object(GROUP, PLURAL, "default", "web").unwrap();
        assert_eq!(util::condition(&hpa, "AbleToScale").unwrap()["reason"], "SucceededRescale");
        assert_eq!(hpa["status"]["desiredReplicas"], 3);
        assert!(hpa["status"]["lastScaleTime"].is_string());
        assert_eq!(hpa["metadata"]["annotations"]["test.example/note"], "edited after the scale commit");
        let events = api.store().list("", "events", Some("default")).0;
        assert_eq!(events.iter().filter(|event| event["reason"] == "SuccessfulRescale"
            && event["involvedObject"]["uid"] == hpa["metadata"]["uid"]).count(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn retarget_and_replacement_do_not_replay_a_finished_scale() -> anyhow::Result<()> {
        for replace_hpa in [false, true] {
            let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
            deployment(&api, "web")?;
            deployment(&api, "other")?;
            let original = autoscaler(&api, "web")?;
            let mut controller = completed_scale(&api).await?;
            if replace_hpa {
                api.delete_named(GROUP, PLURAL, "default", "web")?;
                let replacement = autoscaler(&api, "web")?;
                assert_ne!(util::uid(&original), util::uid(&replacement));
            } else {
                let mut live = api.get_object(GROUP, PLURAL, "default", "web").unwrap();
                live["spec"]["scaleTargetRef"]["name"] = json!("other");
                api.update_object(GROUP, PLURAL, live)?;
            }
            controller.reconcile(&api, "default", "web").await?;
            let hpa = api.get_object(GROUP, PLURAL, "default", "web").unwrap();
            assert!(hpa["status"]["lastScaleTime"].is_null());
            assert!(api.store().list("", "events", Some("default")).0.iter()
                .all(|event| event["reason"] != "SuccessfulRescale"));
            assert_eq!(api.get_object("apps", "deployments", "default", "web").unwrap()["spec"]["replicas"], 3);
            assert_eq!(api.get_object("apps", "deployments", "default", "other").unwrap()["spec"]["replicas"], 1);
        }
        Ok(())
    }

    #[tokio::test]
    async fn dropping_the_controller_cancels_an_inflight_scale_write() {
        let (send, received) = oneshot::channel::<()>();
        let task = crate::kube::ha::spawn_as_leader(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let _ = send.send(());
            Ok::<(), ApiError>(())
        });
        let mut controller = Controller::default();
        controller.scale_writes.insert(
            ("default".into(), "web".into()),
            ScaleWrite {
                selection: ScaleSelection {
                    hpa_uid: String::new(),
                    hpa_generation: None,
                    api_version: String::new(),
                    kind: String::new(),
                    target_name: String::new(),
                    group: String::new(),
                    version: String::new(),
                    plural: String::new(),
                    definition_rv: None,
                },
                hpa_rv: None,
                target_uid: String::new(),
                task: Some(task),
                from: 1,
                desired: 2,
                reason: "test".into(),
            },
        );
        drop(controller);
        let closed = tokio::time::timeout(Duration::from_millis(200), received).await;
        assert!(closed.is_ok_and(|result| result.is_err()), "the scale write kept running after the leader stopped");
    }
}
