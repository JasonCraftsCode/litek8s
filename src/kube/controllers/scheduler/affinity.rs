//! InterPodAffinity filtering and scoring for Kubernetes v1.33.13.

use std::cell::OnceCell;
use std::collections::HashMap;

use serde_json::Value;

use super::PodsByNode;
use super::s;
use crate::kube::controllers::util::is_terminal;
use crate::kube::selector::LabelSelector;
use crate::kube::server::ApiState;

pub(super) const REQUIRED: &str = "node(s) didn't match pod affinity rules";
const ANTI: &str = "node(s) didn't match pod anti-affinity rules";
const EXISTING_ANTI: &str = "node(s) didn't satisfy existing pods anti-affinity rules";

const REQUIRED_TERMS: &str = "requiredDuringSchedulingIgnoredDuringExecution";
const PREFERRED_TERMS: &str = "preferredDuringSchedulingIgnoredDuringExecution";
const HARD_AFFINITY_WEIGHT: i64 = 1;
const PLUGIN_WEIGHT: i64 = 2;

type TopologyCounts<'a> = HashMap<(&'a str, &'a str), i64>;

struct Term<'a> {
    topology_key: &'a str,
    selector: Option<LabelSelector>,
    namespaces: &'a [Value],
    namespace_selector: Option<LabelSelector>,
    default_namespace: Option<&'a str>,
}

impl<'a> Term<'a> {
    fn parse(term: &'a Value, own_namespace: &'a str) -> Self {
        let selector = LabelSelector::from_object(term.get("labelSelector"));
        let namespaces = terms(term, "namespaces");
        let namespace_selector = LabelSelector::from_object(term.get("namespaceSelector"));
        Self {
            topology_key: s(term, "/topologyKey"),
            selector,
            namespaces,
            namespace_selector,
            default_namespace: (namespaces.is_empty()
                && term.get("namespaceSelector").is_none_or(Value::is_null))
            .then_some(own_namespace),
        }
    }

    fn matches(&self, pod: &Value, namespaces: &Namespaces<'_>, existing_rule: bool) -> bool {
        if !self
            .selector
            .as_ref()
            .is_some_and(|selector| selector.matches(pod))
        {
            return false;
        }
        let namespace = s(pod, "/metadata/namespace");
        if self
            .namespaces
            .iter()
            .any(|ns| ns.as_str() == Some(namespace))
        {
            return true;
        }
        let Some(selector) = &self.namespace_selector else {
            return self.default_namespace == Some(namespace);
        };
        if selector.is_empty() {
            return true;
        }

        // Incoming rules expand namespaceSelector to names in the snapshot.
        // Existing rules evaluate against the incoming namespace's labels.
        match namespaces.get(namespace) {
            Some(namespace) => selector.matches(namespace),
            None => existing_rule && selector.matches_labels(None),
        }
    }

    fn domain(&self, node: &'a Value) -> Option<(&'a str, &'a str)> {
        let value = node
            .pointer("/metadata/labels")?
            .get(self.topology_key)?
            .as_str()?;
        Some((self.topology_key, value))
    }
}

fn terms<'a>(rules: &'a Value, field: &str) -> &'a [Value] {
    rules
        .get(field)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

struct Namespaces<'a> {
    api: &'a ApiState,
    snapshot: OnceCell<HashMap<String, Value>>,
}

impl Namespaces<'_> {
    fn get(&self, name: &str) -> Option<&Value> {
        self.snapshot
            .get_or_init(|| {
                self.api
                    .store()
                    .list("", "namespaces", None)
                    .0
                    .into_iter()
                    .map(|ns| (s(&ns, "/metadata/name").to_owned(), ns))
                    .collect()
            })
            .get(name)
    }
}

/// One scheduling cycle. Index by topology once across all nodes, including
/// nodes that the incoming Pod cannot use. Preemption adjusts only the
/// contributions of the candidate's local victims.
pub(super) struct Cycle<'a> {
    pod: &'a Value,
    namespaces: Namespaces<'a>,
    required: Vec<Term<'a>>,
    anti: Vec<Term<'a>>,
    self_matches: bool,
    affinity_counts: TopologyCounts<'a>,
    anti_counts: TopologyCounts<'a>,
    existing_anti_counts: TopologyCounts<'a>,
    scores: TopologyCounts<'a>,
}

