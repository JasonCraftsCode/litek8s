//! Kubernetes custom and external metrics API requests.

use anyhow::{Context, Result, bail, ensure};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::Value;
use tokio::time::Instant;

use crate::kube::{
    aggregator::{self, CUSTOM_METRICS, EXTERNAL_METRICS},
    quantity,
    rbac::UserInfo,
    selector::LabelSelector,
    server::ApiState,
};

use super::super::util;

#[derive(PartialEq, Eq)]
pub(super) struct Query {
    service: Value,
    path: String,
}

fn encoded(value: &str) -> String {
    utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()
}

impl Query {
    pub(super) fn new(
        api: &ApiState,
        namespace: &str,
        metric: &Value,
        pod_selector: &str,
    ) -> Result<Self> {
        let source = match metric["type"].as_str() {
            Some("Pods") => "pods",
            Some("Object") => "object",
            Some("External") => "external",
            _ => bail!("unsupported adapter metric type"),
        };
        let metric_name = path_segment(&metric[source]["metric"]["name"])
            .context("invalid adapter metric name")?;
        let metric_selector = metric_selector(&metric[source]["metric"]["selector"])
            .context("invalid metric label selector")?;
        let (group, versions): (&str, &[_]) = if source == "external" {
            (EXTERNAL_METRICS, &["v1beta1"])
        } else {
            (CUSTOM_METRICS, &["v1beta2", "v1beta1"])
        };
        let (version, service) = versions
            .iter()
            .find_map(|version| {
                aggregator::service_for(api, group, version).map(|service| (*version, service))
            })
            .with_context(|| format!("no APIService is registered for {group}"))?;
        let query = match source {
            "pods" => format!(
                "pods/*/{metric_name}?labelSelector={}&metricLabelSelector={}",
                encoded(pod_selector),
                encoded(&metric_selector),
                metric_name = encoded(metric_name),
            ),
            "object" => format!(
                "{}/{}?metricLabelSelector={}",
                object_path(api, &metric["object"]["describedObject"])?,
                encoded(metric_name),
                encoded(&metric_selector),
            ),
            _ => format!(
                "{}?labelSelector={}",
                encoded(metric_name),
                encoded(&metric_selector)
            ),
        };
        Ok(Self {
            service: super::metrics::endpoint(service),
            path: format!("/apis/{group}/{version}/namespaces/{namespace}/{query}"),
        })
    }

    pub(super) async fn fetch(
        &self,
        api: &ApiState,
        user: &UserInfo,
        deadline: Instant,
    ) -> Result<Vec<Value>> {
        aggregator::adapter_metrics(api, &self.service, &self.path, user, deadline).await
    }
}

fn metric_selector(value: &Value) -> Result<String> {
    if value.is_null() {
        return Ok(String::new());
    }
    ensure!(value.is_object(), "expected a selector object");
    if let Some(labels) = value.get("matchLabels").filter(|value| !value.is_null()) {
        ensure!(
            labels
                .as_object()
                .is_some_and(|labels| labels.values().all(Value::is_string)),
            "matchLabels must map keys to strings"
        );
    }
    if let Some(expressions) = value
        .get("matchExpressions")
        .filter(|value| !value.is_null())
    {
        for expression in expressions
            .as_array()
            .context("matchExpressions must be a list")?
        {
            let values = expression
                .get("values")
                .filter(|value| !value.is_null())
                .map(|values| {
                    values
                        .as_array()
                        .filter(|values| values.iter().all(Value::is_string))
                        .context("expression values must be strings")
                })
                .transpose()?;
            let has_values = values.is_some_and(|values| !values.is_empty());
            ensure!(
                has_values == matches!(expression["operator"].as_str(), Some("In" | "NotIn")),
                "expression values must match the operator"
            );
        }
    }
    let selector = LabelSelector::from_object(Some(value))
        .context("invalid selector operator")?
        .to_string();
    LabelSelector::parse(&selector)?;
    Ok(selector)
}

fn path_segment(value: &Value) -> Option<&str> {
    value.as_str().filter(|name| {
        !name.is_empty() && !matches!(*name, "." | "..") && !name.contains(['/', '%'])
    })
}

