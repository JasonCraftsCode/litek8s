use super::*;

fn sample() -> Value {
    json!({
        "version": "v1alpha1",
        "principal": {"type":"service","id":"service/stock","warehouses":["West"]},
        "action": "inventory.reserve@1",
        "resource":{"type":"warehouse","id":"warehouse/west","warehouse":"West","order":"R-17","revision":6},
        "context":{
            "tenant":"shop-8","check":"parentWarehouseAccess","caller":"agent/support",
            "initiator":"user/ana","actingFor":{"type":"person","id":"user/ana"},
            "workload":"pod/p7","arguments":{"sku":"SKU-42","quantity":3}
        }
    })
}

const PARENT: Check = Check::ParentWarehouseAccess;
const ENGINES: [Engine; 2] = [Engine::Cel, Engine::Cedar];

#[test]
fn parents_match_under_both_native_engines_and_reversal() {
    let stock = sample();
    let mut ana = stock.clone();
    ana["principal"] = json!({"type":"human", "id":"user/ana","warehouses":["West","East"]});
    for engine in ENGINES {
        let program = engine.starter(PARENT).as_ref().unwrap();
        for mut inputs in [[ana.clone(), stock.clone()], [stock.clone(), ana.clone()]] {
            assert_eq!(
                combine(&inputs.each_ref().map(|v| engine.warehouse(v))),
                Reason::Granted.normalized()
            );
            for input in &mut inputs {
                input["resource"]["warehouse"] = json!("East");
                input["resource"]["id"] = json!("warehouse/east");
            }
            assert_eq!(
                combine(&inputs.each_ref().map(|v| engine.warehouse(v))),
                Reason::MissingGrant.normalized()
            );
        }
        assert!(!program.decide(PARENT, &stock).rules.is_empty());
    }
}

#[test]
fn every_named_check_has_a_closed_starter_mapping() {
    for check in Check::ALL {
        if check == PARENT {
            continue;
        }
        let kind = if check == Check::AgentMayPerform {
            "agent"
        } else {
            "human"
        };
        let mut v = sample();
        v["context"]["check"] = json!(check);
        for engine in ENGINES {
            engine.starter(check).as_ref().unwrap();
            v["principal"] = json!({"type":kind,"id":"u","rights":[check]});
            assert_eq!(
                engine.permission(&v),
                Reason::Granted.normalized(),
                "{engine:?} {check:?}"
            );
            v["principal"]["rights"] = json!(["prohibit"]);
            assert_eq!(
                engine.permission(&v),
                check.refusal().normalized(),
                "{engine:?} {check:?}"
            );
        }
    }
}

#[test]
fn invalid_even_if_a_branch_would_ignore_the_attribute() {
    for engine in ENGINES {
        let mut v = sample();
        v["principal"]["warehouses"] = json!([]);
        assert_eq!(engine.warehouse(&v), Reason::MissingGrant.normalized());
        v["principal"]["warehouses"] = json!(["East"]);
        assert_eq!(engine.warehouse(&v), Reason::MissingGrant.normalized());
        v["principal"].as_object_mut().unwrap().remove("warehouses");
        assert_eq!(engine.warehouse(&v), Reason::InvalidInput.normalized());
        for (pointer, replacement) in [
            ("/principal/warehouses", json!(["West", "West"])),
            (
                "/context/actingFor",
                json!({"type":"person","id":"user/ana","admin":true}),
            ),
            ("/context/arguments/quantity", json!("3")),
            ("/context/arguments/quantity", json!(0)),
            ("/resource/revision", json!(1.0)),
            ("/version", json!("v1alpha2")),
        ] {
            let mut v = sample();
            *v.pointer_mut(pointer).unwrap() = replacement;
            assert_eq!(
                engine.warehouse(&v),
                Reason::InvalidInput.normalized(),
                "{pointer}"
            );
        }
    }
}

#[test]
fn lazy_variables_follow_scope_and_first_matching_false_stops() -> Result<()> {
    let source = r#"
name: nested
rule:
  variables:
  - name: broken
    expression: "1 / 0"
  - name: site
    expression: "resource.warehouse"
  match:
  - condition: "variables.site in principal.warehouses"
    rule:
      variables:
      - name: site
        expression: "'East'"
      match:
      - condition: "variables.site == 'East'"
        output: "false"
      - output: "variables.broken == 0"
  - condition: "true"
    output: "true"
  - output: "false"
"#;
    let program = Program::compile(PARENT, Format::CelPolicyYaml, source)?;
    let outcome = program.decide(PARENT, &sample());
    assert_eq!(outcome.reason, Reason::MissingGrant);
    assert_eq!(outcome.rules, ["nested/0/0"]);
    let source = source.replace("== 'East'", "== 'West'");
    let program = Program::compile(PARENT, Format::CelPolicyYaml, &source)?;
    assert_eq!(
        program.decide(PARENT, &sample()).reason,
        Reason::EvaluationError
    );
    Ok(())
}