impl<'a> Cycle<'a> {
    pub(super) fn new(
        api: &'a ApiState,
        pod: &'a Value,
        nodes: &'a [Value],
        assigned: &PodsByNode<'a>,
    ) -> Self {
        let rules = pod.pointer("/spec/affinity").unwrap_or(&Value::Null);
        let ns = s(pod, "/metadata/namespace");
        let required = |field: &str| {
            terms(&rules[field], REQUIRED_TERMS)
                .iter()
                .map(|term| Term::parse(term, ns))
                .collect()
        };
        let mut cycle = Self {
            pod,
            namespaces: Namespaces {
                api,
                snapshot: OnceCell::new(),
            },
            required: required("podAffinity"),
            anti: required("podAntiAffinity"),
            self_matches: false,
            affinity_counts: HashMap::new(),
            anti_counts: HashMap::new(),
            existing_anti_counts: HashMap::new(),
            scores: HashMap::new(),
        };
        cycle.self_matches = cycle.matches_all_required(pod);
        let preferred: Vec<_> = ["podAffinity", "podAntiAffinity"]
            .into_iter()
            .zip([1, -1])
            .flat_map(|(field, sign)| {
                terms(&rules[field], PREFERRED_TERMS)
                    .iter()
                    .filter_map(move |weighted| {
                        Some((
                            Term::parse(weighted.get("podAffinityTerm")?, ns),
                            signed_weight(weighted.get("weight")?, sign)?,
                        ))
                    })
            })
            .collect();
        for node in nodes {
            let Some(peers) = assigned.get(s(node, "/metadata/name")) else {
                continue;
            };
            if node
                .pointer("/metadata/labels")
                .and_then(Value::as_object)
                .is_none_or(|labels| labels.is_empty())
            {
                continue;
            }
            for peer in peers {
                // Succeeded and Failed Pods leave the scheduler cache. A
                // nonterminal Pod with deletionTimestamp still counts.
                if !affinity_peer(peer) {
                    continue;
                }
                cycle.adjust(node, peer, 1);
                for (term, weight) in &preferred {
                    if term.matches(peer, &cycle.namespaces, false)
                        && let Some(domain) = term.domain(node)
                    {
                        add_score(&mut cycle.scores, domain, *weight);
                    }
                }
                cycle.score_peer_rules(node, peer);
            }
        }
        cycle
    }

    fn matches_all_required(&self, pod: &Value) -> bool {
        !self.required.is_empty()
            && self
                .required
                .iter()
                .all(|term| term.matches(pod, &self.namespaces, false))
    }

