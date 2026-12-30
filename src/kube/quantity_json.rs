//! Preserve JSON numbers at the typed quantity fields that feed the HPA.
//! Newly decoded numbers enter the object store as typed quantity strings.

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
};

use serde_json::{Number, Value, value::RawValue};

use super::{patch, quantity::{QuantityParts, json_number_wire}, registry::ResourceType};

#[derive(Clone, Copy)]
pub(super) enum Fields {
    Object(&'static [(&'static str, Self)]),
    Array(&'static Self),
    Quantity { milli_scale: bool },
}

use Fields::{Array, Object, Quantity};

const TYPED_QUANTITY: Fields = Quantity { milli_scale: false };
const RESOURCE_QUANTITY: Fields = Quantity { milli_scale: true };
const CPU_MEMORY: Fields = Object(&[("cpu", RESOURCE_QUANTITY), ("memory", RESOURCE_QUANTITY)]);
const CONTAINERS: Fields = Array(&Object(&[(
    "resources",
    // A missing request defaults to the limit.
    Object(&[("requests", CPU_MEMORY), ("limits", CPU_MEMORY)]),
)]));
const POD: Fields = Object(&[(
    "spec",
    Object(&[
        ("containers", CONTAINERS), ("initContainers", CONTAINERS),
        ("resources", Object(&[("requests", CPU_MEMORY), ("limits", CPU_MEMORY)])),
    ]),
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
    Object(&[("averageValue", TYPED_QUANTITY), ("value", TYPED_QUANTITY)]),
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
const LEGACY_TARGET: Fields = Object(&[("targetAverageValue", TYPED_QUANTITY)]);
pub(super) const HPA_V1_METRICS: Fields = Array(&Object(&[
    ("resource", LEGACY_TARGET),
    ("containerResource", LEGACY_TARGET),
    (
        "object",
        Object(&[
            ("targetValue", TYPED_QUANTITY),
            ("averageValue", TYPED_QUANTITY),
        ]),
    ),
    ("pods", LEGACY_TARGET),
    (
        "external",
        Object(&[
            ("targetValue", TYPED_QUANTITY),
            ("targetAverageValue", TYPED_QUANTITY),
        ]),
    ),
]));

pub(super) const POD_METRICS: Fields = Object(&[(
    "items",
    Array(&Object(&[(
        "containers",
        Array(&Object(&[(
            "usage",
            Object(&[("cpu", TYPED_QUANTITY), ("memory", TYPED_QUANTITY)]),
        )])),
    )])),
)]);

pub(super) const ADAPTER_METRICS: Fields = Object(&[(
    "items",
    Array(&Object(&[("value", TYPED_QUANTITY)])),
)]);

pub(super) fn resource_body<'a>(
    bytes: &'a [u8],
    rt: &ResourceType,
    sub: Option<&str>,
) -> serde_json::Result<Cow<'a, [u8]>> {
    resource_fields(rt, sub).map_or(Ok(Cow::Borrowed(bytes)), |fields| fields.preserve(bytes))
}

pub(super) fn strategic_body(
    bytes: &[u8],
    rt: &ResourceType,
    sub: Option<&str>,
) -> serde_json::Result<Value> {
    let Some(fields) = resource_fields(rt, sub) else {
        return serde_json::from_slice(bytes);
    };
    let mut tokens = Vec::new();
    let encoded = fields.rewrite_numbers(bytes, |token, _, output| {
        QuantityParts::parse(token).ok_or_else(invalid_quantity_number)?;
        output.extend_from_slice(tokens.len().to_string().as_bytes());
        tokens.push(token);
        Ok(())
    })?;
    let mut body = serde_json::from_slice(&encoded)?;
    // Kubernetes' unstructured JSON decoder keeps i64 integers and otherwise
    // rounds once to f64. serde_json's default parser can round differently.
    fields.transform_numbers(&mut body, &mut |id, _| {
        let token = tokens[id.as_u64().unwrap() as usize];
        if let Ok(integer) = token.parse::<i64>() {
            return Ok(Value::Number(integer.into()));
        }
        if let Ok(float) = token.parse::<f64>()
            && let Some(number) = Number::from_f64(float)
        {
            return Ok(Value::Number(number));
        }
        serde_json::from_str::<Number>(token).map(Value::Number)
    })?;
    Ok(body)
}

pub(super) fn normalize_resource(rt: &ResourceType, sub: Option<&str>, obj: &mut Value) {
    if let Some(fields) = resource_fields(rt, sub) {
        fields.normalize(obj, &normalized_number);
    }
}

pub(super) fn apply_resource_numbers(rt: &ResourceType, sub: Option<&str>, obj: &mut Value) {
    if let Some(fields) = resource_fields(rt, sub) {
        // Versioned YAML writes retain unsigned integers. Apply decodes into
        // an unstructured object whose numeric types are i64 and f64.
        fields.transform_numbers(obj, &mut |number, _| {
            let number = if number.is_u64() && !number.is_i64() {
                Number::from_f64(number.as_f64().unwrap()).unwrap()
            } else {
                number.clone()
            };
            Ok::<_, std::convert::Infallible>(Value::Number(number))
        }).unwrap();
    }
}

fn normalized_number(number: &Number, milli_scale: bool) -> String {
    let spelling = versioned_number_spelling(number);
    json_number_wire(&spelling, milli_scale)
        .expect("a decoded finite JSON number has a valid quantity exponent")
        .into_owned()
}

fn versioned_number_spelling(number: &Number) -> String {
    let spelling = number.to_string();
    // Go's JSON encoder chooses fixed notation at these magnitudes. The
    // notation determines whether Quantity retains a DecimalExponent format.
    // Shift the decimal point in serde_json's shortest representation so that
    // its tie-to-even digits do not change during conversion to fixed notation.
    if !number.is_f64() || !(1e-6..1e21).contains(&number.as_f64().unwrap().abs()) {
        return spelling;
    }
    let Some((mantissa, exponent)) = spelling.split_once('e') else {
        return spelling;
    };
    let (sign, mantissa) = mantissa.strip_prefix('-').map_or(("", mantissa), |digits| ("-", digits));
    let point = mantissa.find('.').unwrap_or(mantissa.len()) as i32 + exponent.parse::<i32>().unwrap();
    let mut digits = mantissa.replace('.', "");
    if point <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat((-point) as usize))
    } else {
        let point = point as usize;
        if point < digits.len() {
            digits.insert(point, '.');
        } else {
            digits.extend(std::iter::repeat_n('0', point - digits.len()));
        }
        format!("{sign}{digits}")
    }
}

