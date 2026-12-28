//! One complete inventory mapping per tenant. Only prefetch can perform I/O.
//! The journal repeats all local checks and binds every remote answer to
//! the freshly reconstructed input and authority revision before issue.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Check, Engine, Format, Outcome, Program, Reason, input};
use crate::contract::{VERSION, digest};
use crate::identity::Caller;

const ACTION: &str = "inventory.reserve@1";
const RESOURCE: &str = "warehouse";
const MAX_AGE: i64 = 30;
const KINDS: [&str; 3] = ["human", "agent", "service"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatalogSpec {
    pub version: String,
    pub tenant: String,
    pub action: String,
    pub resource_type: String,
    pub revision: u64,
    pub reviewers: BTreeSet<String>,
    pub assignments: Vec<Assignment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Assignment {
    pub check: Check,
    pub subject_type: String,
    pub kind: String,
    pub schema: String,
    pub policy_revision: u64,
    pub binding: Binding,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    deny_unknown_fields,
    tag = "authority",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Binding {
    Cel {
        format: Format,
        source: String,
    },
    Cedar {
        format: Format,
        source: String,
    },
    External {
        config_ref: String,
        evaluator_version: String,
    },
}

impl Check {
    fn kind(self) -> &'static str {
        if self == Self::WarehouseRestriction {
            "restriction"
        } else {
            "grant"
        }
    }

    fn schema(self) -> &'static str {
        if self == Self::ParentWarehouseAccess {
            "17-warehouse-input.schema.json"
        } else {
            "inventory-rights-v1alpha1.schema.json"
        }
    }
}

impl CatalogSpec {
    pub fn starter(
        tenant: &str,
        revision: u64,
        engine: Engine,
        reviewers: BTreeSet<String>,
    ) -> Self {
        let mut assignments = Vec::new();
        for check in Check::ALL {
            let (format, text) = engine.source(check);
            for kind in KINDS {
                if !check.accepts(&json!(kind)) {
                    continue;
                }
                let source = text.to_owned();
                assignments.push(Assignment {
                    check,
                    subject_type: kind.into(),
                    kind: check.kind().into(),
                    schema: check.schema().into(),
                    policy_revision: revision,
                    binding: match engine {
                        Engine::Cel => Binding::Cel { format, source },
                        Engine::Cedar => Binding::Cedar { format, source },
                    },
                });
            }
        }
        Self {
            version: VERSION.into(),
            tenant: tenant.into(),
            action: ACTION.into(),
            resource_type: RESOURCE.into(),
            revision,
            reviewers,
            assignments,
        }
    }
}

#[derive(Clone)]
struct Entry {
    assignment: Assignment,
    program: Option<Arc<Program>>,
}

#[derive(Clone)]
pub struct Catalog {
    tenant: String,
    revision: u64,
    digest: String,
    reviewers: BTreeSet<String>,
    entries: BTreeMap<(Check, String), Entry>,
}

impl Catalog {
    pub fn tenant(&self) -> &str {
        &self.tenant
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Include the exact qualified endpoint identities in the mapping pin.
    /// Changing the destination behind an unchanged configRef requires review.
    pub fn bind_endpoints(mut self, pins: &BTreeMap<String, String>) -> Result<Self> {
        let required: BTreeSet<_> = self
            .entries
            .values()
            .filter_map(|e| match &e.assignment.binding {
                Binding::External { config_ref, .. } => Some(config_ref),
                _ => None,
            })
            .collect();
        ensure!(
            required.iter().copied().eq(pins.keys())
                && pins
                    .values()
                    .all(|pin| pin.len() == 64 && pin.bytes().all(|b| b.is_ascii_hexdigit())),
            "missing or unexpected policy endpoint"
        );
        if !pins.is_empty() {
            self.digest = digest(&(&self.digest, pins))?;
        }
        Ok(self)
    }

    /// The operator supplies the already qualified provider identities and
    /// versions, independently of the editable mapping.
    pub fn compile(spec: CatalogSpec, providers: &BTreeMap<String, String>) -> Result<Self> {
        ensure!(
            spec.version == VERSION
                && spec.action == ACTION
                && spec.resource_type == RESOURCE
                && !spec.tenant.is_empty()
                && spec.revision > 0,
            "invalid inventory scope or revision"
        );
        ensure!(
            !spec.reviewers.is_empty() && spec.reviewers.iter().all(|s| !s.is_empty()),
            "no policy reviewers"
        );
        ensure!(
            spec.assignments.len() <= Check::ALL.len() * KINDS.len(),
            "too many assignments"
        );
        let mut compiled = BTreeMap::<String, Arc<Program>>::new();
        let mut entries = BTreeMap::new();
        let hash = digest(&spec)?;
        for assignment in spec.assignments {
            let check = assignment.check;
            ensure!(
                check.accepts(&json!(assignment.subject_type))
                    && assignment.kind == check.kind()
                    && assignment.schema == check.schema()
                    && assignment.policy_revision > 0,
                "invalid check, kind or schema"
            );
            let program = match &assignment.binding {
                Binding::Cel { format, source } | Binding::Cedar { format, source } => {
                    ensure!(
                        matches!(assignment.binding, Binding::Cel { .. })
                            == (format.engine() == Engine::Cel),
                        "authority and format disagree"
                    );
                    let key = digest(&(assignment.schema.as_str(), &assignment.binding))?;
                    let program = if let Some(known) = compiled.get(&key) {
                        known.clone()
                    } else {
                        let p = Arc::new(Program::compile(check, *format, source)?);
                        compiled.insert(key, p.clone());
                        p
                    };
                    Some(program)
                }
                Binding::External {
                    config_ref,
                    evaluator_version,
                } => {
                    ensure!(
                        !config_ref.is_empty()
                            && !evaluator_version.is_empty()
                            && providers.get(config_ref) == Some(evaluator_version),
                        "unqualified decision service"
                    );
                    None
                }
            };
            let key = (check, assignment.subject_type.clone());
            ensure!(
                entries
                    .insert(
                        key,
                        Entry {
                            assignment,
                            program
                        }
                    )
                    .is_none(),
                "ambiguous check assignment"
            );
        }
        for check in Check::ALL {
            for kind in KINDS {
                ensure!(
                    !check.accepts(&json!(kind)) || entries.contains_key(&(check, kind.into())),
                    "missing {kind} {check:?}"
                );
            }
        }
        Ok(Self {
            tenant: spec.tenant,
            revision: spec.revision,
            digest: hash,
            reviewers: spec.reviewers,
            entries,
        })
    }

    fn resolve(&self, input: &Value) -> Option<&Entry> {
        let check = serde_json::from_value(input["context"]["check"].clone()).ok()?;
        if input["context"]["tenant"] != self.tenant || input::validate(input, check).is_err() {
            return None;
        }
        self.entries
            .get(&(check, input["principal"]["type"].as_str()?.into()))
    }

    /// Call outside all journal transactions. Never accepts a caller-selected
    /// provider and never substitutes the local program for an absent result.
    pub fn prefetch(
        &self,
        inputs: &[Value],
        facts_revision: u64,
        now: i64,
        provider: &dyn Provider,
    ) -> Evidence {
        let mut evidence = Evidence::default();
        for input in inputs {
            let Some(entry) = self.resolve(input) else {
                continue;
            };
            let Binding::External {
                config_ref,
                evaluator_version,
            } = &entry.assignment.binding
            else {
                continue;
            };
            let Ok(key) = digest(&(&self.digest, facts_revision, input)) else {
                continue;
            };
            if evidence.answers.contains_key(&key) {
                continue;
            }
            let request = ProviderRequest {
                evaluator_version,
                version: VERSION,
                digest: &key,
                mapping_revision: self.revision,
                policy_revision: entry.assignment.policy_revision,
                facts_revision,
                input,
            };
            let answer = match provider.evaluate(config_ref, &request) {
                Ok(reply)
                    if reply.version == VERSION
                        && reply.digest == key
                        && reply.evaluator_version == *evaluator_version
                        && reply.policy_revision == request.policy_revision =>
                {
                    let reason = match reply.result {
                        Value::Bool(false) => Reason::UnclassifiedDenial,
                        v => Reason::parse(&v),
                    };
                    let reason = if reason == Reason::MissingGrant {
                        entry.assignment.check.refusal()
                    } else {
                        reason
                    };
                    Answer {
                        reason,
                        observed_at: now,
                        expires: reply.expires.min(now.saturating_add(MAX_AGE)),
                    }
                }
                Err(ProviderError::Timeout) => Answer::error(Reason::Timeout, now),
                Err(ProviderError::Unavailable) => Answer::error(Reason::EvaluationError, now),
                _ => Answer::error(Reason::InvalidResult, now),
            };
            evidence.answers.insert(key, answer);
        }
        evidence
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRequest<'a> {
    pub evaluator_version: &'a str,
    pub version: &'static str,
    pub digest: &'a str,
    pub mapping_revision: u64,
    pub policy_revision: u64,
    pub facts_revision: u64,
    pub input: &'a Value,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProviderReply {
    pub version: String,
    pub digest: String,
    pub policy_revision: u64,
    pub evaluator_version: String,
    pub expires: i64,
    pub result: Value,
}

#[derive(Debug)]
pub enum ProviderError {
    Timeout,
    Unavailable,
    InvalidResult,
}

/// A provider decides a single named check. It has no dispatch, approval,
/// membership-write or record-settlement interface.
pub trait Provider {
    fn evaluate(
        &self,
        config_ref: &str,
        request: &ProviderRequest<'_>,
    ) -> Result<ProviderReply, ProviderError>;
}

struct Answer {
    reason: Reason,
    observed_at: i64,
    expires: i64,
}

impl Answer {
    fn error(reason: Reason, now: i64) -> Self {
        Self {
            reason,
            observed_at: now,
            expires: now.saturating_add(MAX_AGE),
        }
    }
}

/// Opaque, transient and non-serializable. Only a catalog can populate it.
#[derive(Default)]
pub struct Evidence {
    answers: BTreeMap<String, Answer>,
}

pub struct Prepared<'a> {
    pub catalog: &'a Catalog,
    pub evidence: &'a Evidence,
}

impl Prepared<'_> {
    pub fn record(&self, input: &Value, revision: u64, now: i64) -> Value {
        let Some(entry) = self.catalog.resolve(input) else {
            return invalid_record(input, revision, now);
        };
        let a = &entry.assignment;
        let mut observed_at = now;
        let mut valid_until = None;
        let outcome = if let Some(program) = &entry.program {
            program.decide(a.check, input)
        } else {
            let answer = digest(&(self.catalog.digest(), revision, input))
                .ok()
                .and_then(|key| self.evidence.answers.get(&key));
            match answer {
                Some(answer) => {
                    observed_at = answer.observed_at;
                    valid_until = Some(answer.expires);
                    if now < observed_at || now >= answer.expires {
                        Reason::StaleEvidence.into()
                    } else {
                        answer.reason.into()
                    }
                }
                None => Reason::InvalidResult.into(),
            }
        };
        let (authority, format, evaluator_version) = match &a.binding {
            Binding::Cel { format, .. } | Binding::Cedar { format, .. } => (
                format.engine().authority(),
                json!(format),
                format.engine().version(),
            ),
            Binding::External {
                config_ref,
                evaluator_version,
            } => (
                config_ref.as_str(),
                json!("external-v1alpha1"),
                evaluator_version.as_str(),
            ),
        };
        json!({
            "subject":input["principal"]["id"], "check":a.check, "kind":a.kind, "revision":revision,
            "authority":authority, "format":format, "evaluatorVersion":evaluator_version,
            "policyRevision":a.policy_revision, "mappingRevision":self.catalog.revision, "mappingDigest":self.catalog.digest,
            "schema":VERSION,"inputSchema":a.schema,"observedAt":observed_at,"validUntil":valid_until,
            "result":outcome.reason.normalized(),"rules":outcome.rules
        })
    }
}

fn invalid_record(input: &Value, revision: u64, now: i64) -> Value {
    json!({"subject":input["principal"]["id"], "check":input["context"]["check"], "revision":revision,
           "observedAt":now, "result":Reason::InvalidInput.normalized()})
}

impl Engine {
    fn version(self) -> &'static str {
        match self {
            Self::Cel => "cel-core/0.5.1",
            Self::Cedar => "cedar-policy/4.16.0",
        }
    }

    pub fn record(self, input: &Value, revision: u64, now: i64) -> Value {
        let Ok(check) = serde_json::from_value::<Check>(input["context"]["check"].clone()) else {
            return invalid_record(input, revision, now);
        };
        let outcome: Outcome = match self.starter(check) {
            Ok(program) => program.decide(check, input),
            Err(_) => Reason::EvaluationError.into(),
        };
        json!({
            "subject":input["principal"]["id"],"check":check,"kind":check.kind(),"revision":revision,
            "authority":self.authority(),"format":self.format(),"evaluatorVersion":self.version(),
            "policyRevision":revision,"mappingRevision":revision,"schema":VERSION,"inputSchema":check.schema(),
            "observedAt":now,"result":outcome.reason.normalized(),"rules":outcome.rules
        })
    }
}