    fn score_peer_rules(&mut self, node: &'a Value, peer: &'a Value) {
        let Some(rules) = peer.pointer("/spec/affinity") else {
            return;
        };
        let ns = s(peer, "/metadata/namespace");
        let mut score = |term: &'a Value, weight| {
            let term = Term::parse(term, ns);
            if term.matches(self.pod, &self.namespaces, true)
                && let Some(domain) = term.domain(node)
            {
                add_score(&mut self.scores, domain, weight);
            }
        };
        for term in terms(&rules["podAffinity"], REQUIRED_TERMS) {
            score(term, HARD_AFFINITY_WEIGHT);
        }
        for (field, sign) in [("podAffinity", 1), ("podAntiAffinity", -1)] {
            for weighted in terms(&rules[field], PREFERRED_TERMS) {
                if let (Some(term), Some(weight)) = (
                    weighted.get("podAffinityTerm"),
                    weighted
                        .get("weight")
                        .and_then(|weight| signed_weight(weight, sign)),
                ) {
                    score(term, weight);
                }
            }
        }
    }

    pub(super) fn adjust(&mut self, node: &'a Value, peer: &'a Value, delta: i64) {
        if !affinity_peer(peer) {
            return;
        }
        let bump = |counts: &mut TopologyCounts<'a>, term: &Term<'a>| {
            if let Some(pair) = term.domain(node) {
                let count = counts.entry(pair).or_default();
                *count += delta;
                if *count == 0 {
                    counts.remove(&pair);
                }
            }
        };
        if self.matches_all_required(peer) {
            for term in &self.required {
                bump(&mut self.affinity_counts, term);
            }
        }
        for term in &self.anti {
            if term.matches(peer, &self.namespaces, false) {
                bump(&mut self.anti_counts, term);
            }
        }
        if let Some(anti) = peer.pointer("/spec/affinity/podAntiAffinity") {
            let ns = s(peer, "/metadata/namespace");
            for value in terms(anti, REQUIRED_TERMS) {
                let term = Term::parse(value, ns);
                if term.matches(self.pod, &self.namespaces, true) {
                    bump(&mut self.existing_anti_counts, &term);
                }
            }
        }
    }

    pub(super) fn has_hard_rules(&self) -> bool {
        !self.required.is_empty() || !self.anti.is_empty() || !self.existing_anti_counts.is_empty()
    }

    pub(super) fn filter(&self, node: &'a Value) -> Result<(), &'static str> {
        let bootstrap = self.affinity_counts.is_empty() && self.self_matches;
        for term in &self.required {
            let Some(pair) = term.domain(node) else {
                return Err(REQUIRED);
            };
            if !bootstrap && !self.affinity_counts.contains_key(&pair) {
                return Err(REQUIRED);
            }
        }
        if node_counts(node, &self.anti_counts).any(|count| count > 0) {
            return Err(ANTI);
        }
        if node_counts(node, &self.existing_anti_counts).any(|count| count > 0) {
            return Err(EXISTING_ANTI);
        }
        Ok(())
    }

    pub(super) fn has_scores(&self) -> bool {
        !self.scores.is_empty()
    }

    /// Normalize over feasible candidates and apply the default plugin weight.
    pub(super) fn scores(&self, nodes: impl Iterator<Item = &'a Value>) -> Vec<i64> {
        let mut scores: Vec<i64> = nodes
            .map(|node| node_counts(node, &self.scores).sum())
            .collect();
        if let Some((&min, &max)) = scores.iter().min().zip(scores.iter().max()) {
            for score in &mut scores {
                let span = max.saturating_sub(min);
                let normalized = if span == 0 {
                    0
                } else {
                    (i128::from(100) * i128::from(score.saturating_sub(min)) / i128::from(span))
                        as i64
                };
                *score = PLUGIN_WEIGHT.saturating_mul(normalized);
            }
        }
        scores
    }
}

/// The same int32 rule admission uses. A persisted float, string, or
/// out-of-range weight contributes nothing and cannot change sign.
fn signed_weight(weight: &Value, sign: i64) -> Option<i64> {
    let weight = i64::from(crate::kube::validation::preferred_affinity_weight(Some(weight))?);
    Some(weight.saturating_mul(sign))
}

fn add_score<'a>(scores: &mut TopologyCounts<'a>, domain: (&'a str, &'a str), weight: i64) {
    let entry = scores.entry(domain).or_default();
    *entry = entry.saturating_add(weight);
}

fn affinity_peer(pod: &Value) -> bool {
    !is_terminal(pod)
}