fn object_path(api: &ApiState, reference: &Value) -> Result<String> {
    let version = reference["apiVersion"].as_str().unwrap_or_default();
    let kind = reference["kind"]
        .as_str()
        .context("missing described object kind")?;
    let (group, _) = version.split_once('/').unwrap_or(("", version));
    if group.is_empty() && kind == "Namespace" {
        // The stock client uses the HPA namespace regardless of the supplied name.
        return Ok("metrics".into());
    }
    let resource = api
        .resource_for_kind(group, kind)
        .filter(|resource| resource.namespaced)
        .context("described object must resolve to a namespaced resource")?;
    let name = path_segment(&reference["name"]).context("invalid described object name")?;
    let plural = resource.plural;
    let qualified = if group.is_empty() {
        plural
    } else {
        format!("{plural}.{group}")
    };
    Ok(format!("{qualified}/{}", encoded(name)))
}

const MAX_SAMPLE_AGE_MS: i64 = 60_000;

pub(super) fn value(item: &Value, metric_name: &str, now: i64) -> Result<(i64, i64)> {
    let name = item.pointer("/metric/name").unwrap_or(&item["metricName"]);
    ensure!(
        name == metric_name,
        "the adapter returned a different metric"
    );
    let timestamp = util::parse_time(util::s(item, "/timestamp"))
        .context("invalid adapter metric timestamp")?
        .timestamp_millis();
    ensure!(
        (now - MAX_SAMPLE_AGE_MS..=now + 5_000).contains(&timestamp),
        "stale adapter metric"
    );
    let value = quantity::nonnegative_milli_value(&item["value"])
        .context("invalid adapter metric value")?;
    Ok((timestamp, value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn malformed_selector_cannot_turn_into_an_unfiltered_query() {
        assert!(metric_selector(&json!({"matchLabels": "queue=blue"})).is_err());
        assert!(
            metric_selector(&json!({"matchExpressions": [
                {"key": "queue", "operator": "In", "values": []}
            ]}))
            .is_err()
        );
        assert_eq!(
            metric_selector(&json!({"matchLabels": {"queue": ""}})).unwrap(),
            "queue="
        );
    }

    #[test]
    fn queries_match_the_stock_clients_resource_and_label_selectors() -> Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let register = |group: &str, version: &str| {
            api.create_object("apiregistration.k8s.io", "apiservices", None, json!({
                "metadata": {"name": format!("{version}.{group}")},
                "spec": {"group": group, "version": version, "groupPriorityMinimum": 100,
                    "versionPriority": 100, "service": {"namespace": "default", "name": "adapter"}}
            }))
        };
        register(CUSTOM_METRICS, "v1beta1")?;
        let metric = json!({"type": "Pods", "pods": {"metric": {"name": "backlog", "selector": {
            "matchExpressions": [{"key": "queue", "operator": "In", "values": ["blue", "green"]}]
        }}}});
        let query = Query::new(&api, "default", &metric, "app=web,!paused")?;
        assert_eq!(
            query.path,
            "/apis/custom.metrics.k8s.io/v1beta1/namespaces/default/pods/*/backlog?labelSelector=app%3Dweb%2C%21paused&metricLabelSelector=queue%20in%20%28blue%2Cgreen%29"
        );
        register(CUSTOM_METRICS, "v1beta2")?;
        let metric = json!({"type": "Object", "object": {
            "describedObject": {"apiVersion": "apps/v1beta1", "kind": "Deployment", "name": "worker"},
            "metric": {"name": "backlog"}
        }});
        let query = Query::new(&api, "default", &metric, "app=web")?;
        assert_eq!(
            query.path,
            "/apis/custom.metrics.k8s.io/v1beta2/namespaces/default/deployments.apps/worker/backlog?metricLabelSelector="
        );
        let metric = json!({"type": "Object", "object": {
            "describedObject": {"apiVersion": "v1", "kind": "Namespace", "name": "peer"},
            "metric": {"name": "backlog"}
        }});
        let query = Query::new(&api, "default", &metric, "")?;
        assert_eq!(
            query.path,
            "/apis/custom.metrics.k8s.io/v1beta2/namespaces/default/metrics/backlog?metricLabelSelector="
        );
        register(EXTERNAL_METRICS, "v1beta1")?;
        let metric = json!({"type": "External", "external": {
            "metric": {"name": "backlog", "selector": {"matchLabels": {"queue": "blue"}}}
        }});
        let query = Query::new(&api, "default", &metric, "app=web")?;
        assert_eq!(
            query.path,
            "/apis/external.metrics.k8s.io/v1beta1/namespaces/default/backlog?labelSelector=queue%3Dblue"
        );
        Ok(())
    }
}
