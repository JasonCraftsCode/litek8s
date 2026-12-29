//! Resource metrics and scaling behavior for autoscaling/v2.

use std::collections::{HashMap, VecDeque};

use serde_json::{Value, json};

use super::super::util;
use super::adapter;
use super::metrics::{PodSamples, Sample};
use crate::kube::{quantity, resources};

const CPU_INITIALIZATION_MS: i64 = 5 * 60 * 1000;
const CPU_READINESS_DELAY_MS: i64 = 30 * 1000;
const DOWNSCALE_STABILIZATION_SECONDS: i64 = 300;
const HISTORY_MS: i64 = 3600 * 1000;

pub(super) struct Recommendation {
    pub(super) replicas: i64,
    pub(super) metric: Value,
}

fn container_specs(pod: &Value) -> impl Iterator<Item = &Value> {
    let array = |field: &str| pod["spec"][field].as_array().into_iter().flatten();
    array("containers").chain(array("initContainers").filter(|c| c["restartPolicy"] == "Always"))
}

fn sample_usable(pod: &Value, container: &str, sample: &Sample, now: i64, max_age: i64) -> bool {
    let timestamp = sample.timestamp;
    let created = util::parse_time(util::s(pod, "/metadata/creationTimestamp"))
        .map_or(0, |t| t.timestamp_millis());
    let window_start = timestamp.saturating_sub(sample.window);
    if !(now - max_age..=now + 5_000).contains(&timestamp)
        || !(1..=max_age).contains(&sample.window)
        || window_start < created
    {
        return false;
    }
    let states = |field: &str| pod["status"][field].as_array().into_iter().flatten();
    let Some(status) = states("containerStatuses")
        .chain(states("initContainerStatuses"))
        .find(|status| status["name"] == container)
    else {
        return true;
    };
    // A fresh timestamp can still describe the previous container, or a CPU
    // rate measured across a restart. The built-in memory sample uses that window too.
    let state = &status["state"];
    state.get("waiting").is_none()
        && state.get("terminated").is_none()
        && util::parse_time(util::s(state, "/running/startedAt")).is_none_or(|started| {
            // Pod status normally truncates startedAt to whole seconds.
            // A sample taken within that second might precede the restart.
            let precision_ms = if started.timestamp_subsec_nanos() == 0 {
                1000
            } else {
                1
            };
            window_start >= started.timestamp_millis() + precision_ms
        })
}

fn cpu_ready(pod: &Value, sample: &Sample, now: i64) -> bool {
    let Some(ready) = util::condition(pod, "Ready") else {
        return false;
    };
    let Some(start) =
        util::parse_time(util::s(pod, "/status/startTime")).map(|t| t.timestamp_millis())
    else {
        return false;
    };
    let Some(transition) =
        util::parse_time(util::s(ready, "/lastTransitionTime")).map(|t| t.timestamp_millis())
    else {
        return false;
    };
    if now - start < CPU_INITIALIZATION_MS {
        ready["status"] == "True" && sample.timestamp.saturating_sub(sample.window) >= transition
    } else {
        ready["status"] == "True" || transition >= start + CPU_READINESS_DELAY_MS
    }
}

// A Pod budget opts whole-Pod utilization into PodRequests accounting,
// including overhead and the init peak for resources outside the budget.
fn pod_request(spec: &Value, resource: &str, pod: &str) -> Option<Result<f64, String>> {
    let requests = spec["resources"]["requests"].as_object()?;
    if !requests.keys().any(|key| {
        matches!(key.as_str(), "cpu" | "memory") || key.starts_with("hugepages-")
    }) {
        return None;
    }
    let amount = resources::request_nanos(spec, resource);
    // Preserve the distinction between an explicit zero and a missing key.
    if amount == 0
        && !requests.contains_key(resource)
        && spec["overhead"].get(resource).is_none()
        && resources::container_request_peak(spec.as_object()?, resource).is_none()
    {
        return Some(Err(format!("missing pod-level request for {resource} in Pod {pod}")));
    }
    Some(Ok(resources::milli_units(amount) as f64))
}

fn sum_requests<'a>(
    containers: impl Iterator<Item = &'a Value>,
    resource: &str,
    pod: &str,
) -> Result<f64, String> {
    let mut total = 0.0;
    for container in containers {
        let request =
            quantity::nonnegative_milli_value(&container["resources"]["requests"][resource])
                .ok_or_else(|| {
                    format!(
                        "missing {resource} request for container {} in Pod {pod}",
                        container["name"].as_str().unwrap_or_default()
                    )
                })?;
        total += request as f64;
    }
    Ok(total)
}

fn tolerance(object: &Value, direction: &str) -> f64 {
    quantity::milli_of(&object["spec"]["behavior"][direction]["tolerance"])
        .map_or(0.1, |t| t as f64 / 1000.0)
}

