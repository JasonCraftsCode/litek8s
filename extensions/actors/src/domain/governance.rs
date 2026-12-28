//! Durable governance records. A new approval covers exactly one revision
//! and one authority basis. Sensitive grants have a separate review deadline.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Pending {
    pub digest: String,
    pub author: String,
    pub role: String,
    pub revision: u64,
    pub basis: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub reason: String,
    pub amendment: Amendment,
    pub impact: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_review: Option<crate::policy::Checkpoint>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Standing {
    pub reviewer: String,
    pub owner_revision: u64,
    pub expires_at: i64,
    pub amendment: Amendment,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Installed {
    pub bootstrap_digest: String,
    pub catalog: crate::policy::CatalogSpec,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Governance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<Installed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrollment: Option<Enrollment>,
    pub pending: Option<Pending>,
    pub standing: Map<String, Standing>,
}

impl Governance {
    pub fn empty(&self) -> bool {
        self.pending.is_none()
            && self.standing.is_empty()
            && self.enrollment.is_none()
            && self.installed.is_none()
    }
}

/// An immutable enrollment rule. The transition-only human is never copied
/// into the ordinary reviewer set when a personal site becomes organizational.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "profile",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Enrollment {
    Personal {
        owner: String,
        allow_owner_confirmation: bool,
        transition_reviewer: String,
        organizational_reviewers: Set<String>,
    },
}
impl Enrollment {
    pub fn validate(&self, a: &Authority) -> Result<()> {
        let Self::Personal {
            owner,
            transition_reviewer,
            organizational_reviewers,
            ..
        } = self;
        ensure!(
            a.directory_role(owner, "owner")
                && a.directory_role(transition_reviewer, "reviewer")
                && organizational_reviewers
                    .iter()
                    .all(|id| a.directory_role(id, "reviewer"))
                && a.users.contains(owner)
                && a.human(owner)
                && a.person(owner) == owner
                && a.human(transition_reviewer)
                && a.person(transition_reviewer) == transition_reviewer
                && owner != transition_reviewer
                && !organizational_reviewers.is_empty()
                && organizational_reviewers.iter().all(|id| a.human(id)
                    && a.person(id) == id
                    && id != owner
                    && id != transition_reviewer),
            "invalid enrollment identities"
        );
        Ok(())
    }
    pub fn initialize(&self, a: &mut Authority) -> Result<()> {
        self.validate(a)?;
        let Self::Personal {
            owner,
            allow_owner_confirmation,
            ..
        } = self;
        a.personal = true;
        a.independent = !*allow_owner_confirmation;
        a.reviewers.clear();
        a.sponsors.clear();
        a.shared.clear();
        a.users.retain(|id| id == owner);
        a.governance.enrollment = Some(self.clone());
        Ok(())
    }
    pub fn owner(&self) -> &str {
        let Self::Personal { owner, .. } = self;
        owner
    }
}

