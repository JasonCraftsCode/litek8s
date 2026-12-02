//! The v1 APF API defaults, bootstrap policy and request matching.
use serde::Deserialize;
use serde_json::{Value, json};

use crate::kube::cel::lib::{is_dns1123_label, is_dns1123_subdomain};
use crate::kube::rbac::{Attributes, UserInfo};

pub const GROUP: &str = "flowcontrol.apiserver.k8s.io";
pub const SCHEMAS: &str = "flowschemas";
pub const LEVELS: &str = "prioritylevelconfigurations";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Queuing {
    pub queues: usize,
    pub hand_size: usize,
    pub queue_length_limit: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Exempt,
    Reject,
    Queue(Queuing),
}

pub(super) struct Priority {
    pub name: String,
    pub uid: String,
    pub shares: u64,
    pub lendable_percent: u64,
    pub borrowing_limit_percent: Option<u64>,
    pub mode: Mode,
}

impl Priority {
    pub fn parse(obj: &Value) -> Result<Self, String> {
        let name = name(obj);
        let spec = &obj["spec"];
        let kind = spec["type"].as_str().unwrap_or_default();
        if (name == "exempt") != (kind == "Exempt") {
            return Err("spec.type: must be Exempt if and only if the name is exempt".into());
        }
        let (mode, policy, prefix) = match kind {
            "Exempt"
                if spec["limited"].is_null()
                    && (spec["exempt"].is_null() || spec["exempt"].is_object()) =>
            {
                (Mode::Exempt, &spec["exempt"], "spec.exempt")
            }
            "Limited" if spec["exempt"].is_null() && spec["limited"].is_object() => {
                let limited = &spec["limited"];
                let mode = match limited["limitResponse"]["type"].as_str() {
                    Some("Reject") if limited["limitResponse"]["queuing"].is_null() => Mode::Reject,
                    Some("Queue") => {
                        let queue: Queuing = serde_json::from_value(limited["limitResponse"]["queuing"].clone())
                            .map_err(|_| "spec.limited.limitResponse.queuing: expected positive integer queue settings")?;
                        if !(1..=10_000_000).contains(&queue.queues) || queue.queue_length_limit == 0
                            || queue.queue_length_limit > i32::MAX as usize
                        {
                            return Err("spec.limited.limitResponse.queuing: queues or queueLengthLimit is out of range".into());
                        }
                        if !(1..=queue.queues).contains(&queue.hand_size)
                            || (queue.queues as f64).log2() * queue.hand_size as f64 > 60.0
                        {
                            return Err("spec.limited.limitResponse.queuing.handSize: invalid hand size for this queue count".into());
                        }
                        Mode::Queue(queue)
                    }
                    _ => return Err("spec.limited.limitResponse: specify Queue or Reject, with queuing only for Queue".into()),
                };
                (mode, limited, "spec.limited")
            }
            _ => return Err("spec: specify the matching Limited or Exempt configuration".into()),
        };
        let integer = |field: &str, default, max| {
            let value = &policy[field];
            if value.is_null() {
                return Ok(default);
            }
            value
                .as_u64()
                .filter(|n| *n <= max)
                .ok_or_else(|| format!("{prefix}.{field}: expected an integer between 0 and {max}"))
        };
        let shares = integer(
            "nominalConcurrencyShares",
            if mode == Mode::Exempt { 0 } else { 30 },
            i32::MAX as u64,
        )?;
        let lendable_percent = integer("lendablePercent", 0, 100)?;
        let borrowing_limit_percent = if policy["borrowingLimitPercent"].is_null() {
            None
        } else {
            Some(integer("borrowingLimitPercent", 0, i32::MAX as u64)?)
        };
        if name == "catch-all"
            && (mode != Mode::Reject
                || shares != 5
                || lendable_percent != 0
                || borrowing_limit_percent.is_some())
        {
            return Err("spec: catch-all must use its fixed specification".into());
        }
        Ok(Self {
            name: name.to_string(),
            uid: uid(obj),
            shares,
            lendable_percent,
            borrowing_limit_percent,
            mode,
        })
    }
}