fn within_tolerance(hpa: &Value, ratio: f64) -> bool {
    (1.0 - tolerance(hpa, "scaleDown")..=1.0 + tolerance(hpa, "scaleUp")).contains(&ratio)
}

pub(super) struct ReplicaCounts {
    pub(super) desired: i64,
    pub(super) observed: i64,
}

pub(super) fn adapter_recommendation(
    hpa: &Value,
    metric: &Value,
    pods: &[Value],
    items: &[Value],
    scale: ReplicaCounts,
    now: i64,
) -> anyhow::Result<Recommendation> {
    use anyhow::{Context, bail, ensure};

    let key = super::api::metric_key(metric).context("unsupported metric type")?;
    let source = &metric[key];
    let name = util::s(source, "/metric/name");
    let namespace = util::s(hpa, "/metadata/namespace");
    let average = source["target"]["type"] == "AverageValue";
    let field = if average { "averageValue" } else { "value" };
    let target = quantity::nonnegative_milli_value(&source["target"][field])
        .filter(|n| *n > 0)
        .context("invalid adapter metric target")?;
    let current = scale.desired;

    ensure!(!items.is_empty(), "no series returned for metric {name}");
    let (replicas, measured) = match key {
        "pods" => pod_metric_replicas(hpa, pods, items, name, target, current, now)?,
        "object" | "external" => {
            if key == "object" {
                let object = &source["describedObject"];
                let is_namespace =
                    object["kind"] == "Namespace" && !util::s(object, "/apiVersion").contains('/');
                let [item] = items else {
                    bail!("expected exactly one object metric")
                };
                let reference = &item["describedObject"];
                ensure!(
                    reference["kind"] == object["kind"],
                    "unexpected described object kind"
                );
                if is_namespace {
                    ensure!(
                        reference["name"] == namespace,
                        "unexpected described namespace"
                    );
                } else {
                    ensure!(
                        reference["name"] == object["name"] && reference["namespace"] == namespace,
                        "unexpected described object"
                    );
                }
            }
            let mut total = 0i64;
            for item in items {
                total = total
                    .checked_add(adapter::value(item, name, now)?.1)
                    .context("adapter metric sum overflows")?;
            }
            if average {
                // The observed Scale replica count is the divisor for the
                // tolerance check and reported average. Demand is a total.
                let observed = scale.observed;
                let ratio = total as f64 / target as f64;
                let replicas = if observed > 0 && within_tolerance(hpa, ratio / observed as f64) {
                    observed
                } else {
                    ratio.ceil() as i64
                };
                let count = observed.max(1);
                let measured = total / count + i64::from(total % count != 0);
                (replicas, measured)
            } else {
                let ratio = total as f64 / target as f64;
                let replicas = if within_tolerance(hpa, ratio) {
                    current
                } else {
                    ensure!(!pods.is_empty(), "no Pods match the scale selector");
                    let ready = pods
                        .iter()
                        .filter(|pod| {
                            util::is_active(pod)
                                && util::phase(pod) == "Running"
                                && util::condition(pod, "Ready")
                                    .is_some_and(|c| c["status"] == "True")
                        })
                        .count();
                    (ratio * ready as f64).ceil() as i64
                };
                (replicas, total)
            }
        }
        _ => bail!("unsupported adapter metric type"),
    };
    let mut status = json!({"type": metric["type"], key: {
        "metric": source["metric"],
        "current": {field: format!("{measured}m")},
    }});
    if key == "object" {
        status[key]["describedObject"] = source["describedObject"].clone();
    }
    Ok(Recommendation {
        replicas,
        metric: status,
    })
}

