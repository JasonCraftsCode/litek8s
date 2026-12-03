//! Storage and validation of the two served HPA API versions.

use serde_json::{Value, json};

use super::{GROUP, PLURAL};
use crate::kube::{quantity, quantity_json, registry::ResourceType};

const METRICS: &str = "autoscaling.alpha.kubernetes.io/metrics";
const CURRENT: &str = "autoscaling.alpha.kubernetes.io/current-metrics";
const CONDITIONS: &str = "autoscaling.alpha.kubernetes.io/conditions";
const BEHAVIOR: &str = "autoscaling.alpha.kubernetes.io/behavior";

pub(crate) fn versioned(rt: &ResourceType) -> bool {
    rt.group == GROUP && rt.plural == PLURAL
}

fn cpu_target(value: Value) -> Value {
    json!({"type": "Resource", "resource": {"name": "cpu", "target": {"type": "Utilization", "averageUtilization": value}}})
}

pub(crate) fn defaults(obj: &mut Value) {
    if obj["spec"].is_null() {
        obj["spec"] = json!({});
    }
    let Some(spec) = obj["spec"].as_object_mut() else {
        return;
    };
    if spec.get("minReplicas").is_none_or(Value::is_null) {
        spec.insert("minReplicas".into(), json!(1));
    }
    if obj["apiVersion"] != "autoscaling/v1"
        && obj["spec"]
            .get("metrics")
            .is_none_or(|m| m.is_null() || m.as_array().is_some_and(Vec::is_empty))
    {
        obj["spec"]["metrics"] = json!([cpu_target(json!(80))]);
    }
    if let Some(behavior) = obj["spec"].get_mut("behavior").and_then(Value::as_object_mut) {
        for direction in ["scaleUp", "scaleDown"] {
            let scale_up = direction == "scaleUp";
            let rule = behavior.entry(direction).or_insert(Value::Null);
            if rule.is_null() {
                *rule = json!({});
            }
            let Some(rule) = rule.as_object_mut() else { continue };
            if rule.get("selectPolicy").is_none_or(Value::is_null) {
                rule.insert("selectPolicy".into(), json!("Max"));
            }
            if scale_up && rule.get("stabilizationWindowSeconds").is_none_or(Value::is_null) {
                rule.insert("stabilizationWindowSeconds".into(), json!(0));
            } else if rule.get("stabilizationWindowSeconds") == Some(&Value::Null) {
                rule.remove("stabilizationWindowSeconds");
            }
            if rule.get("tolerance") == Some(&Value::Null) {
                rule.remove("tolerance");
            }
            if rule.get("policies").is_none_or(Value::is_null) {
                let percent = json!({"type": "Percent", "value": 100, "periodSeconds": 15});
                let defaults = if scale_up {
                    json!([{"type": "Pods", "value": 4, "periodSeconds": 15}, percent])
                } else {
                    json!([percent])
                };
                rule.insert("policies".into(), defaults);
            }
        }
    }
}

fn set_annotation(obj: &mut Value, key: &str, value: Value) {
    if value.is_null() || value.as_array().is_some_and(Vec::is_empty) {
        return;
    }
    if obj["metadata"]["annotations"].is_null() {
        obj["metadata"]["annotations"] = json!({});
    }
    if let Some(annotations) = obj["metadata"]["annotations"].as_object_mut() {
        annotations.insert(key.into(), json!(value.to_string()));
    }
}

fn take_annotation(obj: &mut Value, key: &str) -> Value {
    obj.pointer_mut("/metadata/annotations")
        .and_then(Value::as_object_mut)
        .and_then(|a| a.remove(key))
        .and_then(|v| {
            let text = v.as_str()?;
            if key == METRICS {
                let bytes = quantity_json::HPA_V1_METRICS.preserve(text.as_bytes()).ok()?;
                serde_json::from_slice(&bytes).ok()
            } else {
                serde_json::from_str(text).ok()
            }
        })
        .unwrap_or_default()
}

