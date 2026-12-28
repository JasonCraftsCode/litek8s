//! Operator enrollment is independent of per-request identity. Validate the
//! very same transport entries the TLS listener will use, including services.
use super::*;
use crate::domain::directory::SiteDirectory;

impl Settings {
    pub(super) fn initial_authority(&self) -> Result<Authority> {
        let engine = self.engine.unwrap_or(Engine::Cel);
        if let Some(directory) = &self.directory {
            ensure!(
                self.profile == "management",
                "directory sites are management-only"
            );
            let mut authority = directory.enroll(&self.tenant, engine)?;
            if let Some(config) = &self.issuer {
                authority
                    .scope
                    .as_mut()
                    .context("directory missing")?
                    .issuer_registration = Some(digest(&config.registration)?);
            }
            return Ok(authority);
        }
        ensure!(
            self.tenant == "shop-8" && self.directory_file.is_none(),
            "explicit directory required"
        );
        let mut a = Authority::fixture(&verify_cases(CASES)?["fixture"], engine)?;
        a.owners.clear();
        Ok(a)
    }
    pub(super) fn load_directory(&mut self, base: &Path) -> Result<()> {
        if let Some(path) = &self.directory_file {
            use std::io::Read;
            ensure!(!path.as_os_str().is_empty(), "missing directory path");
            let mut bytes = vec![];
            std::fs::File::open(base.join(path))?
                .take(262145)
                .read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= 262144, "oversized actor directory");
            self.directory = Some(serde_json::from_value(api::parse_object(&bytes)?)?);
        }
        self.initial_authority()?;
        Ok(())
    }
    pub(super) fn validate_pins(&self, transport: &api::Management) -> Result<()> {
        let Some(directory) = &self.directory else {
            return Ok(());
        };
        directory.verify_identities(transport.identities())?;
        Ok(())
    }
}

impl SiteDirectory {
    fn verify_identities(&self, identities: &[identity::Identity]) -> Result<()> {
        for entry in identities {
            ensure!(entry.tenant == self.tenant, "foreign tenant credential");
            let person = self.people.iter().find(|p| p.id == entry.subject);
            if let Some(person) = person {
                ensure!(
                    person.roles.contains(&entry.role),
                    "unexpected person credential"
                );
            } else {
                ensure!(
                    match entry.role.as_str() {
                        "operator" | "externalAgent" | "externalCaller" => true,
                        "supervisor" =>
                            matches!(entry.subject.as_str(), "service/watch" | "agent/watch"),
                        "auditor" => entry.subject == "service/auditor",
                        "recovery" => entry.subject == "service/recovery",
                        "service" => entry.subject == SUPPORT,
                        _ => false,
                    },
                    "unenrolled identity"
                );
            }
        }
        ensure!(
            self.people
                .iter()
                .all(|p| p.roles.iter().all(|role| identities
                    .iter()
                    .any(|entry| entry.subject == p.id && &entry.role == role))),
            "directory credential missing"
        );
        Ok(())
    }
}