fn pod_metric_replicas(
    hpa: &Value,
    pods: &[Value],
    items: &[Value],
    metric_name: &str,
    target: i64,
    current: i64,
    now: i64,
) -> anyhow::Result<(i64, i64)> {
    use anyhow::{Context, ensure};
    let namespace = util::s(hpa, "/metadata/namespace");
    let mut by_name = HashMap::new();
    let mut pending = 0;
    for pod in pods.iter().filter(|p| util::is_active(p)) {
        if util::phase(pod) == "Pending" {
            pending += 1;
        } else {
            by_name.insert(util::s(pod, "/metadata/name"), (pod, false));
        }
    }
    let mut measured = 0;
    let mut total = 0i128;
    for item in items {
        let reference = &item["describedObject"];
        let name = reference["name"]
            .as_str()
            .filter(|name| crate::kube::cel::lib::is_dns1123_subdomain(name).is_empty())
            .context("the adapter returned a Pod metric without a valid describedObject.name")?;
        let Some((pod, seen)) = by_name.get_mut(name) else {
            continue;
        };
        ensure!(
            !*seen,
            "the adapter returned duplicate metrics for Pod {name}"
        );
        *seen = true;
        ensure!(
            reference["kind"] == "Pod" && reference["namespace"] == namespace,
            "the adapter returned an invalid reference for Pod {name}"
        );
        let (timestamp, value) = adapter::value(item, metric_name, now)
            .with_context(|| format!("invalid sample for Pod {name}"))?;
        let created = util::parse_time(util::s(pod, "/metadata/creationTimestamp"));
        if created.is_none_or(|created| timestamp >= created.timestamp_millis()) {
            measured += 1;
            total += i128::from(value);
        }
    }
    let missing = by_name.len() as i64 - measured;
    ensure!(measured > 0, "no recent metrics for eligible Pods");
    let usage =
        i64::try_from(total / i128::from(measured)).context("Pod metric average overflow")?;
    let ratio = usage as f64 / target as f64;
    if within_tolerance(hpa, ratio) || (ratio < 1.0 && measured + missing + pending < current) {
        return Ok((current, usage));
    }
    let mut counted = measured + missing;
    if ratio < 1.0 {
        total += i128::from(missing) * i128::from(target);
    } else {
        counted += pending;
    }
    let adjusted = (total / i128::from(counted)) as f64 / target as f64;
    let proposed = (adjusted * counted as f64).ceil() as i64;
    if within_tolerance(hpa, adjusted)
        || (ratio < 1.0 && (adjusted >= 1.0 || proposed > current))
        || (ratio > 1.0 && (adjusted <= 1.0 || proposed < current))
    {
        Ok((current, usage))
    } else {
        Ok((proposed, usage))
    }
}

pub(super) fn recommendation(
    hpa: &Value,
    metric: &Value,
    pods: &[Value],
    metrics: &PodSamples,
    current: i64,
    now: i64,
    max_age: i64,
) -> Result<Recommendation, String> {
    let (key, container) = match metric["type"].as_str() {
        Some("Resource") => ("resource", None),
        Some("ContainerResource") => {
            let name = metric["containerResource"]["container"]
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or("ContainerResource metrics require a container name")?;
            ("containerResource", Some(name))
        }
        _ => return Err("the controller supports CPU and memory resource metrics".into()),
    };
    let source = &metric[key];
    let resource = source["name"].as_str().unwrap_or_default();
    if !matches!(resource, "cpu" | "memory") {
        return Err("the controller supports CPU and memory resource metrics".into());
    }
    let utilization = match source["target"]["type"].as_str() {
        Some("Utilization") => true,
        Some("AverageValue") => false,
        _ => return Err("resource metrics require a Utilization or AverageValue target".into()),
    };
    let target = if utilization {
        source["target"]["averageUtilization"]
            .as_f64()
            .filter(|v| *v > 0.0)
    } else {
        quantity::nonnegative_milli_value(&source["target"]["averageValue"])
            .filter(|v| *v > 0)
            .map(|v| v as f64)
    }
    .ok_or_else(|| format!("invalid {resource} target"))?;
    let mut ready = 0;
    let mut total_usage = 0.0;
    let mut total_request = 0.0;
    let mut missing = Vec::new();
    let mut unready = Vec::new();
    for pod in pods.iter().filter(|p| util::is_active(p)) {
        let name = util::s(pod, "/metadata/name");
        let containers =
            || container_specs(pod).filter(|c| container.is_none_or(|n| c["name"] == n));
        if containers().next().is_none() {
            return Err(format!(
                "no eligible containers for {resource} in Pod {name}"
            ));
        }
        let request = if !utilization {
            1.0
        } else if container.is_none()
            && let Some(request) = pod_request(&pod["spec"], resource, name)
        {
            request?
        } else {
            sum_requests(containers(), resource, name)?
        };
        if util::phase(pod) == "Pending" {
            unready.push(request);
            continue;
        }
        let Some(pod_metrics) = metrics.get(name) else {
            missing.push(request);
            continue;
        };
        let mut usage = 0.0;
        let mut present = true;
        let mut ready_for_cpu = true;
        for c in containers() {
            let container = c["name"].as_str().unwrap_or_default();
            let Some(sample) = pod_metrics
                .get(container)
                .filter(|s| sample_usable(pod, container, s, now, max_age))
            else {
                present = false;
                break;
            };
            let measurement = if resource == "cpu" {
                sample.cpu
            } else {
                sample.memory
            };
            let Some(measurement) = measurement else {
                present = false;
                break;
            };
            usage += measurement;
            ready_for_cpu &= resource != "cpu" || cpu_ready(pod, sample, now);
        }
        if !present {
            missing.push(request);
        } else if !ready_for_cpu {
            unready.push(request);
        } else {
            ready += 1;
            total_usage += usage;
            total_request += request;
        }
    }
    if ready == 0 {
        return Err(format!("no recent {resource} metrics for eligible Pods"));
    }
    if total_request == 0.0 {
        return Err(format!(
            "no positive {resource} requests for Pods with metrics"
        ));
    }
    let average = (total_usage / ready as f64).floor();
    let shown = if resource == "memory" && average % 1000.0 == 0.0 {
        crate::obs::resource_metrics::memory_quantity(average / 1000.0)
    } else {
        format!("{}m", average as i128)
    };
    let mut current_metric = json!({"averageValue": shown});
    let measure = |usage: f64, request: f64| {
        if utilization {
            (usage * 100.0 / request).floor()
        } else {
            (usage / request).floor()
        }
    };
    let measured = measure(total_usage, total_request);
    if utilization {
        current_metric["averageUtilization"] = json!(measured as i32);
    }
    let ratio = measured / target;
    let observed = ready + missing.len() as i64 + unready.len() as i64;
    let desired = if within_tolerance(hpa, ratio) || (ratio < 1.0 && observed < current) {
        current
    } else {
        let mut adjusted_count = ready + missing.len() as i64;
        total_request += missing.iter().sum::<f64>();
        if ratio < 1.0 {
            // Treat a Pod missing data as using at least its full request
            // when considering downscale. Raw targets use the target value.
            let fallback = if utilization {
                target.max(100.0) / 100.0
            } else {
                target
            };
            total_usage += missing.iter().sum::<f64>() * fallback;
        } else {
            // Missing and initializing Pods contribute zero during scale-up.
            total_request += unready.iter().sum::<f64>();
            adjusted_count += unready.len() as i64;
        }
        let adjusted = measure(total_usage, total_request) / target;
        let proposed = (adjusted * adjusted_count as f64).ceil() as i64;
        if within_tolerance(hpa, adjusted)
            || (ratio < 1.0 && (adjusted >= 1.0 || proposed > current))
            || (ratio > 1.0 && (adjusted <= 1.0 || proposed < current))
        {
            current
        } else {
            proposed
        }
    };
    let mut status =
        json!({"type": metric["type"], key: {"name": resource, "current": current_metric}});
    if let Some(container) = container {
        status[key]["container"] = json!(container);
    }
    Ok(Recommendation {
        replicas: desired,
        metric: status,
    })
}

