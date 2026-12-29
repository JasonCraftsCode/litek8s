//! Withdraw stale DRA inventory only after observed plugin removal.
use super::*;
use crate::kube::{
    controllers::dra::GROUP,
    store::{ObjectKey, resource_version},
};
use tokio::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Inventory {
    registered: BTreeSet<String>,
    // Slice name -> (driver, original resourceVersion, deadline).
    missing: BTreeMap<String, (String, u64, Instant)>,
}

impl Inventory {
    pub(super) fn observe(
        &mut self,
        api: &ApiState,
        node: &str,
        uid: &str,
        drivers: Vec<String>,
        now: Instant,
    ) -> Result<()> {
        anyhow::ensure!(
            drivers.len() <= super::super::dra::MAX_SOCKETS
                && drivers
                    .iter()
                    .all(|name| !name.is_empty() && name.len() <= 253),
            "invalid DRA driver inventory"
        );
        let current = drivers.into_iter().collect::<BTreeSet<_>>();
        self.missing
            .retain(|_, (driver, ..)| !current.contains(driver));
        let previous = std::mem::replace(&mut self.registered, current);
        if previous.is_subset(&self.registered) {
            return Ok(());
        }
        // Like kubelet, allow a plugin 30s to restart. Scope the work to
        // slices we saw at deregistration, never a replacement's inventory.
        for slice in api.store().list(GROUP, "resourceslices", None).0 {
            let driver = util::s(&slice, "/spec/driver");
            if previous.contains(driver)
                && !self.registered.contains(driver)
                && slice["spec"]["nodeName"] == node
                && !util::is_deleting(&slice)
                && slice["metadata"]["ownerReferences"]
                    .as_array()
                    .is_some_and(|owners| {
                        owners.iter().any(|owner| {
                            owner["apiVersion"] == "v1"
                                && owner["kind"] == "Node"
                                && owner["controller"] == true
                                && owner["name"] == node
                                && owner["uid"] == uid
                        })
                    })
                && let Some(rv) = resource_version(&slice)
            {
                self.missing.insert(
                    util::name(&slice),
                    (driver.to_owned(), rv, now + Duration::from_secs(30)),
                );
            }
        }
        Ok(())
    }

    pub(super) fn expire(
        &mut self,
        api: &ApiState,
        node: &str,
        uid: &str,
        credential: &CommitFence,
        now: Instant,
    ) {
        // A session ending drops all pending removals. Bound work on the
        // heartbeat path and retry failed admission or writes on a later tick.
        let mut budget = 16;
        self.missing.retain(|name, (_, rv, due)| {
            if now < *due || budget == 0 {
                return true;
            }
            let Some(slice) = api.get_object(GROUP, "resourceslices", "", name) else {
                return false;
            };
            if resource_version(&slice) != Some(*rv) {
                return false;
            }
            let Some(mut fence) = session_fence(api, node, Some(uid), credential) else {
                return false;
            };
            if fence.guard.is_none() {
                let Some(current) = current_node(api, node, uid) else {
                    return false;
                };
                let Some(rv) = resource_version(&current) else {
                    return false;
                };
                fence.guards.push(RevisionGuard {
                    key: ObjectKey::new("", "nodes", "", node),
                    rv,
                });
            }
            budget -= 1;
            if let Err(error) = api.delete_worker_slice(&slice, fence) {
                tracing::warn!(%error, %node, %name, "DRA slice cleanup failed");
                *due = now + Duration::from_secs(10);
                return true;
            }
            false
        });
    }
}

#[test]
fn dra_deregistration_expires_only_unchanged_node_owned_slices() -> Result<()> {
    let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
    api.store()
        .create(
            ObjectKey::new("", "nodes", "", "a"),
            json!({"metadata":{"name":"a","uid":"current"}}),
        )
        .unwrap();
    let key = |name| ObjectKey::new(GROUP, "resourceslices", "", name);
    let mut report = Inventory::default();
    let start = Instant::now();
    let later = start + Duration::from_secs(30);
    let present = vec!["gpu.example".to_owned()];
    for (name, node, uid, driver) in [
        ("removed", "a", "current", "gpu.example"),
        ("other", "a", "current", "other.example"),
        ("remote", "b", "current", "gpu.example"),
        ("old", "a", "old", "gpu.example"),
        ("replaced", "a", "current", "gpu.example"),
        ("held", "a", "current", "gpu.example"),
    ] {
        let mut slice = json!({"apiVersion":"resource.k8s.io/v1","kind":"ResourceSlice",
            "metadata":{"name":name,"uid":name,"ownerReferences":[{
                "apiVersion":"v1","kind":"Node","name":"a","uid":uid,"controller":true}]},
            "spec":{"nodeName":node,"driver":driver}});
        if name == "held" {
            slice["metadata"]["finalizers"] = json!(["test.example/hold"]);
        }
        api.store().create(key(name), slice).unwrap();
    }
    let exists = |name| api.store().get(&key(name)).is_some();
    let tick = |report: &mut Inventory, time| {
        report.expire(&api, "a", "current", &Default::default(), time)
    };
    report.observe(&api, "a", "current", vec![], start)?;
    tick(&mut report, later);
    assert!(exists("removed"));
    report.observe(&api, "a", "current", present.clone(), later)?;
    report.observe(&api, "a", "current", vec![], later)?;
    report.observe(
        &api,
        "a",
        "current",
        present,
        later + Duration::from_secs(29),
    )?;
    let restart = later + Duration::from_secs(31);
    tick(&mut report, restart);
    assert!(exists("removed"));
    report.observe(&api, "a", "current", vec![], restart)?;
    let mut replacement = api.store().delete(&key("replaced"), None).unwrap();
    replacement["metadata"]["uid"] = json!("new");
    api.store().create(key("replaced"), replacement).unwrap();
    tick(&mut report, restart + Duration::from_secs(29));
    assert!(exists("removed"));
    tick(&mut report, restart + Duration::from_secs(30));
    assert!(!exists("removed"));
    for name in ["other", "remote", "old", "replaced"] {
        assert!(exists(name), "{name}");
    }
    assert!(util::is_deleting(&api.store().get(&key("held")).unwrap()));
    Ok(())
}
