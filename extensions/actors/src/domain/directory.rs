//! A management site may enroll an immutable local directory and a single
//! bounded inventory scope. Display names are presentation data only.
use super::*;
use crate::contract::{Arguments, Purpose, Target, VERSION};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Person {
    pub id: String,
    pub display_name: String,
    pub roles: Set<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Inventory {
    pub order: String,
    pub revision: u64,
    pub purpose: String,
    pub purpose_revision: u64,
    pub sku: String,
    pub warehouses: Set<String>,
    pub quantity_limit: u64,
    pub maximum_micros: u64,
    pub budget_micros: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SiteDirectory {
    pub version: String,
    pub tenant: String,
    pub people: Vec<Person>,
    pub groups: Map<String, Set<String>>,
    pub reviewers: Set<String>,
    pub customer: String,
    pub inventory: Inventory,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Scope {
    pub directory_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer_registration: Option<String>,
    customer: String,
    inventory: Inventory,
    roles: Map<String, Set<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct IssuerSnapshot {
    pub revision: u64,
    pub observed_at: u64,
    pub digest: String,
    pub membership_digest: String,
    pub requesters: Map<String, Set<String>>,
    pub reviewers: Set<String>,
}

/// A separately scoped mTLS registration. These are never actors, members
/// of a group or represented identities. The registration binds one grant
/// to the current authority, two certificate pins and a verifier.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ExternalGrant {
    pub grant_id: String,
    pub client_id: String,
    pub role: String,
    pub owner: String,
    pub binary_sha256: Option<String>,
    pub binding: String,
    pub issued_at: i64,
    pub expires_at: i64,
    pub accepted_at: Option<i64>,
    pub revoked_at: Option<i64>,
    pub last_sequence: u64,
    pub observed_at: Option<i64>,
}

fn identifier(value: &str) -> bool {
    (1..=96).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
impl SiteDirectory {
    pub fn enroll(&self, tenant: &str, engine: Engine) -> Result<Authority> {
        ensure!(
            self.version == VERSION && identifier(tenant) && self.tenant == tenant,
            "wrong directory scope"
        );
        ensure!(
            (1..=256).contains(&self.people.len()) && self.groups.len() <= 64,
            "invalid directory size"
        );
        let mut roles = Map::new();
        for human in &self.people {
            ensure!(
                human.id.strip_prefix("user/").is_some_and(identifier)
                    && (1..=128).contains(&human.display_name.len())
                    && !human.display_name.trim().is_empty()
                    && !human.display_name.contains(char::is_control)
                    && !human.roles.is_empty()
                    && human.roles.iter().all(|r| matches!(
                        r.as_str(),
                        "owner" | "reviewer" | "requester" | "human" | "supervisor"
                    ))
                    && roles
                        .insert(human.id.clone(), human.roles.clone())
                        .is_none(),
                "invalid directory person"
            );
        }
        let has = |who: &str, role: &str| roles.get(who).is_some_and(|set| set.contains(role));
        ensure!(
            roles.values().any(|v| v.contains("owner"))
                && has(&self.customer, "requester")
                && !self.reviewers.is_empty()
                && self
                    .reviewers
                    .iter()
                    .all(|id| id != &self.customer && has(id, "reviewer")),
            "customer, independent reviewer and owner credentials required"
        );
        ensure!(
            self.groups.iter().all(|(key, members)| key
                .strip_prefix("group/")
                .is_some_and(identifier)
                && members.iter().all(|who| has(who, "requester"))),
            "unknown group member"
        );
        let inventory = &self.inventory;
        ensure!(
            !inventory.warehouses.is_empty()
                && inventory
                    .warehouses
                    .iter()
                    .all(|w| matches!(w.as_str(), "West" | "East"))
                && (1..=9_007_199_254_740_991).contains(&inventory.quantity_limit)
                && (1..=9_007_199_254_740_991).contains(&inventory.budget_micros)
                && (1..=inventory.budget_micros).contains(&inventory.maximum_micros),
            "unbounded inventory scope"
        );
        let scope = Scope {
            directory_digest: digest(self)?,
            issuer_registration: None,
            customer: self.customer.clone(),
            inventory: inventory.clone(),
            roles,
        };
        let parents = [self.customer.clone(), STOCK.into()];
        let a = Authority {
            tenant: self.tenant.clone(),
            engine,
            mapping: None,
            bound: None,
            revision: 1,
            minimum: 1,
            expires: i64::MAX,
            graph: Graph {
                roots: parents.iter().cloned().collect(),
                parents: Map::from([(
                    SUPPORT.into(),
                    parents
                        .iter()
                        .map(|id| Parent {
                            id: id.clone(),
                            role: Role::Restrictive,
                            duties: Set::new(),
                        })
                        .collect(),
                )]),
            },
            owners: Map::new(),
            owner_revision: 1,
            humans: scope.roles.keys().cloned().collect(),
            aliases: Map::new(),
            candidate: None,
            governance: Governance::default(),
            handoffs: Map::new(),
            suspended: false,
            warehouses: parents
                .iter()
                .map(|id| (id.clone(), inventory.warehouses.clone()))
                .collect(),
            restrictions: Set::new(),
            rights: Map::from([
                (
                    self.customer.clone(),
                    Set::from([
                        "mayInvoke".into(),
                        "representedSubjectMayPerform".into(),
                        "representedSubjectMayDelegate".into(),
                    ]),
                ),
                (SUPPORT.into(), Set::from(["agentMayPerform".into()])),
            ]),
            review_quorum: None,
            reviewers: self.reviewers.clone(),
            users: Set::from([self.customer.clone()]),
            groups: self.groups.clone(),
            shared: Set::new(),
            personal: false,
            independent: true,
            payer: format!("account/{tenant}"),
            account: format!("inventory/{tenant}"),
            budget: inventory.budget_micros,
            ceiling: inventory.maximum_micros,
            units: inventory.quantity_limit,
            sources: Map::from([(
                "catalog".into(),
                Set::from([SUPPORT.into(), STOCK.into(), INVENTORY.into()]),
            )]),
            revision_of_grants: 1,
            mandate: None,
            sponsors: Set::new(),
            direct: true,
            scope: Some(scope),
            issuer_snapshot: None,
            external_grants: Map::new(),
            oversight: Map::new(),
        };
        a.catalog_probe()?.validate()?;
        Ok(a)
    }
}

impl Authority {
    fn external(&self) -> bool {
        self.scope
            .as_ref()
            .is_some_and(|s| s.issuer_registration.is_some())
    }
    pub(crate) fn issuer_role(&self, id: &str, role: &str) -> bool {
        !self.external()
            || self
                .issuer_snapshot
                .as_ref()
                .is_some_and(|snapshot| match role {
                    "requester" => snapshot.requesters.contains_key(id),
                    "reviewer" => snapshot.reviewers.contains(id),
                    _ => false,
                })
    }
    pub(crate) fn group_member(&self, group: &str, id: &str) -> bool {
        self.groups
            .get(group)
            .is_some_and(|members| members.contains(id))
            && (!self.external()
                || self
                    .issuer_snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.requesters.get(id))
                    .is_some_and(|groups| groups.contains(group)))
    }
    pub(crate) fn directory_role(&self, id: &str, role: &str) -> bool {
        self.scope
            .as_ref()
            .is_none_or(|s| s.roles.get(id).is_some_and(|roles| roles.contains(role)))
    }
    pub(crate) fn customer(&self) -> &str {
        self.scope
            .as_ref()
            .map_or("user/ana", |scope| &scope.customer)
    }
    pub(crate) fn catalog_probe(&self) -> Result<Proposal> {
        if let Some(scope) = &self.scope {
            let i = &scope.inventory;
            return Ok(Proposal {
                request_key: "scope-check".into(),
                action: "inventory.reserve@1".into(),
                target: Target {
                    order: i.order.clone(),
                    warehouse: i.warehouses.first().context("warehouse required")?.clone(),
                    revision: i.revision,
                },
                arguments: Arguments {
                    sku: i.sku.clone(),
                    quantity: 1,
                },
                purpose: Purpose {
                    id: i.purpose.clone(),
                    revision: i.purpose_revision,
                },
            });
        }
        crate::rehearsal::proposal(
            &crate::contract::verify_cases(crate::contract::CASES)?["fixture"],
        )
    }
    pub(crate) fn in_scope(&self, p: &Proposal) -> bool {
        if let Some(scope) = &self.scope {
            let i = &scope.inventory;
            p.target.order == i.order
                && p.target.revision == i.revision
                && p.arguments.sku == i.sku
                && p.arguments.quantity <= i.quantity_limit
                && p.purpose.id == i.purpose
                && p.purpose.revision == i.purpose_revision
                && i.warehouses.contains(&p.target.warehouse)
        } else {
            p.target.order == "R-17"
                && p.target.revision == 6
                && p.arguments.sku == "SKU-42"
                && p.purpose.id == "fulfil-R-17"
                && p.purpose.revision == 1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example() -> Result<Value> {
        Ok(serde_json::from_slice(include_bytes!(
            "../../policies/directory.example.json"
        ))?)
    }
    #[test]
    fn enrollment_cannot_invent_roles_groups_or_unbounded_inventory() -> Result<()> {
        for (path, value) in [
            ("/version", json!("v2")),
            ("/tenant", json!("south")),
            ("/people/0/id", json!("user/owner")),
            ("/people/1/roles", json!(["operator"])),
            ("/people/2/displayName", json!("  ")),
            ("/customer", json!("user/owner")),
            ("/groups/group~1assistants/0", json!("user/unknown")),
            ("/reviewers", json!(["user/customer"])),
            ("/inventory/budgetMicros", json!(29)),
            ("/inventory/warehouses", json!([])),
            ("/inventory/revision", json!(0)),
        ] {
            let mut directory = example()?;
            *directory.pointer_mut(path).unwrap() = value;
            let parsed: SiteDirectory = serde_json::from_value(directory)?;
            assert!(parsed.enroll("north", Engine::Cel).is_err(), "{path}");
        }
        Ok(())
    }
    #[test]
    fn equal_display_names_never_confer_rights_or_expand_inventory() -> Result<()> {
        let d: SiteDirectory = serde_json::from_value(example()?)?;
        let mut a = d.enroll("north", Engine::Cedar)?;
        assert!(a.owners.is_empty());
        assert!(a.can_invoke("user/customer"));
        for name in ["Alex", "user/owner", "user/reviewer", "user/ana"] {
            assert!(!a.can_invoke(name));
        }
        for actor in [SUPPORT, INVENTORY, STOCK] {
            a.owners.insert(actor.into(), "user/owner".into());
        }
        let p = a.catalog_probe()?;
        let evaluate = |p: &Proposal| a.evaluate(p, a.customer(), &Set::new(), "check", 1);
        assert_eq!(evaluate(&p).result["decision"], "allow");
        for (path, value) in [
            ("/target/order", json!("R-south")),
            ("/target/warehouse", json!("East")),
            ("/target/revision", json!(8)),
            ("/purpose/id", json!("fulfil-south")),
            ("/purpose/revision", json!(3)),
            ("/arguments/sku", json!("SKU-42")),
            ("/arguments/quantity", json!(6)),
        ] {
            let mut proposal = json!(p);
            *proposal.pointer_mut(path).unwrap() = value;
            let result = evaluate(&serde_json::from_value(proposal)?);
            assert_eq!(result.result["decision"], "deny", "{path}");
            assert!(!result.may_request);
        }
        Ok(())
    }
}