#[derive(Default)]
pub(super) struct History {
    recommendations: VecDeque<(i64, i64)>,
    changes: VecDeque<(i64, i64)>,
    /// The prior leader's last scale, when its per-policy history is unknown.
    last_scale_at_start: Option<i64>,
}

impl History {
    pub(super) fn start(hpa: &Value, now: i64, current: i64) -> Self {
        let last_scale_at_start =
            util::parse_time(util::s(hpa, "/status/lastScaleTime")).map(|t| t.timestamp_millis());
        Self {
            recommendations: VecDeque::from([(now, current)]),
            changes: VecDeque::new(),
            last_scale_at_start,
        }
    }

    pub(super) fn record_scale(&mut self, now: i64, delta: i64) {
        self.changes.push_back((now, delta));
    }

    pub(super) fn normalize(
        &mut self,
        hpa: &Value,
        current: i64,
        desired: i64,
        now: i64,
    ) -> (i64, &'static str) {
        self.recommendations
            .retain(|(at, _)| *at > now - HISTORY_MS);
        self.changes.retain(|(at, _)| *at > now - HISTORY_MS);
        let min = hpa["spec"]["minReplicas"].as_i64().unwrap_or(1);
        let max = hpa["spec"]["maxReplicas"]
            .as_i64()
            .unwrap_or(current)
            .max(min);
        let behavior = &hpa["spec"]["behavior"];
        if behavior.is_null() {
            return self.normalize_legacy(current, desired, now, min, max);
        }
        let up = &behavior["scaleUp"];
        let down = &behavior["scaleDown"];
        let up_since = now - up["stabilizationWindowSeconds"].as_i64().unwrap_or(0) * 1000;
        let down_since = now
            - down["stabilizationWindowSeconds"]
                .as_i64()
                .unwrap_or(DOWNSCALE_STABILIZATION_SECONDS)
                * 1000;
        let mut up_goal = desired;
        let mut down_goal = desired;
        for (time, replicas) in &self.recommendations {
            if *time > up_since {
                up_goal = up_goal.min(*replicas);
            }
            if *time > down_since {
                down_goal = down_goal.max(*replicas);
            }
        }
        self.recommendations.push_back((now, desired));
        // Stabilization can slow a change, never reverse it.
        let stabilized = if desired > current {
            up_goal.max(current)
        } else {
            down_goal.min(current)
        };
        let is_up = stabilized > current;
        let rule = if is_up { up } else { down };
        let limited = if stabilized == current {
            current
        } else {
            let limit = self.limit(rule, current, is_up, now);
            if is_up {
                stabilized.min(limit)
            } else {
                stabilized.max(limit)
            }
        };
        if limited < min {
            (min, "TooFewReplicas")
        } else if limited > max {
            (max, "TooManyReplicas")
        } else if stabilized != desired {
            (
                limited,
                if desired > current {
                    "ScaleUpStabilized"
                } else {
                    "ScaleDownStabilized"
                },
            )
        } else if limited != stabilized {
            (
                limited,
                if is_up {
                    "ScaleUpLimit"
                } else {
                    "ScaleDownLimit"
                },
            )
        } else {
            (limited, "DesiredWithinRange")
        }
    }

