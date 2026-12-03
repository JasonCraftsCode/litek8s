//! Label and field selectors, as accepted by `?labelSelector=` and
//! `?fieldSelector=` on list and watch requests.

use std::{cmp::Ordering, fmt};

use anyhow::{Result, bail};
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
    Compare(String, Ordering, i64),
}

/// A parsed label selector. The empty selector matches everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LabelSelector(Vec<LabelRequirement>);

impl LabelSelector {
    pub fn parse(raw: &str) -> Result<Self> {
        let mut requirements = Vec::new();
        if raw.trim_matches(label_whitespace).is_empty() {
            return Ok(Self(requirements));
        }
        for term in split_top_level(raw) {
            let term = term.trim_matches(label_whitespace);
            let requirement = parse_label_term(term)?;
            let (key, values) = match &requirement {
                LabelRequirement::Equals(key, value) | LabelRequirement::NotEquals(key, value) => {
                    (key, std::slice::from_ref(value))
                }
                LabelRequirement::In(key, values) | LabelRequirement::NotIn(key, values) => {
                    (key, values.as_slice())
                }
                LabelRequirement::Exists(key)
                | LabelRequirement::DoesNotExist(key)
                | LabelRequirement::Compare(key, _, _) => (key, &[][..]),
            };
            if !is_qualified_name(key).is_empty() {
                bail!("invalid label selector key in term {term:?}");
            }
            if let Some(value) = values.iter().find(|value| !is_label_value(value).is_empty()) {
                bail!("invalid label selector value {value:?} in term {term:?}");
            }
            requirements.push(requirement);
        }
        Ok(Self(requirements))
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
                .map(|vs| vs.iter().filter_map(|value| {
                    value.as_str().or_else(|| value.is_null().then_some(""))
                }).map(str::to_owned).collect())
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

    pub(crate) fn add_match_label(&mut self, key: &str, value: &str) {
        self.0.push(LabelRequirement::Equals(key.into(), value.into()));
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
            LabelRequirement::Compare(k, order, want) => get(k)
                .and_then(|value| value.parse::<i64>().ok())
                .is_some_and(|value| value.cmp(want) == *order),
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
                LabelRequirement::Compare(k, order, v) => {
                    let op = if *order == Ordering::Greater { '>' } else { '<' };
                    write!(f, "{k}{op}{v}")
                }
            }?;
        }
        Ok(())
    }
}

fn label_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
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
    if let Some(key) = term.strip_prefix('!') {
        return Ok(LabelRequirement::DoesNotExist(key.trim_matches(label_whitespace).to_string()));
    }
    if let Some((prefix, set)) = term.split_once('(') {
        let mut tokens = prefix.split(label_whitespace).filter(|token| !token.is_empty());
        let (Some(key), Some(op @ ("in" | "notin")), None, Some(values)) =
            (tokens.next(), tokens.next(), tokens.next(), set.strip_suffix(')'))
        else {
            bail!("invalid set-based label selector term {term:?}");
        };
        // Kubernetes consumes adjacent commas in pairs. A trailing comma
        // must still be available to terminate the set before its ')'.
        let trailing_commas = values.chars().rev()
            .take_while(|&c| c == ',' || label_whitespace(c))
            .filter(|&c| c == ',')
            .count();
        if trailing_commas > 0 && trailing_commas.is_multiple_of(2) {
            bail!("invalid set-based label selector term {term:?}");
        }
        let values = values.split(',').map(|value| value.trim_matches(label_whitespace).to_owned()).collect();
        return Ok(if op == "in" {
            LabelRequirement::In(key.to_owned(), values)
        } else {
            LabelRequirement::NotIn(key.to_owned(), values)
        });
    }
    let trim = |value: &str| value.trim_matches(label_whitespace).to_owned();
    if let Some((k, v)) = term.split_once("!=") {
        return Ok(LabelRequirement::NotEquals(trim(k), trim(v)));
    }
    if let Some((k, v)) = term.split_once("==") {
        return Ok(LabelRequirement::Equals(trim(k), trim(v)));
    }
    if let Some((k, v)) = term.split_once('=') {
        return Ok(LabelRequirement::Equals(trim(k), trim(v)));
    }
    for (op, order) in [('>', Ordering::Greater), ('<', Ordering::Less)] {
        if let Some((key, value)) = term.split_once(op) {
            let value = value.trim_matches(label_whitespace);
            if !is_label_value(value).is_empty() {
                bail!("invalid label selector value {value:?} in term {term:?}");
            }
            let number = value.parse().map_err(|_| anyhow::anyhow!("expected an integer in label selector term {term:?}"))?;
            return Ok(LabelRequirement::Compare(trim(key), order, number));
        }
    }
    Ok(LabelRequirement::Exists(term.to_string()))
}

/// A parsed field selector: `path=value` / `path==value` / `path!=value` terms
/// over dotted JSON paths such as `metadata.name` or `status.phase`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldSelector(Vec<(Vec<String>, String, bool)>);

const POD_SCHEDULER_PATH: [&str; 2] = ["spec", "schedulerName"];

