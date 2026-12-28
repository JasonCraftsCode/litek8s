//! Read-only local catalog comparison. A report cannot be used as a Change,
//! a reviewer credential, an operation or an approval.
use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use super::{Binding, Catalog, CatalogSpec, Check, Engine, Evidence, Prepared};
use crate::{
    api::parse_object,
    contract::{CASES, digest, verify_cases},
    domain::{Authority, STOCK, SUPPORT},
};

/// Parse the same closed catalog file used by the coordinator.
pub fn local_catalog(bytes: &[u8]) -> Result<CatalogSpec> {
    ensure!(bytes.len() <= 512 * 1024, "oversized catalog");
    Ok(serde_json::from_value(parse_object(bytes)?)?)
}

/// Compare native engines on synthetic inventory facts. Include every mapped
/// subject type, granted and missing rights, both warehouses and two amounts.
pub fn shadow_report(current: CatalogSpec, candidate: CatalogSpec) -> Result<Value> {
    let suite = verify_cases(CASES)?;
    let authority = Authority::fixture(&suite["fixture"], Engine::Cel)?;
    shadow_for(&authority, current, candidate)
}

/// Compare both engines and a rollback with tenant-local customer, owner,
/// reviewer and inventory identifiers from the journal. A negative probe can
/// exercise an ungranted right even when no sponsor is installed.
pub(crate) fn shadow_for(
    authority: &Authority,
    current: CatalogSpec,
    candidate: CatalogSpec,
) -> Result<Value> {
    ensure!(
        current.tenant == authority.tenant
            && current.tenant == candidate.tenant
            && candidate.revision > current.revision,
        "expected the enrolled tenant and a newer revision"
    );
    let mut rollback = current.clone();
    rollback.revision = candidate
        .revision
        .checked_add(1)
        .context("rollback revision exhausted")?;
    for assignment in &mut rollback.assignments {
        assignment.policy_revision = rollback.revision;
    }
    // With an empty set of qualified providers, external assignments are
    // rejected at compile time. Nothing in this path can make a network call.
    let local = BTreeMap::new();
    let catalogs = [
        Catalog::compile(current.clone(), &local)?,
        Catalog::compile(candidate.clone(), &local)?,
        Catalog::compile(rollback, &local)?,
    ];
    let evidence = Evidence::default();
    let policies = catalogs.each_ref().map(|catalog| Prepared {
        catalog,
        evidence: &evidence,
    });
    let mut p = authority.catalog_probe()?;
    let customer = authority.customer();
    let reviewer = authority
        .reviewers
        .first()
        .context("no eligible reviewer")?;
    let owner = authority.owners.get(SUPPORT).context("no accepted owner")?;
    let mut coverage = Vec::new();
    let mut mismatches = Vec::new();
    let mut probes = 0;
    for previous in &current.assignments {
        let check = previous.check;
        let kind = previous.subject_type.as_str();
        let next = candidate
            .assignments
            .iter()
            .find(|r| r.subject_type == kind && r.check == check)
            .context("missing candidate assignment")?;
        let subject = match (kind, check) {
            ("human", Check::MayReview) => reviewer.as_str(),
            ("human", Check::MaySponsor) => authority.sponsors.first().unwrap_or(reviewer).as_str(),
            ("human", Check::MayAcceptOwnership) => owner.as_str(),
            ("human", _) => customer,
            ("agent", _) => SUPPORT,
            ("service", _) => STOCK,
            _ => anyhow::bail!("unknown subject type"),
        };
        let sets = match check {
            Check::ParentWarehouseAccess => [json!([]), json!(["West"]), json!(["West", "East"])],
            Check::WarehouseRestriction => [json!([]), json!(["mayInvoke"]), json!(["prohibit"])],
            _ => [json!([]), json!([check]), json!(["prohibit"])],
        };
        let start = probes;
        let failures = mismatches.len();
        for warehouse in ["West", "East"] {
            p.target.warehouse = warehouse.into();
            for quantity in [1, 3] {
                p.arguments.quantity = quantity;
                for set in &sets {
                    let principal = json!({"type":kind,"id":subject,(check.collection()):set});
                    let input =
                        authority.policy_input(&p, customer, check.name(), principal, "shadow");
                    let results = policies.each_ref().map(|policy| {
                        policy.record(&input, authority.revision, 0)["result"].take()
                    });
                    ensure!(
                        results[0] == results[2],
                        "rollback changed the original decision"
                    );
                    if results[0] != results[1]
                        || results.iter().any(|r| r["decision"] == "unavailable")
                    {
                        mismatches.push(
                            json!({"check":check,"subjectType":kind,"warehouse":warehouse,
                            "quantity":quantity,"attributes":set,"inputDigest":digest(&input)?,
                            "current":results[0],"candidate":results[1],"rollback":results[2]}),
                        );
                    }
                    probes += 1;
                }
            }
        }
        let summary = |binding: &Binding| -> Result<Value> {
            let (format, source) = match binding {
                Binding::Cel { format, source } | Binding::Cedar { format, source } => {
                    (format, source)
                }
                Binding::External { .. } => anyhow::bail!("external policy in offline comparison"),
            };
            Ok(json!({"format":format,"sourceDigest":digest(source)?}))
        };
        coverage.push(
            json!({"subjectType":kind,"check":check,"kind":previous.kind,
            "current":summary(&previous.binding)?,"candidate":summary(&next.binding)?,
            "probes":probes-start,"mismatches":mismatches.len()-failures}),
        );
    }
    let [old, new, revert] = catalogs
        .each_ref()
        .map(|c| json!({"revision":c.revision(),"digest":c.digest()}));
    Ok(
        json!({"mode":"shadow","tenant":current.tenant,"action":current.action,
        "current":old,"candidate":new,"rollback":revert,
        "reviewersAdded":candidate.reviewers.difference(&current.reviewers).collect::<Vec<_>>(),
        "reviewersRemoved":current.reviewers.difference(&candidate.reviewers).collect::<Vec<_>>(),
        "probes":probes,"assignments":coverage,"mismatches":mismatches,
        "decisionsMatch":mismatches.is_empty(),"rollbackChecked":true}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::Format;

    fn pair() -> Result<(CatalogSpec, CatalogSpec)> {
        let current = local_catalog(include_bytes!("../../policies/starter.json"))?;
        let next = CatalogSpec::starter(
            &current.tenant,
            28,
            Engine::Cedar,
            current.reviewers.clone(),
        );
        Ok((current, next))
    }

    #[test]
    fn both_directions_cover_all_mappings_and_recompile_a_new_rollback() -> Result<()> {
        let (mut cel, cedar) = pair()?;
        let forward = shadow_report(cel.clone(), cedar.clone())?;
        cel.revision = 29;
        let reverse = shadow_report(cedar, cel.clone())?;
        for report in [forward, reverse] {
            assert_eq!(report["mode"], "shadow");
            assert_eq!(report["decisionsMatch"], true);
            assert_eq!(report["probes"], 12 * cel.assignments.len());
            assert_ne!(report["rollback"]["digest"], report["current"]["digest"]);
            assert!(
                report["rollback"]["revision"].as_u64() > report["candidate"]["revision"].as_u64()
            );
            assert!(
                report["assignments"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|a| a["probes"] == 12)
            );
        }
        Ok(())
    }

    #[test]
    fn management_probes_use_the_enrolled_tenant_and_order() -> Result<()> {
        let site: crate::domain::directory::SiteDirectory =
            serde_json::from_slice(include_bytes!("../../policies/directory.example.json"))?;
        let mut authority = site.enroll("north", Engine::Cel)?;
        authority.owners.insert(SUPPORT.into(), "user/owner".into());
        let current = CatalogSpec::starter("north", 1, Engine::Cel, authority.reviewers.clone());
        let mut next = CatalogSpec::starter("north", 2, Engine::Cel, authority.reviewers.clone());
        let row = next
            .assignments
            .iter_mut()
            .find(|row| row.check == Check::MayReview)
            .unwrap();
        row.binding = Binding::Cel {
            format: Format::CelExpression,
            source: r#"resource.order == "R-north" && context.tenant == "north" && context.initiator == "user/customer" && principal.id == "user/reviewer""#.into(),
        };
        assert!(shadow_report(current.clone(), next.clone()).is_err());
        let report = shadow_for(&authority, current, next)?;
        assert_eq!(report["tenant"], "north");
        assert!(
            report["mismatches"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["check"] == "mayReview"
                    && v["candidate"]["decision"] == "allow"
                    && v["current"]["decision"] == "deny")
        );
        Ok(())
    }

    #[test]
    fn reports_drift_and_rejects_ambiguous_or_external_inputs() -> Result<()> {
        let (current, mut next) = pair()?;
        next.assignments[0].binding = Binding::Cel {
            format: Format::CelExpression,
            source: "true".into(),
        };
        next.reviewers.insert("user/other".into());
        let report = shadow_report(current.clone(), next.clone())?;
        assert_eq!(report["reviewersAdded"], json!(["user/other"]));
        assert_eq!(report["decisionsMatch"], false);
        let mismatch = &report["mismatches"][0];
        assert_eq!(mismatch["current"]["reason"], "missing_grant");
        assert_eq!(mismatch["candidate"]["reason"], "granted");
        assert_eq!(mismatch["rollback"], mismatch["current"]);
        next.assignments[0].binding = Binding::External {
            config_ref: "untrusted".into(),
            evaluator_version: "1".into(),
        };
        assert!(shadow_report(current.clone(), next).is_err());
        assert!(shadow_report(current.clone(), current).is_err());
        assert!(local_catalog(br#"{"version":"a","version":"b"}"#).is_err());
        Ok(())
    }
}