fn invalid_quantity_number() -> serde_json::Error {
    <serde_json::Error as serde::de::Error>::custom("numeric quantity exponent is out of range")
}

fn resource_fields(rt: &ResourceType, sub: Option<&str>) -> Option<Fields> {
    if sub.is_some() && !(sub == Some("resize") && rt.group.is_empty() && rt.plural == "pods") || rt.custom {
        return None;
    }
    Some(
        match (rt.group.as_str(), rt.version.as_str(), rt.plural.as_str()) {
            ("", "v1", "pods") => POD,
            ("", "v1", "limitranges") => LIMIT_RANGE,
            ("", "v1", "replicationcontrollers")
            | ("apps", _, "deployments" | "replicasets" | "statefulsets" | "daemonsets")
            | ("batch", _, "jobs") => POD_TEMPLATE,
            ("batch", _, "cronjobs") => {
                Object(&[("spec", Object(&[("jobTemplate", POD_TEMPLATE)]))])
            }
            ("autoscaling", "v2", "horizontalpodautoscalers") => HPA,
            _ => return None,
        },
    )
}

pub(super) struct JsonPatch<'a> {
    ops: Value,
    quantities: Option<(Fields, NumberTokens<'a>)>,
}

impl<'a> JsonPatch<'a> {
    pub(super) fn decode(
        bytes: &'a [u8],
        rt: &ResourceType,
        sub: Option<&str>,
    ) -> serde_json::Result<Self> {
        let Some(fields) = resource_fields(rt, sub) else {
            return Ok(Self {
                ops: serde_json::from_slice(bytes)?,
                quantities: None,
            });
        };
        let mut tokens = NumberTokens::default();
        let ops = tokens.decode_patch(bytes)?;
        Ok(Self {
            ops,
            quantities: Some((fields, tokens)),
        })
    }

    pub(super) fn is_array(&self) -> bool {
        self.ops.is_array()
    }

