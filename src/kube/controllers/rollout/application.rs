//! The controller's existing delayed queue schedules each policy. Only a
//! due sample owns a task. A disconnected/legacy agent is a missing input.
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::task::JoinSet;

use super::{Assessment, Failure, Observation, ObservationSpec, Review, digest, s, util};
use crate::kube::agent::hub::{AgentHub, StreamEvent};
use crate::kube::agent::protocol::{Message, ROLLOUT_SAMPLE_FEATURE};
use crate::kube::server::{ApiError, ApiState};
use crate::obs::application::{Counts, Reading, Signal};
use crate::obs::tsdb;

const MAX_PODS: usize = 32;
const MAX_BATCHES: usize = 8;
const PER_NAMESPACE: usize = 2;
const TIMEOUT_MS: i64 = 3000;
const APPROVAL: &str = "/metadata/annotations/rollouts.litek8s.dev~1metrics";

pub(super) fn schema() -> Value {
    json!({"type":"object","properties":{
        "intervalSeconds":{"type":"integer","minimum":1,"maximum":3600,"default":30},
        "totalMetric":{"type":"string","maxLength":128,"pattern":"^[a-zA-Z_:][a-zA-Z0-9_:]*$"},
        "minimumRequests":{"type":"integer","minimum":1,"default":1},
        "maxFailureRateIncrease":{"type":"number","minimum":0,"maximum":1},
        "bucketLe":{"type":"string","maxLength":32,"pattern":"^[0-9]+([.][0-9]+)?$"}
    }})
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Config {
    #[serde(default = "interval")]
    pub(super) interval_seconds: i64,
    total_metric: Option<String>,
    bucket_le: Option<String>,
    #[serde(default = "minimum")]
    minimum_requests: u64,
    max_failure_rate_increase: Option<f64>,
}

impl Config {
    pub(super) fn needs_baseline(&self) -> bool {
        self.max_failure_rate_increase.is_some()
    }

    fn valid(&self, spec: &ObservationSpec, baseline: Option<Counts>) -> bool {
        self.total_metric.as_ref() != Some(&spec.metric)
            && (self.bucket_le.is_none() || self.total_metric.is_some())
            && self.minimum_requests > 0
            && (1..=3600).contains(&self.interval_seconds)
            && self.max_failure_rate_increase.is_none_or(|limit| {
                self.total_metric.is_some()
                    && matches!(spec.comparison, super::Comparison::AtMost)
                    && (0.0..=1.0).contains(&limit)
                    && baseline
                        .is_none_or(|b| b.failed <= b.total && b.total >= self.minimum_requests)
            })
    }
}

fn interval() -> i64 {
    30
}
fn minimum() -> u64 {
    1
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Report {
    interval_seconds: i64,
    requests: u64,
    failed: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<Counts>,
    pairs: u32,
    resets: u32,
    last_sample_ms: i64,
    membership: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    previous: BTreeMap<String, Counts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    breached_gauge: Option<String>,
}

impl Report {
    pub(super) fn baseline_for(&self, config: &Config) -> Option<Counts> {
        config.needs_baseline().then_some(Counts {
            failed: self.failed,
            total: self.requests,
        })
    }

    fn increased(&self, config: &Config) -> bool {
        let Some((base, limit)) = self.baseline.zip(config.max_failure_rate_increase) else {
            return false;
        };
        // Subtract before rounding. e.g. 4% - 3% must pass a 1 point budget.
        let weighted = self.failed as u128 * base.total as u128;
        let prior = base.failed as u128 * self.requests as u128;
        let total = self.requests as u128 * base.total as u128;
        weighted.saturating_sub(prior) as f64 / total as f64 > limit
    }

    pub(super) fn release(&mut self) {
        self.previous.clear();
    }

    /// A reset with a lower total starts a new series. A decreasing
    /// numerator alone cannot establish a valid denominator for that pair.
    fn record(
        &mut self,
        readings: BTreeMap<String, Reading>,
        spec: &ObservationSpec,
        config: &Config,
    ) -> Option<()> {
        let mut previous = BTreeMap::new();
        let (mut requests, mut failed, mut resets) = (0u64, 0u64, 0u32);
        for (uid, reading) in readings {
            match reading {
                Reading::Gauge(value) if config.total_metric.is_none() && value.is_finite() => {
                    if !spec.passes(value) {
                        self.breached_gauge = Some(value.to_string());
                    }
                }
                Reading::Counters(c) if config.total_metric.is_some() && c.failed <= c.total => {
                    if !self.previous.is_empty() {
                        let last = self.previous.get(&uid)?;
                        let delta = if c.total < last.total {
                            resets += 1;
                            c
                        } else {
                            Counts {
                                failed: c.failed.checked_sub(last.failed)?,
                                total: c.total - last.total,
                            }
                        };
                        if delta.failed > delta.total {
                            return None;
                        }
                        requests = requests.checked_add(delta.total)?;
                        failed = failed.checked_add(delta.failed)?;
                    }
                    previous.insert(uid, c);
                }
                _ => return None,
            }
        }
        if !self.previous.is_empty() {
            if self.previous.len() != previous.len() {
                return None;
            }
            self.requests = self.requests.checked_add(requests)?;
            self.failed = self.failed.checked_add(failed)?;
            self.pairs += 1;
            self.resets += resets;
        }
        self.previous = previous;
        Some(())
    }

    fn breached(&self, spec: &ObservationSpec, config: &Config) -> bool {
        if config.total_metric.is_some() {
            self.pairs > 0
                && self.requests >= config.minimum_requests
                && self.requests > 0
                && (!spec.passes(self.failed as f64 / self.requests as f64)
                    || self.increased(config))
        } else {
            self.breached_gauge
                .as_ref()
                .and_then(|v| v.parse::<f64>().ok())
                .is_some_and(|v| v.is_finite() && !spec.passes(v))
        }
    }

    fn verdict(&self, spec: &ObservationSpec, config: &Config) -> Assessment {
        if config.total_metric.is_some() {
            if self.pairs == 0 {
                return Assessment::Inconclusive("InsufficientSamples");
            }
            if self.requests < config.minimum_requests {
                return Assessment::Inconclusive("InsufficientTraffic");
            }
        }
        if self.breached(spec, config) {
            Assessment::Failed(Failure::MetricThresholdExceeded)
        } else {
            Assessment::Healthy
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Target {
    uid: String,
    node: String,
    port: u16,
}

fn approved_port(template: &Value) -> Option<u16> {
    if s(template, APPROVAL) != "true" || template["spec"]["hostNetwork"] == true {
        return None;
    }
    let mut ports = template["spec"]["containers"]
        .as_array()?
        .iter()
        .flat_map(|c| c["ports"].as_array().into_iter().flatten())
        .filter(|p| p["name"] == "metrics");
    let p = ports.next()?;
    if ports.next().is_some() || p.get("protocol").is_some_and(|v| v != "TCP") {
        return None;
    }
    u16::try_from(p["containerPort"].as_u64()?)
        .ok()
        .filter(|&p| p > 0)
}

impl Review<'_> {
    fn targets(&self, set: &Value, replicas: i64) -> Option<(String, Vec<Target>)> {
        if !(1..=MAX_PODS as i64).contains(&replicas) {
            return None;
        }
        let namespace = self.api.get_object("", "namespaces", "", self.ns)?;
        if util::is_deleting(&namespace) {
            return None;
        }
        let port = approved_port(&self.deployment["spec"]["template"])?;
        if approved_port(&set["spec"]["template"])? != port {
            return None;
        }
        let owner = util::uid(set);
        let mut targets = Vec::new();
        for pod in self
            .api
            .store()
            .values("", "pods", Some(self.ns))
            .0
            .filter(|pod| util::controlled_by(pod, &owner) && util::is_active(pod))
        {
            if !util::is_ready(&pod)
                || approved_port(&pod)? != port
                || targets.len() >= replicas as usize
            {
                return None;
            }
            let node = s(&pod, "/spec/nodeName");
            let uid = util::uid(&pod);
            if node.is_empty() || uid.is_empty() {
                return None;
            }
            targets.push(Target {
                node: node.to_owned(),
                uid,
                port,
            });
        }
        if targets.len() != replicas as usize {
            return None;
        }
        targets.sort_unstable_by(|a, b| a.uid.cmp(&b.uid));
        let binding = digest(&json!([
            util::uid(&namespace),
            util::uid(self.deployment),
            owner,
            util::uid(self.policy),
            self.policy["metadata"]["generation"],
            targets
        ]));
        Some((binding, targets))
    }

    pub(super) fn observe_application(
        &self,
        obs: &mut Observation,
        spec: &ObservationSpec,
        config: &Config,
        set: &Value,
        baseline: Option<Counts>,
    ) -> Assessment {
        let deadline = obs.started_at_ms.saturating_add(spec.window_ms());
        let period = spec.period_ms();
        let report = obs.application.get_or_insert_with(|| Report {
            interval_seconds: config.interval_seconds,
            baseline,
            ..Default::default()
        });
        if !config.valid(spec, baseline) || baseline != report.baseline {
            return Assessment::Inconclusive("InvalidApplicationMetrics");
        }
        let wait = |until: i64| {
            Assessment::Observing(Duration::from_millis(
                until.saturating_sub(self.now).max(0) as u64
            ))
        };
        if self.now < obs.next_sample_ms && self.now < deadline {
            return wait(deadline.min(obs.next_sample_ms));
        }
        let Some((binding, targets)) = self.targets(set, obs.replicas) else {
            obs.missing_samples += 1;
            return Assessment::Inconclusive("ApplicationTargetsUnavailable");
        };
        if !report.membership.is_empty() && report.membership != binding {
            return Assessment::Inconclusive("ApplicationPodsChanged");
        }
        report.membership = binding;
        if obs.next_sample_ms <= deadline {
            let due = obs.next_sample_ms;
            let timeout = TIMEOUT_MS.min(period);
            if self.now.saturating_sub(due) >= timeout {
                obs.missing_samples += 1;
                return Assessment::Inconclusive("ApplicationSampleStale");
            }
            let signal = Signal {
                metric: spec.metric.clone(),
                total: config.total_metric.clone(),
                bucket_le: config.bucket_le.clone(),
            };
            let readings = match self.job.poll(
                self.api.hub.clone(),
                &report.membership,
                due,
                targets,
                signal,
            ) {
                Batch::Waiting => return wait((self.now + 100).min(due + timeout)),
                Batch::Ready(readings) => readings,
                Batch::Missing => {
                    obs.missing_samples += 1;
                    return Assessment::Inconclusive("ApplicationSampleMissing");
                }
            };
            if report.record(readings, spec, config).is_none() {
                obs.missing_samples += 1;
                return Assessment::Inconclusive("InvalidApplicationSample");
            }
            report.last_sample_ms = self.now;
            obs.samples += 1;
            obs.next_sample_ms = due.saturating_add(period);
            if report.breached_gauge.is_some() {
                return Assessment::Failed(Failure::MetricThresholdExceeded);
            }
        }
        if self.now < deadline {
            return wait(deadline.min(obs.next_sample_ms));
        }
        if obs.samples == 0 || obs.missing_samples > 0 || self.now - report.last_sample_ms > period
        {
            return Assessment::Inconclusive("ApplicationSampleStale");
        }
        report.verdict(spec, config)
    }

    pub(super) fn application_failure_current(
        &self,
        obs: &Observation,
        set: &Value,
        spec: &ObservationSpec,
        baseline: Option<Counts>,
    ) -> bool {
        let Some((report, config)) = obs
            .application
            .as_ref()
            .zip(spec.application_metrics.as_ref())
        else {
            return false;
        };
        obs.missing_samples == 0
            && config.valid(spec, baseline)
            && (!config.needs_baseline() || baseline.is_some() && baseline == report.baseline)
            && (0..=spec.period_ms()).contains(&self.now.saturating_sub(report.last_sample_ms))
            && report.breached(spec, config)
            && self
                .targets(set, obs.replicas)
                .is_some_and(|(key, _)| key == report.membership)
    }
}

type Readings = BTreeMap<String, Reading>;

async fn one(hub: &AgentHub, target: Target, signal: Signal) -> Option<(String, Reading)> {
    let mut handle = hub
        .open_optional_stream(&target.node, Some(ROLLOUT_SAMPLE_FEATURE), |stream| {
            Message::RolloutSample {
                stream,
                pod_uid: target.uid.clone(),
                port: target.port,
                signal,
            }
        })
        .await
        .ok()?;
    let StreamEvent::Data { channel: 1, bytes } = handle.events.recv().await? else {
        return None;
    };
    if bytes.len() > 256 {
        return None;
    }
    let value = serde_json::from_slice(&bytes).ok()?;
    let StreamEvent::Done { error: None, .. } = handle.events.recv().await? else {
        return None;
    };
    Some((target.uid, value))
}

async fn collect(hub: Arc<AgentHub>, targets: Vec<Target>, signal: Signal) -> Option<Readings> {
    let count = targets.len();
    let mut responses = stream::iter(targets)
        .map(|target| one(&hub, target, signal.clone()))
        .buffer_unordered(2);
    let mut values = BTreeMap::new();
    while let Some(result) = responses.next().await {
        let (uid, value) = result?;
        values.insert(uid, value);
    }
    (values.len() == count).then_some(values)
}

enum Batch {
    Waiting,
    Missing,
    Ready(Readings),
}

struct Flight {
    binding: String,
    due: i64,
    task: JoinSet<Option<Readings>>,
}

#[derive(Default)]
pub(super) struct Slot {
    flight: RefCell<Option<Flight>>,
    allowed: bool,
    keep: Cell<bool>,
}

impl Slot {
    fn poll(
        &self,
        hub: Arc<AgentHub>,
        binding: &str,
        due: i64,
        targets: Vec<Target>,
        signal: Signal,
    ) -> Batch {
        let mut slot = self.flight.borrow_mut();
        if let Some(active) = slot
            .as_mut()
            .filter(|f| f.binding == binding && f.due == due)
        {
            if let Some(result) = active.task.try_join_next() {
                return result.ok().flatten().map_or(Batch::Missing, Batch::Ready);
            }
        } else {
            if !self.allowed {
                return Batch::Missing;
            }
            let mut task = JoinSet::new();
            task.spawn(async move {
                tokio::time::timeout(
                    Duration::from_millis(TIMEOUT_MS as u64),
                    collect(hub, targets, signal),
                )
                .await
                .ok()?
            });
            *slot = Some(Flight {
                binding: binding.into(),
                due,
                task,
            });
        }
        self.keep.set(true);
        Batch::Waiting
    }
}

/// The manager drops the JoinSets on loss of leadership. A changed or
/// deleted policy cannot consume results from its predecessor.
#[derive(Default)]
pub(crate) struct Jobs(BTreeMap<(String, String), Flight>);

impl Jobs {
    pub(crate) fn reconcile(
        &mut self,
        api: &ApiState,
        ns: &str,
        name: &str,
    ) -> Result<super::Requeue, ApiError> {
        self.at(api, ns, name, tsdb::now_ms())
    }

    pub(super) fn at(
        &mut self,
        api: &ApiState,
        ns: &str,
        name: &str,
        now: i64,
    ) -> Result<super::Requeue, ApiError> {
        let key = (ns.to_owned(), name.to_owned());
        let slot = Slot {
            flight: RefCell::new(self.0.remove(&key)),
            allowed: self.0.len() < MAX_BATCHES
                && self.0.keys().filter(|(space, _)| space == ns).count() < PER_NAMESPACE,
            keep: Cell::new(false),
        };
        let result = super::review_at(api, ns, name, now, &slot);
        if result.is_ok()
            && slot.keep.get()
            && let Some(flight) = slot.flight.into_inner()
        {
            self.0.insert(key, flight);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(app: Value) -> ObservationSpec {
        serde_json::from_value(json!({
            "windowSeconds":90, "metric":"failed", "threshold":0.05,
            "comparison":"AtMost","applicationMetrics":app
        }))
        .unwrap()
    }

    fn pair(a: (u64, u64), b: (u64, u64)) -> Readings {
        [("a", a), ("b", b)]
            .into_iter()
            .map(|(uid, (failed, total))| (uid.into(), Reading::Counters(Counts { failed, total })))
            .collect()
    }

    #[test]
    fn independent_app_intervals_and_legacy_gauge() {
        assert_eq!(spec(json!({})).period_ms(), 30_000);
        assert_eq!(spec(json!({"intervalSeconds":45})).period_ms(), 45_000);
        assert_eq!(spec(Value::Null).period_ms(), 10_000);
    }

    #[test]
    fn increase_uses_one_healthy_window_and_keeps_the_absolute_limit() {
        let spec = spec(json!({"totalMetric":"requests", "minimumRequests":50,
                              "maxFailureRateIncrease":0.01}));
        let config = spec.application_metrics.as_ref().unwrap();
        let mut report = Report {
            pairs: 1,
            requests: 100,
            failed: 3,
            ..Default::default()
        };
        assert!(matches!(report.verdict(&spec, config), Assessment::Healthy));
        report.baseline = report.baseline_for(config);
        let mut report: Report = serde_json::from_value(json!(report)).unwrap();
        report.failed = 4;
        assert!(matches!(report.verdict(&spec, config), Assessment::Healthy));
        report.failed = 5;
        assert!(matches!(
            report.verdict(&spec, config),
            Assessment::Failed(_)
        ));
        report.requests = 49;
        assert!(matches!(
            report.verdict(&spec, config),
            Assessment::Inconclusive("InsufficientTraffic")
        ));
        report.requests = 100;
        report.failed = 6;
        report.baseline = Some(Counts {
            failed: 5,
            total: 100,
        });
        assert!(matches!(
            report.verdict(&spec, config),
            Assessment::Failed(_)
        ));
    }

    #[test]
    fn increase_requires_a_failure_ratio_and_comparable_traffic() {
        for app in [
            json!({"maxFailureRateIncrease":0.1}),
            json!({"totalMetric":"requests","maxFailureRateIncrease":-0.1}),
            json!({"totalMetric":"requests","maxFailureRateIncrease":1.1}),
        ] {
            let spec = spec(app);
            assert!(
                !spec
                    .application_metrics
                    .as_ref()
                    .unwrap()
                    .valid(&spec, None)
            );
        }
        let mut spec = spec(
            json!({"totalMetric":"requests", "minimumRequests":50, "maxFailureRateIncrease":0}),
        );
        let config = spec.application_metrics.as_ref().unwrap();
        assert!(config.valid(&spec, None));
        assert!(!config.valid(
            &spec,
            Some(Counts {
                failed: 0,
                total: 49
            })
        ));
        spec.comparison = super::super::Comparison::AtLeast;
        assert!(!config.valid(&spec, None));
    }

    #[test]
    fn counter_pairs_are_weighted_after_resets_and_need_coverage() {
        let spec = spec(json!({"totalMetric":"requests","minimumRequests":100}));
        let config = spec.application_metrics.as_ref().unwrap();
        let mut report = Report::default();
        report
            .record(pair((0, 100), (20, 50)), &spec, config)
            .unwrap();
        assert!(matches!(
            report.verdict(&spec, config),
            Assessment::Inconclusive("InsufficientSamples")
        ));
        report
            .record(pair((0, 100), (20, 50)), &spec, config)
            .unwrap();
        assert!(matches!(
            report.verdict(&spec, config),
            Assessment::Inconclusive("InsufficientTraffic")
        ));
        // One Pod has a reset and 100% failure, but only one request.
        report
            .record(pair((0, 199), (1, 1)), &spec, config)
            .unwrap();
        assert_eq!((report.failed, report.requests, report.resets), (1, 100, 1));
        assert!(matches!(report.verdict(&spec, config), Assessment::Healthy));
        let mut report: Report = serde_json::from_value(json!(report)).unwrap();
        let mut replaced = pair((0, 200), (1, 1));
        let b = replaced.remove("b").unwrap();
        replaced.insert("new".into(), b);
        assert!(report.record(replaced, &spec, config).is_none());
        assert!(
            report
                .record(pair((0, 200), (0, 2)), &spec, config)
                .is_none()
        );
        report
            .record(pair((10, 209), (1, 2)), &spec, config)
            .unwrap();
        assert!(matches!(
            report.verdict(&spec, config),
            Assessment::Failed(Failure::MetricThresholdExceeded)
        ));
        report.release();
        assert!(json!(report).get("previous").is_none());
        assert_eq!((report.failed, report.requests), (11, 111));
    }

    #[test]
    fn application_requires_explicit_private_unambiguous_tcp_port() {
        let mut p =
            json!({"spec":{"containers":[{"ports":[{"name":"metrics","containerPort":8080}]}]}});
        assert_eq!(approved_port(&p), None);
        p["metadata"] = json!({"annotations":{"rollouts.litek8s.dev/metrics":"true"}});
        assert_eq!(approved_port(&p), Some(8080));
        p["spec"]["hostNetwork"] = json!(true);
        assert_eq!(approved_port(&p), None);
        p["spec"]["hostNetwork"] = json!(false);
        p["spec"]["containers"][0]["ports"][0]["protocol"] = json!("UDP");
        assert_eq!(approved_port(&p), None);
        p["spec"]["containers"][0]["ports"][0]["protocol"] = json!("TCP");
        let other = p["spec"]["containers"][0].clone();
        p["spec"]["containers"].as_array_mut().unwrap().push(other);
        assert_eq!(approved_port(&p), None);
    }
}
