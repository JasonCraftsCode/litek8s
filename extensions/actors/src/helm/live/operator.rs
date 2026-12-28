//! Only this module handles raw Helm storage on a Kubernetes connection.
//! No release inventory, arbitrary URI, live Helm CLI or create capability.
use super::*;
use std::io::Write;
use std::process::{Command, Stdio};

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Renderer {
    pub binary: PathBuf,
    pub sha256: String,
    pub helper: PathBuf,
}

impl Renderer {
    pub(super) fn plan(&self, scope: &Scope, records: &Value, action: Value) -> Result<Value> {
        ensure!(
            self.binary.is_absolute() && self.helper.is_absolute(),
            "absolute planner paths required"
        );
        let bytes = serde_json::to_vec(
            &json!({"binary":self.binary,"sha256":self.sha256,"namespace":scope.namespace,
            "release":scope.target.release,"records":records,"action":action}),
        )?;
        ensure!(bytes.len() <= MAX, "oversized release");
        let mut child = Command::new("python3")
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin")
            .args(["-I", "-B"])
            .arg(&self.helper)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child
            .stdin
            .take()
            .context("missing private pipe")?
            .write_all(&bytes);
        let out = child.wait_with_output()?;
        input?;
        ensure!(
            out.status.success() && out.stdout.len() <= MAX,
            "private rendering refused"
        );
        Ok(crate::api::parse_object(&out.stdout)?)
    }
}

pub(super) fn slot(release: &str, i: u64) -> String {
    format!("sh.helm.release.v1.{release}.v{i}")
}

#[derive(PartialEq)]
pub(super) struct Snapshot {
    // Occupied records are never returned in a response or an audit event.
    records: Value,
    reserved: Value,
}
impl Snapshot {
    fn revision(&self) -> u64 {
        SLOTS - self.reserved.as_object().unwrap().len() as u64
    }
    fn object(&self, name: &str) -> Result<&Value> {
        self.records
            .get(name)
            .or_else(|| self.reserved.get(name))
            .context("unknown object")
    }
}

pub(super) struct Plan {
    before: Snapshot,
    after: Value,
    fence: String,
    action: Action,
}

impl<A: Api> Operator<A> {
    fn path(&self, name: &str) -> String {
        let kind = if name == self.scope.setting() {
            "configmaps"
        } else {
            "secrets"
        };
        format!("/api/v1/namespaces/{}/{kind}/{name}", self.scope.namespace)
    }

    fn identities(&self) -> Result<()> {
        let s = &self.scope;
        for (ns, uid) in [
            ("kube-system", &s.target.cluster_uid),
            (&s.namespace, &s.target.namespace_uid),
            (&s.runner_namespace, &s.runner_namespace_uid),
        ] {
            let value = self.api.get(&format!("/api/v1/namespaces/{ns}"))?;
            ensure!(
                value["metadata"]["uid"] == *uid
                    && value["metadata"]["name"] == ns
                    && value["metadata"]["deletionTimestamp"].is_null()
                    && value["status"]["phase"] == "Active",
                "namespace continuity lost"
            );
        }
        Ok(())
    }

