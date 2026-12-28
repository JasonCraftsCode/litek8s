//! Actor permission checks. These do not replace the coordinator's ownership,
//! grant-chain, review, workload or accounting checks.
mod provider;
pub use provider::HttpProvider;
mod catalog;
pub use catalog::*;
mod cedar;
mod cel;
mod input;

use std::sync::OnceLock;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Cel,
    Cedar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    CelPolicyYaml,
    CelExpression,
    CedarText,
    CedarJson,
}

impl Format {
    fn engine(self) -> Engine {
        match self {
            Self::CelPolicyYaml | Self::CelExpression => Engine::Cel,
            Self::CedarText | Self::CedarJson => Engine::Cedar,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Check {
    ParentWarehouseAccess,
    MayAcceptOwnership,
    MayInvoke,
    RepresentedSubjectMayPerform,
    RepresentedSubjectMayDelegate,
    AgentMayPerform,
    MayReview,
    MaySponsor,
    WarehouseRestriction,
}

impl Check {
    pub const ALL: [Self; 9] = [
        Self::ParentWarehouseAccess,
        Self::MayAcceptOwnership,
        Self::MayInvoke,
        Self::RepresentedSubjectMayPerform,
        Self::RepresentedSubjectMayDelegate,
        Self::AgentMayPerform,
        Self::MayReview,
        Self::MaySponsor,
        Self::WarehouseRestriction,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::ParentWarehouseAccess => "parentWarehouseAccess",
            Self::MayAcceptOwnership => "mayAcceptOwnership",
            Self::MayInvoke => "mayInvoke",
            Self::RepresentedSubjectMayPerform => "representedSubjectMayPerform",
            Self::RepresentedSubjectMayDelegate => "representedSubjectMayDelegate",
            Self::AgentMayPerform => "agentMayPerform",
            Self::MayReview => "mayReview",
            Self::MaySponsor => "maySponsor",
            Self::WarehouseRestriction => "warehouseRestriction",
        }
    }

    fn collection(self) -> &'static str {
        if self == Self::ParentWarehouseAccess {
            "warehouses"
        } else {
            "rights"
        }
    }

    fn accepts(self, kind: &Value) -> bool {
        match self {
            Self::ParentWarehouseAccess => kind == "human" || kind == "service",
            Self::MayAcceptOwnership | Self::MayReview | Self::MaySponsor => kind == "human",
            Self::AgentMayPerform => kind == "agent" || kind == "service",
            _ => kind == "human" || kind == "agent" || kind == "service",
        }
    }

    fn refusal(self) -> Reason {
        if self == Self::WarehouseRestriction {
            Reason::Prohibited
        } else {
            Reason::MissingGrant
        }
    }
}

/// Declaration order is the precedence of the v1alpha1 decision table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    InvalidInput,
    StaleEvidence,
    Timeout,
    EvaluationError,
    InvalidResult,
    Prohibited,
    MissingGrant,
    UnclassifiedDenial,
    Granted,
}

impl Reason {
    pub fn normalized(self) -> Value {
        let decision = match self {
            Self::Granted => "allow",
            Self::MissingGrant | Self::Prohibited | Self::UnclassifiedDenial => "deny",
            _ => "unavailable",
        };
        json!({"decision": decision, "reason": self})
    }

    fn parse(value: &Value) -> Self {
        serde_json::from_value::<Self>(value["reason"].clone())
            .ok()
            .filter(|reason| reason.normalized() == *value)
            .unwrap_or(Self::InvalidResult)
    }
}

/// Include a null entry for every omitted mandatory result. Exception
/// eligibility must examine *all* records, not just the highest priority one.
pub fn combine(results: &[Value]) -> Value {
    results
        .iter()
        .map(Reason::parse)
        .min()
        .unwrap_or(Reason::InvalidResult)
        .normalized()
}

struct Outcome {
    reason: Reason,
    rules: Vec<String>,
}

impl From<Reason> for Outcome {
    fn from(reason: Reason) -> Self {
        Self {
            reason,
            rules: Vec::new(),
        }
    }
}

enum Program {
    Cel(cel::Cel),
    Cedar(Box<cedar::Cedar>),
}

impl Program {
    fn compile(check: Check, format: Format, source: &str) -> Result<Self> {
        ensure!(source.len() <= 16_384, "policy exceeds 16 KiB");
        Ok(match format.engine() {
            Engine::Cel => Self::Cel(cel::Cel::compile(check, format, source)?),
            Engine::Cedar => Self::Cedar(Box::new(cedar::Cedar::compile(check, format, source)?)),
        })
    }

    fn decide(&self, check: Check, input: &Value) -> Outcome {
        if input::validate(input, check).is_err() {
            return Reason::InvalidInput.into();
        }
        match self {
            Self::Cel(policy) => policy.evaluate(input, check, cel::RUNTIME_LIMIT),
            Self::Cedar(policy) => policy.evaluate(input, check),
        }
        .unwrap_or_else(|_| Reason::EvaluationError.into())
    }
}

impl Engine {
    pub fn authority(self) -> &'static str {
        match self {
            Self::Cel => "cel",
            Self::Cedar => "cedar",
        }
    }

    pub fn format(self) -> &'static str {
        match self {
            Self::Cel => "cel-policy-yaml",
            Self::Cedar => "cedar-text",
        }
    }

    fn source(self, check: Check) -> (Format, &'static str) {
        match self {
            Self::Cel => (
                Format::CelPolicyYaml,
                match check {
                    Check::ParentWarehouseAccess => include_str!("../../policies/warehouse.yaml"),
                    Check::WarehouseRestriction => include_str!("../../policies/restriction.yaml"),
                    _ => include_str!("../../policies/rights.yaml"),
                },
            ),
            Self::Cedar => (
                Format::CedarText,
                match check {
                    Check::ParentWarehouseAccess => include_str!("../../policies/warehouse.cedar"),
                    Check::WarehouseRestriction => include_str!("../../policies/restriction.cedar"),
                    _ => include_str!("../../policies/rights.cedar"),
                },
            ),
        }
    }

    // Share compiled expressions between checks with the same source and
    // input specialization. No identity or decision lives in this cache.
    fn starter(self, check: Check) -> &'static Result<Program> {
        static PROGRAMS: [[OnceLock<Result<Program>>; 3]; 2] =
            [const { [const { OnceLock::new() }; 3] }; 2];
        let index = match check {
            Check::ParentWarehouseAccess => 0,
            Check::WarehouseRestriction => 1,
            _ => 2,
        };
        PROGRAMS[self as usize][index].get_or_init(|| {
            let (format, source) = self.source(check);
            Program::compile(check, format, source)
        })
    }

    /// Evaluate only coordinator-built, current snapshots. The closed
    /// warehouse schema deliberately does not accept caller-provided roles.
    pub fn warehouse(self, input: &Value) -> Value {
        self.evaluate(Check::ParentWarehouseAccess, input)
    }

    pub fn permission(self, input: &Value) -> Value {
        match serde_json::from_value::<Check>(input["context"]["check"].clone()) {
            Ok(check) if check != Check::ParentWarehouseAccess => self.evaluate(check, input),
            _ => Reason::InvalidInput.normalized(),
        }
    }

    fn evaluate(self, check: Check, input: &Value) -> Value {
        match self.starter(check) {
            Ok(program) => program.decide(check, input).reason,
            Err(_) => Reason::EvaluationError,
        }
        .normalized()
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod replacement;

mod shadow;
pub(crate) use shadow::shadow_for;
pub use shadow::{local_catalog, shadow_report};
