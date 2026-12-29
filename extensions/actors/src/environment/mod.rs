//! Actor environment planning. The reviewed plan is also the runner's comparison
//! target. Never accept an observed plan, host proof or policy revision from a worker.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub mod offline;
pub mod state;

pub(crate) fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_jcs::to_vec(value)?)
    ))
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum Profile {
    Action,
    Review,
    Test,
    Plugin,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Runtime {
    RestrictedOci,
    DedicatedMicrovm,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub cpu: u32,
    #[serde(rename = "memoryMiB")]
    pub memory_mib: u32,
    #[serde(rename = "scratchMiB")]
    pub scratch_mib: u32,
    pub processes: u32,
    pub seconds: u32,
    pub output_bytes: u32,
    pub maximum_micros: u64,
}

/// Closed request type. The caller may narrow the tools but cannot supply a
/// template, an image, a host assurance claim or a destination.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub profile: Profile,
    pub harness: Option<String>,
    pub tools: Option<Vec<String>>,
}

/// Resolved references supplied by the coordinator, never by an MCP caller.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Binding {
    pub tenant: String,
    pub actor: String,
    pub owner: String,
    pub grant_revision: u64,
    pub policy_revision: u64,
    pub budget: String,
    pub run: String,
    pub attempt: String,
    pub generation: u64,
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub binding: Binding,
    pub profile: Profile,
    pub environment: String,
    pub harness: Option<String>,
    pub image: String,
    pub inventory: Vec<String>,
    pub inputs: BTreeMap<String, String>,
    pub launch: Vec<String>,
    pub arbitrary_code: bool,
    pub shell_tool: bool,
    pub writable: Vec<String>,
    pub network: String,
    pub mcp_tools: Vec<String>,
    pub catalog_digest: Option<String>,
    pub model: Option<String>,
    pub exports: Vec<String>,
    pub limits: Limits,
    pub required_runtime: Runtime,
}

