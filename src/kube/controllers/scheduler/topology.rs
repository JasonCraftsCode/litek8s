//! Pod topology spread for explicitly constrained Pods. See Kubernetes v1.33
//! `pkg/scheduler/framework/plugins/podtopologyspread`.

use std::collections::HashMap;

use serde_json::Value;

use super::{SCHEDULING_TAINTS, node_selector_and_affinity_match, untolerated_taint};
use crate::kube::controllers::util::{is_active, s};
use crate::kube::selector::LabelSelector;

const HOSTNAME: &str = "kubernetes.io/hostname";
pub(super) const SKEW: &str = "node(s) didn't match pod topology spread constraints";
const MISSING_LABEL: &str =
    "node(s) didn't match pod topology spread constraints (missing required label)";

type DomainCounts<'a> = HashMap<&'a str, i64>;

struct Constraint<'a> {
    key: &'a str,
    max_skew: i64,
    min_domains: usize,
    selector: Option<LabelSelector>,
    honor_affinity: bool,
    honor_taints: bool,
}

impl Constraint<'_> {
    fn count(&self, pods: &[&Value]) -> i64 {
        // Upstream skips an empty selector when counting peers, even though
        // that selector matches the incoming Pod when computing hard skew.
        self.selector
            .as_ref()
            .filter(|selector| !selector.is_empty())
            .map_or(0, |selector| {
                pods.iter().filter(|p| selector.matches(p)).count() as i64
            })
    }
}

struct HardConstraint<'a> {
    constraint: Constraint<'a>,
    counts: DomainCounts<'a>,
    minimum: i64,
    self_match: i64,
}

pub(super) struct Spread<'a> {
    namespace: &'a str,
    spec: &'a Value,
    pods_by_node: HashMap<&'a str, Vec<&'a Value>>,
    hard: Vec<HardConstraint<'a>>,
    soft: Vec<Constraint<'a>>,
}

impl<'a> Spread<'a> {
    pub(super) fn new(pod: &'a Value, nodes: &'a [Value], pods: &'a [Value]) -> Option<Self> {
        let spec = pod.get("spec")?;
        let raw_constraints = spec.get("topologySpreadConstraints")?.as_array()?;
        let mut hard = Vec::new();
        let mut soft = Vec::new();
        let labels = pod.pointer("/metadata/labels");
        for raw in raw_constraints {
            let constraints = match s(raw, "/whenUnsatisfiable") {
                "DoNotSchedule" => &mut hard,
                "ScheduleAnyway" => &mut soft,
                _ => continue,
            };
            let mut selector = LabelSelector::from_object(raw.get("labelSelector"));
            if let Some(selector) = &mut selector {
                for key in raw
                    .get("matchLabelKeys")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if let Some(value) = labels.and_then(|l| l.get(key)).and_then(Value::as_str) {
                        selector.add_match_label(key, value);
                    }
                }
            }
            constraints.push(Constraint {
                key: s(raw, "/topologyKey"),
                max_skew: positive_int32(raw, "maxSkew").into(),
                min_domains: positive_int32(raw, "minDomains") as usize,
                selector,
                honor_affinity: s(raw, "/nodeAffinityPolicy") != "Ignore",
                honor_taints: s(raw, "/nodeTaintsPolicy") == "Honor",
            });
        }
        if hard.is_empty() && soft.is_empty() {
            return None;
        }

        let namespace = s(pod, "/metadata/namespace");
        let mut spread = Self {
            namespace,
            spec,
            pods_by_node: HashMap::new(),
            hard: Vec::new(),
            soft,
        };
        for peer in pods {
            let node = s(peer, "/spec/nodeName");
            if !node.is_empty() && spread.is_counted_peer(peer) {
                spread.pods_by_node.entry(node).or_default().push(peer);
            }
        }

