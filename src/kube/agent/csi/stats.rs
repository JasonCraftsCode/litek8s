//! Poll verified filesystem publications independently of metrics scrapes.
//! Slow driver RPCs must not block publication, teardown or a kubelet read.
use super::*;
use crate::obs::node::{ClaimRef, Usage};
use futures_util::{StreamExt, stream};
use std::time::Instant;

const PERIOD: Duration = Duration::from_secs(60);

pub(super) struct Publication {
    pub driver: String,
    id: Option<String>,
    usage: Mutex<Option<(Instant, Usage)>>,
}

impl NodeVolumes {
    pub(in crate::kube::agent) fn record_publication(
        &self,
        target: &Path,
        driver: &str,
        id: Option<String>,
    ) {
        let mut published = self.published.lock().unwrap();
        // A token refresh republishes the same target. Keep its sample.
        if published
            .get(target)
            .is_some_and(|p| p.driver == driver && p.id == id)
        {
            return;
        }
        published.insert(
            target.to_owned(),
            Arc::new(Publication {
                driver: driver.into(),
                id,
                usage: Mutex::default(),
            }),
        );
    }

    pub(in crate::kube::agent) fn add_usage(&self, claims: &mut [ClaimRef]) {
        let published = self.published.lock().unwrap();
        for claim in claims {
            if let Some(p) = published.get(&claim.path)
                && let Some((at, usage)) = *p.usage.lock().unwrap()
                && at.elapsed() < PERIOD * 2
            {
                claim.usage = Some(usage);
            }
        }
    }

    pub(super) async fn poll_usage(&self) {
        loop {
            tokio::time::sleep(PERIOD).await;
            if self.enabled_by_server.load(Ordering::Acquire) {
                self.collect_usage().await;
            }
        }
    }

    pub(super) async fn collect_usage(&self) {
        let targets: Vec<_> = self
            .published
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, p)| p.id.is_some())
            .map(|(path, p)| (path.clone(), Arc::downgrade(p)))
            .collect();
        stream::iter(targets)
            .for_each_concurrent(4, |(path, publication)| async move {
                let Some(p) = publication.upgrade() else {
                    return;
                };
                let Some(driver) = self.drivers.read().await.get(&p.driver).cloned() else {
                    return;
                };
                if !driver.stats {
                    return;
                }
                let (Some(id), Some(target)) = (&p.id, path.to_str()) else {
                    return;
                };
                let result = rpc::<wire::StatsResponse>(
                    &driver.client,
                    "/csi.v1.Node/NodeGetVolumeStats",
                    wire::StatsRequest {
                        id: id.clone(),
                        path: target.into(),
                    },
                )
                .await;
                // An unpublish drops the map entry. A late reply updates only
                // this old publication, even if a new mount reused its path.
                *p.usage.lock().unwrap() = result.ok().and_then(usage).map(|u| (Instant::now(), u));
            })
            .await;
    }
}

fn usage(response: wire::StatsResponse) -> Option<Usage> {
    let (mut bytes, mut inodes) = (None, None);
    for value in response.usage {
        let slot = match value.unit {
            1 => &mut bytes,
            2 => &mut inodes,
            _ => continue,
        };
        *slot = Some([
            value.total.try_into().ok()?,
            value.available.try_into().ok()?,
            value.used.try_into().ok()?,
        ]);
    }
    Some(Usage {
        bytes: bytes?,
        inodes,
    })
}

#[test]
fn csi_stats_preserve_filesystem_inodes_for_a_bytes_only_driver() {
    use crate::obs::node::VolumeStats;
    let response = |total| wire::StatsResponse {
        usage: vec![wire::VolumeUsage {
            total,
            unit: 1,
            ..Default::default()
        }],
    };
    assert!(usage(response(-1)).is_none());
    assert!(usage(wire::StatsResponse::default()).is_none());
    let dir = tempfile::tempdir().unwrap();
    let mut claim = ClaimRef {
        path: dir.path().into(),
        capacity: Some(10),
        ..Default::default()
    };
    let mut collector = VolumeStats::default();
    let local = collector.samples(&[claim.clone()]);
    claim.usage = usage(response(20));
    let sampled = collector.samples(&[claim]);
    assert_eq!(sampled.len(), 6);
    assert_eq!(sampled[1].1, 20.0);
    assert_eq!(local[1].1, 10.0);
    // The host can allocate inodes between the two statvfs calls.
    assert_eq!(sampled[3].0, local[3].0);
    assert_eq!(sampled[5].1, (sampled[3].1 - sampled[4].1).max(0.0));
}