pub(crate) fn validate_metric_annotation(obj: &Value) -> Result<(), String> {
    if obj["apiVersion"] == "autoscaling/v1"
        && let Some(text) = obj["metadata"]["annotations"][METRICS].as_str()
    {
        quantity_json::HPA_V1_METRICS.preserve(text.as_bytes())
            .map_err(|error| format!("metadata.annotations[{METRICS}]: {error}"))?;
    }
    Ok(())
}

fn field(obj: &mut Value, key: &str, value: Value) {
    if !value.is_null() {
        obj[key] = value;
    }
}

pub(super) fn metric_key(metric: &Value) -> Option<&'static str> {
    Some(match metric["type"].as_str()? {
        "Resource" => "resource",
        "ContainerResource" => "containerResource",
        "Object" => "object",
        "Pods" => "pods",
        "External" => "external",
        _ => return None,
    })
}

/// The compatibility annotations on v1 HPA objects encode the v1 metric
/// types. Translate the differing target/status fields as well as their shape.
fn encode_metric(mut metric: Value, status: bool) -> Value {
    let Some(key) = metric_key(&metric) else {
        return metric;
    };
    let nested = if status { "current" } else { "target" };
    let Some(source) = metric.get_mut(key).and_then(Value::as_object_mut) else {
        return metric;
    };
    let mut inner = source.remove(nested).unwrap_or_default();
    if !inner.is_object() {
        return metric;
    }
    let source = &mut metric[key];
    let prefix = if status { "current" } else { "target" };
    match key {
        "resource" | "containerResource" => {
            field(
                source,
                &format!("{prefix}AverageUtilization"),
                inner["averageUtilization"].take(),
            );
            field(
                source,
                &format!("{prefix}AverageValue"),
                inner["averageValue"].take(),
            );
        }
        "object" | "external" | "pods" => {
            let id = source["metric"].take();
            source.as_object_mut().unwrap().remove("metric");
            field(source, "metricName", id["name"].clone());
            field(
                source,
                if key == "external" {
                    "metricSelector"
                } else {
                    "selector"
                },
                id["selector"].clone(),
            );
            field(source, &format!("{prefix}Value"), inner["value"].take());
            let avg = if key == "object" {
                "averageValue".into()
            } else {
                format!("{prefix}AverageValue")
            };
            field(source, &avg, inner["averageValue"].take());
            if key == "object" {
                let described = source["describedObject"].take();
                source.as_object_mut().unwrap().remove("describedObject");
                field(source, "target", described);
            }
        }
        _ => {}
    }
    metric
}

fn decode_metric(mut metric: Value, status: bool) -> Value {
    let Some(key) = metric_key(&metric) else {
        return metric;
    };
    let prefix = if status { "current" } else { "target" };
    let source = &mut metric[key];
    let Some(source) = source.as_object_mut() else {
        return metric;
    };
    let mut measure = json!({});
    field(
        &mut measure,
        "value",
        source.remove(&format!("{prefix}Value")).unwrap_or_default(),
    );
    let average = if key == "object" {
        "averageValue".into()
    } else {
        format!("{prefix}AverageValue")
    };
    field(
        &mut measure,
        "averageValue",
        source.remove(&average).unwrap_or_default(),
    );
    field(
        &mut measure,
        "averageUtilization",
        source
            .remove(&format!("{prefix}AverageUtilization"))
            .unwrap_or_default(),
    );
    if !status {
        measure["type"] = json!(if measure.get("averageUtilization").is_some() {
            "Utilization"
        } else if measure.get("averageValue").is_some() {
            "AverageValue"
        } else {
            "Value"
        });
    }
    if matches!(key, "object" | "external" | "pods") {
        let mut id = json!({});
        field(
            &mut id,
            "name",
            source.remove("metricName").unwrap_or_default(),
        );
        let selector = if key == "external" {
            "metricSelector"
        } else {
            "selector"
        };
        field(
            &mut id,
            "selector",
            source.remove(selector).unwrap_or_default(),
        );
        source.insert("metric".into(), id);
        if key == "object" {
            let described = source.remove("target").unwrap_or_default();
            if !described.is_null() {
                source.insert("describedObject".into(), described);
            }
        }
    }
    source.insert(if status { "current" } else { "target" }.into(), measure);
    metric
}

