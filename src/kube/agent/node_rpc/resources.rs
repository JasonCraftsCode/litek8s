use super::{api::*, *};
use std::collections::BTreeMap;

pub(super) const METHODS: &[&str] = &[
    "/v1.PodResourcesLister/List",
    "/v1.PodResourcesLister/Get",
    "/v1.PodResourcesLister/GetAllocatableResources",
];

fn devices(map: BTreeMap<String, Vec<String>>) -> Vec<ContainerDevices> {
    map.into_iter()
        .map(|(resource_name, device_ids)| ContainerDevices {
            resource_name,
            device_ids,
            topology: None,
        })
        .collect()
}
pub(super) fn call<R: PodRuntime>(agent: &Agent<R>, path: &str, data: &[u8]) -> Reply {
    let manager = agent.device_plugins.as_ref().map(|p| &p.manager);
    let target = match path {
        "/v1.PodResourcesLister/GetAllocatableResources" => {
            decode::<AllocatableResourcesRequest>(data)?;
            return Ok(AllocatableResourcesResponse {
                devices: manager
                    .map(|m| devices(m.allocatable_devices()))
                    .unwrap_or_default(),
                ..Default::default()
            }
            .encode_to_vec());
        }
        "/v1.PodResourcesLister/Get" => {
            let q = decode::<GetPodResourcesRequest>(data)?;
            if q.pod_name.is_empty() || q.pod_namespace.is_empty() {
                return Err(Error::Invalid);
            }
            Some(q)
        }
        "/v1.PodResourcesLister/List" => {
            decode::<ListPodResourcesRequest>(data)?;
            None
        }
        _ => return Err(Error::Unsupported),
    };
    let mut pods = Vec::new();
    let views = agent.views.lock().unwrap();
    for (uid, v) in views.iter() {
        if v.terminal
            || target
                .as_ref()
                .is_some_and(|q| q.pod_name != v.name || q.pod_namespace != v.namespace)
        {
            continue;
        }
        // CPU shares and memory limits are not exclusive CPU/NUMA assignments.
        let containers = v
            .resource_containers
            .iter()
            .map(|(name, dynamic)| ContainerResources {
                name: name.clone(),
                devices: manager
                    .map(|m| devices(m.assigned_devices(uid, name)))
                    .unwrap_or_default(),
                dynamic_resources: dynamic.clone(),
                ..Default::default()
            })
            .collect();
        pods.push(PodResources {
            name: v.name.clone(),
            namespace: v.namespace.clone(),
            containers,
            ..Default::default()
        });
    }
    if target.is_some() {
        if pods.len() != 1 {
            return Err(Error::Missing);
        }
        Ok(GetPodResourcesResponse {
            pod_resources: pods.pop(),
        }
        .encode_to_vec())
    } else {
        Ok(ListPodResourcesResponse {
            pod_resources: pods,
        }
        .encode_to_vec())
    }
}
