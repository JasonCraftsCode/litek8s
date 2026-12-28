//! A separate entity store per evaluation prevents cross-tenant joins.
//! No request values are ever interpolated into Cedar source or UIDs.
use anyhow::{Context as _, Result, ensure};
use cedar_policy::{
    Authorizer, Context, Decision, Entities, EntityId, EntityUid, PolicySet, Request, Schema,
    ValidationMode, Validator,
};
use serde_json::{Value, json};

use super::{Check, Format, Outcome, Reason};

pub(super) struct Cedar {
    schema: Schema,
    policies: PolicySet,
}

impl Cedar {
    pub fn compile(check: Check, format: Format, source: &str) -> Result<Self> {
        let schema = include_str!("../../policies/inventory.cedarschema")
            .replace("warehouses:", &format!("{}:", check.collection()));
        let (schema, _) =
            Schema::from_cedarschema_str(&schema).context("inventory entity schema")?;
        let policies = match format {
            Format::CedarText => {
                PolicySet::from_str_with_depth_limit(source, 32).context("Cedar text")?
            }
            Format::CedarJson => {
                crate::api::parse_object(source.as_bytes()).context("strict Cedar JSON")?;
                PolicySet::from_json_str_with_depth_limit(source, 32).context("Cedar JSON")?
            }
            _ => anyhow::bail!("incompatible Cedar format"),
        };
        ensure!(
            (1..=64).contains(&policies.policies().count())
                && policies.templates().next().is_none(),
            "expected 1–64 concrete Cedar policies"
        );
        let report = Validator::new(schema.clone()).validate(&policies, ValidationMode::Strict);
        ensure!(
            report.validation_passed(),
            "Cedar validation failed: {:?}",
            report.validation_errors().next()
        );
        Ok(Self { schema, policies })
    }

    pub fn evaluate(&self, input: &Value, check: Check) -> Result<Outcome> {
        let uid = |name: &str, id: &Value| -> Result<EntityUid> {
            Ok(EntityUid::from_type_name_and_id(
                name.parse()?,
                EntityId::new(id.as_str().context("missing entity ID")?),
            ))
        };
        let principal = uid("Subject", &input["principal"]["id"])?;
        let action = uid("Action", &input["action"])?;
        let resource = uid("Warehouse", &input["resource"]["id"])?;
        let entities = Entities::from_json_value(
            json!([
                {"uid":{"type":"Subject","id":input["principal"]["id"]},"attrs":input["principal"],"parents":[]},
                {"uid":{"type":"Warehouse","id":input["resource"]["id"]},"attrs":input["resource"],"parents":[]}
            ]),
            Some(&self.schema),
        )?;
        let context =
            Context::from_json_value(input["context"].clone(), Some((&self.schema, &action)))?;
        let request = Request::new(principal, action, resource, context, Some(&self.schema))?;
        let response = Authorizer::new().is_authorized(&request, &self.policies, &entities);
        let diagnostics = response.diagnostics();
        let rules = diagnostics
            .reason()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        // A permit does not rescue an error in any other policy. Cedar only
        // reports determining forbids on denial, never an absent permit.
        let reason = if diagnostics.errors().next().is_some() {
            Reason::EvaluationError
        } else if response.decision() == Decision::Allow {
            Reason::Granted
        } else if !rules.is_empty() {
            Reason::Prohibited
        } else {
            check.refusal()
        };
        Ok(Outcome { reason, rules })
    }
}
