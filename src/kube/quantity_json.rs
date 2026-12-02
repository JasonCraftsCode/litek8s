//! Preserve JSON numbers at the typed quantity fields that feed the HPA.
//! Quantities enter the object store as strings, like protobuf quantities.

use std::{borrow::Cow, collections::BTreeMap};

use serde_json::value::RawValue;

use super::registry::ResourceType;

#[derive(Clone, Copy)]
pub(super) enum Fields {
    Object(&'static [(&'static str, Self)]),
    Array(&'static Self),
    Quantity,
}

use Fields::{Array, Object, Quantity};

const CPU_MEMORY: Fields = Object(&[("cpu", Quantity), ("memory", Quantity)]);
const CONTAINERS: Fields = Array(&Object(&[(
    "resources",
    // A missing request defaults to the limit.
    Object(&[("requests", CPU_MEMORY), ("limits", CPU_MEMORY)]),
)]));
const POD: Fields = Object(&[(
    "spec",
    Object(&[("containers", CONTAINERS), ("initContainers", CONTAINERS)]),
)]);
const POD_TEMPLATE: Fields = Object(&[("spec", Object(&[("template", POD)]))]);
const LIMIT_RANGE: Fields = Object(&[(
    "spec",
    Object(&[(
        "limits",
        Array(&Object(&[
            ("default", CPU_MEMORY),
            ("defaultRequest", CPU_MEMORY),
        ])),
    )]),
)]);

const TARGET: Fields = Object(&[(
    "target",
    Object(&[("averageValue", Quantity), ("value", Quantity)]),
)]);
const HPA: Fields = Object(&[(
    "spec",
    Object(&[(
        "metrics",
        Array(&Object(&[
            ("resource", TARGET),
            ("containerResource", TARGET),
            ("object", TARGET),
            ("pods", TARGET),
            ("external", TARGET),
        ])),
    )]),
)]);
const LEGACY_TARGET: Fields = Object(&[("targetAverageValue", Quantity)]);
pub(super) const HPA_V1_METRICS: Fields = Array(&Object(&[
    ("resource", LEGACY_TARGET),
    ("containerResource", LEGACY_TARGET),
    (
        "object",
        Object(&[("targetValue", Quantity), ("averageValue", Quantity)]),
    ),
    ("pods", LEGACY_TARGET),
    (
        "external",
        Object(&[("targetValue", Quantity), ("targetAverageValue", Quantity)]),
    ),
]));

pub(super) const POD_METRICS: Fields = Object(&[(
    "items",
    Array(&Object(&[(
        "containers",
        Array(&Object(&[("usage", CPU_MEMORY)])),
    )])),
)]);

pub(super) fn resource_body<'a>(
    bytes: &'a [u8],
    rt: &ResourceType,
    sub: Option<&str>,
    json_patch: bool,
) -> Cow<'a, [u8]> {
    if sub.is_some() || rt.custom {
        return Cow::Borrowed(bytes);
    }
    let fields = match (rt.group.as_str(), rt.version.as_str(), rt.plural.as_str()) {
        ("", "v1", "pods") => POD,
        ("", "v1", "limitranges") => LIMIT_RANGE,
        ("", "v1", "replicationcontrollers")
        | ("apps", _, "deployments" | "replicasets" | "statefulsets" | "daemonsets")
        | ("batch", _, "jobs") => POD_TEMPLATE,
        ("batch", _, "cronjobs") => Object(&[("spec", Object(&[("jobTemplate", POD_TEMPLATE)]))]),
        ("autoscaling", "v2", "horizontalpodautoscalers") => HPA,
        _ => return Cow::Borrowed(bytes),
    };
    fields.preserve(bytes, json_patch)
}

type RawObject<'a> = BTreeMap<String, &'a RawValue>;