impl FieldSelector {
    pub fn parse(raw: &str) -> Result<Self> {
        let mut terms = Vec::new();
        let mut parts = split_selector_terms(raw);
        parts.sort_unstable();
        for term in parts.into_iter().filter(|term| !term.is_empty()) {
            let Some((path, op, value)) = split_selector_term(term) else {
                bail!("invalid field selector term `{term}`");
            };
            let path = path.split('.').map(str::to_string).collect();
            let value = unescape_selector_value(value)
                .map_err(|()| anyhow::anyhow!("invalid escape in field selector term `{term}`"))?;
            terms.push((path, value, op == "!="));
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

    pub(crate) fn exact_pod_node(&self) -> Option<&str> {
        self.0.iter()
            .find(|(path, _, negate)| !negate && path == &["spec", "nodeName"])
            .map(|(_, value, _)| value.as_str())
    }

    pub fn matches(&self, object: &Value) -> bool {
        self.matches_with_pod_defaults(object, false)
    }

    pub(crate) fn matches_with_pod_defaults(&self, object: &Value, pod: bool) -> bool {
        self.0.iter().all(|(path, want, negate)| {
            let mut cur = Some(object);
            for seg in path {
                cur = cur.and_then(|v| v.get(seg));
            }
            if pod && path == &POD_SCHEDULER_PATH && super::defaults::scheduler_name_is_unset(cur) {
                return (want == super::defaults::DEFAULT_SCHEDULER) != *negate;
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

/// Comma-separated terms. A backslash escapes the following byte, so `\,`
/// stays inside the term with the backslash still present.
fn split_selector_terms(selector: &str) -> Vec<&str> {
    if selector.is_empty() {
        return Vec::new();
    }
    let mut terms = Vec::new();
    let mut start = 0;
    let mut escaped = false;
    for (i, byte) in selector.bytes().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if byte == b'\\' {
            escaped = true;
        } else if byte == b',' {
            terms.push(&selector[start..i]);
            start = i + 1;
        }
    }
    terms.push(&selector[start..]);
    terms
}

fn split_selector_term(term: &str) -> Option<(&str, &str, &str)> {
    // Character boundaries, as Kubernetes v1.33.13's `for i := range term`.
    // A byte offset inside a multibyte key would panic before the audit
    // event for that list or watch could be recorded.
    for (i, _) in term.char_indices() {
        let remaining = &term[i..];
        for op in ["!=", "==", "="] {
            if remaining.starts_with(op) {
                return Some((&term[..i], op, &term[i + op.len()..]));
            }
        }
    }
    None
}

fn unescape_selector_value(value: &str) -> Result<String, ()> {
    if !value.contains(['\\', ',', '=']) {
        return Ok(value.to_string());
    }
    let mut out = String::with_capacity(value.len());
    let mut escaped = false;
    for ch in value.chars() {
        if escaped {
            match ch {
                '\\' | ',' | '=' => out.push(ch),
                _ => return Err(()),
            }
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            ',' | '=' => return Err(()),
            _ => out.push(ch),
        }
    }
    if escaped {
        return Err(());
    }
    Ok(out)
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
        assert!(m("app in(web),tier\tnotin(x,y)"));
        assert!(!m("app in()"));
        let with_empty = obj(json!({"app": "", "count": "3"}));
        assert!(LabelSelector::parse("app in(),count>2,count<4").unwrap().matches(&with_empty));
        assert!(m("app in(web,)"));
        assert!(m("app in(web,,api)"));
        assert!(LabelSelector::parse("app in(,,,)").unwrap().matches(&with_empty));
        for invalid in [
            "=web", "bad key=web", "app=bad/value", "app in (x,bad/value)", "app,",
            "\u{a0}", "app>\u{a0}1", "app>word", "app in(web,,)", "app in(, ,)",
        ] {
            assert!(LabelSelector::parse(invalid).is_err(), "{invalid}");
        }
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
        assert!(!m("metadata.name=a "));
        assert!(!m("metadata.name =a"));
        assert_eq!(FieldSelector::parse("metadata.name=a ").unwrap().exact_name(), Some("a "));
        assert_eq!(
            FieldSelector::parse("metadata.name=x").unwrap().exact_name(),
            Some("x")
        );
    }

    #[test]
    fn exact_name_keeps_escaped_commas_in_other_terms() {
        let exact_name = |raw| FieldSelector::parse(raw).ok()?.exact_name().map(str::to_owned);
        assert_eq!(
            exact_name(r"metadata.name=target,status.phase=a\,b").as_deref(),
            Some("target")
        );
        assert_eq!(
            exact_name(r"status.phase=Running,metadata.name=a\,b").as_deref(),
            Some("a,b")
        );
        assert_eq!(
            exact_name(r"metadata.name=a\=b,status.phase=Running").as_deref(),
            Some("a=b")
        );
        assert_eq!(exact_name(r"metadata.name=target,status.phase=a\x"), None);
        assert_eq!(exact_name("metadata.name!=target,status.phase=Running"), None);
        assert_eq!(exact_name("metadata.name=b,metadata.name=a").as_deref(), Some("a"));
    }

    #[test]
    fn exact_name_survives_a_multibyte_character_before_the_operator() {
        let exact_name = |raw| FieldSelector::parse(raw).ok()?.exact_name().map(str::to_owned);
        assert_eq!(
            exact_name("café=x,metadata.name=target").as_deref(),
            Some("target")
        );
        assert_eq!(exact_name("名字!=值,metadata.name!=other"), None);
        assert_eq!(exact_name("metadata.name=名前"), Some("名前".into()));
    }
}