    fn snapshot(&self, target: &Installation) -> Result<Snapshot> {
        ensure!(target == &self.scope.target, "unavailable");
        self.identities()?;
        let mut records = json!({});
        let mut reserved = json!({});
        let cm = self.scope.setting();
        records[&cm] = self.api.get(&self.path(&cm))?;
        let mut total = serde_json::to_vec(&records)?.len();
        for i in 1..=SLOTS {
            let key = slot(&target.release, i);
            let obj = self.api.get(&self.path(&key))?;
            total += serde_json::to_vec(&obj)?.len();
            ensure!(total <= MAX, "oversized release");
            let meta = &obj["metadata"];
            ensure!(
                meta["name"] == key
                    && meta["namespace"] == self.scope.namespace
                    && obj["type"] == "helm.sh/release.v1"
                    && obj["kind"] == "Secret"
                    && meta["deletionTimestamp"].is_null()
                    && meta["ownerReferences"].is_null()
                    && meta["finalizers"].is_null()
                    && !resource(&obj, "uid")?.is_empty()
                    && !resource(&obj, "resourceVersion")?.is_empty(),
                "invalid slot"
            );
            if obj["data"].is_null() || obj["data"] == json!({}) {
                ensure!(
                    i > 1
                        && meta["labels"].is_null()
                        && meta["annotations"].is_null()
                        && obj["immutable"].is_null(),
                    "invalid reserve"
                );
                reserved[key] = obj;
            } else {
                ensure!(reserved == json!({}), "discontinuous release");
                records[key] = obj;
            }
        }
        let id = format!(
            "{}.{}",
            resource(&records[slot(&target.release, 1)], "uid")?,
            resource(&records[cm], "uid")?
        );
        ensure!(id == target.installation_uid, "installation replaced");
        Ok(Snapshot { records, reserved })
    }

    fn inspect(&self, target: &Installation) -> Result<Observation> {
        let valid_until = now() + 30;
        let s = self.snapshot(target)?;
        let verified = self
            .renderer
            .plan(&self.scope, &s.records, json!("observe"))?;
        ensure!(
            verified["revision"] == s.revision() && now() < valid_until,
            "stale observation"
        );
        Ok(Observation {
            target: target.clone(),
            revision: s.revision(),
            health: Health::Healthy,
            continuity_verified: true,
            valid_until,
        })
    }

    fn render(&self, change: &Change) -> Result<Impact> {
        self.plan.replace(None);
        let fence = self.fence()?;
        let approval = self.handoff.as_ref().context("handoff required")?;
        ensure!(
            approval.fence == fence
                && approval.target == change.target
                && approval.revision == change.grant_revision,
            "lost handoff"
        );
        let before = self.snapshot(&change.target)?;
        ensure!(
            before.revision() == change.expected_revision,
            "stale revision"
        );
        let after = self.renderer.plan(
            &self.scope,
            &before.records,
            serde_json::to_value(&change.action)?,
        )?;
        ensure!(
            after["revision"] == change.expected_revision && now() < approval.exp,
            "stale rendering"
        );
        // Include the exact live objects and reserved UIDs/RVs. Helm's
        // generated time stamps never enter a stable approval fingerprint.
        let rendered_digest = digest(&(
            &fence,
            &before.records,
            &before.reserved,
            &after["rendered"],
            &change.action,
        ))?;
        self.plan.replace(Some(Plan {
            before,
            after,
            fence,
            action: change.action.clone(),
        }));
        Ok(Impact {
            resources: vec![Resource {
                kind: "ConfigMap".into(),
                name: self.scope.setting(),
                namespace_uid: Some(change.target.namespace_uid.clone()),
                installation_uid: change.target.installation_uid.clone(),
                shared: false,
                hook: false,
                creating: false,
            }],
            rendered_digest,
            exclusive_handoff: true,
            complete_and_enforceable: true,
            create_admission: false,
            valid_until: approval.exp,
        })
    }

    fn write(&self, old: &Value, new: Option<&Value>, plan: &Plan, until: u64) -> Result<Value> {
        let name = resource(old, "name")?;
        let path = self.path(&name);
        self.identities()?;
        ensure!(
            self.fence()? == plan.fence && self.api.get(&path)? == *old && now() < until,
            "dispatch fence lost"
        );
        let uid = resource(old, "uid")?;
        let rv = resource(old, "resourceVersion")?;
        if let Some(next) = new {
            let mut obj = old.clone();
            // Preserve UID, resourceVersion and all server-owned metadata.
            obj["data"] = next["data"].clone();
            if old["kind"] == "Secret" {
                obj["metadata"]["labels"] = next["metadata"]["labels"].clone();
            }
            let result = self
                .api
                .call(Method::PUT, &path, Some(&obj))?
                .context("missing update result")?;
            ensure!(
                result["metadata"]["uid"] == uid
                    && result["metadata"]["name"] == name
                    && result["metadata"]["namespace"] == self.scope.namespace
                    && result["metadata"]["labels"] == obj["metadata"]["labels"]
                    && result["data"] == obj["data"]
                    && result["kind"] == obj["kind"]
                    && resource(&result, "resourceVersion")? != rv,
                "unexpected update"
            );
            Ok(result)
        } else {
            let options = json!({"apiVersion":"v1","kind":"DeleteOptions","preconditions":{"uid":uid,"resourceVersion":rv},"propagationPolicy":"Background"});
            self.api
                .call(Method::DELETE, &path, Some(&options))?
                .context("missing deletion result")?;
            ensure!(
                self.api.call(Method::GET, &path, None)?.is_none(),
                "deletion unconfirmed"
            );
            Ok(Value::Null)
        }
    }

