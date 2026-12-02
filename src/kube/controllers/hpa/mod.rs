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
    server::{ApiError, ApiState},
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target<'a> {
    plural: &'static str,
    name: &'a str,
}

impl<'a> Target<'a> {
    fn from_hpa(hpa: &'a Value) -> Option<Self> {
        let reference = &hpa["spec"]["scaleTargetRef"];
        // Kubernetes resolves HPA targets by group and kind, even when the
        // reference uses a version the API server no longer serves.
        let version = reference["apiVersion"].as_str().unwrap_or_default();
        if !version.is_empty()
            && version.strip_prefix("apps/").is_none_or(|version| version.contains('/'))
        {
            return None;
        }
        let plural = match reference["kind"].as_str()? {
            "Deployment" => "deployments",
            "StatefulSet" => "statefulsets",
            _ => return None,
        };
        Some(Self {
            plural,
            name: reference["name"].as_str()?,
        })
    }
}

struct Request {
    version: Value,
    task: JoinHandle<()>,
    received: oneshot::Receiver<anyhow::Result<PodSamples>>,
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
#[derive(Default)]
pub(crate) struct Controller {
    history: HashMap<(String, String), Entry>,
    requests: HashMap<(String, String), Request>,
}

impl Controller {
    pub(crate) fn forget(&mut self, namespace: &str, name: &str) {
        let key = (namespace.into(), name.into());
        self.history.remove(&key);
        self.requests.remove(&key);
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

    pub(crate) fn reconcile(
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
        let Some(target) = Target::from_hpa(&hpa) else {
            self.forget(namespace, name);
            return status.failed_target(
                api,
                &hpa,
                "FailedGetScale",
                "supported targets are Deployments and StatefulSets in the apps group",
            );
        };
        let Some(workload) = api
            .get_object("apps", target.plural, namespace, target.name)
            .filter(|o| !util::is_deleting(o))
        else {
            self.forget(namespace, name);
            return status.failed_target(
                api,
                &hpa,
                "FailedGetScale",
                "the scale target is missing or being deleted",
            );
        };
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
                    && Target::from_hpa(candidate) == Some(target)
                    && order(candidate) < ours
            });
        if duplicate {
            self.forget(namespace, name);
            status.current = util::i(&workload, "/spec/replicas").unwrap_or(1);
            return status.failed_target(
                api,
                &hpa,
                "AmbiguousSelector",
                "another HorizontalPodAutoscaler already controls this target",
            );
        }
        let Some(selector) = LabelSelector::from_object(workload.pointer("/spec/selector"))
            .filter(|s| !s.is_empty())
        else {
            self.forget(namespace, name);
            return status.failed_target(
                api,
                &hpa,
                "InvalidSelector",
                "the target needs a nonempty Pod selector",
            );
        };
        let current = util::i(&workload, "/spec/replicas").unwrap_or(1);
        let min = util::i(&hpa, "/spec/minReplicas").unwrap_or(1);
        let max = util::i(&hpa, "/spec/maxReplicas").unwrap_or(0);
        status.current = current;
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
        let target_uid = util::s(&workload, "/metadata/uid");
        if self
            .history
            .get(&key)
            .is_some_and(|entry| entry.uid != uid || entry.target_uid != target_uid)
        {
            self.forget(namespace, name);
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
            if let Some(previous) = self.history.get(&key).and_then(|entry| entry.sampled_at) {
                let remaining = INTERVAL.saturating_sub(previous.elapsed());
                if !remaining.is_zero() {
                    return Ok(Some(remaining));
                }
            }
            let Some(samples) = self.samples(api, namespace, name) else {
                return Ok(Some(AGGREGATE_POLL));
            };
            let entry = self.history.entry(key.clone()).or_insert_with(|| Entry {
                uid: uid.into(),
                target_uid: target_uid.into(),
                history: History::start(&hpa, now, current),
                sampled_at: None,
            });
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
                    return status.write(api, &hpa, current);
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
        if desired != current {
            let live = api.get_object(GROUP, PLURAL, namespace, name);
            if live.as_ref().and_then(crate::kube::store::resource_version)
                != crate::kube::store::resource_version(&hpa)
            {
                return Ok(Some(Duration::ZERO));
            }
            match api.update_hpa_scale(target.plural, &workload, desired) {
                Ok(()) => {
                    self.history
                        .entry(key)
                        .or_insert_with(|| Entry {
                            uid: uid.into(),
                            target_uid: target_uid.into(),
                            history: History::start(&hpa, now, current),
                            sampled_at: None,
                        })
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
                Err(error) if error.is_conflict() => return Err(error),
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
    fn target_reference_resolves_removed_apps_versions() {
        for (version, expected) in [
            ("", Some("deployments")),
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
            assert_eq!(Target::from_hpa(&hpa).map(|target| target.plural), expected);
        }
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
            controller.reconcile(&api, "default", "web")?,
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

        let mut rollout = scaled.clone();
        rollout["spec"]["template"]["spec"]["containers"][0]["image"] = json!("nginx:1.27-alpine");
        api.update_object("apps", "deployments", rollout)?;
        let stale = api.update_hpa_scale("deployments", &scaled, 2);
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
        after_restart.reconcile(&api, "default", "web")?;
        assert_eq!(
            api.get_object("apps", "deployments", "default", "web")
                .unwrap()["spec"]["replicas"],
            3
        );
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
            let mut scale = |expected| -> anyhow::Result<()> {
                // Drive each reconcile directly without waiting for the work queue timer.
                if let Some(entry) = controller
                    .history
                    .get_mut(&("default".into(), "web".into()))
                {
                    entry.sampled_at = None;
                }
                assert_eq!(
                    controller.reconcile(&api, "default", "web")?,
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
            scale(2)?;

            add_pod("web-1")?;
            sample("web-0", now - 6_000, Some(1.125), Some(mib))?;
            sample("web-1", now - 46_000, Some(1.0), Some(mib))?;
            sample("web-1", now - 45_000, Some(1.0), Some(mib))?;
            scale(2)?;

            // Omitting the selected resource produces a stale marker even
            // when the other resource is still reported by the same source.
            let cpu = (resource != "cpu").then_some(1.0);
            let memory = (resource != "memory").then_some(mib);
            sample("web-1", now - 5_000, cpu, memory)?;
            sample("web-1", now - 4_000, cpu, memory)?;
            scale(2)?;

            sample("web-1", now - 3_000, Some(1.0), Some(mib))?;
            sample("web-1", now - 2_000, Some(1.0), Some(mib))?;
            scale(1)?;
        }
        Ok(())
    }
}
