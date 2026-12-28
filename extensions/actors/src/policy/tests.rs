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