    pub(super) fn apply(&self, change: &Change, until: u64) -> Result<Outcome> {
        let p = self.plan.take().context("no approved plan")?;
        ensure!(
            p.action == change.action
                && self.snapshot(&change.target)? == p.before
                && p.before.revision() == change.expected_revision,
            "stale plan"
        );
        let old = &p.before;
        let cm = self.scope.setting();
        let release = &change.target.release;
        if p.action == Action::Uninstall {
            self.write(old.object(&cm)?, None, &p, until)?;
            // Keep the installation anchor until all other deletes succeeded.
            for i in (1..=old.revision()).rev() {
                self.write(old.object(&slot(release, i))?, None, &p, until)?;
            }
            return Ok(Outcome::Uninstalled);
        }
        let revision = old.revision() + 1;
        let key = slot(release, revision);
        let new = &p.after["records"];
        let pending = self.write(old.object(&key)?, Some(&p.after["pending"]), &p, until)?;
        if old.records[&cm]["data"] != new[&cm]["data"] {
            self.write(old.object(&cm)?, Some(&new[&cm]), &p, until)?;
        }
        for i in 1..revision {
            let name = slot(release, i);
            if old.records[&name]["data"] != new[&name]["data"]
                || old.records[&name]["metadata"]["labels"] != new[&name]["metadata"]["labels"]
            {
                self.write(old.object(&name)?, Some(&new[&name]), &p, until)?;
            }
        }
        self.write(&pending, Some(&new[&key]), &p, until)?;
        let observed = self.inspect(&change.target)?;
        ensure!(observed.revision == revision, "unconfirmed revision");
        Ok(Outcome::Applied { revision })
    }
}

impl<A: Api> Evidence for Operator<A> {
    fn observe(&self, target: &Installation) -> Option<Observation> {
        self.inspect(target).ok()
    }
    fn accepted_owner(&self, g: &Grant, now: u64) -> bool {
        self.handoff.as_ref().is_some_and(|h| {
            h.exp > now
                && h.target == g.target
                && h.owner == g.owner
                && h.tenant == g.tenant
                && h.revision == g.revision
                && self.fence().is_ok_and(|f| f == h.fence)
        })
    }
    fn read_until(&self, peer: &Peer, g: &Grant, now: u64) -> Option<u64> {
        let a = self.authority.as_ref()?;
        (a.peer() == *peer
            && a.exp > now
            && a.tenant == g.tenant
            && a.target == g.target
            && a.grant_revision == g.revision)
            .then_some(a.exp)
    }
    fn impact(&self, c: &Change) -> Option<Impact> {
        self.render(c).ok()
    }
    fn approval(&self, peer: &Peer, g: &Grant, c: &Change, d: &str, now: u64) -> Option<Approval> {
        let exp = self.read_until(peer, g, now)?;
        let a = self.authority.as_ref()?;
        let Request::Dispatch {
            change,
            approval_id,
            digest,
        } = &a.request
        else {
            return None;
        };
        (c == change && digest == d).then(|| Approval {
            id: approval_id.clone(),
            digest: d.to_owned(),
            expires_at: exp,
        })
    }
}
