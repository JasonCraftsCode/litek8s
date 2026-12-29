//! Capacity for dynamic WaitForFirstConsumer claims, sampled once per cycle.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::{ApiState, resources, s};
use crate::kube::{controllers::csi, selector::LabelSelector, validation};

struct Pool {
    topology: LabelSelector,
    limit: i128,
    capacity: i128,
}

#[derive(Default)]
struct Class {
    requested: i128,
    capacity: i128,
}

/// Kubernetes 1.37's default VolumeBinding shape is linear from 100 at
/// zero utilization to 0 at full utilization. Classes get equal weight.
fn score(classes: &HashMap<&str, Class>) -> i64 {
    if classes.is_empty() {
        return 0;
    }
    let total: i64 = classes.values().map(|class| {
        if class.requested >= class.capacity {
            0
        } else {
            100 - (class.requested * 100 / class.capacity) as i64
        }
    }).sum();
    let count = classes.len() as i64;
    (total + count / 2) / count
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
                let capacity = bytes(&object["capacity"]).unwrap_or_default();
                cycle.pools.entry(class.into()).or_default().push(Pool { topology, limit, capacity });
            }
        }
        cycle.volumes = api.store().list("", "persistentvolumes", None).0;
        cycle
    }

    pub(super) fn active(&self) -> bool {
        !self.claims.is_empty()
    }

    pub(super) fn score(&self, node: &Value) -> Option<i64> {
        if !self.active() {
            return Some(0);
        }
        let mut bindings = HashMap::<_, Class>::new();
        let mut provisions = HashMap::<_, Class>::new();
        // A matching PV consumes no new capacity and can cover only one claim.
        let mut chosen = HashSet::new();
        for &(claim, class, requested) in &self.claims {
            let available = self.volumes.iter().filter(|v| !chosen.contains(s(v, "/metadata/name")));
            if let Some(pv) = csi::matching_candidate(claim, Some(node), available) {
                chosen.insert(s(pv, "/metadata/name"));
                let entry = bindings.entry(class).or_default();
                entry.requested += requested;
                entry.capacity += bytes(&pv["spec"]["capacity"]["storage"]).unwrap_or_default();
                continue;
            }
            let pool = self.pools.get(class)?.iter()
                .find(|pool| pool.limit >= requested && pool.topology.matches(node))?;
            // Several claims can share one pool. Add their requests, but
            // count available space only once. The per-volume limit is only a filter.
            let entry = provisions.entry(class).or_default();
            entry.requested += requested;
            entry.capacity = pool.capacity;
        }
        Some(score(if bindings.is_empty() { &provisions } else { &bindings }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dynamic_claims_share_pool_capacity_and_classes_have_equal_weight() {
        let claim = json!({});
        let pool = |capacity| Pool { topology: LabelSelector::default(), limit: 100, capacity };
        let mut cycle = Cycle {
            claims: vec![(&claim, "one", 10), (&claim, "one", 20)],
            pools: HashMap::from([("one".into(), vec![pool(100)]), ("two".into(), vec![pool(20)])]),
            volumes: Vec::new(),
        };
        assert_eq!(cycle.score(&json!({})), Some(70));
        cycle.claims.push((&claim, "two", 3));
        assert_eq!(cycle.score(&json!({})), Some(78));
        cycle.claims.push((&claim, "two", 30));
        assert_eq!(cycle.score(&json!({})), Some(35));
        cycle.claims.push((&claim, "two", 101));
        assert_eq!(cycle.score(&json!({})), None);
    }
}