#[test]
fn reject_optional_aggregate_ill_typed_and_excessive_sources() {
    let yaml = Engine::Cel.source(PARENT).1;
    for bad in [
        yaml.replace("name: parent-warehouse", "name: original\nname: changed"),
        yaml.replace("name: parent-warehouse", "name: original\nunknown: true"),
        yaml.replace("output: \"false\"", "output: true"),
        yaml.replace("output: \"false\"", "output: \"[true]\""),
        yaml.replace("output: \"false\"", "output: \"principal.admin\""),
        yaml.replace("output: \"false\"", "output: \"resource.?order\""),
        yaml.replace("    - output: \"false\"", ""),
        yaml.replace(
            "output: \"false\"",
            "condition: \"false\"\n      output: \"true\"",
        ),
    ] {
        assert!(
            Program::compile(PARENT, Format::CelPolicyYaml, &bad).is_err(),
            "{bad}"
        );
    }
    assert!(Program::compile(PARENT, Format::CelExpression, yaml).is_err());
    assert!(Program::compile(PARENT, Format::CedarJson, Engine::Cedar.source(PARENT).1).is_err());
    assert!(
        Program::compile(
            PARENT,
            Format::CedarText,
            "permit(principal,action,resource) when { principal.admin };"
        )
        .is_err()
    );
    assert!(Program::compile(PARENT, Format::CelExpression, &"true && ".repeat(1024)).is_err());
}

#[test]
fn runtime_budget_is_independent_of_compilation() -> Result<()> {
    let source = "resource.warehouse in principal.warehouses";
    let shorthand = cel::Cel::compile(PARENT, Format::CelExpression, source)?;
    assert_eq!(
        shorthand.evaluate(&sample(), PARENT, 4096)?.reason,
        Reason::Granted
    );
    assert!(shorthand.evaluate(&sample(), PARENT, 1).is_err());
    Ok(())
}

#[test]
fn cedar_text_and_json_forbids_and_errors_override_matching_permits() -> Result<()> {
    let permit = Engine::Cedar.source(PARENT).1;
    for (extra, reason) in [
        ("", Reason::Granted),
        ("forbid(principal, action, resource);", Reason::Prohibited),
        (
            "forbid(principal, action, resource) when { context.arguments.quantity * 9223372036854775807 > 0 };",
            Reason::EvaluationError,
        ),
    ] {
        let text = format!("{permit}\n{extra}");
        let json = text
            .parse::<cedar_policy::PolicySet>()?
            .to_json()?
            .to_string();
        for (format, source) in [(Format::CedarText, text), (Format::CedarJson, json)] {
            let policy = Program::compile(PARENT, format, &source)?;
            assert_eq!(policy.decide(PARENT, &sample()).reason, reason);
        }
    }
    Ok(())
}

#[test]
fn precedence_is_independent_of_input_order() {
    for reason in [Reason::Prohibited, Reason::Timeout, Reason::InvalidInput] {
        let mut results = [Reason::MissingGrant.normalized(), reason.normalized()];
        assert_eq!(combine(&results), reason.normalized());
        results.reverse();
        assert_eq!(combine(&results), reason.normalized());
    }
    for bad in [
        Value::Null,
        json!(true),
        json!({"decision":"allow","reason":"missing_grant"}),
    ] {
        assert_eq!(combine(&[bad]), Reason::InvalidResult.normalized());
    }
    assert_eq!(combine(&[]), Reason::InvalidResult.normalized());
}

use crate::identity::Caller;
use std::collections::{BTreeMap, BTreeSet};

fn starter(engine: Engine, revision: u64) -> CatalogSpec {
    CatalogSpec::starter(
        "shop-8",
        revision,
        engine,
        BTreeSet::from(["user/lee".into()]),
    )
}

fn external() -> Binding {
    Binding::External {
        config_ref: "parent-authorization".into(),
        evaluator_version: "1.0".into(),
    }
}