    pub(super) fn has_operations(&self) -> bool {
        self.ops.as_array().is_some_and(|ops| !ops.is_empty())
    }

    pub(super) fn apply(&self, target: &mut Value) -> anyhow::Result<()> {
        let Some((fields, tokens)) = &self.quantities else {
            return patch::json_patch(target, &self.ops);
        };
        if tokens.entries.is_empty() {
            fields.normalize(target, &normalized_number);
            patch::json_patch(target, &self.ops)?;
            fields.normalize(target, &normalized_number);
            return Ok(());
        }

        let mut tokens = tokens.clone();
        let mut patched = target.clone();
        fields.normalize(&mut patched, &normalized_number);
        tokens.encode_document(&mut patched);
        patch::json_patch(&mut patched, &self.ops)?;
        fields.transform_numbers(&mut patched, &mut |number, milli_scale| {
            let text = json_number_wire(&tokens.token(number).spelling, milli_scale)
                .ok_or_else(invalid_quantity_number)?;
            Ok::<_, serde_json::Error>(Value::String(text.into_owned()))
        })?;
        tokens.restore_document(&mut patched)?;
        *target = patched;
        Ok(())
    }
}

/// JSON Patch only compares and transports numbers. Represent each exact
/// numeric token by a distinct temporary JSON number while applying the patch.
/// This keeps strings distinct and lets tests, copies and moves work even when
/// a number passes through a field that is not a quantity.
#[derive(Clone, Default)]
struct NumberTokens<'a> {
    ids: HashMap<Cow<'a, str>, u64>,
    entries: Vec<NumberToken<'a>>,
}

#[derive(Clone)]
struct NumberToken<'a> {
    spelling: Cow<'a, str>,
    original: Option<Number>,
}

impl<'a> NumberTokens<'a> {
    fn id(&mut self, spelling: Cow<'a, str>) -> u64 {
        *self.ids.entry(spelling.clone()).or_insert_with(|| {
            let id = self.entries.len() as u64;
            self.entries.push(NumberToken {
                spelling,
                original: None,
            });
            id
        })
    }

    fn token(&self, id: &Number) -> &NumberToken<'a> {
        // All numbers in both inputs were assigned an ID before patching.
        &self.entries[id.as_u64().unwrap() as usize]
    }

    fn decode_patch(&mut self, bytes: &'a [u8]) -> serde_json::Result<Value> {
        // RawValue validates JSON without converting numbers to floats. In
        // validated JSON only strings can contain non-token digits.
        let raw: &RawValue = serde_json::from_slice(bytes)?;
        let text = raw.get().as_bytes();
        let mut encoded = Vec::new();
        let mut cursor = 0;
        let mut pos = 0;
        while pos < text.len() {
            match text[pos] {
                b'"' => {
                    pos += 1;
                    while text[pos] != b'"' {
                        pos += if text[pos] == b'\\' { 2 } else { 1 };
                    }
                    pos += 1;
                }
                b'-' | b'0'..=b'9' => {
                    let start = pos;
                    while text.get(pos).is_some_and(|b| {
                        matches!(b, b'0'..=b'9' | b'.' | b'e' | b'E' | b'-' | b'+')
                    }) {
                        pos += 1;
                    }
                    let id = self.id(Cow::Borrowed(&raw.get()[start..pos]));
                    encoded.extend_from_slice(&text[cursor..start]);
                    encoded.extend_from_slice(id.to_string().as_bytes());
                    cursor = pos;
                }
                _ => pos += 1,
            }
        }
        if encoded.is_empty() {
            return serde_json::from_slice(bytes);
        }
        encoded.extend_from_slice(&text[cursor..]);
        serde_json::from_slice(&encoded)
    }

    fn encode_document(&mut self, obj: &mut Value) {
        visit_numbers(obj, &mut |number| {
            let id = self.id(Cow::Owned(number.to_string()));
            // Retain existing numbers without a floating-point roundtrip.
            self.entries[id as usize].original = Some(std::mem::replace(number, id.into()));
            Ok::<_, std::convert::Infallible>(())
        })
        .unwrap();
    }

    fn restore_document(&self, obj: &mut Value) -> serde_json::Result<()> {
        visit_numbers(obj, &mut |number| {
            let token = self.token(number);
            *number = match &token.original {
                Some(original) => original.clone(),
                None => serde_json::from_str(&token.spelling)?,
            };
            Ok(())
        })
    }
}

