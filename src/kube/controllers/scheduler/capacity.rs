//! Capacity for dynamic WaitForFirstConsumer claims, sampled once per cycle.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::{ApiState, resources, s};
use crate::kube::{controllers::csi, selector::LabelSelector, validation};

struct Pool {
    topology: LabelSelector,
    limit: i128,
}

#[derive(Default)]
pub(super) struct Cycle<'a> {
    claims: Vec<(&'a Value, &'a str, i128)>,
    pools: HashMap<String, Vec<Pool>>,
    volumes: Vec<Value>,
}

fn bytes(quantity: &Value) -> Option<i128> {
    resources::nanos_of(quantity).map(resources::units)
}

impl<'a> Cycle<'a> {
    pub(super) fn new(api: &ApiState, waiting: &'a [(Value, Value)]) -> Self {
        let mut cycle = Self::default();
        for (claim, class) in waiting {
            let driver = s(class, "/provisioner");
            if let Some(size) = bytes(&claim["spec"]["resources"]["requests"]["storage"])
                && api.get_object(csi::GROUP, "csidrivers", "", driver)
                    .is_some_and(|object| object["spec"]["storageCapacity"] == true)
            {
                cycle.claims.push((claim, s(class, "/metadata/name"), size));
            }
        }
        if cycle.claims.is_empty() {
            return cycle;
        }
        // A capacity object can be in the provisioner's namespace, independent of the PVC.
        for object in api.store().list(csi::GROUP, "csistoragecapacities", None).0 {
            let class = s(&object, "/storageClassName");
            if !cycle.claims.iter().any(|(_, name, _)| *name == class) {
                continue;
            }
            let topology = &object["nodeTopology"];
            let mut errors = Vec::new();
            validation::validate_label_selector(topology, "nodeTopology", &mut errors);
            if !errors.is_empty() {
                continue;
            }
            let Some(topology) = LabelSelector::from_object(Some(topology)) else { continue };
            let limit = object.get("maximumVolumeSize").filter(|v| !v.is_null()).unwrap_or(&object["capacity"]);
            if let Some(limit) = bytes(limit) {
                cycle.pools.entry(class.into()).or_default().push(Pool { topology, limit });
            }
        }
        cycle.volumes = api.store().list("", "persistentvolumes", None).0;
        cycle
    }

    pub(super) fn fits(&self, node: &Value) -> bool {
        // A matching PV consumes no new capacity and can cover only one claim.
        let mut chosen = HashSet::new();
        for &(claim, class, requested) in &self.claims {
            let available = self.volumes.iter().filter(|v| !chosen.contains(s(v, "/metadata/name")));
            if let Some(pv) = csi::matching_candidate(claim, Some(node), available) {
                chosen.insert(s(pv, "/metadata/name"));
                continue;
            }
            if !self.pools.get(class).into_iter().flatten()
                .any(|pool| pool.limit >= requested && pool.topology.matches(node))
            {
                return false;
            }
        }
        true
    }
}