fn qualified() -> BTreeMap<String, String> {
    BTreeMap::from([("parent-authorization".into(), "1.0".into())])
}

#[test]
fn activation_is_reviewed_under_the_old_catalog_and_never_falls_back() -> Result<()> {
    let mut active = Catalog::compile(starter(Engine::Cel, 27), &BTreeMap::new())?;
    let proposed = || Catalog::compile(starter(Engine::Cedar, 28), &BTreeMap::new());
    let evidence = Evidence::default();
    let compare = |active: &Catalog, new: Catalog| {
        let operator = Caller {
            tenant: "shop-8".into(),
            subject: "user/operator".into(),
            role: "operator".into(),
            fresh: true,
        };
        Change::preview(
            &Prepared {
                catalog: active,
                evidence: &evidence,
            },
            new,
            &evidence,
            &operator,
            &[sample()],
            27,
            1000,
        )
    };
    let view = |active: &Catalog| {
        Prepared {
            catalog: active,
            evidence: &evidence,
        }
        .record(&sample(), 27, 1000)
    };
    let mut reviewer = Caller {
        tenant: "shop-8".into(),
        subject: "user/lee".into(),
        role: "reviewer".into(),
        fresh: true,
    };
    let original = active.digest().to_owned();
    for mutation in 0..7 {
        let mut spec = starter(Engine::Cedar, 28);
        match mutation {
            0 => {
                spec.assignments.pop();
            }
            1 => spec.assignments.push(spec.assignments[0].clone()),
            2 => spec.assignments[0].schema = "other".into(),
            3 => spec.assignments[0].kind = "restriction".into(),
            4 => {
                spec.assignments[0].binding = Binding::Cel {
                    format: Format::CedarText,
                    source: "true".into(),
                }
            }
            5 => spec.assignments[0].binding = external(),
            _ => {
                spec.assignments[0].binding = Binding::Cel {
                    format: Format::CelExpression,
                    source: "resource.nonexistent".into(),
                }
            }
        }
        assert!(Catalog::compile(spec, &BTreeMap::new()).is_err());
        assert_eq!(active.digest(), original);
        assert_eq!(view(&active)["result"], Reason::Granted.normalized());
    }
    let pending = compare(&active, proposed()?)?;
    assert_eq!(pending.comparison()[0]["after"]["authority"], "cedar");
    assert_eq!(view(&active)["authority"], "cel");
    assert!(
        active
            .activate(pending, "changed", &reviewer, 1001)
            .is_err()
    );
    let mut candidate = starter(Engine::Cedar, 28);
    candidate.reviewers.insert("user/new".into());
    let pending = compare(&active, Catalog::compile(candidate, &BTreeMap::new())?)?;
    let hash = pending.digest().to_owned();
    reviewer.subject = "user/new".into();
    assert!(active.activate(pending, &hash, &reviewer, 1001).is_err());
    reviewer.subject = "user/lee".into();
    let competing = compare(&active, proposed()?)?;
    for (catalog, engine) in [
        (proposed()?, "cedar"),
        (
            Catalog::compile(starter(Engine::Cel, 29), &BTreeMap::new())?,
            "cel",
        ),
    ] {
        let change = compare(&active, catalog)?;
        let hash = change.digest().to_owned();
        active.activate(change, &hash, &reviewer, 1001)?;
        assert_eq!(view(&active)["authority"], engine);
    }
    let stale = competing.digest().to_owned();
    assert!(active.activate(competing, &stale, &reviewer, 1001).is_err());
    assert_eq!(active.revision(), 29);
    Ok(())
}

struct Double {
    answer: Value,
    calls: std::cell::Cell<usize>,
}

impl Double {
    fn new(answer: Value) -> Self {
        Self {
            answer,
            calls: std::cell::Cell::new(0),
        }
    }
}

impl Provider for Double {
    fn evaluate(
        &self,
        name: &str,
        req: &ProviderRequest<'_>,
    ) -> Result<ProviderReply, ProviderError> {
        assert_eq!(name, "parent-authorization");
        self.calls.set(self.calls.get() + 1);
        if self.answer == "timeout" {
            return Err(ProviderError::Timeout);
        }
        Ok(ProviderReply {
            version: req.version.into(),
            digest: if self.answer == "changed" {
                "other"
            } else {
                req.digest
            }
            .into(),
            policy_revision: req.policy_revision,
            evaluator_version: "1.0".into(),
            expires: 100,
            result: self.answer.clone(),
        })
    }
}

