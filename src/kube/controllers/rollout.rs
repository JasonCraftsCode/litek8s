//! Opt-in health monitoring for Deployment revisions. The Deployment
//! controller still owns ReplicaSets, surge and availability budgets.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::Requeue;
use super::util::{self, i, s};
use crate::kube::server::{ApiError, ApiState};
#[cfg(test)]
use crate::obs::tsdb;
use crate::obs::tsdb::{MatchOp, Matcher};

mod application;
pub(super) use application::Jobs;

pub(crate) const GROUP: &str = "rollouts.litek8s.dev";
pub(crate) const PLURAL: &str = "rolloutpolicies";
const POLICY: &str = "/metadata/annotations/rollouts.litek8s.dev~1policy";
const COMPONENT: &str = "litek8s-rollout-policy";
const RETRY: Duration = Duration::from_secs(1);
const INTENT_TIMEOUT_MS: i64 = 30_000;
const MAX_OBSERVED_PODS: usize = 128;

pub(crate) fn policy_name(deploy: &Value) -> Option<&str> {
    deploy
        .pointer(POLICY)?
        .as_str()
        .filter(|name| !name.is_empty())
}

pub(crate) fn policy_crd() -> Value {
    json!({
        "apiVersion": "apiextensions.k8s.io/v1",
        "kind": "CustomResourceDefinition",
        "metadata": {"name": format!("{PLURAL}.{GROUP}")},
        "spec": {
            "group": GROUP,
            "scope": "Namespaced",
            "names": {"kind": "RolloutPolicy", "plural": PLURAL, "singular": "rolloutpolicy", "shortNames": ["rop"]},
            "versions": [{
                "name": "v1alpha1", "served": true, "storage": true,
                "subresources": {"status": {}},
                "additionalPrinterColumns": [
                    {"name": "Deployment", "type": "string", "jsonPath": ".spec.deploymentName"},
                    {"name": "Phase", "type": "string", "jsonPath": ".status.phase"},
                    {"name": "Reason", "type": "string", "jsonPath": ".status.reason"}
                ],
                "schema": {"openAPIV3Schema": {
                    "type": "object",
                    "required": ["spec"],
                    "properties": {
                        "spec": {
                            "type": "object",
                            "required": ["deploymentName"],
                            "properties": {
                                "deploymentName": {"type": "string", "minLength": 1, "maxLength": 253,
                                    "pattern": "^[a-z0-9]([-a-z0-9.]*[a-z0-9])?$"},
                                "mode": {"type": "string", "enum": ["Observe", "AutomaticRollback"], "default": "Observe"},
                                "observation": {
                                    "type": "object",
                                    "required": ["windowSeconds", "metric", "comparison", "threshold"],
                                    "properties": {
                                        "windowSeconds": {"type": "integer", "minimum": 1, "maximum": 3600},
                                        "samplePeriodSeconds": {"type": "integer", "minimum": 1, "maximum": 60, "default": 10},
                                        "maxSampleAgeSeconds": {"type": "integer", "minimum": 1, "maximum": 120, "default": 30},
                                        "applicationMetrics": application::schema(),
                                        "metric": {"type": "string", "maxLength": 128, "pattern": "^[a-zA-Z_:][a-zA-Z0-9_:]*$"},
                                        "comparison": {"type": "string", "enum": ["AtLeast", "AtMost"]},
                                        "threshold": {"type": "number"},
                                        "onMissing": {"type": "string", "enum": ["Inconclusive", "Fail"], "default": "Inconclusive"}
                                    }
                                }
                            }
                        },
                        "status": {"type": "object", "x-kubernetes-preserve-unknown-fields": true}
                    }
                }}
            }]
        }
    })
}

