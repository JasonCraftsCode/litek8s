//! Optional horizontal autoscaling from resource, custom and external metrics.

mod adapter;
pub(crate) mod api;
mod metrics;
mod replicas;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::{Requeue, util};
use crate::kube::{
    selector::LabelSelector,
    server::{ApiError, ApiState},
};
use crate::obs::tsdb;
use metrics::{Plan, Samples};
use replicas::{History, ReplicaCounts};

pub(crate) const GROUP: &str = "autoscaling";
pub(crate) const PLURAL: &str = "horizontalpodautoscalers";
const COMPONENT: &str = "horizontal-pod-autoscaler";
const INTERVAL: Duration = Duration::from_secs(15);
const AGGREGATE_POLL: Duration = Duration::from_millis(250);
const MAX_METRIC_COLLECTIONS: usize = 4;

struct Request {
    plan: Arc<Plan>,
    task: JoinHandle<()>,
    received: oneshot::Receiver<Samples>,
    cancelled: bool,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.task.abort();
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
pub(crate) struct Controller {
    history: HashMap<(String, String), Entry>,
    requests: HashMap<(String, String), Request>,
    collection_slots: Arc<Semaphore>,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            history: HashMap::new(),
            requests: HashMap::new(),
            collection_slots: Arc::new(Semaphore::new(MAX_METRIC_COLLECTIONS)),
        }
    }
}

impl Controller {
    pub(crate) fn forget(&mut self, namespace: &str, name: &str) {
        let key = (namespace.into(), name.into());
        self.history.remove(&key);
        self.cancel_collection(&key);
    }

    // Keep the HPA slot until the aborted future drops its HTTP requests.
    fn cancel_collection(&mut self, key: &(String, String)) -> bool {
        if let Some(request) = self.requests.get_mut(key)
            && !request.task.is_finished()
        {
            request.task.abort();
            request.cancelled = true;
            return true;
        }
        self.requests.remove(key);
        false
    }

