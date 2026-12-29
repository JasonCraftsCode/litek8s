//! Advisory type checking for ValidatingAdmissionPolicy. A missing schema
//! must never prevent a policy from being stored or evaluated.
use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::{
    Requeue,
    util::{self, s},
};
use crate::kube::{
    cel::{
        self, AdmissionEnv, AdmissionResult,
        check::{Decl, SemverLib, Ty, Var},
    },
    openapi,
    registry::ResourceType,
    server::{ApiError, ApiState},
};

pub(super) const GROUP: &str = "admissionregistration.k8s.io";
pub(super) const POLICIES: &str = "validatingadmissionpolicies";

fn declaration(api: &ApiState, rt: &ResourceType) -> Option<Var> {
    let decl = if rt.custom {
        Decl::from_schema(api.crd_schema(rt)?.as_ref(), true, &rt.kind)?
    } else {
        let schema = openapi::builtin_schema(&rt.group, &rt.version, &rt.kind)?;
        Decl::from_builtin(schema, &rt.kind)?
    };
    Some(Var {
        ty: decl.ty(),
        decl: Some(decl),
    })
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

// Match concrete main resources only. Bound the number of checked types
// as in the upstream type checker and sort the diagnostics by GVK.
fn targets(api: &ApiState, spec: &Value) -> Vec<ResourceType> {
    let mut types = BTreeMap::new();
    let groups = api.registry.groups();
    for rule in list(&spec["matchConstraints"]["resourceRules"]) {
        let gs = list(&rule["apiGroups"]);
        let vs = list(&rule["apiVersions"]);
        if gs
            .iter()
            .chain(vs)
            .any(|v| v.as_str().is_some_and(|s| s.contains('*')))
        {
            continue;
        }
        for (group, versions) in &groups {
            if !gs.iter().any(|g| g == group) {
                continue;
            }
            for version in versions {
                if !vs.iter().any(|v| v == version) {
                    continue;
                }
                for rt in api.registry.resources(group, version) {
                    if !rt.aggregated
                        && !rt.plural.contains('/')
                        && list(&rule["resources"]).iter().any(|r| r == &rt.plural)
                    {
                        types.insert((group, version, rt.kind.clone()), rt);
                        if types.len() == 10 {
                            return types.into_values().collect();
                        }
                    }
                }
            }
        }
    }
    types.into_values().collect()
}

fn warnings(api: &ApiState, spec: &Value) -> Vec<Value> {
    let params = spec.get("paramKind").filter(|p| p.is_object());
    let param_type = params.and_then(|p| {
        let gv = s(p, "/apiVersion");
        let (group, version) = gv.split_once('/').unwrap_or(("", gv));
        let rt = api
            .registry
            .resources(group, version)
            .into_iter()
            .find(|rt| !rt.aggregated && rt.kind == s(p, "/kind"))?;
        declaration(api, &rt)
    });
    let mut issues = BTreeMap::<(usize, &str), Vec<String>>::new();
    for rt in targets(api, spec) {
        let Some(object) = declaration(api, &rt) else {
            continue;
        };
        let check = |expr, variables: &BTreeMap<String, Ty>| {
            let env = AdmissionEnv {
                params: params.is_some(),
                variables: Some(variables),
            };
            cel::compile_with_types(
                expr,
                SemverLib::Normalize,
                AdmissionResult::Any,
                env,
                Some(&object),
                param_type.as_ref(),
            )
        };
        let mut vars = BTreeMap::new();
        for var in list(&spec["variables"]) {
            let ty = check(s(var, "/expression"), &vars).map_or(Ty::Dyn, |(_, ty)| ty);
            vars.insert(s(var, "/name").to_owned(), ty);
        }
        for (i, validation) in list(&spec["validations"]).iter().enumerate() {
            for field in ["expression", "messageExpression"] {
                if let Some(expr) = validation[field].as_str().filter(|v| !v.is_empty())
                    && let Err(err) = check(expr, &vars)
                {
                    issues.entry((i, field)).or_default().push(format!(
                        "{}, Kind={}: {err}",
                        rt.api_version(),
                        rt.kind
                    ));
                }
            }
        }
    }
    issues
        .into_iter()
        .map(|((i, field), messages)| {
            json!({
                "fieldRef":format!("spec.validations[{i}].{field}"), "warning":messages.join("\n")
            })
        })
        .collect()
}

pub(super) fn reconcile(api: &ApiState, name: &str) -> Result<Requeue, ApiError> {
    let Some(p) = api.get_object(GROUP, POLICIES, "", name) else {
        return Ok(None);
    };
    let generation = util::i(&p, "/metadata/generation").unwrap_or_default();
    if util::is_deleting(&p)
        || (util::i(&p, "/status/observedGeneration") == Some(generation)
            && p["status"]["typeChecking"].is_object())
    {
        return Ok(None);
    }
    let mut status = p
        .get("status")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    status["observedGeneration"] = json!(generation);
    let warnings = warnings(api, &p["spec"]);
    status["typeChecking"] = if warnings.is_empty() {
        json!({})
    } else {
        json!({"expressionWarnings":warnings})
    };
    util::write_status(api, GROUP, POLICIES, &p, status)?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::{super::Manager, GROUP, POLICIES};
    use crate::kube::server::ApiState;
    use serde_json::{Value, json};
    use std::sync::Arc;

    fn policy(group: &str, resource: &str) -> Value {
        json!({
            "metadata":{"name":"replicas.example.com"},
            "spec":{
                "matchConstraints":{"resourceRules":[{
                    "operations":["CREATE"], "apiGroups":[group], "apiVersions":["v1"], "resources":[resource]
                }]},
                "validations":[{
                    "expression":"object.spec.replicas > '1'",
                    "messageExpression":"'want more than one, got ' + object.spec.replicas"
                }]
            }
        })
    }

    #[test]
    fn policy_type_check_skips_unknown_types_wildcards_and_subresources() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let mut p = policy("apps", "deployments");
        let rules = &mut p["spec"]["matchConstraints"]["resourceRules"];
        rules[0]["resources"] = json!(["*", "deployments/status", "missing"]);
        rules.as_array_mut().unwrap().push(json!({
            "apiGroups":["apps","*"], "apiVersions":["v1"], "resources":["deployments"]
        }));
        assert!(super::targets(&api, &p["spec"]).is_empty());
        p["spec"]["matchConstraints"]["resourceRules"][0]["resources"] =
            json!(["deployments", "deployments", "statefulsets"]);
        let warnings = super::warnings(&api, &p["spec"]);
        assert_eq!(warnings.len(), 2);
        let message = warnings[0]["warning"].as_str().unwrap();
        assert_eq!(message.matches("Kind=Deployment:").count(), 1);
        assert_eq!(message.matches("Kind=StatefulSet:").count(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn policy_type_check_reports_warnings_without_rejecting_writes() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let mut manager = Manager::new(api.clone());
        let mut events = api.store().subscribe(None).unwrap().live;
        let get = || {
            api.get_object(GROUP, POLICIES, "", "replicas.example.com")
                .unwrap()
        };
        api.create_object(GROUP, POLICIES, None, policy("apps", "deployments"))?;
        while let Ok(event) = events.try_recv() {
            manager.observe(&event);
        }
        manager.process().await;
        let mut p = get();
        let warnings = &p["status"]["typeChecking"]["expressionWarnings"];
        assert_eq!(
            warnings[0]["fieldRef"], "spec.validations[0].expression",
            "{p}"
        );
        assert!(
            warnings[0]["warning"]
                .as_str()
                .unwrap()
                .contains("found no matching overload for '_>_' applied to '(int, string)'")
        );
        assert_eq!(
            warnings[1]["fieldRef"],
            "spec.validations[0].messageExpression"
        );
        assert!(
            warnings[1]["warning"]
                .as_str()
                .unwrap()
                .contains("found no matching overload for '_+_' applied to '(string, int)'")
        );
        p["spec"]["validations"] = json!([{"expression":"object.spec.replicas > 1"}]);
        api.update_object(GROUP, POLICIES, p)?;
        while let Ok(event) = events.try_recv() {
            manager.observe(&event);
        }
        manager.process().await;
        let p = get();
        assert!(p["status"]["typeChecking"].is_object());
        assert!(p["status"]["typeChecking"]["expressionWarnings"].is_null());
        assert_eq!(
            p["status"]["observedGeneration"],
            p["metadata"]["generation"]
        );
        manager.resync();
        manager.process().await;
        assert_eq!(p, get());
        Ok(())
    }

    #[tokio::test]
    async fn policy_type_check_uses_served_crd_schema_on_resync() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        api.create_object("apiextensions.k8s.io", "customresourcedefinitions", None, json!({
            "metadata":{"name":"crontabs.example.com"},
            "spec":{"group":"example.com","scope":"Namespaced",
                "names":{"plural":"crontabs","singular":"crontab","kind":"CronTab"},
                "versions":[{"name":"v1","served":true,"storage":true,"schema":{"openAPIV3Schema":{
                    "type":"object","properties":{"spec":{"type":"object","properties":{"replicas":{"type":"integer"}}}}
                }}}]}
        }))?;
        let mut p = policy("example.com", "crontabs");
        p["spec"]["variables"] = json!([{"name":"count","expression":"object.spec.replicas"}]);
        p["spec"]["validations"] = json!([
            {"expression":"variables.count > '1'"}, {"expression":"object.spec.maxRetries < 10"}
        ]);
        api.create_object(GROUP, POLICIES, None, p)?;
        let mut manager = Manager::new(api.clone());
        manager.resync();
        manager.process().await;
        let p = api
            .get_object(GROUP, POLICIES, "", "replicas.example.com")
            .unwrap();
        let w = &p["status"]["typeChecking"]["expressionWarnings"];
        assert_eq!(w[0]["fieldRef"], "spec.validations[0].expression", "{p}");
        assert!(w[0]["warning"].as_str().unwrap().contains("(int, string)"));
        assert_eq!(w[1]["fieldRef"], "spec.validations[1].expression");
        assert!(
            w[1]["warning"]
                .as_str()
                .unwrap()
                .contains("undefined field 'maxRetries'")
        );
        Ok(())
    }
}
