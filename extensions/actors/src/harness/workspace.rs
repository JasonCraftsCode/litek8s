//! Private snapshot service for the rehearsal. Only regular source blobs
//! enter the map. No checkout, filesystem resolver or shell is reachable.
use crate::environment::{Binding, digest};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const FILE_LIMIT: usize = 64 * 1024;
pub(crate) const CHANGE_LIMIT: usize = 4096;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    pub path: String,
    pub before: String,
    pub after: String,
}

pub fn validate_path(path: &str) -> Result<()> {
    ensure!(
        path.len() <= 256
            && path
                .split('/')
                .all(|component| !matches!(component, "" | "." | ".." | ".git")
                    && component
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))),
        "invalid_path"
    );
    Ok(())
}

/// Receives data from a typed snapshot connector which never dereferences
/// links or executable hooks. Narrowing the catalog limits access even to
/// blobs already held at the service.
pub struct Workspace {
    pub(super) scope: String,
    snapshot: BTreeMap<String, String>,
    base: String,
    patches: Vec<Patch>,
    requests: BTreeMap<String, String>,
    test_attempts: BTreeMap<String, String>,
}

impl Workspace {
    pub fn new(binding: &Binding, snapshot: BTreeMap<String, String>) -> Result<Self> {
        ensure!(
            !snapshot.is_empty() && snapshot.len() <= 32,
            "invalid_snapshot"
        );
        for (path, body) in &snapshot {
            validate_path(path)?;
            ensure!(
                body.len() <= FILE_LIMIT && !body.contains('\0'),
                "invalid_blob"
            );
        }
        Ok(Self {
            scope: digest(binding)?,
            base: digest(&snapshot)?,
            snapshot,
            patches: vec![],
            requests: BTreeMap::new(),
            test_attempts: BTreeMap::new(),
        })
    }
    pub fn base(&self) -> &str {
        &self.base
    }
    pub fn patches(&self) -> &[Patch] {
        &self.patches
    }
    pub fn inbox_len(&self) -> usize {
        self.requests.len()
    }

    pub fn test_starts(&self) -> usize {
        self.test_attempts.len()
    }

    // The worker route never holds this capability. Only the separate build
    // supervisor can record a launch against the exact outstanding request.
    pub(crate) fn record_start(&mut self, recipe: &str, attempt: &str) -> Result<()> {
        let key = digest(&(&self.scope, recipe, &self.base, &self.patches))?;
        ensure!(
            self.requests.contains_key(&key) && !self.test_attempts.contains_key(&key),
            "invalid_launch"
        );
        self.test_attempts.insert(key, attempt.into());
        Ok(())
    }

    pub(crate) fn read(&self, path: &str) -> Result<&str> {
        validate_path(path)?;
        Ok(self.snapshot.get(path).context("missing_blob")?)
    }

    pub(crate) fn propose(&mut self, patch: Patch) -> Result<String> {
        let contents = self.read(&patch.path)?;
        ensure!(self.patches.is_empty(), "overlay_already_proposed");
        ensure!(
            !patch.before.is_empty()
                && patch.before != patch.after
                && patch.before.len() <= CHANGE_LIMIT
                && patch.after.len() <= CHANGE_LIMIT
                && !patch.after.contains('\0')
                && contents.contains(&patch.before)
                && contents.find(&patch.before) == contents.rfind(&patch.before)
                && contents.len() - patch.before.len() + patch.after.len() <= FILE_LIMIT,
            "invalid_patch"
        );
        let reference = digest(&(&self.scope, &self.base, &patch))?;
        self.patches.push(patch);
        Ok(reference)
    }

    pub(crate) fn request(&mut self, recipe: &str) -> Result<String> {
        ensure!(!self.patches.is_empty(), "missing_patch");
        let key = digest(&(&self.scope, recipe, &self.base, &self.patches))?;
        self.requests
            .entry(key.clone())
            .or_insert_with(|| recipe.to_owned());
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changes_are_bounded_private_and_unambiguous() -> Result<()> {
        for invalid in [
            "/etc/passwd",
            "a//b",
            "a/../b",
            "./a",
            "a/.git/config",
            "a%2fb",
            "a\\b",
            "a/",
        ] {
            assert!(validate_path(invalid).is_err());
        }
        let mut workspace = Workspace::new(
            &crate::environment::demo_binding(),
            BTreeMap::from([("a".into(), "aaa!".into())]),
        )?;
        let mut patch = Patch {
            path: "a".into(),
            before: "a".into(),
            after: "b".into(),
        };
        assert!(workspace.propose(patch.clone()).is_err());
        patch.before = "aa".into();
        assert!(workspace.propose(patch.clone()).is_err());
        patch.before = "!".into();
        workspace.propose(patch.clone())?;
        assert_eq!(workspace.read("a")?, "aaa!");
        assert!(workspace.propose(patch).is_err());
        assert_eq!(workspace.request("recipe")?, workspace.request("recipe")?);
        assert_eq!(workspace.inbox_len(), 1);
        Ok(())
    }
}