/// A candidate cannot authorize its own installation. The proposal digest
/// covers the active revision, candidate and recorded shadow comparison.
pub struct Change {
    candidate: Catalog,
    base: String,
    proposer: String,
    deadline: i64,
    comparison: Vec<Value>,
    digest: String,
}

/// Journal-only commitment to a proposal created by an authenticated operator.
/// The management API never deserializes a checkpoint supplied by a caller.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Checkpoint {
    proposer: String,
    deadline: i64,
    digest: String,
}
impl Change {
    pub(crate) fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            proposer: self.proposer.clone(),
            deadline: self.deadline,
            digest: self.digest.clone(),
        }
    }
    pub(crate) fn restore(
        current: &Prepared<'_>,
        candidate: Catalog,
        snapshots: &[Value],
        revision: u64,
        saved: &Checkpoint,
    ) -> Result<Self> {
        let now = saved
            .deadline
            .checked_sub(300)
            .context("invalid proposal time")?;
        let change = Self::compare(
            current,
            candidate,
            &Evidence::default(),
            &saved.proposer,
            snapshots,
            revision,
            now,
        )?;
        ensure!(change.digest == saved.digest, "changed policy evidence");
        Ok(change)
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn comparison(&self) -> &[Value] {
        &self.comparison
    }

    pub fn preview(
        current: &Prepared<'_>,
        proposed: Catalog,
        proposed_evidence: &Evidence,
        proposer: &Caller,
        snapshots: &[Value],
        revision: u64,
        now: i64,
    ) -> Result<Self> {
        ensure!(
            proposer.role == "operator"
                && proposer.fresh
                && proposer.tenant == current.catalog.tenant
                && proposed.tenant == current.catalog.tenant
                && proposed.revision > current.catalog.revision,
            "unauthorized or stale catalog change"
        );
        Self::compare(
            current,
            proposed,
            proposed_evidence,
            &proposer.subject,
            snapshots,
            revision,
            now,
        )
    }

    fn compare(
        current: &Prepared<'_>,
        proposed: Catalog,
        proposed_evidence: &Evidence,
        proposer: &str,
        snapshots: &[Value],
        revision: u64,
        now: i64,
    ) -> Result<Self> {
        ensure!(
            proposed.tenant == current.catalog.tenant
                && proposed.revision > current.catalog.revision,
            "stale proposal"
        );
        ensure!(!snapshots.is_empty(), "no shadow evidence");
        let shadow = Prepared {
            catalog: &proposed,
            evidence: proposed_evidence,
        };
        let mut comparison = Vec::new();
        for input in snapshots {
            let before = current.record(input, revision, now);
            let after = shadow.record(input, revision, now);
            ensure!(
                before["result"]["decision"] != "unavailable"
                    && after["result"]["decision"] != "unavailable",
                "incomplete comparison"
            );
            comparison.push(json!({"inputDigest":digest(input)?,"before":before,"after":after}));
        }
        let deadline = now
            .checked_add(300)
            .ok_or_else(|| anyhow::anyhow!("invalid review time"))?;
        let base = current.catalog.digest.clone();
        let digest = digest(&(&base, &proposed.digest, proposer, deadline, &comparison))?;
        Ok(Self {
            candidate: proposed,
            base,
            proposer: proposer.to_owned(),
            deadline,
            comparison,
            digest,
        })
    }
}

impl Catalog {
    pub fn activate(
        &mut self,
        change: Change,
        reviewed_digest: &str,
        reviewer: &Caller,
        now: i64,
    ) -> Result<Value> {
        ensure!(
            change.base == self.digest
                && reviewed_digest == change.digest
                && now < change.deadline
                && now >= change.deadline - 300,
            "expired or changed proposal"
        );
        ensure!(
            reviewer.fresh
                && reviewer.role == "reviewer"
                && reviewer.tenant == self.tenant
                && self.reviewers.contains(&reviewer.subject)
                && reviewer.subject != change.proposer,
            "independent authorization by current reviewer required"
        );
        let event = json!({"tenant":self.tenant,"previousRevision":self.revision,"revision":change.candidate.revision,
            "proposal":reviewed_digest,"proposer":change.proposer,"reviewer":reviewer.subject,"activatedAt":now});
        *self = change.candidate;
        Ok(event)
    }
}