/// On upgrade extend only the exact previous built-in observation schema.
/// Preserve other versions, printer columns and administrator customizations.
pub(crate) fn upgrade_schema(api: &ApiState) -> anyhow::Result<()> {
    let group = "apiextensions.k8s.io";
    let resource = "customresourcedefinitions";
    let Some(mut crd) = api.get_object(group, resource, "", &format!("{PLURAL}.{GROUP}")) else {
        anyhow::bail!("missing RolloutPolicy definition");
    };
    let Some(version) = crd["spec"]["versions"]
        .as_array_mut()
        .and_then(|versions| versions.iter_mut().find(|v| v["name"] == "v1alpha1"))
    else {
        return Ok(());
    };
    let path = "/schema/openAPIV3Schema/properties/spec/properties/observation";
    let Some(current) = version.pointer_mut(path) else {
        return Ok(());
    };
    if current["properties"]["applicationMetrics"]["properties"]
        .get("maxFailureRateIncrease")
        .is_some()
    {
        return Ok(());
    }
    let mut previous = policy_crd()["spec"]["versions"][0]
        .pointer(path)
        .unwrap()
        .clone();
    previous["properties"]["applicationMetrics"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("maxFailureRateIncrease");
    let matches_previous = *current == previous;
    previous["properties"]
        .as_object_mut()
        .unwrap()
        .remove("applicationMetrics");
    if matches_previous || *current == previous {
        current["properties"]["applicationMetrics"] = application::schema();
        api.update_object(group, resource, crd)
            .map_err(|e| anyhow::anyhow!("upgrade RolloutPolicy schema: {}", e.message))?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Policy {
    deployment_name: String,
    #[serde(default)]
    mode: Mode,
    observation: Option<ObservationSpec>,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
enum Mode {
    #[default]
    Observe,
    AutomaticRollback,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ObservationSpec {
    window_seconds: i64,
    application_metrics: Option<application::Config>,
    #[serde(default = "default_sample_period")]
    sample_period_seconds: i64,
    #[serde(default = "default_sample_age")]
    max_sample_age_seconds: i64,
    metric: String,
    comparison: Comparison,
    threshold: f64,
    #[serde(default)]
    on_missing: Missing,
}

impl ObservationSpec {
    fn window_ms(&self) -> i64 {
        self.window_seconds.clamp(1, 3600) * 1000
    }

    fn period_ms(&self) -> i64 {
        if let Some(config) = &self.application_metrics {
            return config.interval_seconds.clamp(1, 3600) * 1000;
        }
        self.sample_period_seconds.clamp(1, 60) * 1000
    }

    fn passes(&self, value: f64) -> bool {
        match self.comparison {
            Comparison::AtLeast => value >= self.threshold,
            Comparison::AtMost => value <= self.threshold,
        }
    }
}

fn default_sample_period() -> i64 {
    10
}

fn default_sample_age() -> i64 {
    30
}

#[derive(Deserialize)]
enum Comparison {
    AtLeast,
    AtMost,
}

#[derive(Default, Deserialize, PartialEq, Eq)]
enum Missing {
    #[default]
    Inconclusive,
    Fail,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Revision {
    replica_set: String,
    replica_set_uid: String,
    revision: i64,
    template_digest: String,
}

impl Revision {
    fn for_set(set: &Value) -> Self {
        Self {
            replica_set: util::name(set),
            replica_set_uid: util::uid(set),
            revision: super::deployment::revision(set),
            template_digest: digest(&set_template(set)),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
enum Phase {
    #[default]
    Pending,
    Progressing,
    Observing,
    Healthy,
    Inconclusive,
    Failed,
    NoKnownGood,
    RollbackPending,
    VerifyingRollback,
    RolledBack,
    RecoveryFailed,
    Superseded,
}

impl Phase {
    fn terminal(self) -> bool {
        matches!(
            self,
            Self::Healthy
                | Self::Inconclusive
                | Self::Failed
                | Self::NoKnownGood
                | Self::RolledBack
                | Self::RecoveryFailed
        )
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
enum Failure {
    ProgressDeadlineExceeded,
    MetricThresholdExceeded,
    TelemetryUnavailable,
}

impl Failure {
    fn reason(self) -> &'static str {
        match self {
            Self::ProgressDeadlineExceeded => "ProgressDeadlineExceeded",
            Self::MetricThresholdExceeded => "MetricThresholdExceeded",
            Self::TelemetryUnavailable => "TelemetryUnavailable",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
struct Status {
    observed_generation: i64,
    deployment_uid: String,
    deployment_generation: i64,
    observed_deployment_generation: i64,
    phase: Phase,
    reason: String,
    last_transition_time: String,
    observation_spec_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_revision: Option<Revision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_healthy: Option<Revision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_healthy_counts: Option<crate::obs::application::Counts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observation: Option<Observation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<Failure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rollback: Option<Rollback>,
}

impl Status {
    fn mark_healthy(&mut self, revision: Revision, spec: &Policy) {
        self.last_healthy = Some(revision);
        self.last_healthy_counts = self
            .observation
            .as_ref()
            .and_then(|obs| obs.application.as_ref())
            .and_then(|report| {
                report.baseline_for(spec.observation.as_ref()?.application_metrics.as_ref()?)
            });
    }

    fn phase(&mut self, phase: Phase, reason: &str) {
        self.phase = phase;
        self.reason = reason.into();
    }

    fn track(&mut self, revision: Option<Revision>) {
        if self.current_revision != revision {
            self.current_revision = revision;
            self.observation = None;
            self.failure = None;
            self.phase(Phase::Progressing, "WaitingForAvailability");
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Observation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    application: Option<application::Report>,
    started_at_ms: i64,
    next_sample_ms: i64,
    samples: u32,
    missing_samples: u32,
    #[serde(default)]
    replicas: i64,
    #[serde(default)]
    waiting_for_scale: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Rollback {
    failed: Revision,
    target: Revision,
    failure: Failure,
    requested_at_ms: i64,
}

struct Review<'a> {
    job: &'a application::Slot,
    api: &'a ApiState,
    ns: &'a str,
    deployment: &'a Value,
    policy: &'a Value,
    spec: &'a Policy,
    sets: Vec<Value>,
    now: i64,
}

#[cfg(test)]
fn reconcile(api: &ApiState, ns: &str, name: &str) -> Result<Requeue, ApiError> {
    reconcile_at(api, ns, name, tsdb::now_ms())
}

#[cfg(test)]
fn reconcile_at(api: &ApiState, ns: &str, name: &str, now: i64) -> Result<Requeue, ApiError> {
    Jobs::default().at(api, ns, name, now)
}

fn review_at(
    api: &ApiState,
    ns: &str,
    name: &str,
    now: i64,
    job: &application::Slot,
) -> Result<Requeue, ApiError> {
    let Some(deployment) = api
        .get_object("apps", "deployments", ns, name)
        .filter(|d| !util::is_deleting(d))
    else {
        return Ok(None);
    };
    let Some(policy) = policy_name(&deployment)
        .and_then(|p| api.get_object(GROUP, PLURAL, ns, p))
        .filter(|p| !util::is_deleting(p))
    else {
        return Ok(None);
    };
    let Ok(spec) = serde_json::from_value::<Policy>(policy["spec"].clone()) else {
        return Ok(None);
    };
    if spec.deployment_name != name {
        return Ok(None);
    }
    let review = Review {
        job,
        api,
        ns,
        deployment: &deployment,
        policy: &policy,
        spec: &spec,
        sets: util::owned(api, "apps", "replicasets", ns, &deployment),
        now,
    };
    review.reconcile()
}

impl Review<'_> {
    fn reconcile(&self) -> Result<Requeue, ApiError> {
        let old: Status = serde_json::from_value(self.policy["status"].clone()).unwrap_or_default();
        let mut status = old.clone();
        let uid = util::uid(self.deployment);
        if status.deployment_uid != uid {
            status = Status {
                deployment_uid: uid,
                ..Default::default()
            };
        }
        let observation_digest = digest(&self.policy["spec"]["observation"]);
        let generation = i(self.policy, "/metadata/generation").unwrap_or(1);
        if status.observed_generation != generation {
            if status.observation_spec_digest != observation_digest {
                status.last_healthy = None;
                status.last_healthy_counts = None;
                status.rollback = None;
            }
            if status.rollback.is_none() {
                status.track(None);
            }
        }
        status.observed_generation = generation;
        status.observation_spec_digest = observation_digest;
        status.deployment_generation = i(self.deployment, "/metadata/generation").unwrap_or(1);
        status.observed_deployment_generation =
            i(self.deployment, "/status/observedGeneration").unwrap_or(0);
        let set = self.current_set();
        let timer = if let Some(intent) = status.rollback.clone() {
            self.recover(&mut status, &intent, set)?
        } else {
            self.monitor(&mut status, set)
        };
        if status.phase.terminal()
            && let Some(report) = status
                .observation
                .as_mut()
                .and_then(|o| o.application.as_mut())
        {
            report.release();
        }
        let event = status.phase != old.phase
            || status.reason != old.reason
            || (status.phase.terminal() && status.current_revision != old.current_revision);
        if event {
            status.last_transition_time = util::rfc3339(util::now());
        }
        util::write_status(self.api, GROUP, PLURAL, self.policy, json!(status))?;
        if event {
            self.report(&status);
        }
        Ok(timer)
    }

    fn current_set(&self) -> Option<&Value> {
        let revision = super::deployment::revision(self.deployment);
        let template = self.deployment.pointer("/spec/template")?;
        self.sets.iter().find(|set| {
            revision > 0
                && super::deployment::revision(set) == revision
                && !util::is_deleting(set)
                && set_template(set) == *template
        })
    }

    fn retained(&self, target: &Revision) -> Option<Value> {
        // Re-read the candidate after an intent has been persisted. A set
        // with the same name but a different UID is a different revision.
        let set = self
            .api
            .get_object("apps", "replicasets", self.ns, &target.replica_set)?;
        (!util::is_deleting(&set)
            && util::controlled_by(&set, &util::uid(self.deployment))
            && Revision::for_set(&set) == *target)
            .then(|| set_template(&set))
    }

    fn paused(&self) -> bool {
        self.deployment
            .pointer("/spec/paused")
            .and_then(Value::as_bool)
            == Some(true)
    }

    fn status_is_current(&self) -> bool {
        i(self.deployment, "/status/observedGeneration")
            .is_some_and(|observed| i(self.deployment, "/metadata/generation") == Some(observed))
    }

    fn deadline_exceeded(&self) -> bool {
        util::condition(self.deployment, "Progressing").is_some_and(|c| {
            s(c, "/status") == "False" && s(c, "/reason") == "ProgressDeadlineExceeded"
        })
    }

    fn observe(&self, status: &mut Status, set: &Value) -> Assessment {
        if self.deadline_exceeded() {
            return Assessment::Failed(Failure::ProgressDeadlineExceeded);
        }
        let desired = i(self.deployment, "/spec/replicas").unwrap_or(1);
        let complete = desired > 0
            && util::condition_true(self.deployment, "Available")
            && i(self.deployment, "/status/replicas") == Some(desired)
            && i(self.deployment, "/status/updatedReplicas") == Some(desired)
            && i(self.deployment, "/status/readyReplicas").is_some_and(|ready| ready >= desired)
            && i(self.deployment, "/status/availableReplicas")
                .is_some_and(|ready| ready >= desired);
        let Some(spec) = &self.spec.observation else {
            return if complete {
                Assessment::Healthy
            } else {
                Assessment::Progressing
            };
        };
        if let Some(observation) = &mut status.observation {
            if observation.replicas != desired {
                observation.replicas = desired;
                observation.waiting_for_scale = true;
            }
            if observation.waiting_for_scale {
                let deadline = observation.started_at_ms.saturating_add(spec.window_ms());
                let next = self.now.saturating_add(spec.period_ms());
                if !complete {
                    return if self.now >= deadline {
                        Assessment::Inconclusive("ReplicaChangeDuringObservation")
                    } else {
                        Assessment::Observing(Duration::from_millis(
                            (deadline.min(next) - self.now) as u64,
                        ))
                    };
                }
                if next > deadline {
                    return Assessment::Inconclusive("ReplicaChangeDuringObservation");
                }
                // Give newly ready replicas a full sample interval and keep
                // the original wall-clock deadline for the rollout window.
                observation.waiting_for_scale = false;
                observation.next_sample_ms = next;
            }
        }
        if !complete {
            // Once the observation window starts, bound it even if the
            // Deployment is still adjusting to a separate replica change.
            if let Some(observation) = &status.observation {
                let remaining = observation
                    .started_at_ms
                    .saturating_add(spec.window_ms())
                    .saturating_sub(self.now);
                return if remaining <= 0 {
                    Assessment::Inconclusive("ReadinessLostDuringObservation")
                } else {
                    Assessment::Observing(Duration::from_millis(remaining as u64))
                };
            }
            return Assessment::Progressing;
        }
        let observation = status.observation.get_or_insert_with(|| Observation {
            application: None,
            started_at_ms: self.now,
            next_sample_ms: if spec.application_metrics.is_some() {
                self.now
            } else {
                self.now + spec.period_ms().min(spec.window_ms())
            },
            samples: 0,
            missing_samples: 0,
            replicas: desired,
            waiting_for_scale: false,
        });
        if let Some(config) = &spec.application_metrics {
            if config.needs_baseline()
                && status.last_healthy.is_some()
                && status.last_healthy_counts.is_none()
            {
                return Assessment::Inconclusive("MissingHealthyBaseline");
            }
            return self.observe_application(
                observation,
                spec,
                config,
                set,
                status.last_healthy_counts,
            );
        }
        if self.now < observation.next_sample_ms {
            let remaining = observation
                .next_sample_ms
                .saturating_sub(self.now)
                .min(spec.window_ms());
            return Assessment::Observing(Duration::from_millis(remaining as u64));
        }
        let deadline = observation.started_at_ms.saturating_add(spec.window_ms());
        // A restart that spans scheduled samples cannot prove the rollout
        // stayed healthy during the gap.
        let missed_interval =
            self.now.saturating_sub(observation.next_sample_ms) >= spec.period_ms();
        let sample = self.sample(spec, set, observation.started_at_ms);
        match sample {
            Sample::Breach => return Assessment::Failed(Failure::MetricThresholdExceeded),
            Sample::Missing if spec.on_missing == Missing::Fail => {
                return Assessment::Failed(Failure::TelemetryUnavailable);
            }
            Sample::Missing => {
                observation.missing_samples = observation.missing_samples.saturating_add(1)
            }
            Sample::Pass => observation.samples = observation.samples.saturating_add(1),
        }
        if missed_interval {
            observation.missing_samples = observation.missing_samples.saturating_add(1);
            if spec.on_missing == Missing::Fail {
                return Assessment::Failed(Failure::TelemetryUnavailable);
            }
        }
        if self.now >= deadline {
            return if observation.missing_samples == 0 {
                Assessment::Healthy
            } else {
                Assessment::Inconclusive("TelemetryUnavailable")
            };
        }
        observation.next_sample_ms = (self.now + spec.period_ms()).min(deadline);
        Assessment::Observing(Duration::from_millis(
            (observation.next_sample_ms - self.now) as u64,
        ))
    }

    fn sample(&self, spec: &ObservationSpec, set: &Value, since_ms: i64) -> Sample {
        let Some(obs) = self.api.obs.get() else {
            return Sample::Missing;
        };
        let replicas = i(self.deployment, "/spec/replicas").unwrap_or(1);
        if !(1..=MAX_OBSERVED_PODS as i64).contains(&replicas) {
            return Sample::Missing;
        }
        let pods = util::owned(self.api, "", "pods", self.ns, set);
        let pods: BTreeMap<_, _> = pods
            .iter()
            .filter(|pod| util::is_ready(pod))
            .map(|pod| {
                (
                    s(pod, "/metadata/name"),
                    util::parse_time(s(pod, "/metadata/creationTimestamp"))
                        .map_or(self.now, |t| t.timestamp_millis()),
                )
            })
            .collect();
        if pods.len() != replicas as usize {
            return Sample::Missing;
        }
        let names = pods
            .keys()
            .map(|name| regex::escape(name))
            .collect::<Vec<_>>()
            .join("|");
        let Ok(pod_matcher) = Matcher::new("pod", MatchOp::Re, &names) else {
            return Sample::Missing;
        };
        let matchers = [
            Matcher::eq("__name__", &spec.metric),
            Matcher::eq("namespace", self.ns),
            pod_matcher,
        ];
        let oldest = (self.now - spec.max_sample_age_seconds.clamp(1, 120) * 1000).max(since_ms);
        let Ok(series) = obs.db.select(&matchers, oldest, self.now, 1) else {
            return Sample::Missing;
        };
        let mut covered = BTreeSet::new();
        for series in &series {
            let Some(name) = series
                .labels
                .iter()
                .find(|(name, _)| name == "pod")
                .map(|(_, name)| name.as_str())
            else {
                continue;
            };
            let Some((timestamp, value)) = series.samples.last().copied() else {
                continue;
            };
            if !value.is_finite() || pods.get(name).is_none_or(|start| timestamp < *start) {
                continue;
            }
            if !spec.passes(value) {
                return Sample::Breach;
            }
            covered.insert(name);
        }
        if covered.len() == pods.len() {
            Sample::Pass
        } else {
            Sample::Missing
        }
    }

    fn monitor(&self, status: &mut Status, set: Option<&Value>) -> Requeue {
        if self.paused() {
            if !status.phase.terminal() && status.observation.is_none() {
                status.phase(Phase::Pending, "DeploymentPaused");
            }
            return None;
        }
        if !self.status_is_current() {
            return None;
        }
        let set = set?;
        let current = Revision::for_set(set);
        status.track(Some(current.clone()));
        if status.phase.terminal() {
            if matches!(status.phase, Phase::Failed | Phase::NoKnownGood)
                && status.failure == Some(Failure::ProgressDeadlineExceeded)
                && !self.deadline_exceeded()
            {
                status.failure = None;
                status.observation = None;
            } else {
                return None;
            }
        }
        match self.observe(status, set) {
            Assessment::Progressing => status.phase(Phase::Progressing, "WaitingForAvailability"),
            Assessment::Observing(after) => {
                status.phase(Phase::Observing, "CheckingTelemetry");
                return Some(after);
            }
            Assessment::Healthy => {
                status.mark_healthy(current, self.spec);
                status.phase(Phase::Healthy, "RolloutHealthy");
            }
            Assessment::Inconclusive(reason) => status.phase(Phase::Inconclusive, reason),
            Assessment::Failed(failure) => {
                status.failure = Some(failure);
                if self.spec.mode == Mode::Observe {
                    status.phase(Phase::Failed, failure.reason());
                } else if let Some(target) = status.last_healthy.clone().filter(|target| {
                    target.template_digest != current.template_digest
                        && self.retained(target).is_some()
                }) {
                    // The next reconcile re-reads the Deployment and policy
                    // after this intent is committed, including on restart.
                    status.rollback = Some(Rollback {
                        failed: current,
                        target,
                        failure,
                        requested_at_ms: self.now,
                    });
                    status.phase(Phase::RollbackPending, failure.reason());
                    return Some(Duration::ZERO);
                } else {
                    status.phase(Phase::NoKnownGood, "NoRetainedHealthyRevision");
                }
            }
        }
        None
    }

    fn recover(
        &self,
        status: &mut Status,
        intent: &Rollback,
        set: Option<&Value>,
    ) -> Result<Requeue, ApiError> {
        let live_digest = digest(&self.deployment["spec"]["template"]);
        if live_digest == intent.target.template_digest {
            return Ok(self.verify_recovery(status, intent, set));
        }
        if live_digest != intent.failed.template_digest || status.phase == Phase::VerifyingRollback
        {
            status.rollback = None;
            status.track(None);
            status.phase(Phase::Superseded, "DeploymentTemplateChanged");
            return Ok(Some(Duration::ZERO));
        }
        if self.spec.mode == Mode::Observe
            || self.paused()
            || i(self.deployment, "/spec/replicas") == Some(0)
        {
            status.rollback = None;
            status.phase(Phase::Inconclusive, "RollbackCancelled");
            return Ok(None);
        }
        if self.now.saturating_sub(intent.requested_at_ms) >= INTENT_TIMEOUT_MS {
            status.rollback = None;
            status.phase(Phase::RecoveryFailed, "RollbackWriteTimedOut");
            return Ok(None);
        }
        let Some(set) = set.filter(|_| self.status_is_current()) else {
            return Ok(Some(RETRY));
        };
        if Revision::for_set(set) != intent.failed {
            status.rollback = None;
            status.track(None);
            status.phase(Phase::Superseded, "DeploymentRevisionChanged");
            return Ok(Some(Duration::ZERO));
        }
        if !self.failure_still_confirmed(status, intent, set) {
            status.rollback = None;
            status.phase(Phase::Inconclusive, "FailureNoLongerConfirmed");
            return Ok(None);
        }
        let Some(template) = self.retained(&intent.target) else {
            status.rollback = None;
            status.phase(Phase::NoKnownGood, "NoRetainedHealthyRevision");
            return Ok(None);
        };
        let live_policy = self
            .api
            .get_object(GROUP, PLURAL, self.ns, &util::name(self.policy));
        if live_policy.as_ref().is_none_or(|p| {
            util::uid(p) != util::uid(self.policy)
                || s(p, "/metadata/resourceVersion") != s(self.policy, "/metadata/resourceVersion")
        }) || !self.api.leads()
        {
            return Ok(Some(RETRY));
        }
        // The Deployment we just checked carries the resourceVersion that
        // guards this write, including concurrent edits to its replica count.
        let mut replacement = self.deployment.clone();
        replacement["spec"]["template"] = template;
        match self.api.update_object("apps", "deployments", replacement) {
            Ok(_) => Ok(Some(Duration::ZERO)),
            Err(error) if error.is_conflict() => Ok(Some(RETRY)),
            Err(error) if error.is_forbidden() => {
                status.rollback = None;
                status.phase(Phase::RecoveryFailed, "RollbackWriteForbidden");
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn failure_still_confirmed(&self, status: &Status, intent: &Rollback, set: &Value) -> bool {
        if intent.failure == Failure::ProgressDeadlineExceeded {
            return self.deadline_exceeded();
        }
        let Some((spec, observation)) = self
            .spec
            .observation
            .as_ref()
            .zip(status.observation.as_ref())
        else {
            return false;
        };
        if observation.waiting_for_scale
            || observation.replicas != i(self.deployment, "/spec/replicas").unwrap_or(1)
        {
            return false;
        }
        if spec.application_metrics.is_some() {
            return intent.failure == Failure::MetricThresholdExceeded
                && self.application_failure_current(
                    observation,
                    set,
                    spec,
                    status.last_healthy_counts,
                );
        }
        let sample = self.sample(spec, set, observation.started_at_ms);
        if intent.failure == Failure::MetricThresholdExceeded {
            return matches!(sample, Sample::Breach);
        }
        spec.on_missing == Missing::Fail
            && (matches!(sample, Sample::Missing)
                || self.now.saturating_sub(observation.next_sample_ms) >= spec.period_ms())
    }

    fn verify_recovery(
        &self,
        status: &mut Status,
        intent: &Rollback,
        set: Option<&Value>,
    ) -> Requeue {
        if status.phase != Phase::VerifyingRollback {
            status.observation = None;
            status.phase(Phase::VerifyingRollback, "RestoringHealthyTemplate");
        }
        if !self
            .sets
            .iter()
            .any(|set| !util::is_deleting(set) && util::uid(set) == intent.target.replica_set_uid)
        {
            status.rollback = None;
            status.phase(Phase::RecoveryFailed, "RecoveryRevisionMissing");
            return None;
        }
        if self.paused() || !self.status_is_current() {
            return None;
        }
        let set = set?;
        let revision = Revision::for_set(set);
        if revision.replica_set_uid != intent.target.replica_set_uid {
            status.rollback = None;
            status.phase(Phase::RecoveryFailed, "RecoveryRevisionMissing");
            return None;
        }
        if status.current_revision.as_ref() != Some(&revision) {
            status.observation = None;
            status.current_revision = Some(revision.clone());
        }
        match self.observe(status, set) {
            Assessment::Healthy => {
                status.mark_healthy(revision, self.spec);
                status.rollback = None;
                status.phase(Phase::RolledBack, "HealthyRevisionRestored");
            }
            Assessment::Progressing => {}
            Assessment::Observing(after) => return Some(after),
            Assessment::Inconclusive(reason) => {
                status.rollback = None;
                status.phase(Phase::RecoveryFailed, reason);
            }
            Assessment::Failed(failure) => {
                status.rollback = None;
                status.phase(Phase::RecoveryFailed, failure.reason());
            }
        }
        None
    }

    fn report(&self, status: &Status) {
        let (type_, message) = match status.phase {
            Phase::Pending | Phase::Progressing => return,
            Phase::Observing => (
                "Normal",
                "The new revision reached availability and entered its observation window.",
            ),
            Phase::Healthy => (
                "Normal",
                "The Deployment revision passed rollout monitoring.",
            ),
            Phase::Inconclusive => (
                "Warning",
                "Rollout monitoring could not establish a health or recovery result.",
            ),
            Phase::Failed => (
                "Warning",
                "The Deployment revision failed rollout monitoring.",
            ),
            Phase::NoKnownGood => (
                "Warning",
                "Rollback requires a previously healthy revision whose ReplicaSet is still retained.",
            ),
            Phase::RollbackPending => (
                "Warning",
                "Recorded intent to restore the last healthy Deployment template.",
            ),
            Phase::VerifyingRollback => (
                "Normal",
                "The healthy template has been restored. Waiting for the Deployment to recover.",
            ),
            Phase::RolledBack => (
                "Normal",
                "The restored Deployment revision passed rollout monitoring.",
            ),
            Phase::RecoveryFailed => (
                "Warning",
                "Automatic rollback could not restore a verified healthy Deployment. Operator action is required.",
            ),
            Phase::Superseded => (
                "Normal",
                "A template change superseded the pending rollback.",
            ),
        };
        let event_reason = format!("Rollout{:?}", status.phase);
        let message = format!(
            "{message} Policy {} reported {}.",
            util::name(self.policy),
            status.reason
        );
        util::record_event(
            self.api,
            self.deployment,
            type_,
            &event_reason,
            &message,
            COMPONENT,
        );
    }
}

enum Assessment {
    Progressing,
    Observing(Duration),
    Healthy,
    Inconclusive(&'static str),
    Failed(Failure),
}

enum Sample {
    Pass,
    Breach,
    Missing,
}

fn digest(value: &Value) -> String {
    hex::encode(Sha256::digest(
        serde_json::to_vec(value).unwrap_or_default(),
    ))
}

fn set_template(set: &Value) -> Value {
    util::template_without_label(&set["spec"]["template"], super::deployment::HASH_LABEL)
}

pub(crate) fn render_metrics(api: &ApiState, out: &mut String) {
    let mut counts: BTreeMap<&'static str, usize> = [
        "Pending",
        "Progressing",
        "Observing",
        "Healthy",
        "Inconclusive",
        "Failed",
        "NoKnownGood",
        "RollbackPending",
        "VerifyingRollback",
        "RolledBack",
        "RecoveryFailed",
        "Superseded",
    ]
    .into_iter()
    .map(|phase| (phase, 0))
    .collect();
    for policy in api.store().list(GROUP, PLURAL, None).0 {
        let phase = s(&policy, "/status/phase");
        if let Some(count) = counts.get_mut(if phase.is_empty() { "Pending" } else { phase }) {
            *count += 1;
        }
    }
    out.push_str("# TYPE litek8s_rollout_policies gauge\n");
    for (phase, count) in counts {
        let _ = writeln!(out, "litek8s_rollout_policies{{phase=\"{phase}\"}} {count}");
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::*;

    const NS: &str = "default";
    const NAME: &str = "web";
    const TEMPLATE: &str = "/spec/template/spec/containers/0/image";
    const GOOD: &str = "nginx:1.27";
    const BAD: &str = "registry.invalid/missing:1";
    const NEXT: &str = "nginx:1.28";
    const TEST_SPEC: &str = r#"{"windowSeconds": 2, "samplePeriodSeconds": 1, "metric": "test_latency_seconds", "comparison": "AtMost", "threshold": 1}"#;

    fn api(dir: Option<&Path>) -> ApiState {
        ApiState::open(dir, "127.0.0.1:0".into(), false).unwrap()
    }

    fn setup(api: &ApiState, mode: Option<&str>, observation: Option<Value>) {
        assert!(api.resource(GROUP, PLURAL).is_none());
        api.create_object(
            "apiextensions.k8s.io",
            "customresourcedefinitions",
            None,
            policy_crd(),
        )
        .unwrap();
        let mut policy = json!({"metadata": {"name": NAME}, "spec": {"deploymentName": NAME}});
        if let Some(mode) = mode {
            policy["spec"]["mode"] = json!(mode);
        }
        if let Some(observation) = observation {
            policy["spec"]["observation"] = observation;
        }
        api.create_object(GROUP, PLURAL, Some(NS), policy).unwrap();
        api.create_object("apps", "deployments", Some(NS), json!({
            "metadata": {"name": NAME, "annotations": {"rollouts.litek8s.dev/policy": NAME}},
            "spec": {
                "replicas": 2,
                "strategy": {"type": "RollingUpdate", "rollingUpdate": {"maxSurge": 1, "maxUnavailable": 0}},
                "progressDeadlineSeconds": 10,
                "selector": {"matchLabels": {"app": NAME}},
                "template": {"metadata": {"labels": {"app": NAME}}, "spec": {"containers": [{"name": NAME, "image": GOOD}]}},
            },
        })).unwrap();
    }

    fn deployment(api: &ApiState) -> Value {
        api.get_object("apps", "deployments", NS, NAME).unwrap()
    }

    fn policy(api: &ApiState) -> Value {
        api.get_object(GROUP, PLURAL, NS, NAME).unwrap()
    }

    fn status(api: &ApiState) -> Status {
        serde_json::from_value(policy(api)["status"].clone()).unwrap()
    }

    fn tick(api: &ApiState) -> Requeue {
        reconcile(api, NS, NAME).unwrap()
    }

    fn change_image(api: &ApiState, image: &str) {
        let mut d = deployment(api);
        *d.pointer_mut(TEMPLATE).unwrap() = json!(image);
        api.update_object("apps", "deployments", d).unwrap();
    }

    fn sync_deployment(api: &ApiState) {
        super::super::deployment::reconcile(api, NS, NAME).unwrap();
    }

    fn complete(api: &ApiState) {
        for _ in 0..4 {
            sync_deployment(api);
            for mut set in api.store().list("apps", "replicasets", Some(NS)).0 {
                let desired = set["spec"]["replicas"].clone();
                set["status"] = json!({"replicas": desired, "readyReplicas": desired, "availableReplicas": desired});
                api.update_status("apps", "replicasets", set).unwrap();
            }
        }
        sync_deployment(api);
        assert_eq!(
            s(
                util::condition(&deployment(api), "Progressing").unwrap(),
                "/reason"
            ),
            "NewReplicaSetAvailable"
        );
    }

    fn stall(api: &ApiState) {
        change_image(api, BAD);
        sync_deployment(api);
        let d = deployment(api);
        assert_eq!(
            i(&d, "/status/availableReplicas"),
            i(&d, "/spec/replicas"),
            "old replicas remain available"
        );
        let total: i64 = api
            .store()
            .list("apps", "replicasets", Some(NS))
            .0
            .iter()
            .filter_map(|rs| i(rs, "/spec/replicas"))
            .sum();
        assert_eq!(total, 3, "the Deployment owns the surge budget");
        exceed_deadline(api, d);
    }

    fn exceed_deadline(api: &ApiState, mut d: Value) {
        let progressing = d["status"]["conditions"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|c| c["type"] == "Progressing")
            .unwrap();
        progressing["lastUpdateTime"] =
            json!(util::rfc3339(util::now() - chrono::Duration::seconds(11)));
        api.update_status("apps", "deployments", d).unwrap();
        sync_deployment(api);
        assert_eq!(
            s(
                util::condition(&deployment(api), "Progressing").unwrap(),
                "/reason"
            ),
            "ProgressDeadlineExceeded"
        );
    }

    fn events(api: &ApiState, reason: &str) -> usize {
        api.store()
            .list("", "events", Some(NS))
            .0
            .iter()
            .filter(|e| s(e, "/source/component") == COMPONENT && s(e, "/reason") == reason)
            .count()
    }

    #[test]
    fn observation_is_default_preserves_budget_and_deduplicates_events() {
        let api = api(None);
        setup(&api, None, None);
        complete(&api);
        assert_eq!(tick(&api), None);
        assert_eq!(status(&api).phase, Phase::Healthy);
        stall(&api);
        for _ in 0..3 {
            assert_eq!(tick(&api), None);
            assert_eq!(status(&api).phase, Phase::Failed);
        }
        assert_eq!(events(&api, "RolloutFailed"), 1);
        assert_eq!(s(&deployment(&api), TEMPLATE), BAD);
        let mut out = String::new();
        render_metrics(&api, &mut out);
        assert!(out.contains("litek8s_rollout_policies{phase=\"Failed\"} 1"));
    }

    #[test]
    fn rollback_survives_restart_and_preserves_replicas() {
        let dir = tempfile::tempdir().unwrap();
        let open = || api(Some(dir.path()));
        let mut api = open();
        setup(&api, Some("AutomaticRollback"), None);
        complete(&api);
        tick(&api);
        stall(&api);
        assert_eq!(tick(&api), Some(Duration::ZERO));
        let rollback = status(&api).rollback.unwrap();
        assert_eq!(status(&api).phase, Phase::RollbackPending);
        assert_eq!(
            s(&deployment(&api), TEMPLATE),
            BAD,
            "persist intent before changing the Deployment"
        );
        let mut d = deployment(&api);
        d["spec"]["replicas"] = json!(3);
        api.update_object("apps", "deployments", d).unwrap();
        drop(api);
        api = open();
        assert_eq!(
            tick(&api),
            Some(RETRY),
            "last status predates the new replica count"
        );
        sync_deployment(&api);
        assert_eq!(tick(&api), Some(Duration::ZERO));
        assert_eq!(s(&deployment(&api), TEMPLATE), GOOD);
        assert_eq!(i(&deployment(&api), "/spec/replicas"), Some(3));
        drop(api);
        api = open();
        tick(&api);
        assert_eq!(status(&api).phase, Phase::VerifyingRollback);
        complete(&api);
        tick(&api);
        assert_eq!(status(&api).phase, Phase::RolledBack);
        let new_baseline = status(&api).last_healthy.unwrap();
        assert_eq!(
            new_baseline.replica_set_uid,
            rollback.target.replica_set_uid
        );
        assert!(new_baseline.revision > rollback.failed.revision);
        assert_eq!(events(&api, "RolloutRollbackPending"), 1);
        assert_eq!(events(&api, "RolloutVerifyingRollback"), 1);
        assert_eq!(events(&api, "RolloutRolledBack"), 1);
    }

    #[test]
    fn automatic_rollback_requires_retained_history() {
        let api = api(None);
        setup(&api, Some("AutomaticRollback"), None);
        complete(&api);
        tick(&api);
        stall(&api);
        tick(&api);
        let target = status(&api).last_healthy.unwrap();
        api.delete_named("apps", "replicasets", NS, &target.replica_set)
            .unwrap();
        assert_eq!(tick(&api), None);
        assert_eq!(status(&api).phase, Phase::NoKnownGood);
        assert_eq!(s(&deployment(&api), TEMPLATE), BAD);
    }

    #[test]
    fn unsuccessful_rollback_stops_at_a_failed_recovery() {
        let api = api(None);
        setup(&api, Some("AutomaticRollback"), None);
        complete(&api);
        tick(&api);
        stall(&api);
        tick(&api);
        let target = status(&api).last_healthy.unwrap();
        tick(&api);
        let mut set = api
            .get_object("apps", "replicasets", NS, &target.replica_set)
            .unwrap();
        set["status"] = json!({"replicas": 2, "readyReplicas": 0, "availableReplicas": 0});
        api.update_status("apps", "replicasets", set).unwrap();
        sync_deployment(&api);
        tick(&api);
        assert_eq!(status(&api).phase, Phase::VerifyingRollback);
        exceed_deadline(&api, deployment(&api));
        tick(&api);
        assert_eq!(status(&api).phase, Phase::RecoveryFailed);
        assert!(status(&api).rollback.is_none());
        assert_eq!(events(&api, "RolloutRecoveryFailed"), 1);
        assert_eq!(s(&deployment(&api), TEMPLATE), GOOD);
    }

    #[test]
    fn a_concurrent_deployment_update_supersedes_pending_rollback() {
        let api = api(None);
        setup(&api, Some("AutomaticRollback"), None);
        complete(&api);
        tick(&api);
        stall(&api);
        tick(&api);
        let snapshot = deployment(&api);
        let policy = policy(&api);
        let spec = serde_json::from_value(policy["spec"].clone()).unwrap();
        let old = Review {
            job: &application::Slot::default(),
            api: &api,
            ns: NS,
            deployment: &snapshot,
            policy: &policy,
            spec: &spec,
            sets: util::owned(&api, "apps", "replicasets", NS, &snapshot),
            now: tsdb::now_ms(),
        };
        change_image(&api, NEXT);
        assert_eq!(
            old.reconcile().unwrap(),
            Some(RETRY),
            "a stale template write must conflict"
        );
        assert_eq!(s(&deployment(&api), TEMPLATE), NEXT);
        tick(&api);
        assert_eq!(status(&api).phase, Phase::Superseded);
        assert!(status(&api).rollback.is_none());
    }

    #[test]
    fn missing_telemetry_is_inconclusive_by_default() {
        let api = api(None);
        setup(
            &api,
            Some("AutomaticRollback"),
            Some(serde_json::from_str(TEST_SPEC).unwrap()),
        );
        complete(&api);
        let now = tsdb::now_ms();
        assert_eq!(reconcile_at(&api, NS, NAME, now).unwrap(), Some(RETRY));
        assert_eq!(status(&api).phase, Phase::Observing);
        assert_eq!(
            reconcile_at(&api, NS, NAME, now + 1000).unwrap(),
            Some(RETRY)
        );
        assert_eq!(reconcile_at(&api, NS, NAME, now + 2000).unwrap(), None);
        assert_eq!(status(&api).phase, Phase::Inconclusive);
        assert!(status(&api).last_healthy.is_none());
        assert_eq!(s(&deployment(&api), TEMPLATE), GOOD);

        let mut policy = policy(&api);
        policy["spec"]["observation"]["onMissing"] = json!("Fail");
        api.update_object(GROUP, PLURAL, policy).unwrap();
        assert_eq!(
            reconcile_at(&api, NS, NAME, now + 3000).unwrap(),
            Some(RETRY)
        );
        assert_eq!(reconcile_at(&api, NS, NAME, now + 4000).unwrap(), None);
        assert_eq!(status(&api).phase, Phase::NoKnownGood);
        assert_eq!(status(&api).failure, Some(Failure::TelemetryUnavailable));
    }

    #[test]
    fn bounded_observation_uses_fresh_owned_pod_samples() {
        let api = api(None);
        setup(&api, None, Some(serde_json::from_str(TEST_SPEC).unwrap()));
        complete(&api);
        let obs = Arc::new(crate::obs::server::Obs::open(Default::default()).unwrap());
        assert!(api.obs.set(obs.clone()).is_ok());
        let set = util::owned(&api, "apps", "replicasets", NS, &deployment(&api))
            .pop()
            .unwrap();
        for name in ["pod-a", "pod-b"] {
            let mut pod = util::pod_from_template(&set["spec"]["template"], &set, &[]);
            pod["metadata"]["name"] = json!(name);
            let mut pod = api.create_object("", "pods", Some(NS), pod).unwrap();
            pod["status"] =
                json!({"phase": "Running", "conditions": [{"type": "Ready", "status": "True"}]});
            api.update_status("", "pods", pod).unwrap();
        }
        let now = tsdb::now_ms();
        for (source, delay, pods) in [
            ("a", -100, vec!["pod-a", "pod-b"]),
            ("a", 1000, vec!["pod-a", "pod-b", "unowned"]),
            ("a", 2000, vec!["pod-a", "pod-b"]),
        ] {
            let samples = pods
                .into_iter()
                .map(|pod| {
                    let value = if pod == "unowned" || delay < 0 {
                        99.0
                    } else {
                        0.5
                    };
                    (
                        vec![
                            ("__name__".into(), "test_latency_seconds".into()),
                            ("namespace".into(), NS.into()),
                            ("pod".into(), pod.into()),
                        ],
                        value,
                    )
                })
                .collect();
            obs.db.append(source, now + delay, samples).unwrap();
        }
        reconcile_at(&api, NS, NAME, now).unwrap();
        reconcile_at(&api, NS, NAME, now + 1000).unwrap();
        reconcile_at(&api, NS, NAME, now + 2000).unwrap();
        assert_eq!(status(&api).phase, Phase::Healthy);
        assert_eq!(status(&api).observation.unwrap().samples, 2);
    }

    #[test]
    fn scaling_during_observation_does_not_count_as_missing_telemetry() {
        let api = api(None);
        setup(
            &api,
            Some("AutomaticRollback"),
            Some(json!({
                "windowSeconds": 10, "samplePeriodSeconds": 1,
                "metric": "test_latency_seconds", "comparison": "AtMost", "threshold": 1, "onMissing": "Fail"
            })),
        );
        complete(&api);
        let now = tsdb::now_ms();
        reconcile_at(&api, NS, NAME, now).unwrap();

        let mut scaled = deployment(&api);
        scaled["spec"]["replicas"] = json!(3);
        api.update_object("apps", "deployments", scaled).unwrap();
        sync_deployment(&api);
        reconcile_at(&api, NS, NAME, now + 1_500).unwrap();
        assert!(status(&api).observation.unwrap().waiting_for_scale);

        complete(&api);
        reconcile_at(&api, NS, NAME, now + 4_000).unwrap();
        let status = status(&api);
        assert_eq!(status.phase, Phase::Observing);
        assert!(status.rollback.is_none());
        let observation = status.observation.unwrap();
        assert_eq!(observation.missing_samples, 0);
        assert_eq!(observation.next_sample_ms, now + 5_000);
    }

    #[test]
    fn upgrade_extends_only_the_old_builtin_observation_schema_once() {
        let api = api(None);
        let mut old = policy_crd();
        let path = "/spec/versions/0/schema/openAPIV3Schema/properties/spec/properties/observation/properties";
        old.pointer_mut(path)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("applicationMetrics");
        let group = "apiextensions.k8s.io";
        let resource = "customresourcedefinitions";
        api.create_object(group, resource, None, old).unwrap();
        let read = || {
            api.get_object(group, resource, "", &format!("{PLURAL}.{GROUP}"))
                .unwrap()
        };
        upgrade_schema(&api).unwrap();
        let updated = read();
        assert_eq!(
            updated.pointer(path).unwrap()["applicationMetrics"],
            application::schema()
        );
        upgrade_schema(&api).unwrap();
        assert_eq!(updated, read());
        let mut prev = updated;
        let properties = prev.pointer_mut(path).unwrap()["applicationMetrics"]["properties"]
            .as_object_mut()
            .unwrap();
        properties.remove("maxFailureRateIncrease");
        api.update_object(group, resource, prev).unwrap();
        upgrade_schema(&api).unwrap();
        assert_eq!(
            read().pointer(path).unwrap()["applicationMetrics"],
            application::schema()
        );
        let mut custom = read();
        let properties = custom.pointer_mut(path).unwrap()["applicationMetrics"]["properties"]
            .as_object_mut()
            .unwrap();
        properties.remove("maxFailureRateIncrease");
        properties.remove("bucketLe");
        api.update_object(group, resource, custom).unwrap();
        let custom = read();
        upgrade_schema(&api).unwrap();
        assert_eq!(custom, read());
    }

    #[test]
    fn policy_schema_rejects_an_unbounded_observation_or_unknown_mode() {
        let api = api(None);
        api.create_object(
            "apiextensions.k8s.io",
            "customresourcedefinitions",
            None,
            policy_crd(),
        )
        .unwrap();
        let invalid = |name: &str, spec: Value| {
            api.create_object(
                GROUP,
                PLURAL,
                Some(NS),
                json!({"metadata": {"name": name}, "spec": spec}),
            )
            .unwrap_err()
        };
        assert_eq!(
            invalid("mode", json!({"deploymentName": NAME, "mode": "Invalid"})).reason,
            "Invalid"
        );
        let mut observation: Value = serde_json::from_str(TEST_SPEC).unwrap();
        for (name, interval) in [("zero", 0), ("negative", -1), ("large", 3601)] {
            observation["applicationMetrics"] = json!({"intervalSeconds":interval});
            assert_eq!(
                invalid(
                    name,
                    json!({"deploymentName":NAME, "observation":observation})
                )
                .reason,
                "Invalid"
            );
        }
        observation
            .as_object_mut()
            .unwrap()
            .remove("applicationMetrics");
        observation["windowSeconds"] = json!(3601);
        assert_eq!(
            invalid(
                "window",
                json!({"deploymentName": NAME, "observation": observation})
            )
            .reason,
            "Invalid"
        );
    }
}