fn names(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

impl Plan {
    /// Build a synthetic catalog revision. The references below describe
    /// rehearsal content, never production image attestations.
    pub(crate) fn rehearsal(selection: Selection, binding: Binding) -> Result<Self> {
        let profile = selection.profile;
        let arbitrary = matches!(profile, Profile::Test | Profile::Plugin);
        let (revision, worker, mut inventory, launch, tools, exports) = match profile {
            Profile::Action => (
                "inventory@1",
                None,
                names(&["inventory-client"]),
                names(&["inventory-client"]),
                vec![],
                names(&["operation-status"]),
            ),
            Profile::Review => (
                "review@19",
                Some("goose@1"),
                names(&["worker", "trust-roots"]),
                names(&["worker"]),
                names(&["read_file", "propose_patch", "request_test"]),
                names(&["bounded-patch", "request"]),
            ),
            Profile::Test => (
                "rust-test@3",
                Some("recipe@1"),
                names(&[
                    "rustc", "rustdoc", "cargo", "linker", "libstd", "libc", "headers",
                ]),
                names(&["cargo", "test", "--frozen"]),
                vec![],
                names(&["bounded-test-report"]),
            ),
            Profile::Plugin => (
                "plugin@1",
                Some("plugin@1"),
                names(&["plugin"]),
                names(&["plugin"]),
                vec![],
                names(&["bounded-result"]),
            ),
        };
        let mut harness = worker.map(String::from);
        if let Some(selected) = selection.harness {
            ensure!(
                profile == Profile::Review
                    && matches!(selected.as_str(), "goose@1" | "pi@1" | "rig@1")
                    || harness.as_ref() == Some(&selected),
                "unapproved_harness"
            );
            harness = Some(selected);
        }
        if profile == Profile::Review {
            let driver = crate::harness::worker::Driver::resolve(
                harness.as_deref().context("missing_adapter")?,
            )?;
            inventory.push(driver.inventory().to_owned());
        }
        let mut mcp_tools = tools;
        if let Some(requested) = selection.tools {
            ensure!(
                requested.iter().collect::<BTreeSet<_>>().len() == requested.len()
                    && requested.iter().all(|name| mcp_tools.contains(name)),
                "unapproved_tool"
            );
            mcp_tools.retain(|name| requested.contains(name));
        }
        let image = digest(&("scripted", revision, &harness, &inventory))?;
        let mut inputs = BTreeMap::new();
        if profile == Profile::Test {
            for (key, reference) in [
                ("source", "source@42"),
                ("patch", "patch@6"),
                ("vendor", "vendor@9"),
            ] {
                inputs.insert(key.to_string(), digest(&reference)?);
            }
        }
        let large = profile == Profile::Test;
        Ok(Self {
            binding,
            profile,
            environment: revision.to_owned(),
            harness,
            inventory,
            image,
            inputs,
            launch,
            arbitrary_code: arbitrary,
            shell_tool: false,
            writable: if large {
                names(&["scratch", "target"])
            } else {
                names(&["scratch"])
            },
            network: if arbitrary { "none" } else { "gateway-only" }.to_owned(),
            mcp_tools,
            catalog_digest: None,
            model: (profile == Profile::Review).then(|| "code-review".to_owned()),
            exports,
            limits: Limits {
                cpu: if large { 2 } else { 1 },
                memory_mib: if large { 2048 } else { 256 },
                scratch_mib: if large { 4096 } else { 64 },
                seconds: 300,
                processes: if large { 256 } else { 8 },
                output_bytes: 65536,
                maximum_micros: 100,
            },
            required_runtime: if arbitrary {
                Runtime::DedicatedMicrovm
            } else {
                Runtime::RestrictedOci
            },
        })
    }

    pub fn digest(&self) -> Result<String> {
        digest(self)
    }

    /// Compare trusted, current host evidence with the approved plan. No
    /// effects are performed by this function, even on success.
    pub fn differences(&self, observed: &Observation, now: i64) -> Result<Vec<&'static str>> {
        let mut differences = vec![];
        let vm = self.required_runtime == Runtime::DedicatedMicrovm;
        let checks = [
            (self.binding.expires_at > now, "lease_expired"),
            (
                observed.valid_until > now
                    && observed.observed_at <= now
                    && observed.observed_at >= now.saturating_sub(30),
                "stale_observation",
            ),
            (
                observed.approved_digest == self.digest()?,
                "approval_changed",
            ),
            (
                observed.effective.binding == self.binding,
                "identity_or_grant_changed",
            ),
            (
                observed.effective.image == self.image && observed.trusted_artifact,
                "image_unverified",
            ),
            (observed.effective.inputs == self.inputs, "inputs_changed"),
            (
                observed.effective.limits == self.limits && observed.quotas_enforced,
                "limits_changed",
            ),
            (
                observed.effective.network == self.network && observed.egress_enforced,
                "egress_unverified",
            ),
            (observed.effective == *self, "effective_plan_changed"),
            (
                observed.private_scratch && observed.mounts_verified,
                "mounts_unverified",
            ),
            (observed.no_ambient_credentials, "unexpected_credentials"),
            (
                observed.lease_enforced && observed.kernel_controls,
                "host_controls_unverified",
            ),
            (
                if vm {
                    self.arbitrary_code && self.network == "none"
                } else {
                    !self.arbitrary_code && observed.no_code_execution
                },
                "execution_boundary_unverified",
            ),
            (
                !vm || observed.tap_denied_or_absent,
                "vm_tap_policy_unverified",
            ),
            (
                !vm || observed.dedicated_boot
                    && !observed.boot_id.is_empty()
                    && observed.supervisor_bound,
                "vm_boot_unverified",
            ),
        ];
        for (ok, reason) in checks {
            if !ok {
                differences.push(reason);
            }
        }
        Ok(differences)
    }
}

#[derive(Clone, Debug)]
pub struct Observation {
    pub effective: Plan,
    pub approved_digest: String,
    pub observed_at: i64,
    pub valid_until: i64,
    pub trusted_artifact: bool,
    pub quotas_enforced: bool,
    pub egress_enforced: bool,
    pub private_scratch: bool,
    pub mounts_verified: bool,
    pub no_ambient_credentials: bool,
    pub lease_enforced: bool,
    pub kernel_controls: bool,
    pub no_code_execution: bool,
    pub tap_denied_or_absent: bool,
    pub dedicated_boot: bool,
    pub boot_id: String,
    pub supervisor_bound: bool,
}

pub(crate) fn demo_binding() -> Binding {
    Binding {
        tenant: "shop-8".into(),
        actor: "agent/support".into(),
        owner: "user/mira".into(),
        grant_revision: 27,
        policy_revision: 27,
        budget: "account/shop-8".into(),
        run: "development".into(),
        attempt: "review-8".into(),
        generation: 3,
        expires_at: 1_798_409_100,
    }
}