impl Fields {
    /// Quote numeric tokens before the regular JSON or YAML decoder sees them.
    /// The rest of the input goes through the original decoder, including syntax
    /// errors and YAML input outside the JSON subset.
    pub(super) fn preserve(self, bytes: &[u8], json_patch: bool) -> Cow<'_, [u8]> {
        let Ok(root) = serde_json::from_slice::<&RawValue>(bytes) else {
            return Cow::Borrowed(bytes);
        };
        let mut numbers = Vec::new();
        if json_patch {
            self.patch_numbers(root, &mut numbers);
        } else {
            self.numbers(root, &mut numbers);
        }
        if numbers.is_empty() {
            return Cow::Borrowed(bytes);
        }
        // Borrowed RawValues point into the original input. A map lookup orders
        // its keys independently of their position in that input.
        numbers.sort_unstable_by_key(|token| token.as_ptr());
        let mut output = Vec::with_capacity(bytes.len() + 2 * numbers.len());
        let mut cursor = 0;
        for token in numbers {
            let start = token.as_ptr() as usize - bytes.as_ptr() as usize;
            let end = start + token.len();
            output.extend_from_slice(&bytes[cursor..start]);
            output.push(b'"');
            output.extend_from_slice(&bytes[start..end]);
            output.push(b'"');
            cursor = end;
        }
        output.extend_from_slice(&bytes[cursor..]);
        Cow::Owned(output)
    }

    fn numbers<'a>(self, raw: &'a RawValue, numbers: &mut Vec<&'a str>) {
        let text = raw.get();
        match self {
            Quantity if text.starts_with(|ch: char| ch.is_ascii_digit() || ch == '-') => {
                numbers.push(text);
            }
            Object(fields) if text.starts_with('{') => {
                if let Ok(object) = serde_json::from_str::<RawObject>(text) {
                    for (key, child) in fields {
                        if let Some(raw) = object.get(*key) {
                            child.numbers(raw, numbers);
                        }
                    }
                }
            }
            Array(child) if text.starts_with('[') => {
                if let Ok(items) = serde_json::from_str::<Vec<&RawValue>>(text) {
                    for item in items {
                        child.numbers(item, numbers);
                    }
                }
            }
            _ => {}
        }
    }

    fn patch_numbers<'a>(self, raw: &'a RawValue, numbers: &mut Vec<&'a str>) {
        let Ok(ops) = serde_json::from_str::<Vec<&RawValue>>(raw.get()) else {
            return;
        };
        for op in ops {
            let Ok(op) = serde_json::from_str::<RawObject>(op.get()) else {
                continue;
            };
            let (Some(name), Some(path), Some(value)) =
                (op.get("op"), op.get("path"), op.get("value"))
            else {
                continue;
            };
            if !matches!(
                serde_json::from_str::<String>(name.get()).as_deref(),
                Ok("add" | "replace")
            ) {
                continue;
            }
            if let Ok(path) = serde_json::from_str::<String>(path.get())
                && let Some(fields) = self.at_pointer(&path)
            {
                fields.numbers(value, numbers);
            }
        }
    }

    fn at_pointer(mut self, path: &str) -> Option<Self> {
        if path.is_empty() {
            return Some(self);
        }
        for token in path.strip_prefix('/')?.split('/') {
            // Quantity paths use plain keys, with array indexes or '-' for append.
            self = match self {
                Object(fields) => fields.iter().find(|(key, _)| *key == token)?.1,
                Array(child) if token == "-" || token.parse::<usize>().is_ok() => *child,
                _ => return None,
            };
        }
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::quantity::nonnegative_milli_value;
    use serde_json::Value;

    #[test]
    fn unquoted_tokens_match_the_string_oracle_at_each_hpa_input() {
        for (token, milli) in [
            ("0.00100000000000000001", 2),
            ("0.00099999999999999999", 1),
            ("100.000000000000000001E-5", 2),
        ] {
            for (fields, body, pointer) in [
                (
                    HPA,
                    r#"{"spec":{"metrics":[{"resource":{"target":{"averageValue":TOKEN}}}]}}"#,
                    "/spec/metrics/0/resource/target/averageValue",
                ),
                (
                    POD,
                    r#"{"spec":{"initContainers":[{"resources":{"requests":{"cpu":TOKEN}}}]}}"#,
                    "/spec/initContainers/0/resources/requests/cpu",
                ),
                (
                    POD_TEMPLATE,
                    r#"{"spec":{"template":{"spec":{"containers":[{"resources":{"limits":{"memory":TOKEN}}}]}}}}"#,
                    "/spec/template/spec/containers/0/resources/limits/memory",
                ),
                (
                    LIMIT_RANGE,
                    r#"{"spec":{"limits":[{"type":"Container","defaultRequest":{"cpu":TOKEN}}]}}"#,
                    "/spec/limits/0/defaultRequest/cpu",
                ),
                (
                    POD_METRICS,
                    r#"{"items":[{"containers":[{"usage":{"cpu":TOKEN}}]}]}"#,
                    "/items/0/containers/0/usage/cpu",
                ),
                (
                    HPA_V1_METRICS,
                    r#"[{"resource":{"targetAverageValue":TOKEN}}]"#,
                    "/0/resource/targetAverageValue",
                ),
            ] {
                for spelling in [token.to_owned(), format!(r#""{token}""#)] {
                    let body = body.replace("TOKEN", &spelling);
                    let object: Value =
                        serde_json::from_slice(&fields.preserve(body.as_bytes(), false)).unwrap();
                    assert_eq!(
                        nonnegative_milli_value(object.pointer(pointer).unwrap()),
                        Some(milli),
                        "{body}"
                    );
                }
            }
        }
    }

    #[test]
    fn json_patch_follows_the_destination_of_each_value() {
        let token = "0.00100000000000000001";
        let body = r#"[
            {"op":"add","path":"/spec/containers/-","value":{"resources":{"requests":{"cpu":TOKEN}}}},
            {"op":"replace","path":"/spec/containers/0/resources/limits/memory","value":TOKEN},
            {"op":"add","path":"/metadata/labels/cpu","value":TOKEN},
            {"op":"test","path":"/spec/containers/0/resources/requests/cpu","value":TOKEN}
        ]"#.replace("TOKEN", token);
        let patch: Value = serde_json::from_slice(&POD.preserve(body.as_bytes(), true)).unwrap();
        assert_eq!(patch[0]["value"]["resources"]["requests"]["cpu"], token);
        assert_eq!(patch[1]["value"], token);
        assert!(patch[2]["value"].is_number());
        assert!(patch[3]["value"].is_number());
    }

    #[test]
    fn preserves_only_the_typed_quantity_paths() {
        let body = br#"{"metadata":{"cpu":1.23},"spec":{"metrics":[{"resource":{"target":{
            "averageValue":0.00100000000000000001,"averageUtilization":80,"other":0.00100000000000000001
        }}}]}}"#;
        let rewritten = String::from_utf8(HPA.preserve(body, false).into_owned()).unwrap();
        assert_eq!(
            rewritten,
            std::str::from_utf8(body).unwrap().replace(
                "\"averageValue\":0.00100000000000000001",
                "\"averageValue\":\"0.00100000000000000001\""
            ),
        );
        let yaml = b"spec:\n  metrics: []\n";
        assert!(matches!(HPA.preserve(yaml, false), Cow::Borrowed(_)));
    }
}
