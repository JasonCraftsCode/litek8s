use serde_json::Value;

use crate::integrations::LoadBalancerOwner;

pub(crate) fn is_load_balancer(service: &Value) -> bool {
    service.pointer("/spec/type").and_then(Value::as_str) == Some("LoadBalancer")
}

pub(crate) fn load_balancer_class(service: &Value) -> Option<&Value> {
    service
        .pointer("/spec/loadBalancerClass")
        .filter(|value| !value.is_null())
}

pub(crate) fn owned_load_balancer(service: &Value, owner: LoadBalancerOwner) -> bool {
    owner == LoadBalancerOwner::Bundled
        && is_load_balancer(service)
        && load_balancer_class(service).is_none()
        && service
            .pointer("/metadata/deletionTimestamp")
            .is_none_or(Value::is_null)
}

pub(crate) fn needs_health_check(service: &Value) -> bool {
    is_load_balancer(service) && external_traffic_local(service)
}

pub(crate) fn external_traffic_local(service: &Value) -> bool {
    service
        .pointer("/spec/externalTrafficPolicy")
        .and_then(Value::as_str)
        == Some("Local")
}

pub(crate) fn allocated_ports(service: &Value) -> impl Iterator<Item = (i64, Option<usize>)> + '_ {
    service
        .pointer("/spec/ports")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, port)| Some((port.get("nodePort")?.as_i64()?, Some(i))))
        .chain(
            service
                .pointer("/spec/healthCheckNodePort")
                .and_then(Value::as_i64)
                .map(|port| (port, None)),
        )
        .filter(|(port, _)| *port != 0)
}

pub(crate) fn port_field(index: Option<usize>) -> String {
    match index {
        Some(i) => format!("spec.ports[{i}].nodePort"),
        None => "spec.healthCheckNodePort".into(),
    }
}
