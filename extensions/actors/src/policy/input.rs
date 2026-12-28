//! Closed v1alpha1 inputs. A caller never supplies these facts directly.
//! The inventory resolver builds them from the verified operation and directory.
use std::collections::HashSet;

use anyhow::{Result, ensure};
use serde_json::Value;

use super::Check;

fn object(value: &Value, keys: &[&str]) -> Result<()> {
    ensure!(
        value
            .as_object()
            .is_some_and(|o| o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k))),
        "missing or unexpected policy attributes"
    );
    Ok(())
}

fn strings(value: &Value, keys: &[&str]) -> Result<()> {
    for key in keys {
        ensure!(
            value[key]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 512),
            "invalid {key}"
        );
    }
    Ok(())
}

/// Validate both the base schema and the selected specialization before
/// either evaluator sees a field. Bound every value shared with the engines
/// and use the common signed 64-bit range for exact integers.
pub(super) fn validate(v: &Value, check: Check) -> Result<()> {
    object(
        v,
        &["version", "action", "principal", "resource", "context"],
    )?;
    ensure!(
        v["version"] == "v1alpha1" && v["action"] == "inventory.reserve@1",
        "unknown schema or action"
    );
    let subject = &v["principal"];
    let collection = check.collection();
    object(subject, &["type", "id", collection])?;
    strings(subject, &["id"])?;
    ensure!(check.accepts(&subject["type"]), "unsupported subject type");
    let Some(list) = subject[collection].as_array() else {
        anyhow::bail!("missing collection")
    };
    ensure!(list.len() <= 256, "oversized collection");
    let mut unique = HashSet::new();
    for item in list {
        ensure!(
            item.as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 512 && unique.insert(s)),
            "unordered collection must be a set of strings"
        );
    }

    let resource = &v["resource"];
    object(resource, &["type", "id", "warehouse", "order", "revision"])?;
    strings(resource, &["id", "warehouse", "order"])?;
    ensure!(
        resource["type"] == "warehouse" && resource["revision"].as_i64().is_some_and(|n| n > 0),
        "invalid target"
    );
    let context = &v["context"];
    object(
        context,
        &[
            "tenant",
            "check",
            "caller",
            "initiator",
            "actingFor",
            "workload",
            "arguments",
        ],
    )?;
    strings(context, &["tenant", "caller", "initiator", "workload"])?;
    ensure!(context["check"] == check.name(), "wrong policy check");
    let represented = &context["actingFor"];
    object(represented, &["type", "id"])?;
    strings(represented, &["id"])?;
    ensure!(
        represented["type"] == "person" || represented["type"] == "group",
        "invalid represented party"
    );
    let arguments = &context["arguments"];
    object(arguments, &["quantity", "sku"])?;
    strings(arguments, &["sku"])?;
    ensure!(
        arguments["quantity"].as_i64().is_some_and(|n| n > 0),
        "invalid quantity"
    );
    Ok(())
}

#[test]
fn every_check_has_an_explicit_schema_and_actor_mapping() -> Result<()> {
    let rights: Value = serde_json::from_str(include_str!(
        "../../policies/inventory-rights-v1alpha1.schema.json"
    ))?;
    let parent: Value = serde_json::from_str(include_str!(
        "../../contract/17-warehouse-input.schema.json"
    ))?;
    let checks = &rights["properties"]["context"]["properties"]["check"]["enum"];
    let names: Vec<_> = Check::ALL
        .iter()
        .filter(|&&c| c != Check::ParentWarehouseAccess)
        .map(|c| c.name())
        .collect();
    assert_eq!(checks, &serde_json::json!(names));
    assert_eq!(
        parent["properties"]["context"]["properties"]["check"]["const"],
        Check::ParentWarehouseAccess.name()
    );
    for check in Check::ALL {
        let schema = if check == Check::ParentWarehouseAccess {
            &parent
        } else {
            &rights
        };
        assert_eq!(
            schema["properties"]["principal"]["required"][0],
            check.collection()
        );
        for actor in ["agent", "service", "human"] {
            let actor = serde_json::json!(actor);
            let mut expected = schema["properties"]["principal"]["properties"]["type"]["enum"]
                .as_array()
                .unwrap()
                .contains(&actor);
            for branch in &schema["allOf"].as_array().unwrap()[1..] {
                let condition = &branch["if"]["properties"]["context"]["properties"]["check"];
                if condition["const"] == check.name()
                    || condition["enum"]
                        .as_array()
                        .is_some_and(|c| c.iter().any(|s| s == check.name()))
                {
                    let allowed = &branch["then"]["properties"]["principal"]["properties"]["type"];
                    expected = allowed["const"] == actor
                        || allowed["enum"]
                            .as_array()
                            .is_some_and(|c| c.contains(&actor));
                }
            }
            assert_eq!(expected, check.accepts(&actor));
        }
    }
    Ok(())
}
