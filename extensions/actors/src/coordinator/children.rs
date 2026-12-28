//! Management-only reservations. The configured ceiling, accepted template
//! and independent human review are distinct from execution credentials.
use super::*;
use crate::store::children::{Command, Outcome, Template};
use std::collections::BTreeSet;

const RIGHTS: &[&str] = &[
    "child.create",
    "child.allocate",
    "child.replace",
    "child.retire",
    "child.persist",
    "child.prompt",
    "child.tools",
    "child.model",
    "child.delegate",
];

impl Settings {
    pub(super) fn check_child_rights(&self) -> Result<()> {
        if !self.child_rights.is_empty() {
            ensure!(
                self.profile == "management"
                    && self.child_rights.contains("child.create")
                    && self.child_rights.contains("child.allocate")
                    && self
                        .child_rights
                        .iter()
                        .all(|r| RIGHTS.contains(&r.as_str())),
                "invalid management child rights"
            );
        }
        Ok(())
    }
    pub(super) fn matches_child_rights(&self, a: &Authority) -> bool {
        let configured: BTreeSet<_> = a
            .rights
            .get(SUPPORT)
            .into_iter()
            .flatten()
            .filter(|r| r.starts_with("child."))
            .cloned()
            .collect();
        configured == self.child_rights
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "change",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Change {
    AcceptChildTemplate {
        revision: u64,
        template: Template,
    },
    InspectChildTemplate {},
    ReviewChildTemplate {
        revision: i64,
        digest: String,
    },
    ChildCommand {
        revision: i64,
        request_key: String,
        command: Command,
    },
    SettleChild {
        child: String,
        receipt: String,
        compute_ms: i64,
        micros: i64,
    },
}

pub(super) fn matches(body: &Value) -> bool {
    matches!(
        body["change"].as_str(),
        Some(
            "acceptChildTemplate"
                | "inspectChildTemplate"
                | "reviewChildTemplate"
                | "childCommand"
                | "settleChild"
        )
    )
}

pub(super) fn apply(s: &Site<'_>, c: &Caller, body: Value) -> Result<Reply> {
    let change: Change = parse(body)?;
    let role = c.role.as_str();
    match change {
        Change::AcceptChildTemplate { revision, template } if role == "owner" => {
            if s.a.owner_revision != revision {
                return Ok(conflict());
            }
            let version = template.revision;
            let digest = s.accept_child_template(c, template)?;
            Ok((
                202,
                json!({"status":"pending","revision":version,"digest":digest}),
            ))
        }
        Change::InspectChildTemplate {} if matches!(role, "owner" | "reviewer") => {
            Ok((200, s.child_template_view(c)?))
        }
        Change::ReviewChildTemplate { revision, digest } if role == "reviewer" => {
            let view = s.child_template_view(c)?;
            if view["template"]["revision"] != revision || view["digest"] != digest {
                return Ok(conflict());
            }
            s.review_child_template(c, &digest)?;
            Ok((
                200,
                json!({"status":"reviewed","revision":revision,"digest":digest}),
            ))
        }
        Change::ChildCommand {
            revision,
            request_key,
            command,
        } if role == "service" => {
            let outcome = s.child_command(c, revision, &request_key, &command)?;
            if outcome == Outcome::CapacityDenied {
                // The denial is durable even if the response is lost.
                return Ok(refuse(429, "child_capacity"));
            }
            Ok((200, json!({"outcome":outcome,"executionGranted":false})))
        }
        Change::SettleChild {
            child,
            receipt,
            compute_ms,
            micros,
        } if role == "recovery" => {
            let recorded = s.settle_child(c, &child, &receipt, compute_ms, micros)?;
            Ok((200, json!({"recorded":recorded})))
        }
        _ => Ok(denied()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_child_permissions_are_pinned_to_a_management_journal() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("site.json");
        let config = |rights: Value| -> Result<Settings> {
            std::fs::write(
                &path,
                json!({
                    "profile":"management","tenant":"shop-8","database":"journal",
                    "tlsConfig":"tls.json","childRights":rights
                })
                .to_string(),
            )?;
            Settings::load(&path)
        };
        assert!(config(json!(["child.create"])).is_err());
        assert!(config(json!(["child.allocate", "child.create", "child.execute"])).is_err());
        let grants = json!(["child.create", "child.allocate"]);
        let mut settings = config(grants.clone())?;
        settings.profile = "trusted-http".into();
        assert!(settings.check_child_rights().is_err());
        let service = Coordinator::open(config(grants.clone())?)?;
        let owner = Caller {
            tenant: "shop-8".into(),
            subject: "user/mira".into(),
            role: "owner".into(),
            fresh: true,
        };
        let change = |site: &Coordinator, who: Caller, body| {
            site.handle(who, "POST", "/v1alpha1/actors/support/changes", body)
        };
        assert_eq!(
            change(
                &service,
                owner.clone(),
                json!({"change":"inspectChildTemplate"})
            )?
            .0,
            403
        );
        assert_eq!(
            change(
                &service,
                owner.clone(),
                json!({"change":"inspectChildTemplate","unexpected":true})
            )?
            .0,
            400
        );
        drop(service);
        assert!(Coordinator::open(config(json!([]))?).is_err());
        assert!(
            Coordinator::open(config(json!([
                "child.create",
                "child.allocate",
                "child.persist"
            ]))?)
            .is_err()
        );
        drop(Coordinator::open(config(grants)?)?);
        let disabled = Coordinator::management(&dir.path().join("default"), "shop-8")?;
        assert_eq!(
            change(&disabled, owner, json!({"change":"inspectChildTemplate"}))?.0,
            403
        );
        Ok(())
    }
}