fn node_counts<'m>(
    node: &'m Value,
    counts: &'m TopologyCounts<'_>,
) -> impl Iterator<Item = i64> + 'm {
    let labels = if counts.is_empty() {
        None
    } else {
        node.pointer("/metadata/labels").and_then(Value::as_object)
    };
    labels
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| counts.get(&(key.as_str(), value.as_str()?)).copied())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(name: &str, labels: Value) -> Value {
        json!({"metadata": {"name": name, "labels": labels}})
    }

    fn pod(ns: &str, node: &str, labels: Value, rules: Value) -> Value {
        json!({"metadata": {"namespace": ns, "labels": labels}, "spec": {"nodeName": node, "affinity": rules}})
    }

    fn assigned(pods: &[Value]) -> PodsByNode<'_> {
        let mut assigned = PodsByNode::new();
        for peer in pods {
            assigned
                .entry(s(peer, "/spec/nodeName"))
                .or_default()
                .push(peer);
        }
        assigned
    }

    fn term(topology: &str, labels: Value) -> Value {
        json!({"topologyKey": topology, "labelSelector": {"matchLabels": labels}})
    }

    #[test]
    fn required_terms_match_one_peer_and_bootstrap_only_without_a_matching_domain() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let nodes = [
            node("a", json!({"zone": "east", "rack": "one"})),
            node("b", json!({"zone": "east", "rack": "one"})),
            node("c", json!({"zone": "west", "rack": "two"})),
            node("d", json!({"zone": "west"})),
        ];
        let incoming = pod(
            "default",
            "",
            json!({}),
            json!({"podAffinity": {REQUIRED_TERMS: [
                term("zone", json!({"app": "web"})),
                term("rack", json!({"team": "a"})),
            ]}}),
        );
        let mut peers = vec![
            pod("default", "a", json!({"app": "web"}), Value::Null),
            pod("default", "a", json!({"team": "a"}), Value::Null),
        ];
        let cycle = Cycle::new(&api, &incoming, &nodes, &assigned(&peers));
        assert_eq!(cycle.filter(&nodes[1]), Err(REQUIRED));
        drop(cycle);

        peers[0]["metadata"]["labels"]["team"] = json!("a");
        let cycle = Cycle::new(&api, &incoming, &nodes, &assigned(&peers));
        assert_eq!(cycle.filter(&nodes[1]), Ok(()));
        drop(cycle);
        // Succeeded and Failed leave the cache, including while terminating.
        // A Running Pod with deletionTimestamp stays a peer.
        peers[0]["status"]["phase"] = json!("Succeeded");
        peers[0]["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
        let cycle = Cycle::new(&api, &incoming, &nodes, &assigned(&peers));
        assert_eq!(cycle.filter(&nodes[1]), Err(REQUIRED));
        drop(cycle);
        peers[0]["status"]["phase"] = json!("Failed");
        let cycle = Cycle::new(&api, &incoming, &nodes, &assigned(&peers));
        assert_eq!(cycle.filter(&nodes[1]), Err(REQUIRED));
        drop(cycle);
        peers[0]["status"]["phase"] = json!("Running");
        let cycle = Cycle::new(&api, &incoming, &nodes, &assigned(&peers));
        assert_eq!(cycle.filter(&nodes[1]), Ok(()));
        assert_eq!(cycle.filter(&nodes[2]), Err(REQUIRED));

        let mut bootstrap = incoming.clone();
        bootstrap["metadata"]["labels"] = json!({"app": "web", "team": "a"});
        let cycle = Cycle::new(&api, &bootstrap, &nodes, &HashMap::new());
        assert_eq!(cycle.filter(&nodes[2]), Ok(()));
        assert_eq!(cycle.filter(&nodes[3]), Err(REQUIRED));
        let cycle = Cycle::new(&api, &bootstrap, &nodes, &assigned(&peers));
        assert_eq!(cycle.filter(&nodes[2]), Err(REQUIRED));

        bootstrap["spec"]["affinity"]["podAffinity"][REQUIRED_TERMS][0]["labelSelector"] =
            Value::Null;
        let cycle = Cycle::new(&api, &bootstrap, &nodes, &HashMap::new());
        assert_eq!(cycle.filter(&nodes[0]), Err(REQUIRED));
    }

    #[test]
    fn namespace_union_and_empty_selector_apply_to_both_directions() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.create_object(
            "",
            "namespaces",
            None,
            json!({"metadata": {"name": "selected", "labels": {"team": "a"}}}),
        )
        .unwrap();
        let nodes = [
            node("a", json!({"zone": "east"})),
            node("b", json!({"zone": "east"})),
            node("c", json!({"zone": "west"})),
            node("d", json!({})),
        ];
        let mut rule = term("zone", json!({"app": "web"}));
        let peers = [
            pod("selected", "a", json!({"app": "web"}), Value::Null),
            pod("explicit", "c", json!({"app": "web"}), Value::Null),
        ];
        let incoming = |term| {
            pod(
                "default",
                "",
                json!({}),
                json!({"podAntiAffinity": {REQUIRED_TERMS: [term]}}),
            )
        };
        let get_cycle = |incoming| Cycle::new(&api, incoming, &nodes, &assigned(&peers));

        rule["namespaceSelector"] = Value::Null;
        let pending = incoming(rule.clone());
        assert_eq!(get_cycle(&pending).filter(&nodes[1]), Ok(()));
        rule["namespaces"] = json!(["explicit"]);
        rule["namespaceSelector"] = json!({"matchLabels": {"team": "a"}});
        let pending = incoming(rule.clone());
        let cycle = get_cycle(&pending);
        assert_eq!(cycle.filter(&nodes[1]), Err(ANTI));
        assert_eq!(cycle.filter(&nodes[2]), Err(ANTI));
        assert_eq!(cycle.filter(&nodes[3]), Ok(()));

        rule["namespaces"] = json!([]);
        rule["namespaceSelector"] = json!({});
        let peers = [pod(
            "default",
            "a",
            json!({}),
            json!({"podAntiAffinity": {REQUIRED_TERMS: [rule]}}),
        )];
        let incoming = pod("elsewhere", "", json!({"app": "web"}), Value::Null);
        let cycle = Cycle::new(&api, &incoming, &nodes, &assigned(&peers));
        assert_eq!(cycle.filter(&nodes[1]), Err(EXISTING_ANTI));
        assert_eq!(cycle.filter(&nodes[2]), Ok(()));
    }

    #[test]
    fn scores_combine_incoming_and_existing_preferences_then_normalize_on_feasible_nodes() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let nodes = [
            node("a", json!({"zone": "east", "host": "a"})),
            node("b", json!({"zone": "east", "host": "b"})),
            node("c", json!({"zone": "west", "host": "c"})),
            node("d", json!({"zone": "north", "host": "d"})),
        ];
        let preferred = |weight, term| json!({"weight": weight, "podAffinityTerm": term});
        let client = term("host", json!({"app": "client"}));
        let peers = [
            pod(
                "default",
                "a",
                json!({"app": "peer"}),
                json!({"podAffinity": {REQUIRED_TERMS: [client]}}),
            ),
            pod(
                "default",
                "c",
                json!({"app": "peer"}),
                json!({"podAntiAffinity": {PREFERRED_TERMS: [preferred(9, client)]}}),
            ),
        ];
        let incoming = pod(
            "default",
            "",
            json!({"app": "client"}),
            json!({
                "podAffinity": {PREFERRED_TERMS: [preferred(7, term("zone", json!({"app": "peer"})))]},
                "podAntiAffinity": {PREFERRED_TERMS: [preferred(2, term("host", json!({"app": "peer"})))]},
            }),
        );
        let cycle = Cycle::new(&api, &incoming, &nodes, &assigned(&peers));
        // Raw scores 6, 7 and -4 across the three feasible nodes.
        assert_eq!(cycle.scores(nodes[..3].iter()), vec![180, 200, 0]);
        assert_eq!(
            cycle.scores([&nodes[0], &nodes[1]].into_iter()),
            vec![0, 200]
        );
        let unconstrained = pod("default", "", json!({"app": "client"}), Value::Null);
        let cycle = Cycle::new(&api, &unconstrained, &nodes, &assigned(&peers));
        assert_eq!(cycle.scores(nodes[..3].iter()), vec![200, 180, 0]);
    }

    #[test]
    fn terminal_peers_drop_out_of_both_directions_and_preemption_simulation() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let nodes = [node("a", json!({"kubernetes.io/hostname": "a"}))];
        let incoming = pod(
            "default",
            "",
            json!({"app": "new"}),
            json!({"podAntiAffinity": {REQUIRED_TERMS: [term("kubernetes.io/hostname", json!({"app": "web"}))]}}),
        );
        let mut running = pod("default", "a", json!({"app": "web"}), Value::Null);
        running["status"]["phase"] = json!("Running");
        let mut terminating = running.clone();
        terminating["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
        let mut succeeded = running.clone();
        succeeded["status"]["phase"] = json!("Succeeded");
        let mut failed = running.clone();
        failed["status"]["phase"] = json!("Failed");
        failed["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
        let existing = pod(
            "default",
            "a",
            json!({}),
            json!({"podAntiAffinity": {REQUIRED_TERMS: [term("kubernetes.io/hostname", json!({"app": "new"}))]}}),
        );
        let mut existing_done = existing.clone();
        existing_done["status"]["phase"] = json!("Succeeded");
        let done = [succeeded.clone(), failed.clone(), existing_done];
        let cycle = Cycle::new(&api, &incoming, &nodes, &assigned(&done));
        assert_eq!(cycle.filter(&nodes[0]), Ok(()));

        let peers = [
            running.clone(),
            terminating.clone(),
            succeeded,
            failed,
            existing,
        ];
        let mut cycle = Cycle::new(&api, &incoming, &nodes, &assigned(&peers));
        assert_eq!(cycle.filter(&nodes[0]), Err(ANTI));
        cycle.adjust(&nodes[0], &peers[3], -1);
        assert_eq!(cycle.filter(&nodes[0]), Err(ANTI));
        cycle.adjust(&nodes[0], &peers[2], -1);
        assert_eq!(cycle.filter(&nodes[0]), Err(ANTI));
        cycle.adjust(&nodes[0], &peers[1], -1);
        assert_eq!(cycle.filter(&nodes[0]), Err(ANTI));
        cycle.adjust(&nodes[0], &peers[0], -1);
        assert_eq!(cycle.filter(&nodes[0]), Err(EXISTING_ANTI));
        let mut existing_live = peers[4].clone();
        existing_live["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
        existing_live["status"]["phase"] = json!("Running");
        cycle.adjust(&nodes[0], &peers[4], -1);
        cycle.adjust(&nodes[0], &existing_live, 1);
        assert_eq!(cycle.filter(&nodes[0]), Err(EXISTING_ANTI));
        cycle.adjust(&nodes[0], &existing_live, -1);
        assert_eq!(cycle.filter(&nodes[0]), Ok(()));
    }

    #[test]
    fn invalid_preferred_weights_cannot_invert_or_overflow_the_score() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let nodes = [
            node("a", json!({"zone": "east"})),
            node("b", json!({"zone": "west"})),
        ];
        let preferred = |weight: Value, anti: bool| {
            let field = if anti {
                "podAntiAffinity"
            } else {
                "podAffinity"
            };
            json!({field: {PREFERRED_TERMS: [{"weight": weight, "podAffinityTerm": term("zone", json!({"app": "peer"}))}]}})
        };
        let peer = pod("default", "a", json!({"app": "peer"}), Value::Null);
        for weight in [
            json!(0),
            json!(-5),
            json!(101),
            json!(50.0),
            json!(1.5),
            json!("50"),
            json!(3_000_000_000u64),
            json!(i64::MAX),
            json!(i64::MIN),
        ] {
            for anti in [false, true] {
                let incoming = pod("default", "", json!({}), preferred(weight.clone(), anti));
                let peers = [peer.clone()];
                let cycle = Cycle::new(&api, &incoming, &nodes, &assigned(&peers));
                assert_eq!(
                    cycle.scores(nodes.iter()),
                    vec![0, 0],
                    "{weight} anti={anti}"
                );
            }
        }
        let incoming = pod(
            "default",
            "",
            json!({"app": "peer"}),
            preferred(json!(10), false),
        );
        for malformed in [json!(i64::MIN), json!(50.0), json!("50")] {
            let mut huge = peer.clone();
            huge["spec"]["affinity"] = preferred(malformed, true);
            let peers = [huge];
            let cycle = Cycle::new(&api, &incoming, &nodes, &assigned(&peers));
            assert_eq!(cycle.scores(nodes.iter()), vec![200, 0]);
        }
    }
}