    fn normalize_legacy(
        &mut self,
        current: i64,
        desired: i64,
        now: i64,
        min: i64,
        max: i64,
    ) -> (i64, &'static str) {
        let cutoff = now - DOWNSCALE_STABILIZATION_SECONDS * 1000;
        let stabilized = self
            .recommendations
            .iter()
            .filter(|(at, _)| *at >= cutoff)
            .map(|(_, replicas)| *replicas)
            .fold(desired, i64::max);
        self.recommendations.push_back((now, desired));
        let ceiling = current.saturating_mul(2).max(4);
        if stabilized < min {
            (min, "TooFewReplicas")
        } else if stabilized > max.min(ceiling) {
            if ceiling < max {
                (ceiling, "ScaleUpLimit")
            } else {
                (max, "TooManyReplicas")
            }
        } else if stabilized != desired {
            (stabilized, "ScaleDownStabilized")
        } else {
            (stabilized, "DesiredWithinRange")
        }
    }

    fn limit(&self, rule: &Value, current: i64, up: bool, now: i64) -> i64 {
        if rule["selectPolicy"] == "Disabled" {
            return current;
        }
        let defaults = if up {
            json!([{"type": "Pods", "value": 4, "periodSeconds": 15}, {"type": "Percent", "value": 100, "periodSeconds": 15}])
        } else {
            json!([{"type": "Percent", "value": 100, "periodSeconds": 15}])
        };
        let policies = rule["policies"]
            .as_array()
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| defaults.as_array().unwrap());
        let limits = policies.iter().map(|p| {
            let since = now - p["periodSeconds"].as_i64().unwrap_or(15) * 1000;
            if self.last_scale_at_start.is_some_and(|at| at > since) {
                return current;
            }
            let previous = (current
                - self
                    .changes
                    .iter()
                    .filter(|(at, _)| *at > since)
                    .map(|(_, c)| c)
                    .sum::<i64>())
            .max(0);
            let value = p["value"].as_i64().unwrap_or(0);
            let delta = if p["type"] == "Pods" {
                value
            } else {
                (previous.saturating_mul(value).saturating_add(99)) / 100
            };
            if up {
                previous.saturating_add(delta).max(current)
            } else {
                (previous - delta).max(0).min(current)
            }
        });
        let smallest_limit = up == (rule["selectPolicy"] == "Min");
        if smallest_limit {
            limits.min()
        } else {
            limits.max()
        }
        .unwrap_or(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn pod(name: &str) -> Value {
        json!({
            "metadata": {"name":name},
            "spec": {"containers": [{"name":"app", "resources":{"requests":{"memory":"100Mi"}}}]},
            "status": {"phase":"Running"},
        })
    }

    fn memory(usage: f64, timestamp: i64) -> BTreeMap<String, Sample> {
        BTreeMap::from([(
            "app".into(),
            Sample {
                timestamp,
                window: 10_000,
                cpu: None,
                memory: Some(usage * 1024.0 * 1024.0 * 1000.0),
            },
        )])
    }

    #[test]
    fn custom_pod_metrics_treat_missing_and_pre_replacement_samples_conservatively()
    -> anyhow::Result<()> {
        let hpa = json!({"metadata": {"namespace": "default"}});
        let metric = json!({"type":"Pods", "pods":{
            "metric":{"name":"backlog"}, "target":{"type":"AverageValue","averageValue":"10"}
        }});
        let pods = ["a", "b"].map(|name| {
            json!({
                "metadata":{"name":name,"creationTimestamp":"1970-01-01T00:01:35Z"},
                "status":{"phase":"Running"}
            })
        });
        let item = |pod, value, ts| {
            json!({
                "describedObject":{"kind":"Pod","namespace":"default","name":pod},
                "metric":{"name":"backlog"},"value":value,"timestamp":ts
            })
        };
        let now = 100_000;
        let old = "1970-01-01T00:01:34Z";
        let fresh = "1970-01-01T00:01:40Z";
        let evaluate = |items: &[Value]| {
            adapter_recommendation(
                &hpa,
                &metric,
                &pods,
                items,
                ReplicaCounts {
                    desired: 2,
                    observed: 2,
                },
                now,
            )
        };
        assert_eq!(
            evaluate(&[item("a", "1", fresh), item("b", "100", old)])?.replicas,
            2
        );
        assert_eq!(
            evaluate(&[item("a", "1", fresh), item("b", "0", fresh)])?.replicas,
            1
        );
        assert_eq!(evaluate(&[item("a", "30", fresh)])?.replicas, 3);
        assert!(evaluate(&[item("a", "1", old)]).is_err());
        assert!(evaluate(&[item("a", "1", fresh), item("a", "1", fresh)]).is_err());
        assert_eq!(evaluate(&[item("a", "1", fresh)])?.replicas, 2);
        let good = item("a", "1", fresh);
        for invalid in [
            item("b", "bad", fresh),
            item("b", "-1", fresh),
            item("b", "1", "bad"),
            item("b", "1", "1970-01-01T00:01:50Z"),
        ] {
            assert!(evaluate(&[good.clone(), invalid]).is_err());
        }
        let low = [good, item("b", "0", fresh)];
        assert_eq!(
            evaluate(&[
                low[0].clone(),
                low[1].clone(),
                item("unselected", "bad", fresh)
            ])?
            .replicas,
            1
        );
        let mut unnamed = item("unselected", "1", fresh);
        unnamed["describedObject"]
            .as_object_mut()
            .unwrap()
            .remove("name");
        for malformed in [
            unnamed,
            json!({"describedObject": {"name": 42}}),
            item("", "1", fresh),
            item("bad/name", "1", fresh),
        ] {
            let error = evaluate(&[low[0].clone(), low[1].clone(), malformed])
                .err()
                .expect("an unidentified series must prevent a downscale");
            assert!(error.to_string().contains("describedObject.name"));
        }
        Ok(())
    }

    #[test]
    fn object_and_external_targets_use_total_or_observed_average() -> anyhow::Result<()> {
        let hpa = json!({"metadata": {"namespace": "default"}});
        let pods =
            [json!({"status":{"phase":"Running","conditions":[{"type":"Ready","status":"True"}]}})];
        let now = 100_000;
        let sample = |value| {
            json!({
                "metricName":"backlog","value":value,"timestamp":"1970-01-01T00:01:40Z"
            })
        };
        let external = |kind: &str, field: &str| {
            json!({"type":"External", "external":{
                "metric":{"name":"backlog"},"target":{"type":kind,(field):"10"}
            }})
        };
        let evaluate = |metric: &Value, items: &[Value]| {
            adapter_recommendation(
                &hpa,
                metric,
                &pods,
                items,
                ReplicaCounts {
                    desired: 3,
                    observed: 2,
                },
                now,
            )
        };
        let items = [sample("12"), sample("13.001")];
        let result = evaluate(&external("AverageValue", "averageValue"), &items)?;
        assert_eq!(result.replicas, 3);
        assert_eq!(
            result.metric["external"]["current"]["averageValue"],
            "12501m"
        );
        let result = evaluate(&external("Value", "value"), &[sample("12")])?;
        assert_eq!(result.replicas, 2);
        assert_eq!(result.metric["external"]["current"]["value"], "12000m");
        assert!(evaluate(&external("AverageValue", "averageValue"), &[]).is_err());
        assert!(evaluate(&external("AverageValue", "averageValue"), &[sample("NaN")]).is_err());

        let object = json!({"type":"Object","object":{
            "metric":{"name":"backlog"},"target":{"type":"AverageValue","averageValue":"10"},
            "describedObject":{"kind":"Service","apiVersion":"v1","name":"queue"}
        }});
        let mut item = sample("20.5");
        item["describedObject"] = json!({"kind":"Service","namespace":"default","name":"queue"});
        let result = evaluate(&object, &[item.clone()])?;
        assert_eq!(result.replicas, 2); // Tolerance uses observed replicas.
        assert_eq!(result.metric["object"]["current"]["averageValue"], "10250m");
        item["describedObject"]["namespace"] = json!("peer");
        assert!(evaluate(&object, &[item]).is_err());
        Ok(())
    }

    #[test]
    fn cpu_recommendation_uses_exact_milli_values_for_targets_and_requests() {
        let mut pods = [pod("app")];
        pods[0]["status"]["startTime"] = json!("1970-01-01T00:00:01Z");
        pods[0]["status"]["conditions"] = json!([{
            "type":"Ready", "status":"True", "lastTransitionTime":"1970-01-01T00:00:02Z"
        }]);
        for (quantity, milli) in [
            ("1100u", 2.0),
            ("100u", 1.0),
            ("0.1000000000000000000000000000000000", 100.0),
            ("0.0009999999999999999999999999999999999", 1.0),
            ("1.0000000000000000000000000000000001e-3", 2.0),
        ] {
            pods[0]["spec"]["containers"][0]["resources"]["requests"]["cpu"] = json!(quantity);
            let metric = json!({
                "type":"Resource",
                "resource":{"name":"cpu","target":{"type":"AverageValue","averageValue":quantity}}
            });
            let hpa = json!({"apiVersion":"autoscaling/v2","spec":{
                "scaleTargetRef":{"apiVersion":"apps/v1","kind":"Deployment","name":"app"},
                "minReplicas":1, "maxReplicas":10, "metrics":[metric.clone()]
            }});
            assert!(super::super::api::validate(&hpa).is_empty());
            let samples = PodSamples::from([(
                "app".into(),
                BTreeMap::from([(
                    "app".into(),
                    Sample {
                        timestamp: 100_000,
                        window: 10_000,
                        cpu: Some(3.0 * milli),
                        memory: None,
                    },
                )]),
            )]);
            let decision =
                recommendation(&hpa, &metric, &pods, &samples, 1, 100_000, 30_000).unwrap();
            assert_eq!(decision.replicas, 3, "{quantity}");

            let mut utilization = metric;
            utilization["resource"]["target"] =
                json!({"type":"Utilization","averageUtilization":100});
            let decision =
                recommendation(&hpa, &utilization, &pods, &samples, 1, 100_000, 30_000).unwrap();
            assert_eq!(decision.replicas, 3, "{quantity}");
            assert_eq!(
                decision.metric["resource"]["current"]["averageUtilization"], 300,
                "{quantity}"
            );
        }
    }

    #[test]
    fn missing_or_stale_measurements_prevent_unsafe_downscale() {
        let metric = json!({"type":"Resource","resource":{"name":"memory","target":{"type":"Utilization","averageUtilization":50}}});
        let pods = [pod("a"), pod("b")];
        let now = 100_000;
        let mut samples = PodSamples::from([
            ("a".into(), memory(10.0, now)),
            ("b".into(), memory(10.0, 1)),
        ]);
        let hpa = json!({});
        assert_eq!(
            recommendation(&hpa, &metric, &pods, &samples, 2, now, 30_000)
                .unwrap()
                .replicas,
            2
        );
        samples.insert("b".into(), memory(10.0, now));
        assert_eq!(
            recommendation(&hpa, &metric, &pods, &samples, 2, now, 30_000)
                .unwrap()
                .replicas,
            1
        );
        samples.remove("b");
        samples.insert("a".into(), memory(100.0, now));
        assert_eq!(
            recommendation(&hpa, &metric, &pods, &samples, 2, now, 30_000)
                .unwrap()
                .replicas,
            2
        );
        let mut no_requests = pods;
        no_requests[1]["spec"]["containers"][0]["resources"].take();
        assert!(recommendation(&hpa, &metric, &no_requests, &samples, 2, now, 30_000).is_err());
    }

    #[test]
    fn memory_from_before_a_container_restart_is_missing() {
        let metric = json!({"type":"Resource","resource":{"name":"memory","target":{"type":"Utilization","averageUtilization":50}}});
        let now = 100_000;
        let mut pods = [pod("a"), pod("b")];
        let mut samples = PodSamples::from([
            ("a".into(), memory(10.0, now)),
            ("b".into(), memory(10.0, now)),
        ]);
        pods[1]["status"]["containerStatuses"] = json!([{
            "name":"app", "state":{"running":{"startedAt":"1970-01-01T00:01:35Z"}}
        }]);
        let recommend = |samples: &PodSamples| {
            recommendation(&json!({}), &metric, &pods, samples, 2, now, 30_000)
                .unwrap()
                .replicas
        };
        assert_eq!(recommend(&samples), 2);
        samples.get_mut("b").unwrap().get_mut("app").unwrap().window = 4_500;
        assert_eq!(recommend(&samples), 2);
        samples.get_mut("b").unwrap().get_mut("app").unwrap().window = 4_000;
        assert_eq!(recommend(&samples), 1);
    }

    #[test]
    fn utilization_uses_pod_requests_only_for_whole_pod_metrics() {
        let mut p = pod("a");
        p["status"]["startTime"] = json!("1970-01-01T00:00:01Z");
        p["status"]["conditions"] = json!([{
            "type":"Ready", "status":"True", "lastTransitionTime":"1970-01-01T00:00:02Z"
        }]);
        p["spec"]["resources"]["requests"] = json!({"cpu":"500m","memory":"500Mi"});
        let mut samples = memory(100.0, 100_000);
        samples.get_mut("app").unwrap().cpu = Some(250.0);
        let samples = PodSamples::from([("a".into(), samples)]);
        let source = json!({"name":"cpu","target":{"type":"Utilization","averageUtilization":20}});
        let whole = json!({"type":"Resource","resource":source});
        let mut app = json!({"type":"ContainerResource","containerResource":source});
        app["containerResource"]["container"] = json!("app");
        let evaluate = |p: &Value, metric: &Value| {
            recommendation(&json!({}), metric, std::slice::from_ref(p), &samples, 1, 100_000, 30_000)
        };
        let result = evaluate(&p, &whole).unwrap();
        assert_eq!(result.metric["resource"]["current"]["averageUtilization"], 50);
        assert_eq!(result.replicas, 3);
        assert!(evaluate(&p, &app).is_err());

        p["spec"]["containers"][0]["resources"]["requests"]["cpu"] = json!("250m");
        p["spec"]["overhead"] = json!({"cpu":"125m"});
        assert_eq!(evaluate(&p, &whole).unwrap().replicas, 2);
        assert_eq!(evaluate(&p, &app).unwrap().replicas, 5);
        p["spec"]["resources"]["requests"] = json!({"memory":"500Mi"});
        assert_eq!(evaluate(&p, &whole).unwrap().replicas, 4);
        p["spec"]["overhead"] = Value::Null;
        p["spec"]["containers"][0]["resources"] = Value::Null;
        assert!(evaluate(&p, &whole).is_err());
    }

    #[test]
    fn utilization_accepts_explicit_zero_requests_with_a_positive_total() {
        let metric = json!({"type":"Resource","resource":{"name":"memory","target":{"type":"Utilization","averageUtilization":50}}});
        let mut pods = [pod("a"), pod("b")];
        let now = 100_000;
        let samples = PodSamples::from([
            ("a".into(), memory(10.0, now)),
            ("b".into(), memory(10.0, now)),
        ]);
        pods[1]["spec"]["containers"][0]["resources"]["requests"]["memory"] = json!("0");
        let result = recommendation(&json!({}), &metric, &pods, &samples, 2, now, 30_000).unwrap();
        assert_eq!(
            result.metric["resource"]["current"]["averageUtilization"],
            20
        );
        assert_eq!(result.replicas, 1);
        pods[0]["spec"]["containers"][0]["resources"]["requests"]["memory"] = json!("0");
        assert!(recommendation(&json!({}), &metric, &pods, &samples, 2, now, 30_000).is_err());
    }

    #[test]
    fn scale_up_without_behavior_uses_the_legacy_ceiling() {
        let now = 100_000;
        for (behavior, expected) in [(Value::Null, 4), (json!({}), 5)] {
            let hpa = json!({"spec":{"maxReplicas":20, "behavior":behavior}});
            let mut history = History::start(&hpa, now, 1);
            assert_eq!(
                history.normalize(&hpa, 1, 10, now),
                (expected, "ScaleUpLimit")
            );
        }
        let hpa = json!({"spec":{"maxReplicas":20}});
        let mut history = History::start(&hpa, now, 1);
        assert_eq!(history.normalize(&hpa, 1, 10, now), (4, "ScaleUpLimit"));
        history.record_scale(now, 3);
        assert_eq!(
            history.normalize(&hpa, 4, 4, now + 15_000),
            (8, "ScaleUpLimit")
        );
        assert_eq!(
            history.normalize(&hpa, 8, 4, now + 330_000),
            (4, "DesiredWithinRange")
        );
    }

    #[test]
    fn history_stabilizes_downward_and_honors_directional_rate_limits() {
        let hpa = json!({"spec":{"minReplicas":1,"maxReplicas":20,"behavior":{
            "scaleUp":{"selectPolicy":"Min","policies":[{"type":"Pods","value":2,"periodSeconds":60},{"type":"Percent","value":200,"periodSeconds":60}]},
            "scaleDown":{"stabilizationWindowSeconds":120},
        }}});
        let now = 100_000;
        let mut history = History::start(&hpa, now, 2);
        assert_eq!(history.normalize(&hpa, 2, 14, now), (4, "ScaleUpLimit"));
        history.record_scale(now, 2);
        assert_eq!(
            history.normalize(&hpa, 4, 14, now + 15_000),
            (4, "ScaleUpLimit")
        );
        assert_eq!(
            history.normalize(&hpa, 4, 14, now + 75_000),
            (6, "ScaleUpLimit")
        );
        assert_eq!(
            history.normalize(&hpa, 4, 1, now + 90_000),
            (4, "ScaleDownStabilized")
        );
        assert_eq!(
            history.normalize(&hpa, 4, 1, now + 210_000),
            (1, "DesiredWithinRange")
        );
    }
}