fn behavior_case(value: Value, upper: bool) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, val)| {
                    let mut chars = key.chars();
                    let key = match chars.next() {
                        Some(c) if upper => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
                        Some(c) => format!("{}{}", c.to_ascii_lowercase(), chars.as_str()),
                        None => key,
                    };
                    (key, behavior_case(val, upper))
                })
                .collect(),
        ),
        Value::Array(items) => {
            Value::Array(items.into_iter().map(|v| behavior_case(v, upper)).collect())
        }
        other => other,
    }
}

pub(crate) fn canonical(mut obj: Value) -> Value {
    if obj["apiVersion"] == "autoscaling/v1" {
        let mut metrics: Vec<Value> = take_annotation(&mut obj, METRICS)
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| decode_metric(v.clone(), false))
            .collect();
        if let Some(spec) = obj.get_mut("spec").and_then(Value::as_object_mut) {
            if let Some(cpu) = spec
                .remove("targetCPUUtilizationPercentage")
                .filter(|v| !v.is_null())
            {
                metrics.push(cpu_target(cpu));
            }
            spec.insert("metrics".into(), json!(metrics));
        }
        let behavior = behavior_case(take_annotation(&mut obj, BEHAVIOR), false);
        if behavior.is_object() && obj["spec"].is_object() {
            field(&mut obj["spec"], "behavior", behavior);
        }
        let current = take_annotation(&mut obj, CURRENT);
        let conditions = take_annotation(&mut obj, CONDITIONS);
        if let Some(status) = obj.get_mut("status").and_then(Value::as_object_mut) {
            let cpu = status
                .remove("currentCPUUtilizationPercentage")
                .unwrap_or_default();
            let current: Vec<Value> = if let Some(metrics) = current.as_array() {
                metrics
                    .iter()
                    .map(|m| decode_metric(m.clone(), true))
                    .collect()
            } else if !cpu.is_null() {
                vec![
                    json!({"type":"Resource", "resource":{"name":"cpu","current":{"averageUtilization":cpu}}}),
                ]
            } else {
                Vec::new()
            };
            if !current.is_empty() {
                status.insert("currentMetrics".into(), json!(current));
            }
            if conditions.is_array() {
                status.insert("conditions".into(), conditions);
            }
        }
    }
    if !obj.is_object() {
        return obj;
    }
    for key in [METRICS, BEHAVIOR, CURRENT, CONDITIONS] {
        take_annotation(&mut obj, key);
    }
    if obj
        .pointer("/metadata/annotations")
        .and_then(Value::as_object)
        .is_some_and(serde_json::Map::is_empty)
    {
        obj["metadata"]
            .as_object_mut()
            .unwrap()
            .remove("annotations");
    }
    obj["apiVersion"] = json!("autoscaling/v2");
    defaults(&mut obj);
    obj
}