#[derive(Copy, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Right {
    MayInvoke,
    RepresentedSubjectMayPerform,
    RepresentedSubjectMayDelegate,
    AgentMayPerform,
}
impl Right {
    fn name(self) -> &'static str {
        match self {
            Self::MayInvoke => "mayInvoke",
            Self::RepresentedSubjectMayPerform => "representedSubjectMayPerform",
            Self::RepresentedSubjectMayDelegate => "representedSubjectMayDelegate",
            Self::AgentMayPerform => "agentMayPerform",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Amendment {
    Catalog {
        catalog: Box<crate::policy::CatalogSpec>,
    },
    Organizational {},
    Mandate {
        group: String,
        manager: String,
        trigger: String,
        warehouse: String,
        units: u64,
        ceiling: u64,
        expires_at: i64,
    },
    EndMandate {
        group: String,
    },
    Parents {
        parents: Vec<Parent>,
    },
    Membership {
        group: String,
        human: String,
        enabled: bool,
    },
    Sharing {
        group: String,
        enabled: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        expires_at: Option<i64>,
    },
    Reviewer {
        human: String,
        enabled: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        expires_at: Option<i64>,
    },
    Grant {
        principal: String,
        right: Right,
        enabled: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        expires_at: Option<i64>,
    },
}

impl Amendment {
    pub fn beneficiary(&self, human: &str, a: &Authority) -> bool {
        match self {
            Self::Mandate {
                manager, trigger, ..
            } => manager == human || trigger == human,
            Self::Parents { parents } => parents
                .iter()
                .any(|edge| edge.id == human && edge.role != Role::Restrictive),
            Self::Grant {
                principal,
                enabled: true,
                ..
            } => principal == human || a.owners.get(principal).is_some_and(|o| o == human),
            Self::Reviewer {
                human: id,
                enabled: true,
                ..
            }
            | Self::Membership {
                human: id,
                enabled: true,
                ..
            } => id == human,
            Self::Sharing {
                group,
                enabled: true,
                ..
            } => a.groups.get(group).is_some_and(|v| v.contains(human)),
            _ => false,
        }
    }
    pub fn revocation(&self) -> bool {
        matches!(
            self,
            Self::EndMandate { .. }
                | Self::Membership { enabled: false, .. }
                | Self::Sharing { enabled: false, .. }
                | Self::Reviewer { enabled: false, .. }
                | Self::Grant { enabled: false, .. }
        )
    }
    fn standing(&self) -> Option<(String, Option<i64>)> {
        match self {
            Self::Mandate {
                group, expires_at, ..
            } => Some((format!("mandate/{group}"), Some(*expires_at))),
            Self::EndMandate { group } => Some((format!("mandate/{group}"), None)),
            Self::Sharing {
                group, expires_at, ..
            } => Some((format!("share/{group}"), *expires_at)),
            Self::Reviewer {
                human, expires_at, ..
            } => Some((format!("review/{human}"), *expires_at)),
            Self::Grant {
                principal,
                right,
                expires_at,
                ..
            } => Some((format!("grant/{principal}/{}", right.name()), *expires_at)),
            _ => None,
        }
    }
    /// Only the catalog's explicit, bounded inventory actions are grantable.
    /// Granting an invocation never supplies either represented-party right.
    fn mutate(&self, a: &mut Authority, enable: bool) -> Result<bool> {
        fn set(items: &mut Set<String>, key: &str, enable: bool) -> bool {
            if enable {
                items.insert(key.into())
            } else {
                items.remove(key)
            }
        }
        Ok(match self {
            // A mapping can change only through Site::activate_policy, which
            // checks the durable review and journal guard in the same write.
            Self::Catalog { .. } => anyhow::bail!("catalog review required"),
            Self::Organizational {} => {
                let Some(Enrollment::Personal {
                    organizational_reviewers,
                    ..
                }) = &a.governance.enrollment
                else {
                    anyhow::bail!("no transition rule");
                };
                ensure!(
                    a.personal
                        && enable
                        && organizational_reviewers
                            .iter()
                            .all(|id| a.humans.contains(id)),
                    "transition unavailable"
                );
                a.personal = false;
                a.independent = true;
                a.reviewers = organizational_reviewers.clone();
                true
            }
            Self::Mandate {
                group,
                manager,
                trigger,
                warehouse,
                units,
                ceiling,
                ..
            } => {
                if enable {
                    ensure!(
                        a.owners.get(SUPPORT) == Some(manager)
                            && a.human(manager)
                            && trigger != manager
                            && a.human(trigger)
                            && a.person(trigger) == trigger
                            && a.shared.contains(group)
                            && a.group_member(group, trigger),
                        "ineligible manager or trigger"
                    );
                    ensure!(
                        matches!(warehouse.as_str(), "West" | "East")
                            && (1..=a.units).contains(units)
                            && (a.ceiling..=a.budget).contains(ceiling)
                            && !a.restrictions.contains(warehouse)
                            && a.rights
                                .get(SUPPORT)
                                .is_some_and(|r| r.contains("agentMayPerform"))
                            && a.graph.restrictive(SUPPORT).iter().all(|p| a
                                .warehouses
                                .get(p)
                                .is_some_and(|set| set.contains(warehouse))),
                        "out of scope mandate"
                    );
                }
                true
            }
            Self::EndMandate { group } => a
                .governance
                .standing
                .contains_key(&format!("mandate/{group}")),
            Self::Parents { parents } => {
                ensure!(
                    enable && !parents.is_empty() && parents.len() <= 32,
                    "invalid parent set"
                );
                let mut edges = Set::new();
                for parent in parents {
                    let id = &parent.id;
                    ensure!(
                        id != SUPPORT && edges.insert((id.clone(), digest(&parent.role)?)),
                        "duplicate or cyclic parent"
                    );
                    ensure!(
                        a.human(id) && a.person(id) == id || a.accepted(id),
                        "unenrolled parent"
                    );
                    if parent.role != Role::Supervising {
                        ensure!(parent.duties.is_empty(), "unexpected oversight");
                    }
                    match parent.role {
                        Role::Restrictive => {
                            ensure!(a.warehouses.contains_key(id), "unmapped restrictive parent")
                        }
                        Role::Delegating => ensure!(
                            a.can_delegate_inventory(id),
                            "issuer lacks a complete grant"
                        ),
                        Role::Supervising => ensure!(
                            a.human(id)
                                && !parent.duties.is_empty()
                                && parent
                                    .duties
                                    .iter()
                                    .all(|v| matches!(v.as_str(), "pause" | "revoke")),
                            "invalid oversight"
                        ),
                    }
                    if a.human(id) {
                        a.graph.roots.insert(id.clone());
                    }
                }
                ensure!(
                    parents
                        .iter()
                        .any(|e| e.id == STOCK && e.role == Role::Restrictive),
                    "missing platform restriction"
                );
                let changed = digest(&a.graph.parents.get(SUPPORT))? != digest(parents)?;
                a.graph.parents.insert(SUPPORT.into(), parents.clone());
                a.graph.validate(SUPPORT)?;
                a.withdraw_execution();
                changed
            }
            Self::Membership { group, human, .. } => {
                // Never revive a prior mandate when group scope is restored.
                a.governance.standing.remove(&format!("mandate/{group}"));
                ensure!(
                    !enable
                        || a.human(human)
                            && a.person(human) == human
                            && a.directory_role(human, "requester"),
                    "unknown human"
                );
                set(
                    a.groups.get_mut(group).context("unknown group")?,
                    human,
                    enable,
                )
            }
            Self::Sharing { group, .. } => {
                if !enable {
                    a.governance.standing.remove(&format!("mandate/{group}"));
                }
                ensure!(a.groups.contains_key(group), "unknown group");
                set(&mut a.shared, group, enable)
            }
            Self::Reviewer { human, .. } => {
                ensure!(
                    !enable
                        || a.human(human)
                            && a.person(human) == human
                            && a.directory_role(human, "reviewer"),
                    "unknown reviewer"
                );
                set(&mut a.reviewers, human, enable)
            }
            Self::Grant {
                principal, right, ..
            } => {
                ensure!(
                    if *right == Right::AgentMayPerform {
                        principal == SUPPORT
                    } else {
                        !enable
                            || a.human(principal)
                                && a.person(principal) == principal
                                && a.directory_role(principal, "requester")
                    },
                    "invalid grant subject"
                );
                if enable && *right == Right::AgentMayPerform {
                    ensure!(a.delegators_valid(), "unavailable delegation");
                }
                if *right == Right::MayInvoke {
                    set(&mut a.users, principal, enable);
                }
                let changed = set(
                    a.rights.entry(principal.clone()).or_default(),
                    right.name(),
                    enable,
                );
                if !enable && (*right == Right::AgentMayPerform || !a.delegators_valid()) {
                    a.withdraw_execution();
                }
                changed
            }
        })
    }
    pub fn apply(&self, a: &mut Authority, reviewer: &str, now: i64) -> Result<()> {
        ensure!(
            !a.personal || matches!(self, Self::Organizational {}),
            "organizational governance required"
        );
        let enable = !self.revocation();
        let changed = self.mutate(a, enable)?;
        match self.standing() {
            Some((key, Some(until))) if enable => {
                ensure!(
                    until > now && until <= now.saturating_add(30 * 86400),
                    "invalid review deadline"
                );
                ensure!(
                    changed || a.governance.standing.contains_key(&key),
                    "already enabled"
                );
                a.governance.standing.insert(
                    key,
                    Standing {
                        reviewer: reviewer.into(),
                        owner_revision: a.owner_revision,
                        expires_at: until,
                        amendment: self.clone(),
                    },
                );
            }
            Some((key, None)) if !enable => {
                ensure!(changed, "already revoked");
                a.governance.standing.remove(&key);
            }
            None => ensure!(changed, "unchanged governance"),
            _ => anyhow::bail!("missing or unexpected deadline"),
        }
        Ok(())
    }
}

impl Authority {
    fn can_delegate_inventory(&self, id: &str) -> bool {
        self.human(id)
            && self.warehouses.contains_key(id)
            && self.rights.get(id).is_some_and(|rights| {
                rights.contains("representedSubjectMayPerform")
                    && rights.contains("representedSubjectMayDelegate")
            })
    }
    pub(crate) fn delegators_valid(&self) -> bool {
        self.graph
            .parents
            .get(SUPPORT)
            .into_iter()
            .flatten()
            .filter(|e| e.role == Role::Delegating)
            .all(|edge| self.can_delegate_inventory(&edge.id))
    }
    pub(crate) fn withdraw_execution(&mut self) {
        self.governance
            .standing
            .retain(|_, entry| !matches!(entry.amendment, Amendment::Mandate { .. }));
        if let Some(rights) = self.rights.get_mut(SUPPORT) {
            rights.remove("agentMayPerform");
        }
        self.governance
            .standing
            .remove(&format!("grant/{SUPPORT}/agentMayPerform"));
    }
    /// Use one aggregate site balance for personal and group work. Group
    /// limits can only narrow that balance and cannot create a new allowance.
    pub fn limits(&self, attempt: &str) -> (u64, u64) {
        if !attempt.starts_with("mandate:") {
            return (self.units, self.budget);
        }
        match self.mandate_terms(attempt) {
            Some(Amendment::Mandate { units, ceiling, .. }) => {
                (self.units.min(*units), self.budget.min(*ceiling))
            }
            _ => (0, 0),
        }
    }
    fn mandate_terms(&self, attempt: &str) -> Option<&Amendment> {
        let group = attempt.strip_prefix("mandate:")?;
        self.governance
            .standing
            .get(&format!("mandate/{group}"))
            .map(|v| &v.amendment)
    }
    pub(crate) fn mandate_manager(
        &self,
        p: &Proposal,
        subject: &str,
        attempt: &str,
    ) -> Option<&str> {
        let Amendment::Mandate {
            group,
            manager,
            trigger,
            warehouse,
            units,
            ceiling,
            ..
        } = self.mandate_terms(attempt)?
        else {
            return None;
        };
        (self.shared.contains(group)
            && self.group_member(group, subject)
            && self.human(subject)
            && self.human(manager)
            && self.owners.get(SUPPORT) == Some(manager)
            && subject == trigger
            && p.action == "inventory.reserve@1"
            && p.target.warehouse == *warehouse
            && p.arguments.quantity <= *units
            && self.ceiling <= *ceiling
            && !self.personal)
            .then_some(manager)
    }
    pub(crate) fn governance_basis(&self, generation: i64) -> Result<String> {
        let mut snapshot = self.clone();
        snapshot.governance.pending = None;
        // Separate monitoring assignments and external observation counters
        // cannot grant inventory rights or veto an unrelated grant review.
        snapshot.oversight.clear();
        snapshot.external_grants.clear();
        // Key rotation and a renewed timestamp alone do not change the
        // persons, membership or approval rights under review.
        if let Some(pin) = snapshot.issuer_snapshot.as_mut() {
            pin.revision = 0;
            pin.observed_at = 0;
            pin.digest.clear();
        }
        digest(&("governance@1", generation, &snapshot))
    }
    fn overdue(&self, grant: &Standing, now: i64) -> bool {
        grant.expires_at <= now
            || grant.owner_revision != self.owner_revision
            || !self.human(&grant.reviewer)
            || !self.reviewers.contains(&grant.reviewer)
            || !self.issuer_role(&grant.reviewer, "reviewer")
    }
    pub(crate) fn governance_due(&self, now: i64) -> bool {
        self.governance
            .standing
            .values()
            .any(|v| self.overdue(v, now))
    }
    pub(crate) fn expire_governance(&mut self, now: i64) -> Result<Vec<String>> {
        let mut expired = vec![];
        // Losing a reviewer's own standing grant can invalidate other grants.
        while let Some(key) = self
            .governance
            .standing
            .iter()
            .find_map(|(key, v)| self.overdue(v, now).then(|| key.clone()))
        {
            let record = self
                .governance
                .standing
                .remove(&key)
                .context("missing review")?;
            record.amendment.mutate(self, false)?;
            expired.push(key);
        }
        Ok(expired)
    }
}