#[test]
fn mixed_checks_preserve_scope_and_revision_and_do_not_rescue_failures() -> Result<()> {
    let mut spec = starter(Engine::Cel, 27);
    for a in &mut spec.assignments {
        if a.check == PARENT && a.subject_type == "service" {
            a.binding = external();
        }
        if a.check == Check::RepresentedSubjectMayDelegate {
            a.binding = Binding::Cedar {
                format: Format::CedarText,
                source: "forbid(principal,action,resource);".into(),
            };
        }
    }
    let catalog = Catalog::compile(spec, &qualified())?;
    let input = sample();
    let mut delegate = input.clone();
    delegate["context"]["check"] = json!(Check::RepresentedSubjectMayDelegate);
    delegate["principal"] =
        json!({"type":"human","id":"user/ana","rights":["representedSubjectMayDelegate"]});
    for (answer, reason) in [
        (json!(false), Reason::UnclassifiedDenial),
        (Reason::MissingGrant.normalized(), Reason::MissingGrant),
        (json!(null), Reason::InvalidResult),
        (json!("changed"), Reason::InvalidResult),
        (json!("timeout"), Reason::Timeout),
        (Reason::Granted.normalized(), Reason::Granted),
    ] {
        let provider = Double::new(answer);
        let evidence = catalog.prefetch(
            &[input.clone(), delegate.clone(), input.clone()],
            27,
            1,
            &provider,
        );
        let policy = Prepared {
            catalog: &catalog,
            evidence: &evidence,
        };
        assert_eq!(policy.record(&input, 27, 2)["result"], reason.normalized());
        let refused = policy.record(&delegate, 27, 2);
        assert_eq!(refused["authority"], "cedar");
        assert_eq!(refused["result"], Reason::Prohibited.normalized());
        assert_eq!(provider.calls.get(), 1);
        assert_eq!(
            policy.record(&input, 27, 31)["result"],
            Reason::StaleEvidence.normalized()
        );
        assert_eq!(
            policy.record(&input, 28, 2)["result"],
            Reason::InvalidResult.normalized()
        );
        for pointer in [
            "/context/tenant",
            "/resource/id",
            "/context/workload",
            "/principal/id",
        ] {
            let mut changed = input.clone();
            *changed.pointer_mut(pointer).unwrap() = json!("other");
            assert_eq!(
                policy.record(&changed, 27, 2)["result"]["decision"],
                "unavailable"
            );
        }
    }
    Ok(())
}

#[test]
fn external_all_allow_cannot_grant_missing_local_rights_or_bypass_ownership() -> Result<()> {
    use crate::{
        contract::CASES,
        domain::{Authority, SUPPORT},
    };
    let f = &serde_json::from_str::<Value>(CASES)?["fixture"];
    let p = serde_json::from_value(
        json!({"requestKey":"trial","target":f["target"],"arguments":f["arguments"],
        "action":f["action"],"purpose":f["purpose"]}),
    )?;
    let mut a = Authority::fixture(f, Engine::Cel)?;
    let mut spec = starter(Engine::Cel, 27);
    for assignment in &mut spec.assignments {
        assignment.binding = external();
    }
    let catalog = Catalog::compile(spec, &qualified())?;
    let evaluate = |authority: &Authority| {
        let inputs = authority.policy_inputs(&p, "user/ana", &BTreeSet::new(), "pod/p7");
        let provider = Double::new(Reason::Granted.normalized());
        let evidence = catalog.prefetch(&inputs, authority.revision, 1, &provider);
        let policy = Prepared {
            catalog: &catalog,
            evidence: &evidence,
        };
        let result =
            authority.evaluate_prepared(&p, "user/ana", &BTreeSet::new(), "pod/p7", 2, &policy);
        assert_eq!(provider.calls.get(), inputs.len());
        assert!(
            result
                .records
                .iter()
                .all(|record| record["authority"] != "cel" && record["authority"] != "cedar")
        );
        result
    };
    assert_eq!(evaluate(&a).result, Reason::Granted.normalized());
    a.minimum += 1;
    assert_eq!(evaluate(&a).result, Reason::StaleEvidence.normalized());
    a.minimum -= 1;
    a.rights.remove(SUPPORT);
    assert_eq!(evaluate(&a).result, Reason::Prohibited.normalized());
    a.owners.remove(SUPPORT);
    assert!(!evaluate(&a).active);
    Ok(())
}

