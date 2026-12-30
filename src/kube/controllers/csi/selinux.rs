//! Reconcile SELinux warnings with the same bound claim and Pod snapshot
//! used for CSI publication. The controller cannot assume node policy defaults.
use super::*;
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Consumer {
    uid: String,
    namespace: String,
    name: String,
    label: [String; 4],
}

impl Consumer {
    fn policy(&self) -> &'static str {
        if self.label.iter().all(String::is_empty) {
            "Recursive"
        } else {
            "MountOption"
        }
    }

    fn value(&self, property: &str) -> String {
        if property == "SELinuxChangePolicy" {
            self.policy().into()
        } else if self.policy() == "Recursive" {
            String::new()
        } else {
            self.label.join(":")
        }
    }

    fn conflicts(&self, other: &Self) -> bool {
        self.label
            .iter()
            .zip(&other.label)
            .enumerate()
            .any(|(i, (a, b))| a != b && (i == 3 || (!a.is_empty() && !b.is_empty())))
    }
}

fn consumer(pod: &Value, claim: &str) -> Result<Option<Consumer>, ()> {
    let spec = &pod["spec"];
    let mut labels = BTreeSet::new();
    let mut mounted = false;
    for volume in spec["volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| claim_name(pod, v).as_deref() == Some(claim))
    {
        for c in ["initContainers", "containers", "ephemeralContainers"]
            .into_iter()
            .flat_map(|field| spec[field].as_array().into_iter().flatten())
        {
            if !c["volumeMounts"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|m| m["name"] == volume["name"])
            {
                continue;
            }
            mounted = true;
            let options = c
                .pointer("/securityContext/seLinuxOptions")
                .filter(|v| !v.is_null())
                .unwrap_or(&spec["securityContext"]["seLinuxOptions"]);
            if !options.is_null() {
                labels.insert(
                    ["user", "role", "type", "level"]
                        .map(|key| options[key].as_str().unwrap_or_default().to_owned()),
                );
            }
        }
    }
    if !mounted {
        return Ok(None);
    }
    if labels.len() > 1 {
        return Err(());
    }
    let label = if spec["securityContext"]["seLinuxChangePolicy"] == "Recursive" {
        Default::default()
    } else {
        labels.pop_first().unwrap_or_default()
    };
    let (namespace, name) = util::ns_name(pod);
    Ok(Some(Consumer {
        uid: util::uid(pod),
        namespace,
        name,
        label,
    }))
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Conflict(Consumer, Consumer, &'static str);

fn conflicts(consumers: &[Consumer]) -> BTreeSet<Conflict> {
    let mut result = BTreeSet::new();
    // Shared read-only volumes can have many identical consumers.
    if consumers
        .windows(2)
        .all(|pair| pair[0].label == pair[1].label)
    {
        return result;
    }
    for (i, a) in consumers.iter().enumerate() {
        for b in &consumers[..i] {
            for (different, property) in [
                (a.policy() != b.policy(), "SELinuxChangePolicy"),
                (a.conflicts(b), "SELinuxLabel"),
            ] {
                if different {
                    result.insert(Conflict(a.clone(), b.clone(), property));
                    result.insert(Conflict(b.clone(), a.clone(), property));
                }
            }
        }
    }
    result
}

#[derive(Default)]
struct VolumeWarnings {
    conflicts: BTreeSet<Conflict>,
    multiple: BTreeSet<String>,
}

#[derive(Default)]
pub(crate) struct Warnings(Mutex<BTreeMap<String, VolumeWarnings>>);

impl Warnings {
    pub(super) fn clear(&self, pv: &str) {
        self.0.lock().unwrap().remove(pv);
    }

    pub(super) fn reconcile(&self, api: &ApiState, pv: &str, claim: &str, pods: &[Value]) {
        let mut users = Vec::new();
        let mut multiple = BTreeSet::new();
        for pod in pods.iter().filter(|p| util::is_active(p)) {
            match consumer(pod, claim) {
                Ok(Some(user)) => users.push(user),
                Ok(None) => (),
                Err(()) => {
                    multiple.insert(util::uid(pod));
                }
            }
        }
        let next = conflicts(&users);
        let (added, invalid) = {
            let mut volumes = self.0.lock().unwrap();
            if next.is_empty() && multiple.is_empty() {
                volumes.remove(pv);
                return;
            }
            let current = volumes.entry(pv.to_owned()).or_default();
            let added = next
                .difference(&current.conflicts)
                .cloned()
                .collect::<Vec<_>>();
            let invalid = multiple
                .difference(&current.multiple)
                .cloned()
                .collect::<Vec<_>>();
            *current = VolumeWarnings {
                conflicts: next,
                multiple,
            };
            (added, invalid)
        };
        for uid in invalid {
            if let Some(pod) = pods.iter().find(|pod| s(pod, "/metadata/uid") == uid) {
                let message = format!(
                    "Claim {claim:?} is mounted with different SELinux labels inside this pod"
                );
                util::record_event_counted(
                    api,
                    pod,
                    "Warning",
                    "MultipleSELinuxLabels",
                    &message,
                    "selinux-warning-controller",
                );
            }
        }
        for Conflict(a, b, property) in added {
            let Some(pod) = pods.iter().find(|pod| s(pod, "/metadata/uid") == a.uid) else {
                continue;
            };
            let message = format!(
                "{property} {:?} conflicts with pod {} that uses the same volume as this pod with {property} {:?}. If both pods land on the same node, only one of them may access the volume.",
                a.value(property),
                b.name,
                b.value(property)
            );
            util::record_event_counted(
                api,
                pod,
                "Normal",
                &format!("{property}Conflict"),
                &message,
                "selinux-warning-controller",
            );
        }
    }

    pub(crate) fn render(&self, out: &mut String) {
        let volumes = self.0.lock().unwrap();
        if volumes.is_empty() {
            return;
        }
        out.push_str("# TYPE selinux_warning_controller_selinux_volume_conflict gauge\n");
        for Conflict(a, b, property) in volumes
            .values()
            .flat_map(|v| &v.conflicts)
            .collect::<BTreeSet<_>>()
        {
            let mut labels = vec![
                (
                    "__name__".into(),
                    "selinux_warning_controller_selinux_volume_conflict".into(),
                ),
                ("property".into(), property.to_string()),
            ];
            for (n, c) in [(1, a), (2, b)] {
                labels.push((format!("pod{n}_namespace"), c.namespace.clone()));
                labels.push((format!("pod{n}_name"), c.name.clone()));
                labels.push((format!("pod{n}_value"), c.value(property)));
            }
            crate::obs::expo::write_sample(out, &labels, 1., None);
        }
    }
}

#[test]
fn selinux_conflict_uses_only_known_fields_and_reports_both_consumers() {
    let pod = |uid: &str, opts: Value| {
        json!({"metadata":{"namespace":"ns","name":uid,"uid":uid},
        "spec":{"volumes":[{"name":"v","persistentVolumeClaim":{"claimName":"claim"}}],
        "initContainers":[{"securityContext":{"seLinuxOptions":opts},"volumeMounts":[{"name":"v"}]}]}})
    };
    let a = consumer(
        &pod("a", json!({"type":"container_t","level":"s0:c1,c2"})),
        "claim",
    )
    .unwrap()
    .unwrap();
    let mut b = pod("b", json!({"level":"s0:c1,c2"}));
    assert!(conflicts(&[a.clone(), consumer(&b, "claim").unwrap().unwrap()]).is_empty());
    b["spec"]["initContainers"][0]["securityContext"]["seLinuxOptions"]["level"] =
        json!("s0:c3,c4");
    assert_eq!(
        conflicts(&[a.clone(), consumer(&b, "claim").unwrap().unwrap()]).len(),
        2
    );
    b["spec"]["securityContext"] = json!({"seLinuxChangePolicy":"Recursive"});
    assert_eq!(
        conflicts(&[a, consumer(&b, "claim").unwrap().unwrap()]).len(),
        4
    );
    assert!(consumer(&b, "other").unwrap().is_none());
}