pub(crate) fn serve_as(rt: &ResourceType, obj: Value) -> Value {
    if !versioned(rt) {
        return obj;
    }
    let mut obj = canonical(obj);
    if rt.version != "v1" {
        return obj;
    }
    obj["apiVersion"] = json!("autoscaling/v1");
    if let Some(spec) = obj["spec"].as_object_mut() {
        let metrics = spec.remove("metrics").unwrap_or_default();
        let mut behavior = spec.remove("behavior").unwrap_or_default();
        if let Some(behavior) = behavior.as_object_mut() {
            for rule in behavior.values_mut().filter_map(Value::as_object_mut) {
                // The v1 annotation encodes internal Go structs, including nil pointers.
                rule.entry("stabilizationWindowSeconds").or_insert(Value::Null);
                rule.entry("tolerance").or_insert(Value::Null);
            }
        }
        let mut other = Vec::new();
        for metric in metrics.as_array().into_iter().flatten() {
            if metric["type"] == "Resource"
                && metric["resource"]["name"] == "cpu"
                && let Some(cpu) = metric.pointer("/resource/target/averageUtilization")
            {
                spec.insert("targetCPUUtilizationPercentage".into(), cpu.clone());
            } else {
                other.push(encode_metric(metric.clone(), false));
            }
        }
        set_annotation(&mut obj, METRICS, json!(other));
        set_annotation(&mut obj, BEHAVIOR, behavior_case(behavior, true));
    }
    if let Some(status) = obj.get_mut("status").and_then(Value::as_object_mut) {
        let metrics = status.remove("currentMetrics").unwrap_or_default();
        let conditions = status.remove("conditions").unwrap_or_default();
        let mut encoded = Vec::new();
        for metric in metrics.as_array().into_iter().flatten() {
            if metric["type"] == "Resource"
                && metric["resource"]["name"] == "cpu"
                && let Some(cpu) = metric.pointer("/resource/current/averageUtilization")
            {
                status.insert("currentCPUUtilizationPercentage".into(), cpu.clone());
            }
            encoded.push(encode_metric(metric.clone(), true));
        }
        set_annotation(&mut obj, CONDITIONS, conditions);
        set_annotation(&mut obj, CURRENT, json!(encoded));
    }
    obj
}

pub(crate) fn preserve_subresource_annotations(old: &Value, new: &mut Value, status: bool) {
    let keys = if status {
        [METRICS, BEHAVIOR]
    } else {
        [CURRENT, CONDITIONS]
    };
    for key in keys {
        let value = old
            .pointer("/metadata/annotations")
            .and_then(|a| a.get(key));
        if let Some(value) = value {
            if new
                .pointer("/metadata/annotations")
                .is_none_or(Value::is_null)
            {
                new["metadata"]["annotations"] = json!({});
            }
            if let Some(annotations) = new
                .pointer_mut("/metadata/annotations")
                .and_then(Value::as_object_mut)
            {
                annotations.insert(key.into(), value.clone());
            }
        } else {
            take_annotation(new, key);
        }
    }
}

