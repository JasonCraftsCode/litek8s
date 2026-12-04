//! The audit.k8s.io/v1 policy evaluator, following Kubernetes v1.33.13.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::kube::rbac::{Attributes, UserInfo};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) enum Stage {
    RequestReceived,
    ResponseStarted,
    ResponseComplete,
    Panic,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(super) enum Level {
    None,
    Metadata,
    Request,
    RequestResponse,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Policy {
    api_version: String,
    kind: String,
    // A stock Policy may carry object metadata.
    #[serde(default, rename = "metadata")]
    _metadata: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    omit_stages: Vec<Stage>,
    #[serde(default)]
    omit_managed_fields: bool,
    rules: Vec<Rule>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Rule {
    level: Level,
    #[serde(default)]
    users: Vec<String>,
    #[serde(default)]
    user_groups: Vec<String>,
    #[serde(default)]
    verbs: Vec<String>,
    #[serde(default)]
    namespaces: Vec<String>,
    #[serde(default)]
    resources: Vec<GroupResources>,
    #[serde(default, rename = "nonResourceURLs")]
    non_resource_urls: Vec<String>,
    #[serde(default)]
    omit_stages: Vec<Stage>,
    omit_managed_fields: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GroupResources {
    #[serde(default)]
    group: String,
    #[serde(default)]
    resources: Vec<String>,
    #[serde(default)]
    resource_names: Vec<String>,
}

#[derive(Clone, Copy)]
pub(super) struct Selection {
    pub level: Level,
    pub omit_managed_fields: bool,
    omitted: u8,
}

impl Selection {
    pub fn omits(self, stage: Stage) -> bool {
        self.omitted & (1 << stage as u8) != 0
    }
}

impl Policy {
    pub(super) fn builtin() -> Result<Self> {
        Self::parse(br#"
apiVersion: audit.k8s.io/v1
kind: Policy
omitStages: [RequestReceived]
rules:
  - level: Metadata
    resources:
      - group: ""
        resources: [secrets, serviceaccounts/token]
      - group: authentication.k8s.io
      - group: authorization.k8s.io
  - level: Metadata
    verbs: [create, update, patch, delete, deletecollection, connect]
  - level: None
    nonResourceURLs: [/healthz, /healthz/*, /livez, /livez/*, /readyz, /readyz/*, /metrics, /metrics/*]
  - level: Metadata
"#)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let source =
            std::fs::read(path).with_context(|| format!("read audit policy {}", path.display()))?;
        Self::parse(&source).with_context(|| format!("invalid audit policy {}", path.display()))
    }

    fn parse(source: &[u8]) -> Result<Self> {
        let policy: Self = serde_yaml::from_slice(source)?;
        ensure!(
            policy.api_version == "audit.k8s.io/v1" && policy.kind == "Policy",
            "expected audit.k8s.io/v1 Policy"
        );
        ensure!(
            !policy.rules.is_empty(),
            "audit policy requires at least one rule"
        );
        for (index, rule) in policy.rules.iter().enumerate() {
            rule.validate().with_context(|| format!("rules[{index}]"))?;
        }
        Ok(policy)
    }

    pub fn select(&self, attrs: &Attributes, user: Option<&UserInfo>) -> Option<Selection> {
        let rule = self.rules.iter().find(|rule| rule.matches(attrs, user))?;
        if rule.level == Level::None {
            return None;
        }
        Some(Selection {
            level: rule.level,
            omit_managed_fields: rule.omit_managed_fields.unwrap_or(self.omit_managed_fields),
            omitted: self
                .omit_stages
                .iter()
                .chain(&rule.omit_stages)
                .fold(0, |mask, stage| mask | (1 << *stage as u8)),
        })
    }
}

fn includes(values: &[String], value: &str) -> bool {
    values.is_empty() || values.iter().any(|candidate| candidate == value)
}

impl Rule {
    fn validate(&self) -> Result<()> {
        if !self.non_resource_urls.is_empty() {
            ensure!(
                self.resources.is_empty() && self.namespaces.is_empty(),
                "nonResourceURLs cannot be combined with resources or namespaces"
            );
            for url in &self.non_resource_urls {
                let prefix = url.strip_suffix('*').unwrap_or(url);
                ensure!(
                    url == "*" || (prefix.starts_with('/') && !prefix.contains('*')),
                    "invalid nonResourceURLs pattern {url:?}"
                );
            }
        }
        for group in &self.resources {
            ensure!(
                group.group.is_empty()
                    || crate::kube::cel::lib::is_dns1123_subdomain(&group.group).is_empty(),
                "invalid API group {:?}",
                group.group
            );
            ensure!(
                group.resource_names.is_empty() || !group.resources.is_empty(),
                "resourceNames requires at least one resource"
            );
        }
        Ok(())
    }

    fn matches(&self, attrs: &Attributes, user: Option<&UserInfo>) -> bool {
        if !includes(&self.verbs, &attrs.verb)
            || (!self.users.is_empty() && !user.is_some_and(|u| includes(&self.users, &u.username)))
            || (!self.user_groups.is_empty()
                && !user.is_some_and(|u| u.groups.iter().any(|g| includes(&self.user_groups, g))))
        {
            return false;
        }
        if !self.namespaces.is_empty() || !self.resources.is_empty() {
            return attrs.resource_request
                && includes(&self.namespaces, &attrs.namespace)
                && (self.resources.is_empty()
                    || self.resources.iter().any(|group| group.matches(attrs)));
        }
        self.non_resource_urls.is_empty()
            || (!attrs.resource_request
                && self.non_resource_urls.iter().any(|url| {
                    url == &attrs.path
                        || url
                            .strip_suffix('*')
                            .is_some_and(|prefix| attrs.path.starts_with(prefix))
                }))
    }
}

impl GroupResources {
    fn matches(&self, attrs: &Attributes) -> bool {
        self.group == attrs.api_group
            && includes(&self.resource_names, &attrs.name)
            && (self.resources.is_empty()
                || self.resources.iter().any(|pattern| {
                    if pattern == "*" {
                        return true;
                    }
                    if let Some((resource, subresource)) = pattern.split_once('/') {
                        return (resource == attrs.resource && subresource == "*")
                            || (!attrs.subresource.is_empty()
                                && subresource == attrs.subresource
                                && (resource == attrs.resource || resource == "*"));
                    }
                    pattern == &attrs.resource && attrs.subresource.is_empty()
                }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_match_user_and_resource_filters_and_stage_union() {
        let policy = Policy::parse(
            br#"
apiVersion: audit.k8s.io/v1
kind: Policy
omitStages: [RequestReceived]
omitManagedFields: true
rules:
- level: None
  resources: [{resources: [pods/exec]}]
- level: RequestResponse
  users: [alice]
  userGroups: [devs]
  verbs: [patch]
  namespaces: [default]
  resources: [{resources: ["*/status"], resourceNames: [web]}]
  omitStages: [ResponseStarted]
  omitManagedFields: false
- level: Metadata
  resources: [{resources: ["pods/*"]}]
- level: Metadata
  nonResourceURLs: ["/healthz*"]
"#,
        )
        .unwrap();
        let user = UserInfo {
            username: "alice".into(),
            groups: vec!["devs".into()],
            ..Default::default()
        };
        let mut attrs = Attributes::resource("patch", "", "pods/status", "default", "web");
        let selected = policy.select(&attrs, Some(&user)).unwrap();
        assert_eq!(selected.level, Level::RequestResponse);
        assert!(!selected.omit_managed_fields);
        assert!(selected.omits(Stage::RequestReceived));
        assert!(selected.omits(Stage::ResponseStarted));
        assert!(!selected.omits(Stage::ResponseComplete));
        for user in [None, Some(&UserInfo::anonymous())] {
            assert_eq!(policy.select(&attrs, user).unwrap().level, Level::Metadata);
        }
        attrs.subresource = "exec".into();
        assert!(policy.select(&attrs, Some(&user)).is_none());
        attrs.subresource.clear();
        // Upstream's resource/* also matches the parent resource.
        assert_eq!(policy.select(&attrs, None).unwrap().level, Level::Metadata);
        assert!(
            policy
                .select(&Attributes::non_resource("get", "/healthz/ping"), None)
                .is_some()
        );
        assert!(
            policy
                .select(&Attributes::non_resource("get", "/version"), None)
                .is_none()
        );
    }

    #[test]
    fn invalid_configuration_fails_startup() {
        for rule in [
            "level: typo",
            "level: Metadata\n  omitStages: [Complete]",
            "level: Metadata\n  nonResourceURLs: ['/x*y']",
            "level: Metadata\n  nonResourceURLs: ['/*']\n  namespaces: [default]",
            "level: Metadata\n  resources: [{group: apps/v1}]",
            "level: Metadata\n  resources: [{resourceNames: [test]}]",
            "level: Metadata\n  userGroup: [typo]",
        ] {
            let document = format!("apiVersion: audit.k8s.io/v1\nkind: Policy\nrules:\n- {rule}");
            assert!(Policy::parse(document.as_bytes()).is_err(), "{rule}");
        }
    }
}
