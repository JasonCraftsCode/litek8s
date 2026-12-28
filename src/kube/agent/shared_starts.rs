//! Bridge the interval between a Pod assignment and the first durable
//! journal record. A worker can be cancelled, or outlive an agent session.
use std::collections::HashMap;
use std::sync::Mutex;

use anyhow::{Context, Result, ensure};
use tokio::sync::oneshot;

use super::{Link, runtime::SharedVmSpec};
use crate::kube::microvm_shared::{HostBudget, Reservations, valid_reservations};

#[derive(Default)]
pub(super) struct Starts(Mutex<HashMap<String, (String, HostBudget)>>);

pub(super) struct Intent<'a> {
    starts: &'a Starts,
    uid: &'a str,
}

impl Starts {
    pub(super) fn begin<'a>(&'a self, uid: &'a str, group: &SharedVmSpec) -> Result<Intent<'a>> {
        let mut pending = self.0.lock().unwrap();
        ensure!(!pending.contains_key(uid), "shared microVM start already pending for this Pod");
        let budget = HostBudget::new(group.cpu_milli, group.memory_bytes);
        pending.insert(uid.to_owned(), (group.class_uid.clone(), budget));
        Ok(Intent { starts: self, uid })
    }

    pub(super) fn snapshot(&self, journal: impl FnOnce() -> Result<Reservations>) -> Result<Reservations> {
        // Sample intents first. If one has already retired, its launch
        // either failed or is visible in the subsequent journal read.
        let pending = self.0.lock().unwrap().clone();
        let mut groups = journal()?;
        for (class, budget) in pending.into_values() {
            ensure!(groups.insert(class, budget).is_none_or(|old| old == budget), "conflicting shared microVM budgets");
        }
        ensure!(valid_reservations(&groups), "invalid shared microVM reservations");
        Ok(groups)
    }
}

impl Intent<'_> {
    pub(super) async fn publish(&self, link: &Link) -> Result<()> {
        let writer = link.publish_groups.as_ref().context("missing reservation publisher")?;
        let (tx, rx) = oneshot::channel();
        tokio::time::timeout(super::SERVER_SILENCE, async {
            writer.send(tx).await.context("disconnected from reservation publisher")?;
            rx.await.context("shared microVM reservation was not published")
        }).await.context("timed out publishing shared microVM reservation")?
    }
}

impl Drop for Intent<'_> {
    fn drop(&mut self) {
        self.starts.0.lock().unwrap().remove(self.uid);
    }
}

#[test]
fn shared_microvm_intents_cover_launch_cancellation_and_journal_handoff() -> Result<()> {
    let starts = Starts::default();
    let group = SharedVmSpec {
        class_uid: "class".into(), namespace_uid: "namespace".into(),
        cpu_milli: 350, memory_bytes: 96 << 20, idle_seconds: 120,
    };
    let live = Reservations::from([("class".into(), HostBudget::new(350, 96 << 20))]);
    let empty = || Ok(Reservations::new());
    let first = starts.begin("a", &group)?;
    let second = starts.begin("b", &group)?;
    assert_eq!(starts.snapshot(empty)?, live);
    drop(first);
    assert_eq!(starts.snapshot(empty)?, live);
    assert!(starts.snapshot(|| Ok(Reservations::from([("class".into(), HostBudget::new(250, 1))]))).is_err());
    assert_eq!(starts.snapshot(|| {
        drop(second);
        Ok(live.clone())
    })?, live);
    assert_eq!(starts.snapshot(|| Ok(live.clone()))?, live);
    assert!(starts.snapshot(empty)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn shared_microvm_publication_waits_for_its_session_writer() -> Result<()> {
    let starts = Starts::default();
    let group = SharedVmSpec {
        class_uid: "class".into(), namespace_uid: "namespace".into(),
        cpu_milli: 350, memory_bytes: 96 << 20, idle_seconds: 120,
    };
    let intent = starts.begin("a", &group)?;
    let (tx, _frames) = tokio::sync::mpsc::channel(1);
    let (requests, mut writer) = tokio::sync::mpsc::channel(1);
    let link = Link { publish_groups: Some(requests), ..Link::new(tx) };
    let mut publishing = Box::pin(intent.publish(&link));
    let sent = tokio::select! {
        result = &mut publishing => panic!("published without heartbeat: {result:?}"),
        sent = writer.recv() => sent.unwrap(),
    };
    sent.send(()).unwrap();
    publishing.await?;
    drop(writer);
    assert!(intent.publish(&link).await.is_err());
    Ok(())
}
