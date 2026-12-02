//! Label and field selectors, as accepted by `?labelSelector=` and
//! `?fieldSelector=` on list and watch requests.

use std::fmt;

use anyhow::{Result, bail, ensure};
use serde_json::Value;

use super::cel::lib::{is_label_value, is_qualified_name};

#[derive(Debug, Clone, PartialEq, Eq)]
enum LabelRequirement {
    Equals(String, String),
    NotEquals(String, String),
    In(String, Vec<String>),
    NotIn(String, Vec<String>),
    Exists(String),
    DoesNotExist(String),
    GreaterThan(String, i64),
    LessThan(String, i64),
}

/// A parsed label selector. The empty selector matches everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LabelSelector(Vec<LabelRequirement>);

impl LabelSelector {
    pub fn parse(raw: &str) -> Result<Self> {
        if raw.trim().is_empty() {
            return Ok(Self::default());
        }
        split_top_level(raw).into_iter().map(|term| parse_label_term(term.trim()))
            .collect::<Result<Vec<_>>>().map(Self)
    }

    /// A structured `metav1.LabelSelector` (`matchLabels` plus
    /// `matchExpressions`). `None` (or `null`) selects nothing, the empty
    /// object everything, as in Kubernetes.
    pub fn from_object(selector: Option<&Value>) -> Option<Self> {
        let selector = selector.filter(|s| !s.is_null())?;
        let mut requirements = Vec::new();
        if let Some(labels) = selector.get("matchLabels").and_then(Value::as_object) {
            for (k, v) in labels {
                requirements.push(LabelRequirement::Equals(k.clone(), v.as_str().unwrap_or_default().to_string()));
            }
        }
        for expr in selector.get("matchExpressions").and_then(Value::as_array).into_iter().flatten() {
            let key = expr.get("key").and_then(Value::as_str).unwrap_or_default().to_string();
            let values: Vec<String> = expr
                .get("values")
                .and_then(Value::as_array)
                .map(|vs| vs.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            requirements.push(match expr.get("operator").and_then(Value::as_str).unwrap_or_default() {
                "In" => LabelRequirement::In(key, values),
                "NotIn" => LabelRequirement::NotIn(key, values),
                "Exists" => LabelRequirement::Exists(key),
                "DoesNotExist" => LabelRequirement::DoesNotExist(key),
                _ => return None,
            });
        }
        Some(Self(requirements))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn matches(&self, object: &Value) -> bool {
        self.matches_labels(object.pointer("/metadata/labels"))
    }

    /// [`LabelSelector::matches`] given only the object's `metadata.labels`.
    pub fn matches_labels(&self, labels: Option<&Value>) -> bool {
        let get = |key: &str| labels.and_then(|l| l.get(key)).and_then(Value::as_str);
        self.0.iter().all(|req| match req {
            LabelRequirement::Equals(k, v) => get(k) == Some(v.as_str()),
            LabelRequirement::NotEquals(k, v) => get(k) != Some(v.as_str()),
            LabelRequirement::In(k, vs) => get(k).is_some_and(|got| vs.iter().any(|v| v == got)),
            LabelRequirement::NotIn(k, vs) => !get(k).is_some_and(|got| vs.iter().any(|v| v == got)),
            LabelRequirement::Exists(k) => get(k).is_some(),
            LabelRequirement::DoesNotExist(k) => get(k).is_none(),
            LabelRequirement::GreaterThan(k, v) => get(k).and_then(|s| s.parse::<i64>().ok()).is_some_and(|n| n > *v),
            LabelRequirement::LessThan(k, v) => get(k).and_then(|s| s.parse::<i64>().ok()).is_some_and(|n| n < *v),
        })
    }
}

impl fmt::Display for LabelSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, requirement) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(",")?;
            }
            match requirement {
                LabelRequirement::Equals(k, v) => write!(f, "{k}={v}"),
                LabelRequirement::NotEquals(k, v) => write!(f, "{k}!={v}"),
                LabelRequirement::In(k, values) => write!(f, "{k} in ({})", values.join(",")),
                LabelRequirement::NotIn(k, values) => write!(f, "{k} notin ({})", values.join(",")),
                LabelRequirement::Exists(k) => f.write_str(k),
                LabelRequirement::DoesNotExist(k) => write!(f, "!{k}"),
                LabelRequirement::GreaterThan(k, v) => write!(f, "{k}>{v}"),
                LabelRequirement::LessThan(k, v) => write!(f, "{k}<{v}"),
            }?;
        }
        Ok(())
    }
}

/// Split on commas that are not inside a `(...)` value set.
fn split_top_level(raw: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, c) in raw.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&raw[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&raw[start..]);
    parts
}