pub(super) struct Flow {
    pub name: String,
    pub uid: String,
    spec: FlowSpec,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FlowSpec {
    matching_precedence: u16,
    priority_level_configuration: Named,
    distinguisher_method: Option<Distinguisher>,
    #[serde(default)]
    rules: Vec<Rule>,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Distinguisher {
    #[serde(rename = "type")]
    kind: DistinguisherKind,
}

#[derive(Deserialize)]
enum DistinguisherKind {
    ByUser,
    ByNamespace,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rule {
    subjects: Vec<Subject>,
    #[serde(default)]
    resource_rules: Vec<ResourceRule>,
    #[serde(default)]
    non_resource_rules: Vec<NonResourceRule>,
}

#[derive(Deserialize)]
#[serde(tag = "kind")]
enum Subject {
    User {
        user: Named,
    },
    Group {
        group: Named,
    },
    ServiceAccount {
        #[serde(rename = "serviceAccount")]
        service_account: ServiceAccount,
    },
}

#[derive(Deserialize)]
struct ServiceAccount {
    name: String,
    namespace: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResourceRule {
    verbs: Vec<String>,
    api_groups: Vec<String>,
    resources: Vec<String>,
    #[serde(default)]
    namespaces: Vec<String>,
    #[serde(default)]
    cluster_scope: bool,
}

#[derive(Deserialize)]
struct NonResourceRule {
    verbs: Vec<String>,
    #[serde(rename = "nonResourceURLs")]
    urls: Vec<String>,
}

fn array_matches(values: &[String], value: &str) -> bool {
    values == ["*"] || values.iter().any(|v| v == value)
}

fn path_matches(rule: &str, path: &str) -> bool {
    let prefix = rule.strip_suffix('*').unwrap_or(rule);
    rule == "*"
        || path == rule
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| prefix.ends_with('/') || rest.starts_with('/'))
}

impl Flow {
    pub fn parse(obj: &Value) -> Result<Self, String> {
        let spec: FlowSpec =
            serde_json::from_value(obj["spec"].clone()).map_err(|err| format!("spec: {err}"))?;
        let schema = Self {
            name: name(obj).to_string(),
            uid: uid(obj),
            spec,
        };
        if !(1..=10_000).contains(&schema.spec.matching_precedence)
            || (schema.spec.matching_precedence == 1 && schema.name != "exempt")
        {
            return Err(
                "spec.matchingPrecedence: must be 1 to 10000, with 1 reserved for exempt".into(),
            );
        }
        if !is_dns1123_subdomain(schema.level()).is_empty() {
            return Err("spec.priorityLevelConfiguration.name: expected a DNS subdomain".into());
        }
        for (i, rule) in schema.spec.rules.iter().enumerate() {
            if let Err(error) = rule.validate() {
                return Err(format!("spec.rules[{i}].{error}"));
            }
            for (j, subject) in obj["spec"]["rules"][i]["subjects"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                for (kind, field) in [
                    ("User", "user"),
                    ("Group", "group"),
                    ("ServiceAccount", "serviceAccount"),
                ] {
                    if subject["kind"] != kind && !subject[field].is_null() {
                        return Err(format!(
                            "spec.rules[{i}].subjects[{j}].{field}: forbidden for this subject kind"
                        ));
                    }
                }
            }
        }
        if matches!(schema.name.as_str(), "exempt" | "catch-all")
            && obj["spec"] != mandatory_flow(&schema.name)["spec"]
        {
            return Err(format!(
                "spec: {} must use its fixed specification",
                schema.name
            ));
        }
        Ok(schema)
    }

    pub fn order(&self) -> (u16, &str) {
        (self.spec.matching_precedence, &self.name)
    }

    pub fn level(&self) -> &str {
        &self.spec.priority_level_configuration.name
    }

    pub fn distinguisher<'a>(&self, user: &'a UserInfo, attrs: &'a Attributes) -> &'a str {
        match self
            .spec
            .distinguisher_method
            .as_ref()
            .map(|method| &method.kind)
        {
            Some(DistinguisherKind::ByUser) => &user.username,
            Some(DistinguisherKind::ByNamespace) => &attrs.namespace,
            None => "",
        }
    }

    pub fn matches(&self, user: &UserInfo, attrs: &Attributes) -> bool {
        self.spec.rules.iter().any(|rule| rule.matches(user, attrs))
    }
}

impl Rule {
    fn matches(&self, user: &UserInfo, attrs: &Attributes) -> bool {
        if !self.subjects.iter().any(|subject| subject.matches(user)) {
            return false;
        }
        if !attrs.resource_request {
            return self.non_resource_rules.iter().any(|rule| {
                array_matches(&rule.verbs, &attrs.verb)
                    && rule.urls.iter().any(|url| path_matches(url, &attrs.path))
            });
        }
        let subresource;
        let resource = if attrs.subresource.is_empty() {
            &attrs.resource
        } else {
            subresource = format!("{}/{}", attrs.resource, attrs.subresource);
            &subresource
        };
        self.resource_rules.iter().any(|rule| {
            array_matches(&rule.verbs, &attrs.verb)
                && array_matches(&rule.api_groups, &attrs.api_group)
                && array_matches(&rule.resources, resource)
                && if attrs.namespace.is_empty() {
                    rule.cluster_scope
                } else {
                    array_matches(&rule.namespaces, &attrs.namespace)
                }
        })
    }

    fn validate(&self) -> Result<(), String> {
        if self.subjects.is_empty() {
            return Err("subjects: at least one subject is required".into());
        }
        for (i, subject) in self.subjects.iter().enumerate() {
            if !subject.valid() {
                return Err(format!("subjects[{i}]: invalid name or namespace"));
            }
        }
        if self.resource_rules.is_empty() && self.non_resource_rules.is_empty() {
            return Err(
                "resourceRules: at least one resource or non-resource rule is required".into(),
            );
        }
        let exclusive_wildcard =
            |values: &[String]| values.len() == 1 || !values.iter().any(|v| v == "*");
        let valid_verbs = |verbs: &[String]| {
            let supported = [
                "*",
                "get",
                "list",
                "create",
                "update",
                "delete",
                "deletecollection",
                "patch",
                "watch",
                "proxy",
            ];
            !verbs.is_empty()
                && exclusive_wildcard(verbs)
                && verbs.iter().all(|v| supported.contains(&v.as_str()))
        };
        for (i, rule) in self.resource_rules.iter().enumerate() {
            let invalid = if !valid_verbs(&rule.verbs) {
                Some("verbs")
            } else if rule.api_groups.is_empty() || !exclusive_wildcard(&rule.api_groups) {
                Some("apiGroups")
            } else if rule.resources.is_empty() || !exclusive_wildcard(&rule.resources) {
                Some("resources")
            } else if (rule.namespaces.is_empty() && !rule.cluster_scope)
                || !exclusive_wildcard(&rule.namespaces)
                || rule
                    .namespaces
                    .iter()
                    .any(|ns| ns != "*" && !is_dns1123_label(ns).is_empty())
            {
                Some("namespaces")
            } else {
                None
            };
            if let Some(field) = invalid {
                return Err(format!("resourceRules[{i}].{field}: invalid rule values"));
            }
        }
        for (i, rule) in self.non_resource_rules.iter().enumerate() {
            if !valid_verbs(&rule.verbs) {
                return Err(format!("nonResourceRules[{i}].verbs: invalid rule verbs"));
            }
            if rule.urls.is_empty()
                || !exclusive_wildcard(&rule.urls)
                || rule.urls.iter().any(|url| !valid_url(url))
            {
                return Err(format!(
                    "nonResourceRules[{i}].nonResourceURLs: invalid paths"
                ));
            }
        }
        Ok(())
    }
}

fn valid_url(url: &str) -> bool {
    if url == "*" {
        return true;
    }
    let prefix = url.strip_suffix("/*").unwrap_or(url);
    url.starts_with('/')
        && !prefix.contains('*')
        && !url.contains("//")
        && !url.trim().contains(char::is_whitespace)
        && url.trim() == url
}

impl Subject {
    fn matches(&self, user: &UserInfo) -> bool {
        match self {
            Self::User { user: rule } => rule.name == "*" || rule.name == user.username,
            Self::Group { group } => group.name == "*" || user.groups.contains(&group.name),
            Self::ServiceAccount {
                service_account: rule,
            } => user
                .username
                .strip_prefix("system:serviceaccount:")
                .and_then(|name| name.split_once(':'))
                .is_some_and(|(ns, name)| {
                    ns == rule.namespace && (rule.name == "*" || name == rule.name)
                }),
        }
    }

    fn valid(&self) -> bool {
        match self {
            Self::User { user } => !user.name.is_empty(),
            Self::Group { group } => !group.name.is_empty(),
            Self::ServiceAccount {
                service_account: sa,
            } => {
                is_dns1123_label(&sa.namespace).is_empty()
                    && (sa.name == "*" || is_dns1123_subdomain(&sa.name).is_empty())
            }
        }
    }
}

fn name(obj: &Value) -> &str {
    obj["metadata"]["name"].as_str().unwrap_or_default()
}

fn uid(obj: &Value) -> String {
    obj["metadata"]["uid"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

pub fn default_kind(kind: &str, obj: &mut Value) {
    fn set(value: &mut Value, n: u64, zero_is_missing: bool) {
        if value.is_null() || (zero_is_missing && value.as_u64() == Some(0)) {
            *value = json!(n);
        }
    }

    if kind == "FlowSchema" {
        if let Some(spec) = obj.get_mut("spec").filter(|s| s.is_object()) {
            set(&mut spec["matchingPrecedence"], 1000, true);
        }
        return;
    }
    let Some(spec) = obj.get_mut("spec") else {
        return;
    };
    for (mode, shares) in [("limited", 30), ("exempt", 0)] {
        if let Some(policy) = spec.get_mut(mode).filter(|p| p.is_object()) {
            set(&mut policy["nominalConcurrencyShares"], shares, false);
            set(&mut policy["lendablePercent"], 0, false);
            if let Some(queuing) = policy
                .pointer_mut("/limitResponse/queuing")
                .filter(|q| q.is_object())
            {
                for (key, default) in [("queues", 64), ("handSize", 8), ("queueLengthLimit", 50)] {
                    set(&mut queuing[key], default, true);
                }
            }
        }
    }
}

pub fn validate(kind: &str, obj: &Value) -> Result<(), String> {
    if kind == "FlowSchema" {
        Flow::parse(obj).map(|_| ())
    } else {
        Priority::parse(obj).map(|_| ())
    }
}

fn metadata(name: &str) -> Value {
    json!({"name": name, "annotations": {"apf.kubernetes.io/autoupdate-spec": "true"}})
}

pub(super) fn mandatory_level(name: &str) -> Value {
    if name == "exempt" {
        json!({"metadata": metadata(name),
            "spec": {"type": "Exempt", "exempt": {"nominalConcurrencyShares": 0, "lendablePercent": 0}}})
    } else {
        json!({"metadata": metadata(name), "spec": {"type": "Limited", "limited": {
            "nominalConcurrencyShares": 5, "lendablePercent": 0, "limitResponse": {"type": "Reject"}
        }}})
    }
}

fn flow(name: &str, level: &str, precedence: u16, method: &str, rule: Value) -> Value {
    let mut obj = json!({"metadata": metadata(name), "spec": {
        "matchingPrecedence": precedence, "priorityLevelConfiguration": {"name": level}, "rules": [rule]
    }});
    if !method.is_empty() {
        obj["spec"]["distinguisherMethod"] = json!({"type": method});
    }
    obj
}

fn group(name: &str) -> Value {
    json!({"kind": "Group", "group": {"name": name}})
}

fn user(name: &str) -> Value {
    json!({"kind": "User", "user": {"name": name}})
}

fn system_sa(name: &str) -> Value {
    json!({"kind": "ServiceAccount", "serviceAccount": {"namespace": "kube-system", "name": name}})
}

fn everyone() -> [Value; 2] {
    [
        group("system:unauthenticated"),
        group("system:authenticated"),
    ]
}

fn resource(verbs: &[&str], api: &str, resources: &[&str], cluster: bool) -> Value {
    let mut rule =
        json!({"apiGroups": [api], "resources": resources, "verbs": verbs, "namespaces": ["*"]});
    if cluster {
        rule["clusterScope"] = json!(true);
    }
    rule
}

fn all_requests(subjects: &[Value]) -> Value {
    json!({"subjects": subjects, "resourceRules": [resource(&["*"], "*", &["*"], true)],
        "nonResourceRules": [{"verbs": ["*"], "nonResourceURLs": ["*"]}]})
}

pub(super) fn mandatory_flow(name: &str) -> Value {
    if name == "exempt" {
        flow(name, name, 1, "", all_requests(&[group("system:masters")]))
    } else {
        flow(name, name, 10000, "ByUser", all_requests(&everyone()))
    }
}

pub fn bootstrap_objects() -> Vec<(&'static str, Value)> {
    let mut objects = Vec::new();
    for name in ["exempt", "catch-all"] {
        objects.push((LEVELS, mandatory_level(name)));
        objects.push((SCHEMAS, mandatory_flow(name)));
    }
    for (name, shares, lendable, queues, hand) in [
        ("system", 30, 33, 64, 6),
        ("node-high", 40, 25, 64, 6),
        ("leader-election", 10, 0, 16, 4),
        ("workload-high", 40, 50, 128, 6),
        ("workload-low", 100, 90, 128, 6),
        ("global-default", 20, 50, 128, 6),
    ] {
        objects.push((LEVELS, json!({"metadata": metadata(name), "spec": {"type": "Limited", "limited": {
            "nominalConcurrencyShares": shares, "lendablePercent": lendable, "limitResponse": {
                "type": "Queue", "queuing": {"queues": queues, "handSize": hand, "queueLengthLimit": 50}
            }
        }}})));
    }
    let election = ["get", "create", "update"];
    let lease = resource(&election, "coordination.k8s.io", &["leases"], false);
    for schema in [
        flow(
            "probes",
            "exempt",
            2,
            "",
            json!({
                "subjects": everyone(), "nonResourceRules": [{"verbs": ["get"], "nonResourceURLs": ["/healthz", "/readyz", "/livez"]}]
            }),
        ),
        flow(
            "system-leader-election",
            "leader-election",
            100,
            "ByUser",
            json!({
                "subjects": [user("system:kube-controller-manager"), user("system:kube-scheduler"), system_sa("*")],
                "resourceRules": [lease]
            }),
        ),
        flow(
            "endpoint-controller",
            "workload-high",
            150,
            "ByUser",
            json!({
                "subjects": [user("system:kube-controller-manager"), system_sa("endpoint-controller"), system_sa("endpointslicemirroring-controller")],
                "resourceRules": [resource(&election, "", &["endpoints"], false)]
            }),
        ),
        flow(
            "workload-leader-election",
            "leader-election",
            200,
            "ByUser",
            json!({
                "subjects": [system_sa("*")], "resourceRules": [resource(&election, "", &["endpoints", "configmaps"], false), lease]
            }),
        ),
        flow(
            "system-node-high",
            "node-high",
            400,
            "ByUser",
            json!({
                "subjects": [group("system:nodes")], "resourceRules": [
                    resource(&["*"], "", &["nodes", "nodes/status"], true),
                    resource(&["*"], "coordination.k8s.io", &["leases"], false)
                ]
            }),
        ),
        flow(
            "system-nodes",
            "system",
            500,
            "ByUser",
            all_requests(&[group("system:nodes")]),
        ),
        flow(
            "kube-controller-manager",
            "workload-high",
            800,
            "ByNamespace",
            all_requests(&[user("system:kube-controller-manager")]),
        ),
        flow(
            "kube-scheduler",
            "workload-high",
            800,
            "ByNamespace",
            all_requests(&[user("system:kube-scheduler")]),
        ),
        flow(
            "kube-system-service-accounts",
            "workload-high",
            900,
            "ByNamespace",
            all_requests(&[system_sa("*")]),
        ),
        flow(
            "service-accounts",
            "workload-low",
            9000,
            "ByUser",
            all_requests(&[group("system:serviceaccounts")]),
        ),
        flow(
            "global-default",
            "global-default",
            9900,
            "ByUser",
            all_requests(&everyone()),
        ),
    ] {
        objects.push((SCHEMAS, schema));
    }
    objects
}