        if !hard.is_empty() {
            let mut counts = vec![HashMap::new(); hard.len()];
            // Hard minima include every policy-eligible domain, even if the
            // nodes in that domain fail a separate scheduling filter.
            spread.for_each_domain(nodes, &hard, |i, constraint, domain, node| {
                *counts[i].entry(domain).or_default() += constraint.count(spread.pods_on(node));
            });
            spread.hard = hard
                .into_iter()
                .zip(counts)
                .map(|(constraint, counts)| {
                    let minimum = if counts.len() >= constraint.min_domains {
                        counts.values().min().copied().unwrap_or(0)
                    } else {
                        0
                    };
                    let self_match = i64::from(
                        constraint
                            .selector
                            .as_ref()
                            .is_some_and(|selector| selector.matches_labels(labels)),
                    );
                    HardConstraint {
                        constraint,
                        counts,
                        minimum,
                        self_match,
                    }
                })
                .collect();
        }
        Some(spread)
    }

    fn is_counted_peer(&self, pod: &Value) -> bool {
        // Succeeded and Failed Pods are outside the scheduler cache. A
        // nonterminal Pod with deletionTimestamp is excluded here too;
        // inter-pod affinity still counts that Pod.
        s(pod, "/metadata/namespace") == self.namespace && is_active(pod)
    }

    fn pods_on(&self, node: &Value) -> &[&Value] {
        self.pods_by_node
            .get(s(node, "/metadata/name"))
            .map_or(&[], Vec::as_slice)
    }

    fn for_each_domain(
        &self,
        nodes: &'a [Value],
        constraints: &[Constraint<'_>],
        mut visit: impl FnMut(usize, &Constraint<'_>, &'a str, &'a Value),
    ) {
        let honors_affinity = constraints.iter().any(|c| c.honor_affinity);
        let honors_taints = constraints.iter().any(|c| c.honor_taints);
        for node in nodes {
            let labels = node.pointer("/metadata/labels");
            if !has_topologies(labels, constraints.iter().map(|c| c.key)) {
                continue;
            }
            let affinity_matches =
                !honors_affinity || node_selector_and_affinity_match(self.spec, node);
            let taints_tolerated =
                !honors_taints || untolerated_taint(self.spec, node, SCHEDULING_TAINTS).is_none();
            for (i, constraint) in constraints.iter().enumerate() {
                if (!constraint.honor_affinity || affinity_matches)
                    && (!constraint.honor_taints || taints_tolerated)
                    && let Some(domain) = topology_value(labels, constraint.key)
                {
                    visit(i, constraint, domain, node);
                }
            }
        }
    }

    pub(super) fn has_hard_labels(&self, node: &Value) -> bool {
        has_topologies(
            node.pointer("/metadata/labels"),
            self.hard.iter().map(|c| c.constraint.key),
        )
    }

    pub(super) fn has_hard(&self) -> bool {
        !self.hard.is_empty()
    }

    pub(super) fn filter(&self, node: &Value, victims: &[&Value]) -> Result<(), &'static str> {
        let labels = node.pointer("/metadata/labels");
        for hard in &self.hard {
            let constraint = &hard.constraint;
            let domain = topology_value(labels, constraint.key).ok_or(MISSING_LABEL)?;
            let count = hard.counts.get(domain).copied().unwrap_or(0);
            let removed = if victims.is_empty() {
                0
            } else {
                constraint
                    .selector
                    .as_ref()
                    .filter(|selector| !selector.is_empty())
                    .map_or(0, |selector| {
                        victims
                            .iter()
                            .filter(|p| self.is_counted_peer(p) && selector.matches(p))
                            .count() as i64
                    })
            };
            // Simulated preemption only lowers the count of the candidate's
            // domain. It can also lower the global minimum for that rule.
            let remaining = count - removed;
            let minimum = if removed > 0 {
                hard.minimum.min(remaining)
            } else {
                hard.minimum
            };
            let skew = remaining + hard.self_match - minimum;
            if skew > constraint.max_skew {
                return Err(SKEW);
            }
        }
        Ok(())
    }

    pub(super) fn has_soft(&self) -> bool {
        !self.soft.is_empty()
    }

    pub(super) fn scores(
        &self,
        nodes: &'a [Value],
        candidates: impl Iterator<Item = &'a Value> + Clone,
    ) -> Vec<i64> {
        let mut counts = vec![HashMap::new(); self.soft.len()];
        let mut labeled = 0;
        let has_soft_labels = |labels| has_topologies(labels, self.soft.iter().map(|c| c.key));
        for node in candidates.clone() {
            let labels = node.pointer("/metadata/labels");
            if !has_soft_labels(labels) {
                continue;
            }
            labeled += 1;
            for (constraint, counts) in self.soft.iter().zip(&mut counts) {
                if constraint.key != HOSTNAME
                    && let Some(domain) = topology_value(labels, constraint.key)
                {
                    counts.entry(domain).or_insert(0);
                }
            }
        }
        // Score only domains represented among the feasible nodes, but count
        // peers on all policy-eligible nodes in those domains. The hostname
        // rule is scored per candidate node, even for repeated label values.
        if counts.iter().any(|counts| !counts.is_empty()) {
            self.for_each_domain(nodes, &self.soft, |i, constraint, domain, node| {
                if let Some(count) = counts[i].get_mut(domain) {
                    *count += constraint.count(self.pods_on(node));
                }
            });
        }
        let weights: Vec<_> = self
            .soft
            .iter()
            .zip(&counts)
            .map(|(constraint, counts)| {
                let size = if constraint.key == HOSTNAME {
                    labeled
                } else {
                    counts.len()
                };
                ((size + 2) as f64).ln()
            })
            .collect();
        let raw: Vec<_> = candidates
            .map(|node| {
                let labels = node.pointer("/metadata/labels");
                if !has_soft_labels(labels) {
                    return None;
                }
                let score: f64 = self
                    .soft
                    .iter()
                    .zip(&counts)
                    .zip(&weights)
                    .map(|((constraint, counts), weight)| {
                        let count = if constraint.key == HOSTNAME {
                            constraint.count(self.pods_on(node))
                        } else {
                            topology_value(labels, constraint.key)
                                .and_then(|domain| counts.get(domain))
                                .copied()
                                .unwrap_or(0)
                        };
                        count as f64 * weight + (constraint.max_skew - 1) as f64
                    })
                    .sum();
                Some(score.round() as i64)
            })
            .collect();
        let min = raw.iter().flatten().copied().min().unwrap_or(0);
        let max = raw.iter().flatten().copied().max().unwrap_or(0);
        raw.into_iter()
            .map(|score| match score {
                None => 0,
                Some(_) if max == 0 => 100,
                Some(score) => 100 * (max + min - score) / max,
            })
            .collect()
    }
}