#[test]
fn journal_rechecks_remote_answers_without_network_io_and_rolls_back_policy_changes() -> Result<()>
{
    use crate::{
        contract::{CASES, Proposal},
        domain::Authority,
        store::{Gate, Journal},
    };
    use std::sync::Arc;
    let f = &serde_json::from_str::<Value>(CASES)?["fixture"];
    let mut a = Authority::fixture(f, Engine::Cel)?;
    let p: Proposal = serde_json::from_value(json!({"requestKey":"trial","target":f["target"],
        "arguments":f["arguments"], "action":f["action"],"purpose":f["purpose"]}))?;
    let mut spec = starter(Engine::Cel, 27);
    for row in &mut spec.assignments {
        if (row.check == PARENT && row.subject_type == "service") || row.check == Check::MayReview {
            row.binding = external();
        }
    }
    let active = Arc::new(Catalog::compile(spec, &qualified())?);
    a.configure_catalog(&active)?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("trial");
    let mut db = Journal::open(&path)?;
    db.enroll(&a)?;
    let tenant = &a.tenant;
    let inputs = db.write(tenant, 1, |s| {
        assert_eq!(
            s.plan("op", "user/ana", p.clone(), "pod/p7")?.status,
            "unavailable"
        );
        s.policy_inputs(&p, "user/ana", "pod/p7", &[("mayReview", "user/lee")])
    })?;
    let provider = Double::new(Reason::Granted.normalized());
    let answers = || active.prefetch(&inputs, a.revision, 1, &provider);
    let evidence = answers();
    db.write(tenant, 1, |s| {
        s.bind_policy(active.clone(), evidence)?;
        let mut op = s.propose("op", "user/ana", p.clone(), "pod/p7")?;
        assert_eq!(op.status, "pending");
        let digest = op.digest.clone();
        assert!(s.decide(&mut op, "user/lee", 1, &digest, "approve", true)?);
        assert_eq!(provider.calls.get(), 2);
        Ok(())
    })?;
    let mut db = Journal::open(&path)?;
    let proposed = || Catalog::compile(starter(Engine::Cedar, 28), &BTreeMap::new());
    let operator = Caller {
        tenant: tenant.clone(),
        subject: "user/admin".into(),
        role: "operator".into(),
        fresh: true,
    };
    let reviewer = Caller {
        tenant: tenant.clone(),
        subject: "user/lee".into(),
        role: "reviewer".into(),
        fresh: true,
    };
    let change = || {
        Change::preview(
            &Prepared {
                catalog: &active,
                evidence: &answers(),
            },
            proposed()?,
            &Evidence::default(),
            &operator,
            &inputs,
            27,
            2,
        )
    };
    let first = change()?;
    let hash = first.digest().to_owned();
    let rolled_back: Result<()> = db.write(tenant, 3, |s| {
        s.activate_policy(&active, first, &hash, &reviewer)?;
        anyhow::bail!("injected rollback")
    });
    assert!(
        rolled_back
            .unwrap_err()
            .to_string()
            .contains("injected rollback")
    );
    let expired = answers();
    db.write(tenant, 32, |s| {
        s.bind_policy(active.clone(), expired)?;
        let mut op = s.get("op")?;
        assert!(!s.claim(&mut op, &p, "pod/p7", Gate::Immediate)?);
        assert_eq!(op.evidence.result, Reason::StaleEvidence.normalized());
        assert_eq!(s.balance("op")?["claims"], 0);
        Ok(())
    })?;
    let next = change()?;
    let hash = next.digest().to_owned();
    let activated = Arc::new(db.write(tenant, 33, |s| {
        s.activate_policy(&active, next, &hash, &reviewer)
    })?);
    let mut db = Journal::open(&path)?;
    db.write(tenant, 34, |s| {
        assert!(s.bind_policy(active.clone(), Evidence::default()).is_err());
        s.bind_policy(activated, Evidence::default())?;
        let mut op = s.get("op")?;
        assert!(!s.claim(&mut op, &p, "pod/p7", Gate::Immediate)?);
        assert_eq!(op.status, "conflict");
        assert_eq!(s.balance("op")?["claims"], 0);
        let history = s.events(0)?;
        let events = history["items"].as_array().unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|e| e["event"]["kind"] == "policyActivated")
                .count(),
            1
        );
        assert!(events.iter().any(|e| {
            e["event"]["kind"] == "approve"
                && e["event"]["evidence"]["checks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v["authority"] == "parent-authorization")
        }));
        Ok(())
    })?;
    Ok(())
}