fn parse_label_term(term: &str) -> Result<LabelRequirement> {
    let key = |key: &str| -> Result<String> {
        let key = key.trim();
        ensure!(is_qualified_name(key).is_empty(), "invalid label selector key in `{term}`");
        Ok(key.to_owned())
    };
    let value = |value: &str| -> Result<String> {
        let value = value.trim();
        ensure!(is_label_value(value).is_empty(), "invalid label selector value in `{term}`");
        Ok(value.to_owned())
    };
    if let Some(label) = term.strip_prefix('!') {
        return Ok(LabelRequirement::DoesNotExist(key(label)?));
    }
    if let Some((head, set)) = term.split_once('(') {
        let mut head = head.split_whitespace();
        let (Some(label), Some(op), None, Some(values)) = (head.next(), head.next(), head.next(), set.strip_suffix(')')) else {
            bail!("invalid label selector term `{term}`: expected a (value, ...) set");
        };
        let label = key(label)?;
        let values = values.split(',').map(value).collect::<Result<_>>()?;
        return match op {
            "in" => Ok(LabelRequirement::In(label, values)),
            "notin" => Ok(LabelRequirement::NotIn(label, values)),
            _ => bail!("invalid label selector operator in `{term}`"),
        };
    }
    if let Some((k, v)) = term.split_once("!=") {
        return Ok(LabelRequirement::NotEquals(key(k)?, value(v)?));
    }
    if let Some((k, v)) = term.split_once("==").or_else(|| term.split_once('=')) {
        return Ok(LabelRequirement::Equals(key(k)?, value(v)?));
    }
    if let Some((k, v)) = term.split_once('>') {
        return Ok(LabelRequirement::GreaterThan(key(k)?, value(v)?.parse()?));
    }
    if let Some((k, v)) = term.split_once('<') {
        return Ok(LabelRequirement::LessThan(key(k)?, value(v)?.parse()?));
    }
    Ok(LabelRequirement::Exists(key(term)?))
}

/// A parsed field selector: `path=value` / `path==value` / `path!=value` terms
/// over dotted JSON paths such as `metadata.name` or `status.phase`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldSelector(Vec<(Vec<String>, String, bool)>);

impl FieldSelector {
    pub fn parse(raw: &str) -> Result<Self> {
        let mut terms = Vec::new();
        for term in raw.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            let (path, value, negate) = if let Some((p, v)) = term.split_once("!=") {
                (p, v, true)
            } else if let Some((p, v)) = term.split_once("==") {
                (p, v, false)
            } else if let Some((p, v)) = term.split_once('=') {
                (p, v, false)
            } else {
                bail!("invalid field selector term `{term}`");
            };
            let path = path.trim().split('.').map(str::to_string).collect();
            terms.push((path, value.trim().to_string(), negate));
        }
        Ok(Self(terms))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The `metadata.name=` value, if the selector pins one; lets callers
    /// turn a list into a single lookup.
    pub fn exact_name(&self) -> Option<&str> {
        self.0
            .iter()
            .find(|(path, _, negate)| !negate && path == &["metadata", "name"])
            .map(|(_, v, _)| v.as_str())
    }

    pub fn matches(&self, object: &Value) -> bool {
        self.0.iter().all(|(path, want, negate)| {
            let mut cur = Some(object);
            for seg in path {
                cur = cur.and_then(|v| v.get(seg));
            }
            // core/v1 Events select on `source` as the source component.
            if let Some(Value::Object(m)) = cur {
                if path.len() == 1 && path[0] == "source" {
                    cur = m.get("component");
                }
            }
            let got = match cur {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Bool(b)) => b.to_string(),
                Some(Value::Number(n)) => n.to_string(),
                // Boolean fields the API server formats with strconv.FormatBool,
                // so an absent value selects as "false".
                _ if matches!(path_str(path).as_str(), "spec.unschedulable" | "spec.hostNetwork") => {
                    "false".into()
                }
                _ => String::new(),
            };
            (got == *want) != *negate
        })
    }
}

fn path_str(path: &[String]) -> String {
    path.join(".")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(labels: Value) -> Value {
        json!({"metadata": {"name": "a", "labels": labels}, "status": {"phase": "Running"}})
    }

    #[test]
    fn label_selector_operators() {
        let o = obj(json!({"app": "web", "tier": "front"}));
        let m = |s: &str| LabelSelector::parse(s).unwrap().matches(&o);
        assert!(m(""));
        assert!(m("app=web"));
        assert!(m("app==web,tier"));
        assert!(!m("app!=web"));
        assert!(m("tier in (front, back)"));
        assert!(!m("tier notin (front)"));
        assert!(m("!missing"));
        assert!(!m("missing"));
        assert!(m("app=web,tier in (x,front)"));
    }

    #[test]
    fn field_selector_paths() {
        let o = obj(json!({}));
        let m = |s: &str| FieldSelector::parse(s).unwrap().matches(&o);
        assert!(m("metadata.name=a"));
        assert!(!m("metadata.name!=a"));
        assert!(m("status.phase==Running"));
        assert!(!m("status.phase=Pending"));
        assert!(m("spec.unschedulable=false"));
        assert_eq!(
            FieldSelector::parse("metadata.name=x").unwrap().exact_name(),
            Some("x")
        );
    }
}
