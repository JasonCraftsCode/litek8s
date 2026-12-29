use std::collections::BTreeMap;
use std::net::IpAddr;

use super::controllers::util::s;
use super::server::ApiState;

use serde_json::Value;

use crate::integrations::LoadBalancerOwner;

pub(super) fn endpoint_slice_service(slice: &Value) -> &str {
    super::controllers::util::s(slice, "/metadata/labels/kubernetes.io~1service-name")
}

pub(super) fn uses_default_proxy(service: &Value) -> bool {
    service["metadata"]["labels"].get("service.kubernetes.io/service-proxy-name").is_none()
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PortKind {
    LoadBalancer,
    HealthCheck,
    NodePort,
}

pub(crate) fn has_node_ports(service: &Value) -> bool {
    matches!(
        service.pointer("/spec/type").and_then(Value::as_str),
        Some("NodePort" | "LoadBalancer")
    )
}

pub(crate) fn externally_accessible(service: &Value) -> bool {
    externally_accessible_spec(&service["spec"])
}

pub(crate) fn externally_accessible_spec(spec: &Value) -> bool {
    matches!(spec["type"].as_str(), Some("NodePort" | "LoadBalancer"))
        || (spec["type"] == "ClusterIP"
            && spec["externalIPs"].as_array().is_some_and(|ips| !ips.is_empty()))
}

pub(super) fn port_protocol(port: &Value) -> &str {
    port.get("protocol").and_then(Value::as_str).filter(|p| !p.is_empty()).unwrap_or("TCP")
}

pub(super) fn same_protocol(a: &Value, b: &Value) -> bool {
    port_protocol(a).eq_ignore_ascii_case(port_protocol(b))
}

pub(crate) fn port_number(object: &Value, field: &str) -> Option<u16> {
    object
        .pointer(field)?
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .filter(|&port| port != 0)
}

pub(super) fn endpoint_port(group: &Value, port: &Value) -> Option<u16> {
    group.get("ports")?.as_array()?.iter()
        .find(|p| s(p, "/name") == s(port, "/name") && same_protocol(p, port))
        .and_then(|p| port_number(p, "/port"))
}

/// HTTP clients need a ready TCP endpoint and the port of that specific
/// slice. Use legacy Endpoints only while no slices have been published.
pub(super) fn ready_backend<T>(
    api: &ApiState, ns: &str, name: &str, port: &Value,
    mut select: impl FnMut(&Value, IpAddr, u16) -> Option<T>,
) -> anyhow::Result<T> {
    anyhow::ensure!(port_protocol(port).eq_ignore_ascii_case("TCP"), "service port must use TCP");
    let slices = api.store().service_slices(ns, name);
    if slices.is_empty() {
        let ep = api.get_object("", "endpoints", ns, name)
            .ok_or_else(|| anyhow::anyhow!("no endpoints for service \"{ns}/{name}\""))?;
        for subset in ep["subsets"].as_array().into_iter().flatten() {
            let Some(target) = endpoint_port(subset, port) else { continue };
            for address in subset["addresses"].as_array().into_iter().flatten() {
                if let Ok(ip) = s(address, "/ip").parse()
                    && let Some(result) = select(address, ip, target)
                {
                    return Ok(result);
                }
            }
        }
    } else {
        for slice in &slices {
            let Some(target) = endpoint_port(slice, port) else { continue };
            for endpoint in super::dns::ready_slice_endpoints(slice) {
                for ip in super::dns::slice_ips(endpoint) {
                    if let Some(result) = select(endpoint, ip, target) {
                        return Ok(result);
                    }
                }
            }
        }
    }
    anyhow::bail!("no ready endpoints for service \"{ns}/{name}\"")
}

/// A published endpoint alone cannot authorize a tunnel to an arbitrary Pod.
pub(super) fn endpoint_pod(api: &ApiState, ns: &str, endpoint: &Value, ip: IpAddr) -> Option<Value> {
    let reference = endpoint.get("targetRef")?;
    let namespace = s(reference, "/namespace");
    if s(reference, "/kind") != "Pod" || (!namespace.is_empty() && namespace != ns) {
        return None;
    }
    let pod = api.get_object("", "pods", ns, s(reference, "/name"))?;
    let uid = s(reference, "/uid");
    if (!uid.is_empty() && uid != s(&pod, "/metadata/uid")) || !super::ip::pod_ips(&pod).any(|addr| addr == ip) {
        return None;
    }
    Some(pod)
}

/// NodePorts and health checks take precedence over bundled Service ports.
pub(crate) fn listener_ports<'a>(
    services: impl IntoIterator<Item = &'a Value>,
    owner: LoadBalancerOwner,
    publish_lb: bool,
) -> BTreeMap<u16, PortKind> {
    let mut ports = BTreeMap::new();
    for service in services
        .into_iter()
        .filter(|service| has_node_ports(service) && uses_default_proxy(service))
    {
        if needs_health_check(service)
            && let Some(port) = port_number(service, "/spec/healthCheckNodePort")
        {
            ports
                .entry(port)
                .and_modify(|kind| *kind = PortKind::HealthCheck.max(*kind))
                .or_insert(PortKind::HealthCheck);
        }
        let bundled = publish_lb && owned_load_balancer(service, owner);
        for port in service
            .pointer("/spec/ports")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if !matches!(
                port.get("protocol").and_then(Value::as_str),
                None | Some("" | "TCP")
            ) {
                continue;
            }
            if let Some(node_port) = port_number(port, "/nodePort") {
                ports.insert(node_port, PortKind::NodePort);
            }
            if bundled && let Some(service_port) = port_number(port, "/port") {
                ports.entry(service_port).or_insert(PortKind::LoadBalancer);
            }
        }
    }
    ports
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