fn visit_numbers<E>(
    val: &mut Value,
    f: &mut impl FnMut(&mut Number) -> Result<(), E>,
) -> Result<(), E> {
    match val {
        Value::Object(fields) => fields
            .values_mut()
            .try_for_each(|val| visit_numbers(val, f)),
        Value::Array(items) => items.iter_mut().try_for_each(|val| visit_numbers(val, f)),
        Value::Number(number) => f(number),
        _ => Ok(()),
    }
}

type RawObject<'a> = BTreeMap<String, &'a RawValue>;

impl Fields {
    /// Encode numeric tokens before the regular JSON decoder loses precision.
    /// Syntax errors and all other fields go through the original decoder.
    pub(super) fn preserve(self, bytes: &[u8]) -> serde_json::Result<Cow<'_, [u8]>> {
        self.rewrite_numbers(bytes, |token, milli_scale, output| {
            let text = json_number_wire(token, milli_scale).ok_or_else(invalid_quantity_number)?;
            output.push(b'"');
            output.extend_from_slice(text.as_bytes());
            output.push(b'"');
            Ok(())
        })
    }

    fn rewrite_numbers<'a>(
        self,
        bytes: &'a [u8],
        mut write: impl FnMut(&'a str, bool, &mut Vec<u8>) -> serde_json::Result<()>,
    ) -> serde_json::Result<Cow<'a, [u8]>> {
        let Ok(root) = serde_json::from_slice::<&RawValue>(bytes) else {
            return Ok(Cow::Borrowed(bytes));
        };
        let mut numbers = Vec::new();
        self.numbers(root, &mut numbers);
        if numbers.is_empty() {
            return Ok(Cow::Borrowed(bytes));
        }
        // Borrowed RawValues point into the original input. A map lookup orders
        // its keys independently of their position in that input.
        numbers.sort_unstable_by_key(|(token, _)| token.as_ptr());
        let mut output = Vec::with_capacity(bytes.len() + 2 * numbers.len());
        let mut cursor = 0;
        for (token, milli_scale) in numbers {
            let start = token.as_ptr() as usize - bytes.as_ptr() as usize;
            let end = start + token.len();
            output.extend_from_slice(&bytes[cursor..start]);
            write(token, milli_scale, &mut output)?;
            cursor = end;
        }
        output.extend_from_slice(&bytes[cursor..]);
        Ok(Cow::Owned(output))
    }

    fn numbers<'a>(self, raw: &'a RawValue, numbers: &mut Vec<(&'a str, bool)>) {
        let text = raw.get();
        match self {
            Quantity { milli_scale }
                if text.starts_with(|ch: char| ch.is_ascii_digit() || ch == '-') =>
            {
                numbers.push((text, milli_scale));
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

    fn normalize(self, val: &mut Value, spelling: &impl Fn(&Number, bool) -> String) {
        self.transform_numbers(val, &mut |number, milli_scale| {
            Ok::<_, std::convert::Infallible>(Value::String(spelling(number, milli_scale)))
        })
        .unwrap();
    }

    fn transform_numbers<E>(
        self,
        val: &mut Value,
        f: &mut impl FnMut(&Number, bool) -> Result<Value, E>,
    ) -> Result<(), E> {
        match (self, val) {
            (Quantity { milli_scale }, value) => {
                if let Value::Number(number) = value {
                    *value = f(number, milli_scale)?;
                }
            }
            (Object(fields), Value::Object(object)) => {
                for (key, child) in fields {
                    if let Some(value) = object.get_mut(*key) {
                        child.transform_numbers(value, f)?;
                    }
                }
            }
            (Array(child), Value::Array(items)) => {
                for item in items {
                    child.transform_numbers(item, f)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::quantity::nonnegative_milli_value;
    use crate::kube::registry::Registry;
    use serde_json::json;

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
                    ADAPTER_METRICS,
                    r#"{"items":[{"value":TOKEN}]}"#,
                    "/items/0/value",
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
                        serde_json::from_slice(&fields.preserve(body.as_bytes()).unwrap()).unwrap();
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
    fn json_patch_retains_numbers_until_all_operations_finish() {
        let rt = Registry::with_builtins()
            .find("autoscaling", "v2", "horizontalpodautoscalers")
            .unwrap();
        let mut object = json!({
            "metadata": {"generation": 1, "name": "scale123"},
            "spec": {"metrics": [{"resource": {"target": {"averageValue": "1"}}}]},
        });
        let quantity = "/spec/metrics/0/resource/target/averageValue";
        let body = br#"[
            {"op":"test","path":"/metadata/name","value":"scale123"},
            {"op":"test","path":"/metadata/generation","value":1},
            {"op":"test","path":"/spec/metrics/0/resource/target/averageValue","value":"1"},
            {"op":"replace","path":"/spec/metrics/0/resource/target/averageValue","value":1},
            {"op":"test","path":"/spec/metrics/0/resource/target/averageValue","value":1},
            {"op":"add","path":"/metadata/scratch","value":{"n":100.000000000000000001E-5}},
            {"op":"copy","from":"/metadata/scratch","path":"/spec/scratch"},
            {"op":"move","from":"/spec/scratch/n","path":"/spec/metrics/0/resource/target/averageValue"},
            {"op":"test","path":"/spec/metrics/0/resource/target/averageValue","value":100.000000000000000001E-5},
            {"op":"remove","path":"/spec/scratch"}
        ]"#;
        JsonPatch::decode(body, &rt, None)
            .unwrap()
            .apply(&mut object)
            .unwrap();
        assert_eq!(object.pointer(quantity).unwrap(), "1000001e-9");
        assert_eq!(
            nonnegative_milli_value(object.pointer(quantity).unwrap()),
            Some(2)
        );
        assert_eq!(object["metadata"]["generation"], 1);
        assert!(object["metadata"]["scratch"]["n"].is_number());

        let original = object.clone();
        for test_value in [r#""1""#, "1.0"] {
            let body = format!(
                r#"[
                {{"op":"replace","path":"{quantity}","value":1}},
                {{"op":"test","path":"{quantity}","value":{test_value}}}
            ]"#
            );
            assert!(
                JsonPatch::decode(body.as_bytes(), &rt, None)
                    .unwrap()
                    .apply(&mut object)
                    .is_err()
            );
            assert_eq!(object, original);
        }
    }

    #[test]
    fn json_patch_reads_the_typed_wire_form_of_an_existing_number() {
        let rt = Registry::with_builtins().find("", "v1", "pods").unwrap();
        let mut object = json!({"spec":{"containers":[{"resources":{"requests":{"cpu":1.5}}}]}});
        let body = br#"[{"op":"test","path":"/spec/containers/0/resources/requests/cpu","value":"1500m"}]"#;
        JsonPatch::decode(body, &rt, None)
            .unwrap()
            .apply(&mut object)
            .unwrap();
        assert_eq!(
            object["spec"]["containers"][0]["resources"]["requests"]["cpu"],
            "1500m"
        );
    }

    #[test]
    fn preserves_only_the_typed_quantity_paths() {
        let body = br#"{"metadata":{"cpu":1.23},"spec":{"metrics":[{"resource":{"target":{
            "averageValue":0.00100000000000000001,"averageUtilization":80,"other":0.00100000000000000001
        }}}]}}"#;
        let rewritten = String::from_utf8(HPA.preserve(body).unwrap().into_owned()).unwrap();
        assert_eq!(
            rewritten,
            std::str::from_utf8(body).unwrap().replace(
                "\"averageValue\":0.00100000000000000001",
                "\"averageValue\":\"1000001n\""
            ),
        );
        let yaml = b"spec:\n  metrics: []\n";
        assert!(matches!(HPA.preserve(yaml), Ok(Cow::Borrowed(_))));
    }

    #[test]
    fn versioned_numbers_use_go_ties_and_notation() {
        for (token, spelling) in [
            ("1000000000000000.25", "1000000000000000.2"),
            ("1e21", "1e+21"),
            ("1e20", "100000000000000000000"),
            ("1e-6", "0.000001"),
            ("-1.01e-6", "-0.00000101"),
            ("1e-7", "1e-7"),
        ] {
            let decoded = Number::from_f64(token.parse().unwrap()).unwrap();
            assert_eq!(versioned_number_spelling(&decoded), spelling);
        }
    }
}