fn has_topologies<'a>(labels: Option<&Value>, mut keys: impl Iterator<Item = &'a str>) -> bool {
    keys.all(|key| topology_value(labels, key).is_some())
}

fn topology_value<'a>(labels: Option<&'a Value>, key: &str) -> Option<&'a str> {
    labels?.get(key)?.as_str()
}

fn positive_int32(constraint: &Value, key: &str) -> i32 {
    constraint
        .get(key)
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .filter(|&n| n > 0)
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn soft_hostname_scores_match_upstream_normalization_and_selector_counting() {
        let nodes = [
            json!({"metadata": {"name": "a", "labels": {HOSTNAME: "shared"}}}),
            json!({"metadata": {"name": "b", "labels": {HOSTNAME: "shared"}}}),
            json!({"metadata": {"name": "c", "labels": {HOSTNAME: "c"}}}),
            json!({"metadata": {"name": "d", "labels": {HOSTNAME: "d"}}}),
            json!({"metadata": {"name": "missing"}}),
        ];
        let peer = |node, namespace, revision| {
            json!({
                "metadata": {"namespace": namespace, "labels": {"app": "test", "revision": revision}},
                "spec": {"nodeName": node},
            })
        };
        let mut deleting = peer("c", "test", "v2");
        deleting["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
        let mut finished = peer("b", "test", "v2");
        finished["status"]["phase"] = json!("Succeeded");
        let mut failed = peer("b", "test", "v2");
        failed["status"]["phase"] = json!("Failed");
        let pods = [
            peer("a", "test", "v2"),
            peer("a", "test", "v2"),
            peer("b", "test", "v2"),
            finished,
            failed,
            peer("c", "test", "v1"),
            peer("c", "other", "v2"),
            deleting,
            peer("d", "test", "v2"),
            peer("d", "test", "v2"),
            peer("d", "test", "v2"),
            peer("", "test", "v2"),
        ];
        let mut pod = json!({"metadata": {"namespace": "test", "labels": {"app": "test", "revision": "v2"}},
            "spec": {"topologySpreadConstraints": [{"topologyKey": HOSTNAME, "maxSkew": 2,
                "whenUnsatisfiable": "ScheduleAnyway", "matchLabelKeys": ["revision", "absent"],
                "labelSelector": {"matchExpressions": [{"key": "app", "operator": "In", "values": ["test"]}]}}]}});
        // The v1.33 scoring fixture for maxSkew=2 and counts 2/1/0/3.
        let spread = Spread::new(&pod, &nodes, &pods).unwrap();
        assert_eq!(spread.scores(&nodes, nodes.iter()), [33, 66, 100, 16, 0]);

        let rule = &mut pod["spec"]["topologySpreadConstraints"][0];
        rule["labelSelector"] = Value::Null;
        let spread = Spread::new(&pod, &nodes, &pods).unwrap();
        assert_eq!(spread.scores(&nodes, nodes.iter()), [100, 100, 100, 100, 0]);

        let rule = &mut pod["spec"]["topologySpreadConstraints"][0];
        rule["labelSelector"] = json!({});
        let spread = Spread::new(&pod, &nodes, &pods).unwrap();
        assert_eq!(spread.scores(&nodes, nodes.iter()), [33, 66, 100, 16, 0]);

        pod["spec"]["topologySpreadConstraints"][0]["matchLabelKeys"] = json!([]);
        let spread = Spread::new(&pod, &nodes, &pods).unwrap();
        assert_eq!(spread.scores(&nodes, nodes.iter()), [100, 100, 100, 100, 0]);
    }

    #[test]
    fn hard_spread_counts_only_nodes_with_all_hard_keys_and_adds_self_on_match() {
        let nodes = [
            json!({"metadata": {"name": "a", "labels": {"zone": "east", "rack": "a"}}}),
            json!({"metadata": {"name": "b", "labels": {"zone": "west", "rack": "b"}}}),
            json!({"metadata": {"name": "no-rack", "labels": {"zone": "west"}}}),
        ];
        let pods = ["a", "no-rack"].map(|name| json!({
            "metadata": {"namespace": "test", "labels": {"app": "test"}}, "spec": {"nodeName": name},
        }));
        let mut pod = json!({"metadata": {"namespace": "test", "labels": {"app": "test"}},
        "spec": {"topologySpreadConstraints": [
            {"topologyKey": "zone", "whenUnsatisfiable": "DoNotSchedule", "maxSkew": 1,
                "labelSelector": {"matchLabels": {"app": "test"}}},
            {"topologyKey": "rack", "whenUnsatisfiable": "DoNotSchedule", "maxSkew": 3,
                "labelSelector": {"matchLabels": {"app": "test"}}},
        ]}});
        let spread = Spread::new(&pod, &nodes, &pods).unwrap();
        assert_eq!(spread.filter(&nodes[0], &[]), Err(SKEW));
        assert_eq!(spread.filter(&nodes[1], &[]), Ok(()));
        assert_eq!(spread.filter(&nodes[2], &[]), Err(MISSING_LABEL));

        pod["metadata"]["labels"]["app"] = json!("other");
        let spread = Spread::new(&pod, &nodes, &pods).unwrap();
        assert_eq!(spread.filter(&nodes[0], &[]), Ok(()));
    }
}
