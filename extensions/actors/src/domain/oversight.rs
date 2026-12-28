//! Monitoring permissions are separate from invocation, review, guard and
//! recovery permissions. Changing one supervisor never refreshes another.
use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Assignment {
    pub tenant: String,
    pub id: String,
    pub revision: u64,
    pub supervisor: String,
    pub kind: String,
    pub supervisor_revision: String,
    pub owner: String,
    pub actor: String,
    pub run: Option<String>,
    pub mode: String,
    pub purpose: String,
    pub route: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_digest: Option<String>,
    pub sources: Set<String>,
    pub fields: Set<String>,
    pub permissions: Set<String>,
    pub expires_at: i64,
    pub escalation_seconds: u64,
    pub rule: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Candidate {
    pub assignment: Assignment,
    pub owner: String,
    pub proposed_at: i64,
    pub nonce: String,
    pub reason_digest: String,
    pub deadline: i64,
    pub binding: String,
    pub basis: String,
    pub digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Approved {
    pub proposal: Candidate,
    pub reviewer: String,
    pub approved_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Record {
    pub revision: u64,
    pub current: Option<Approved>,
    pub previous: Option<Assignment>,
    pub pending: Option<Candidate>,
}

impl Authority {
    pub(crate) fn oversight_basis(&self, generation: i64) -> Result<String> {
        digest(&(
            "oversight@1",
            &self.tenant,
            generation,
            self.revision,
            self.basis("oversight"),
        ))
    }

    pub fn oversight_for(
        &self,
        supervisor: &str,
        generation: i64,
        now: i64,
    ) -> Option<&Assignment> {
        let record = self.oversight.get(supervisor)?;
        let approved = record.current.as_ref()?;
        let p = &approved.proposal;
        let a = &p.assignment;
        (a.supervisor == supervisor
            && self.tenant == a.tenant
            && a.actor == SUPPORT
            && a.revision == record.revision
            && approved.approved_at <= now
            && now < a.expires_at
            && !self.personal
            && !self.suspended
            && self.revision >= self.minimum
            && now < self.expires
            && !self.governance_due(now)
            && self.accepted(SUPPORT)
            && self.owners.get(SUPPORT) == Some(&a.owner)
            && self.person(&a.owner) == a.owner
            && (a.kind != "human"
                || (self.human(supervisor) && self.person(supervisor) == supervisor))
            && self.human(&approved.reviewer)
            && self.person(&approved.reviewer) == approved.reviewer
            && self.reviewers.contains(&approved.reviewer)
            && self.issuer_role(&approved.reviewer, "reviewer")
            && p.basis == self.oversight_basis(generation).ok()?)
        .then_some(a)
    }

    pub fn oversight_active(&self, generation: i64, now: i64) -> impl Iterator<Item = &Assignment> {
        self.oversight
            .keys()
            .filter_map(move |id| self.oversight_for(id, generation, now))
    }
}
