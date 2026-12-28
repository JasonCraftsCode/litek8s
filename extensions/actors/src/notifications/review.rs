//! Read exactly the same reviewed schedule at the source and the sender.
//! The public projection is confined to one actor component and tenant.
use super::*;
use sha2::{Digest, Sha256};
use std::io::Read;

const SAFE: i64 = 9_007_199_254_740_991;
impl Definition {
    pub(super) fn reviewed(path: &Path, sha256: &str) -> Result<Self> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(65537)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= 65536 && hex::encode(Sha256::digest(&bytes)) == sha256,
            "missing or unreviewed route plan"
        );
        // Decode through Value so duplicate stage or channel names are
        // rejected before a typed BTreeMap can overwrite a recipient.
        let raw: serde_yaml::Value = serde_yaml::from_slice(&bytes)?;
        let plan: Self = serde_yaml::from_value(raw)?;
        plan.check_plan(&Self::load()?)?;
        Ok(plan)
    }

    fn check_plan(&self, approved: &Self) -> Result<()> {
        // The operator can change timing and opt into a shared actor
        // publisher. Stage identities, address books and scope are fixed.
        let r = &self.route;
        let prior = &approved.route;
        ensure!(
            self.version == approved.version
                && r.id == prior.id
                && (prior.revision..=SAFE).contains(&r.revision)
                && r.template == prior.template
                && r.acknowledge == prior.acknowledge
                && r.on_exhausted == prior.on_exhausted
                && r.on_all_channels_failed == prior.on_all_channels_failed
                && r.steps().map(|v| v.0).eq(prior.steps().map(|v| v.0))
                && (r.revision > prior.revision || r.steps().eq(prior.steps()))
                && r.stages[0].after_seconds == 0
                && self.bindings.len() == approved.bindings.len(),
            "unreviewed schedule"
        );
        let mut last = -1;
        for (_, at) in r.steps() {
            ensure!(at > last && at <= 86400, "invalid stage timing");
            last = at;
        }
        let mut components = BTreeSet::new();
        let mut rules = BTreeSet::new();
        for b in &self.bindings {
            let old = approved.by_component(&b.component)?;
            let publisher = approved.by_publisher(&b.publisher)?;
            ensure!(
                components.insert(&b.component)
                    && rules.insert((&b.publisher, &b.r#match.kind))
                    && b.scope == old.scope
                    && b.scope == publisher.scope
                    && b.route_ref == old.route_ref
                    && b.r#match.kind == old.r#match.kind
                    && b.r#match.severity == old.r#match.severity
                    && (old.revision..=SAFE).contains(&b.revision)
                    && (b.revision > old.revision
                        || (b.publisher == old.publisher && b.destinations == old.destinations)),
                "unreviewed or ambiguous source mapping"
            );
            approved.validate(b)?;
        }
        Ok(())
    }

    pub(super) fn pin(&self, b: &Binding) -> Result<String> {
        digest(&("notification-binding@1", &self.version, &self.route, b))
    }

    fn projection(&self, tenant: &str) -> Result<Option<Value>> {
        let b = self.by_component("transfer-oversight")?;
        if b.scope != format!("tenant/{tenant}") {
            return Ok(None);
        }
        Ok(Some(
            json!({"component":b.component,"route":self.route.id,"routeRevision":self.route.revision,
            "bindingRevision":b.revision,"bindingDigest":self.pin(b)?,"recipients":b.destinations,
            "stages":self.route.stages,"ackDeadlineSeconds":self.route.ack_deadline_seconds,
            "delivery":"unverified"}),
        ))
    }
}

/// Preview the embedded example for the authorized tenant. The digest
/// commits to its complete schedule, source mapping and exact recipients.
pub fn oversight_binding(tenant: &str) -> Result<Option<Value>> {
    Definition::load()?.projection(tenant)
}

/// Preview an operator-approved alternative. The same file bytes and SHA-256
/// must be installed at the sender. Never accept these fields from an event.
pub fn reviewed_oversight(tenant: &str, route: &Path, sha256: &str) -> Result<Option<Value>> {
    Definition::reviewed(route, sha256)?.projection(tenant)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn through_file(plan: &Definition) -> Result<Value> {
        let file = tempfile::NamedTempFile::new()?;
        let bytes = serde_yaml::to_string(plan)?.into_bytes();
        std::fs::write(file.path(), &bytes)?;
        ensure!(
            reviewed_oversight("shop-8", file.path(), &"0".repeat(64)).is_err(),
            "bad digest"
        );
        reviewed_oversight("shop-8", file.path(), &hex::encode(Sha256::digest(bytes)))?
            .context("no binding")
    }

    #[test]
    fn a_valid_file_pin_cannot_hide_a_duplicate_recipient() -> Result<()> {
        let ambiguous = ROUTE.replace(
            "initial: {email: security/duty-inbox,",
            "initial: {email: infra/duty-inbox, email: security/duty-inbox,",
        );
        assert_ne!(ambiguous, ROUTE);
        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(file.path(), &ambiguous)?;
        let sha = hex::encode(Sha256::digest(ambiguous.as_bytes()));
        assert!(reviewed_oversight("shop-8", file.path(), &sha).is_err());
        Ok(())
    }

    #[test]
    fn reviewed_plan_is_tenant_scoped_and_has_no_implicit_configuration_changes() -> Result<()> {
        let mut d = Definition::load()?;
        let embedded = oversight_binding("shop-8")?.unwrap();
        assert!(oversight_binding("shop-9")?.is_none());
        assert_eq!(through_file(&d)?, embedded);
        d.route.stages[1].after_seconds = 90;
        assert!(through_file(&d).is_err());
        d.route.revision += 1;
        let early = through_file(&d)?;
        assert_ne!(early["bindingDigest"], embedded["bindingDigest"]);
        assert_eq!(early["stages"][1]["afterSeconds"], 90);
        d.bindings[2].publisher = "actors-shop-8".into();
        assert!(through_file(&d).is_err());
        d.bindings[2].revision += 1;
        let combined = through_file(&d)?;
        assert_ne!(combined["bindingDigest"], early["bindingDigest"]);
        assert!(!combined.to_string().contains("operations/"));
        let mut wrong = d.clone();
        wrong.bindings[2].publisher = "cluster-west".into();
        assert!(through_file(&wrong).is_err());
        wrong = d.clone();
        wrong.bindings[2].r#match.kind = "actors.alert".into();
        assert!(through_file(&wrong).is_err());
        wrong = d.clone();
        wrong.bindings[2]
            .destinations
            .get_mut("initial")
            .unwrap()
            .insert("email".into(), "infra/duty-inbox".into());
        assert!(through_file(&wrong).is_err());
        wrong = d.clone();
        wrong.route.ack_deadline_seconds = 500;
        assert!(through_file(&wrong).is_err());
        wrong = d;
        wrong.bindings.pop();
        assert!(through_file(&wrong).is_err());
        Ok(())
    }
}