pub(crate) fn validate(obj: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    if let Err(error) = validate_metric_annotation(obj) {
        errors.push(error);
    }
    if let Some(cpu) = obj.pointer("/spec/targetCPUUtilizationPercentage")
        && !integer_in(cpu, 1, i32::MAX.into())
    {
        errors.push(
            "spec.targetCPUUtilizationPercentage: Invalid value: must be greater than 0".into(),
        );
    }
    let v1_behavior = (obj["apiVersion"] == "autoscaling/v1").then(|| {
        obj["metadata"]["annotations"][BEHAVIOR]
            .as_str()
            .and_then(|text| serde_json::from_str(text).ok())
            .map(|value| behavior_case(value, false))
            .unwrap_or_default()
    });
    let obj = canonical(obj.clone());
    let spec = &obj["spec"];
    let reference = &spec["scaleTargetRef"];
    for key in ["kind", "name"] {
        if reference[key].as_str().is_none_or(str::is_empty) {
            errors.push(format!("spec.scaleTargetRef.{key}: Required value"));
        }
    }
    let min = spec["minReplicas"].as_i64().unwrap_or(1);
    if !integer_in(&spec["minReplicas"], 1, i32::MAX.into()) {
        errors.push("spec.minReplicas: Invalid value: must be between 1 and 2147483647".into());
    }
    if !integer_in(&spec["maxReplicas"], min.max(1), i32::MAX.into()) {
        errors.push(
            "spec.maxReplicas: Invalid value: must be positive and at least minReplicas".into(),
        );
    }
    if let Some(metrics) = spec["metrics"].as_array() {
        for (index, metric) in metrics.iter().enumerate() {
            let path = format!("spec.metrics[{index}]");
            let Some(key) = metric_key(metric) else {
                errors.push(format!("{path}.type: Unsupported value"));
                continue;
            };
            let source = &metric[key];
            let target = &source["target"];
            let ty = target["type"].as_str().unwrap_or_default();
            let allowed = match key {
                "resource" | "containerResource" => matches!(ty, "Utilization" | "AverageValue"),
                "pods" => ty == "AverageValue",
                _ => matches!(ty, "Value" | "AverageValue"),
            };
            if !allowed {
                errors.push(format!("{path}.{key}.target.type: Unsupported value"));
            } else {
                for (t, f) in [
                    ("Utilization", "averageUtilization"),
                    ("AverageValue", "averageValue"),
                    ("Value", "value"),
                ] {
                    let value = &target[f];
                    if ty == t {
                        let valid = if t == "Utilization" {
                            integer_in(value, 1, i32::MAX.into())
                        } else {
                            quantity::is_positive_quantity(value)
                        };
                        if !valid {
                            errors.push(format!(
                                "{path}.{key}.target.{f}: Invalid value: must be greater than 0"
                            ));
                        }
                    } else if !value.is_null() {
                        errors.push(format!(
                            "{path}.{key}.target.{f}: Forbidden for target type {ty}"
                        ));
                    }
                }
            }
            let name = if matches!(key, "resource" | "containerResource") {
                &source["name"]
            } else {
                &source["metric"]["name"]
            };
            if name.as_str().is_none_or(str::is_empty) {
                errors.push(format!(
                    "{path}.{key}: Required value: metric name is required"
                ));
            }
            if key == "containerResource" && source["container"].as_str().is_none_or(str::is_empty)
            {
                errors.push(format!("{path}.{key}.container: Required value"));
            }
            if [
                "resource",
                "containerResource",
                "object",
                "pods",
                "external",
            ]
            .into_iter()
            .any(|k| k != key && !metric[k].is_null())
            {
                errors.push(format!(
                    "{path}: Invalid value: only the metric source named in type may be set"
                ));
            }
        }
    } else {
        errors.push("spec.metrics: Invalid value: must be a list".into());
    }
    // The v1 converter validates the supplied annotation before storage-side v2 defaulting.
    let behavior = v1_behavior.as_ref().unwrap_or(&spec["behavior"]);
    for direction in ["scaleUp", "scaleDown"] {
        let rule = &behavior[direction];
        if !rule.is_object() {
            continue;
        }
        let path = format!("spec.behavior.{direction}");
        if let Some(select) = rule.get("selectPolicy").filter(|value| !value.is_null())
            && !matches!(select.as_str(), Some("Min" | "Max" | "Disabled"))
        {
            errors.push(format!("{path}.selectPolicy: Unsupported value"));
        }
        if let Some(window) = rule.get("stabilizationWindowSeconds").filter(|value| !value.is_null())
            && !integer_in(window, 0, 3600)
        {
            errors.push(format!(
                "{path}.stabilizationWindowSeconds: Invalid value: must be between 0 and 3600"
            ));
        }
        if let Some(tolerance) = rule.get("tolerance").filter(|value| !value.is_null())
            && quantity::milli_of(tolerance).is_none_or(|v| v < 0)
        {
            errors.push(format!(
                "{path}.tolerance: Invalid value: must be a non-negative quantity"
            ));
        }
        let Some(policies) = rule.get("policies").and_then(Value::as_array).filter(|p| !p.is_empty()) else {
            errors.push(format!("{path}.policies: Invalid value: must be a nonempty list"));
            continue;
        };
        for (index, policy) in policies.iter().enumerate() {
            let p = format!("{path}.policies[{index}]");
            if !matches!(policy["type"].as_str(), Some("Pods" | "Percent")) {
                errors.push(format!("{p}.type: Unsupported value"));
            }
            if !integer_in(&policy["value"], 1, i32::MAX.into()) {
                errors.push(format!("{p}.value: Invalid value: must be positive"));
            }
            if !integer_in(&policy["periodSeconds"], 1, 1800) {
                errors.push(format!(
                    "{p}.periodSeconds: Invalid value: must be between 1 and 1800"
                ));
            }
        }
    }
    errors
}

fn integer_in(value: &Value, min: i64, max: i64) -> bool {
    value.as_i64().is_some_and(|n| (min..=max).contains(&n))
}