    fn samples(
        &mut self,
        api: &Arc<ApiState>,
        namespace: &str,
        name: &str,
        hpa: &Value,
        selector: &str,
    ) -> Option<Samples> {
        let key = (namespace.into(), name.into());
        let plan = Plan::new(api, namespace, hpa, selector);
        self.requests
            .retain(|_, request| !request.cancelled || !request.task.is_finished());
        if !plan.uses_network() {
            self.cancel_collection(&key);
            return Some(plan.local(api, namespace));
        }
        if self
            .requests
            .get(&key)
            .is_some_and(|request| request.cancelled || *request.plan != plan)
            && self.cancel_collection(&key)
        {
            return None;
        }
        if let Some(request) = self.requests.get_mut(&key) {
            match request.received.try_recv() {
                Ok(result) => {
                    self.requests.remove(&key);
                    return Some(result);
                }
                Err(oneshot::error::TryRecvError::Empty) => return None,
                Err(oneshot::error::TryRecvError::Closed) => {
                    self.requests.remove(&key);
                    return Some(plan.local(api, namespace));
                }
            }
        }
        if self.requests.len() < MAX_METRIC_COLLECTIONS
            && let Ok(slot) = self.collection_slots.clone().try_acquire_owned()
        {
            let (send, received) = oneshot::channel();
            let plan = Arc::new(plan);
            let collect = plan
                .clone()
                .prepare_collection(api.clone(), namespace.to_owned());
            let task = tokio::spawn(async move {
                // An aborted collection still occupies its slot until the
                // task drops its in-flight requests.
                let _slot = slot;
                let _ = send.send(collect.await);
            });
            self.requests.insert(
                key,
                Request {
                    plan,
                    task,
                    received,
                    cancelled: false,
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
        let snapshot = match api
            .load_scale(&resource, Some(namespace), target_name)
            .await
        {
            Ok(snapshot) if !snapshot.is_deleting() => snapshot,
            result => {
                self.forget(namespace, name);
                let message = match result {
                    Err(error) => error.to_string(),
                    Ok(_) => "the scale target is being deleted".into(),
                };
                return status.failed_target(api, &hpa, "FailedGetScale", &message);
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
        let key = (namespace.into(), name.into());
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
        let update = current.clamp(min, max);
        let (desired, reason) = if update != current {
            // Explicit replica bounds take precedence over metric decisions.
            self.cancel_collection(&key);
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
            let raw_selector = util::s(scale, "/status/selector");
            let Some(selector) = LabelSelector::parse(raw_selector)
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
                return status.write(api, &hpa, current);
            };
            if let Some(previous) = self.history.get(&key).and_then(|entry| entry.sampled_at) {
                let remaining = INTERVAL.saturating_sub(previous.elapsed());
                if !remaining.is_zero() {
                    return Ok(Some(remaining));
                }
            }
            let Some(samples) = self.samples(api, namespace, name, &hpa, raw_selector) else {
                return Ok(Some(AGGREGATE_POLL));
            };
            let entry = self.history.get_mut(&key).unwrap();
            entry.sampled_at = Some(Instant::now());
            let desired = status.metrics(
                api,
                &hpa,
                &selector,
                samples,
                util::i(scale, "/status/replicas").unwrap_or(0),
            );
            let desired = match desired {
                Ok(desired) => desired,
                Err((reason, message)) => {
                    status.warning(api, &hpa, "ScalingActive", reason, &message);
                    status.condition(
                        "ScalingLimited",
                        "False",
                        "DesiredWithinRange",
                        "replicas are unchanged",
                    );
                    return status.write(api, &hpa, current);
                }
            };
            status.condition(
                "ScalingActive",
                "True",
                "ValidMetricFound",
                "a valid metric was calculated",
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
        if desired != current {
            match api
                .update_hpa_scale(&resource, &snapshot, &hpa, desired)
                .await
            {
                Ok(()) => {
                    self.history
                        .get_mut(&key)
                        .unwrap()
                        .history
                        .record_scale(now, desired - current);
                    status.last_scale_time = Some(json!(util::rfc3339(util::now())));
                    let message = format!("New size: {desired}; reason: {reason}");
                    util::record_event(
                        api,
                        &hpa,
                        "Normal",
                        "SuccessfulRescale",
                        &message,
                        COMPONENT,
                    );
                    status.condition(
                        "AbleToScale",
                        "True",
                        "SucceededRescale",
                        "the target scale was updated",
                    );
                }
                Err(error) if error.is_conflict() => {
                    self.history.get_mut(&key).unwrap().sampled_at = None;
                    return Err(error);
                }

                Err(error) => {
                    status.warning(
                        api,
                        &hpa,
                        "AbleToScale",
                        "FailedRescale",
                        &error.to_string(),
                    );
                    return status.write(api, &hpa, current);
                }
            }
        }
        status.write(api, &hpa, desired)
    }
}

struct Status {
    current: i64,
    conditions: Vec<Value>,
    metrics: Vec<Value>,
    last_scale_time: Option<Value>,
}

impl Status {
    fn new(hpa: &Value) -> Self {
        Self {
            current: 0,
            conditions: util::conditions_of(hpa),
            metrics: Vec::new(),
            last_scale_time: hpa.pointer("/status/lastScaleTime").cloned(),
        }
    }

    fn condition(&mut self, kind: &str, status: &str, reason: &str, message: &str) {
        util::set_condition(&mut self.conditions, kind, status, reason, message);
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
        hpa: &Value,
        selector: &LabelSelector,
        mut samples: Samples,
        observed: i64,
    ) -> Result<i64, (&'static str, String)> {
        let namespace = util::s(hpa, "/metadata/namespace");
        let (mut pods, _) = api.store().list("", "pods", Some(namespace));
        pods.retain(|p| selector.matches(p));
        let now = tsdb::now_ms();
        let mut goal = None::<i64>;
        let mut failed = None;
        for (index, metric) in hpa["spec"]["metrics"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let reason = match metric["type"].as_str() {
                Some("Pods") => "FailedGetPodsMetric",
                Some("Object") => "FailedGetObjectMetric",
                Some("External") => "FailedGetExternalMetric",
                _ => "FailedGetResourceMetric",
            };
            let result = if let Some(values) = samples.adapter.remove(&index) {
                values
                    .and_then(|values| {
                        replicas::adapter_recommendation(
                            hpa,
                            metric,
                            &pods,
                            &values,
                            ReplicaCounts {
                                desired: self.current,
                                observed,
                            },
                            now,
                        )
                    })
                    .map_err(|error| format!("{error:#}"))
            } else {
                samples
                    .resource
                    .as_ref()
                    .map_err(|error| format!("{error:#}"))
                    .and_then(|pods_samples| {
                        replicas::recommendation(
                            hpa,
                            metric,
                            &pods,
                            pods_samples,
                            self.current,
                            now,
                            samples.resource_max_age,
                        )
                    })
            };
            match result {
                Ok(result) => {
                    self.metrics.push(result.metric);
                    goal = Some(goal.map_or(result.replicas, |r| r.max(result.replicas)));
                }
                Err(error) => {
                    failed.get_or_insert((reason, error));
                }
            }
        }
        match (goal, failed) {
            (Some(goal), None) => Ok(goal),
            (Some(goal), Some((reason, message))) if goal >= self.current => {
                util::record_event_counted(api, hpa, "Warning", reason, &message, COMPONENT);
                Ok(goal)
            }
            (_, Some(failed)) => Err(failed),
            (None, None) => Err(("InvalidMetricSourceType", "no configured metrics".into())),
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
        util::write_status(api, GROUP, PLURAL, hpa, status)?;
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
            ("", Some("deployments")),
            ("v1", None),
            ("apps/v1", Some("deployments")),
            ("apps/v1beta2", Some("deployments")),
            ("example.org/v1", None),
            ("apps/v1beta2/invalid", None),
        ] {
            let hpa = json!({"spec": {"scaleTargetRef": {
                "apiVersion": version,
                "kind": "Deployment",
                "name": "web"
            }}});
            assert_eq!(
                api.hpa_scale_resource(&hpa["spec"]["scaleTargetRef"])
                    .as_ref()
                    .map(|target| target.plural.as_str()),
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn failed_adapter_metric_blocks_mixed_downscale_and_allows_scale_up() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let selector = LabelSelector::parse("app=worker")?;
        let hpa = json!({"metadata": {"namespace":"default","name":"worker"}, "spec":{"metrics": [
            {"type":"Object", "object":{"metric":{"name":"queue"}}},
            {"type":"External", "external":{"metric":{"name":"depth"},
                "target":{"type":"AverageValue","averageValue":"10"}}}
        ]}});
        let evaluate = |value, status: &mut Status| {
            let sample = json!({
                "metricName": "depth", "value": value, "timestamp": util::rfc3339(util::now()),
            });
            status.metrics(
                &api,
                &hpa,
                &selector,
                Samples {
                    adapter: HashMap::from([
                        (0, Err(anyhow::anyhow!("adapter unreachable"))),
                        (1, Ok(vec![sample])),
                    ]),
                    resource: Ok(Default::default()),
                    resource_max_age: 30_000,
                },
                2,
            )
        };
        let mut status = Status::new(&hpa);
        status.current = 2;
        assert_eq!(
            evaluate("1", &mut status).unwrap_err().0,
            "FailedGetObjectMetric"
        );
        assert_eq!(evaluate("30", &mut status).unwrap(), 3);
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
        let stale = api.update_hpa_scale(&resource, &snapshot, &hpa, 2).await;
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
        let stale = api.update_hpa_scale(&resource, &snapshot, &hpa, 3).await;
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
}