/// Only synthetic profiles are installed. A preview cannot attest host
/// controls or authorize an execution request.
pub fn preview(input: &Value) -> Result<Value> {
    let selection: Selection =
        serde_json::from_value(input.clone()).context("invalid environment selection")?;
    let plan = Plan::rehearsal(selection, demo_binding())?;
    let reason = match plan.profile {
        Profile::Test | Profile::Plugin => "vm_tap_policy_unverified",
        Profile::Review => "harness_image_unqualified",
        Profile::Action => "worker_guard_unverified",
    };
    let mut result = serde_json::to_value(&plan)?;
    // No example tenant, actor or authorities in a caller's preview.
    result.as_object_mut().unwrap().remove("binding");
    result["decision"] = json!("unavailable");
    result["reason"] = json!(reason);
    result["source"] = json!("synthetic-catalog");
    result["interactiveShell"] = json!(false);
    Ok(result)
}

impl Observation {
    /// Scripted host for the deterministic offline trial only. Never accept
    /// these observations from a caller or connect the trial to a real host.
    pub(crate) fn scripted(plan: &Plan, now: i64) -> Result<Self> {
        Ok(Self {
            effective: plan.clone(),
            approved_digest: plan.digest()?,
            observed_at: now,
            valid_until: now + 30,
            trusted_artifact: true,
            quotas_enforced: true,
            egress_enforced: true,
            private_scratch: true,
            mounts_verified: true,
            no_ambient_credentials: true,
            lease_enforced: true,
            kernel_controls: true,
            no_code_execution: !plan.arbitrary_code,
            tap_denied_or_absent: true,
            dedicated_boot: plan.required_runtime == Runtime::DedicatedMicrovm,
            boot_id: digest(&("scripted-boot", &plan.binding))?,
            supervisor_bound: true,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_profile_downgrade_or_arbitrary_templates() {
        for (profile, runtime) in [
            ("action", "restricted-oci"),
            ("review", "restricted-oci"),
            ("test", "dedicated-microvm"),
            ("plugin", "dedicated-microvm"),
        ] {
            let plan = preview(&json!({"profile":profile})).unwrap();
            assert_eq!(plan["requiredRuntime"], runtime);
            assert_eq!(plan["decision"], "unavailable");
            assert!(plan.get("binding").is_none());
        }
        let test = preview(&json!({"profile":"test"})).unwrap();
        assert_eq!(test["launch"], json!(["cargo", "test", "--frozen"]));
        assert_eq!(test["network"], "none");
        assert_eq!(test["reason"], "vm_tap_policy_unverified");
        assert!(preview(&json!({"profile":"review","hostPath":"/"})).is_err());
        assert!(preview(&json!({"profile":"review","tools":["shell"]})).is_err());
        assert!(preview(&json!({"profile":"test","harness":"pi@1"})).is_err());
        assert_eq!(
            preview(&json!({"profile":"review","tools":[]})).unwrap()["mcpTools"],
            json!([])
        );
    }

    #[test]
    fn changing_inputs_runtime_or_lease_blocks_release() -> Result<()> {
        let plan = Plan::rehearsal(
            Selection {
                profile: Profile::Test,
                harness: None,
                tools: None,
            },
            demo_binding(),
        )?;
        let now = plan.binding.expires_at - 300;
        let valid = Observation::scripted(&plan, now)?;
        assert!(plan.differences(&valid, now)?.is_empty());
        assert!(!plan.differences(&valid, now + 30)?.is_empty());
        let mut observed = valid.clone();
        observed.tap_denied_or_absent = false;
        assert_eq!(
            plan.differences(&observed, now)?,
            vec!["vm_tap_policy_unverified"]
        );
        let mut observed = valid.clone();
        observed
            .effective
            .inputs
            .insert("patch".into(), "other".into());
        observed.effective.binding.grant_revision += 1;
        observed.effective.limits.seconds += 1;
        observed.effective.network = "gateway".into();
        observed.effective.image.push_str("other");
        let reasons = plan.differences(&observed, now)?;
        for reason in [
            "inputs_changed",
            "identity_or_grant_changed",
            "limits_changed",
            "image_unverified",
            "egress_unverified",
        ] {
            assert!(reasons.contains(&reason));
        }
        Ok(())
    }
}
