//! Stable, transport-independent input. Identity and the continuation ID are never
//! accepted as part of a keyed proposal.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const VERSION: &str = "v1alpha1";
pub const CASES: &str = include_str!("../contract/17-actor-cases.json");
pub const OPENAPI: &str = include_str!("../contract/openapi.json");
const LOCK: &str = include_str!("../contract/cases.lock.json");

pub fn digest(value: &impl Serialize) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_jcs::to_vec(value)?)))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Proposal {
    pub request_key: String,
    pub action: String,
    pub target: Target,
    pub arguments: Arguments,
    pub purpose: Purpose,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub order: String,
    pub revision: u64,
    pub warehouse: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arguments {
    pub sku: String,
    pub quantity: u64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Purpose {
    pub id: String,
    pub revision: u64,
}
impl Proposal {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            matches!(
                self.action.as_str(),
                "inventory.reserve@1" | "support.reserveOwnOrder@1" | "inventory.lookup@1"
            ),
            "unsupported action"
        );
        ensure!(
            matches!(self.target.warehouse.as_str(), "West" | "East"),
            "unknown warehouse"
        );
        for v in [
            &self.request_key,
            &self.target.order,
            &self.arguments.sku,
            &self.purpose.id,
        ] {
            ensure!(
                !v.is_empty()
                    && v.len() <= 128
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)),
                "invalid identifier"
            );
        }
        for v in [
            self.target.revision,
            self.arguments.quantity,
            self.purpose.revision,
        ] {
            ensure!((1..=9_007_199_254_740_991).contains(&v), "unsafe number");
        }
        Ok(())
    }
    pub fn mode(&self) -> &'static str {
        if self.action == "support.reserveOwnOrder@1" {
            "service"
        } else {
            "delegated"
        }
    }
}
pub fn verify_cases(raw: &str) -> Result<Value> {
    let manifest: Value = serde_json::from_str(LOCK)?;
    let suite: Value = serde_json::from_str(raw)?;
    ensure!(suite["version"] == VERSION, "unknown version");
    let mut ids = BTreeSet::new();
    for case in suite["cases"].as_array().context("missing cases")? {
        let id = case["id"].as_str().context("case without id")?;
        ensure!(ids.insert(id), "duplicate case {id}");
        for step in case["steps"].as_array().context("missing steps")? {
            ensure!(
                manifest["steps"].as_array().unwrap().contains(step),
                "unknown step {step}"
            );
        }
    }
    ensure!(
        ids.len() == 52
            && manifest["ids"]
                .as_array()
                .unwrap()
                .iter()
                .all(|id| ids.contains(id.as_str().unwrap())),
        "missing case"
    );
    for (name, data) in [
        ("17-actor-cases.json", raw),
        ("openapi.json", OPENAPI),
        (
            "17-oversight-cases.json",
            include_str!("../contract/17-oversight-cases.json"),
        ),
        (
            "17-notification-route.yaml",
            include_str!("../contract/17-notification-route.yaml"),
        ),
        (
            "17-harness-cases.json",
            include_str!("../contract/17-harness-cases.json"),
        ),
        (
            "17-policy-input.schema.json",
            include_str!("../contract/17-policy-input.schema.json"),
        ),
        (
            "17-warehouse-input.schema.json",
            include_str!("../contract/17-warehouse-input.schema.json"),
        ),
        (
            "17-policy-result.schema.json",
            include_str!("../contract/17-policy-result.schema.json"),
        ),
    ] {
        ensure!(
            manifest["sha256"][name] == hex::encode(Sha256::digest(data.as_bytes())),
            "contract drift in {name}"
        );
    }
    Ok(suite)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_schema_references_resolve_and_every_post_has_a_typed_body() -> Result<()> {
        let api: Value = serde_json::from_str(OPENAPI)?;
        fn verify(api: &Value, item: &Value) {
            if let Some(reference) = item.get("$ref").and_then(Value::as_str) {
                assert!(
                    api.pointer(reference.strip_prefix('#').unwrap()).is_some(),
                    "{reference}"
                );
            }
            if let Some(map) = item.as_object() {
                for value in map.values() {
                    verify(api, value);
                }
            } else if let Some(list) = item.as_array() {
                for value in list {
                    verify(api, value);
                }
            }
        }
        verify(&api, &api);
        for (path, methods) in api["paths"].as_object().unwrap() {
            if let Some(post) = methods.get("post") {
                assert!(
                    post["requestBody"]["content"]["application/json"]["schema"]["$ref"]
                        .is_string(),
                    "{path}"
                );
            }
        }
        Ok(())
    }
    #[test]
    fn pin_all_cases_and_assertions() {
        let suite = verify_cases(CASES).unwrap();
        let reject = |v: Value, reason: &str| {
            assert!(
                verify_cases(&v.to_string())
                    .unwrap_err()
                    .to_string()
                    .contains(reason)
            )
        };
        let mut missing = suite.clone();
        missing["cases"].as_array_mut().unwrap().pop();
        reject(missing, "missing case");
        for (field, val, error) in [
            ("id", serde_json::json!("approved"), "duplicate"),
            ("steps", serde_json::json!(["fake"]), "unknown step"),
            ("expect", Value::Null, "drift"),
        ] {
            let mut bad = suite.clone();
            bad["cases"][0][field] = val;
            reject(bad, error);
        }
    }
}
