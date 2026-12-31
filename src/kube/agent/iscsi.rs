//! Administrator-assigned, single-path Linux iSCSI volumes.
use super::{
    local_device, local_media, registered,
    runtime::FilesystemGroup,
    volumes::{ClaimMount, Prepared, checked_dir},
};
use crate::kube::controllers::local_volume::IscsiTarget;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::watch;

mod session;
pub(super) const MARKERS: &str = "iscsi-references";

// CRI can consume a verified host mount. Only direct crun carries the
// exclusive descriptor through raw device publication.
pub(super) fn supports(runtime: &str, block: bool) -> bool {
    runtime == "crun" || (runtime == "containerd" && !block)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    target: IscsiTarget,
    #[serde(default)]
    pv_uid: Option<String>,
    #[serde(default)]
    namespace: Option<String>,
    mode: String,
    bytes: u64,
    #[serde(default)]
    uuid: String,
}

impl Grant {
    fn load(pod: &Path, target: &IscsiTarget) -> Result<Self> {
        let dir = pod
            .ancestors()
            .nth(2)
            .context("missing node directory")?
            .join("iscsi");
        registered::trusted(&dir, true).context("native iSCSI requires a node registration")?;
        let path = dir.join(format!("{}-{}.json", target.iqn, target.lun));
        registered::trusted(&path, false).context("unregistered iSCSI LUN")?;
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }

    fn authorize(
        &self,
        target: &IscsiTarget,
        owner: Option<&str>,
        ns: &str,
        block: bool,
        read_only: bool,
    ) -> Result<()> {
        let mut expected = target.clone();
        expected.read_only = self.target.read_only;
        ensure!(
            self.target == expected
                && (!self.target.read_only || read_only)
                && self.bytes > 0
                && self.pv_uid.as_deref() == owner
                && self.namespace.as_deref() == owner.is_none().then_some(ns)
                && owner.is_none_or(registered::component)
                && if block {
                    owner.is_some() && self.mode == "Block" && self.uuid.is_empty()
                } else {
                    self.mode == "Filesystem" && !self.uuid.is_empty()
                },
            "wrong iSCSI target, owner, mode or read-only policy"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Lease {
    grant: Grant,
    session: session::Identity,
}

impl Lease {
    pub(super) fn matches(&self, target: &IscsiTarget, read_only: bool) -> bool {
        self.grant.target.iqn == target.iqn
            && self.grant.target.target_portal == target.target_portal
            && self.grant.target.lun == target.lun
            && (!target.read_only || read_only)
    }

    pub(super) fn verify(&self, pod: &Path, rdev: u64) -> Result<()> {
        let t = &self.grant.target;
        ensure!(
            Grant::load(pod, t)? == self.grant,
            "iSCSI assignment changed"
        );
        session::verify(t, &self.session)?;
        ensure!(
            local_device::verify_session(Path::new("/sys"), rdev, t)? == self.session.sid,
            "iSCSI device belongs to a different session"
        );
        Ok(())
    }
}

pub(super) fn reserve(pod: &Path) -> Result<File> {
    let path = pod.join(MARKERS);
    checked_dir(pod, &path)?;
    let file = File::open(path)?;
    file.try_lock().context("iSCSI publication busy")?;
    Ok(file)
}

pub(super) fn unpublish(pod: &Path) -> Result<()> {
    session::unpublish(pod)
}

fn active(cancel: &watch::Receiver<bool>) -> Result<()> {
    ensure!(
        !*cancel.borrow() && cancel.has_changed().is_ok(),
        "iSCSI publication cancelled"
    );
    Ok(())
}

async fn device(path: &Path, mut cancel: watch::Receiver<bool>) -> Result<PathBuf> {
    for _ in 0..50 {
        active(&cancel)?;
        match path.canonicalize() {
            Ok(path) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        tokio::select! {
            _ = cancel.wait_for(|v| *v) => anyhow::bail!("iSCSI publication cancelled"),
            _ = tokio::time::sleep(Duration::from_millis(100)) => (),
        }
    }
    anyhow::bail!("timed out waiting for the authorized iSCSI LUN")
}

pub(super) struct Request {
    pub pod: PathBuf,
    pub name: String,
    pub namespace: String,
    pub claim: Option<ClaimMount>,
    pub target: IscsiTarget,
    pub block: bool,
    pub group: Option<FilesystemGroup>,
    pub context: Option<String>,
    pub cancel: watch::Receiver<bool>,
}

impl Request {
    pub(super) fn publish(self, _reservation: File) -> Result<Prepared> {
        let Self {
            pod,
            name,
            namespace,
            mut claim,
            target,
            block,
            group,
            context,
            cancel,
        } = self;
        active(&cancel)?;
        let owner = claim.as_ref().map(|c| c.pv_uid.as_str());
        let read_only = target.read_only || claim.as_ref().is_some_and(|c| c.read_only);
        let grant = Grant::load(&pod, &target)?;
        grant.authorize(&target, owner, &namespace, block, read_only)?;
        let uid = owner
            .map(str::to_owned)
            .unwrap_or_else(|| format!("inline-{namespace}"));
        if let Some(binding) = &mut claim {
            binding.read_only = read_only;
        }
        let (_session, identity) = session::Locked::acquire(&pod, &target)?;
        let link = PathBuf::from(format!(
            "/dev/disk/by-path/ip-{}-iscsi-{}-lun-{}",
            target.target_portal, target.iqn, target.lun
        ));
        let path = tokio::runtime::Handle::current().block_on(device(&link, cancel.clone()))?;
        let lease = Lease {
            grant,
            session: identity,
        };
        let disk = local_media::NetworkDisk::open(
            &pod,
            uid,
            path,
            lease.grant.bytes,
            lease.grant.uuid.clone(),
            lease,
        )?;
        active(&cancel)?;
        if block {
            let claim = claim.context("inline Block is unsupported")?;
            let raw = disk.raw(&pod)?;
            Ok(Prepared::LocalBlock { raw, claim })
        } else {
            let publication = disk.mount(&pod, &name, read_only, group, context, cancel)?;
            Ok(Prepared::Media { publication, claim })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iscsi_cri_accepts_only_filesystem_publications() {
        for block in [false, true] {
            assert!(supports("crun", block));
            assert_eq!(supports("containerd", block), !block);
            assert!(!supports("docker", block));
            assert!(!supports("microvm", block));
        }
    }

    #[test]
    fn iscsi_grant_is_scoped_to_one_owner_mode_and_lun() -> Result<()> {
        let target = IscsiTarget {
            target_portal: "192.0.2.2:3260".parse()?,
            iqn: "iqn.2026-01.example:disk".into(),
            lun: 0,
            read_only: false,
        };
        let mut grant = Grant {
            target: target.clone(),
            pv_uid: Some("pv".into()),
            namespace: None,
            mode: "Block".into(),
            bytes: 512,
            uuid: String::new(),
        };
        grant.authorize(&target, Some("pv"), "ns", true, false)?;
        assert!(
            grant
                .authorize(&target, Some("other"), "ns", true, false)
                .is_err()
        );
        assert!(
            grant
                .authorize(&target, Some("pv"), "ns", false, false)
                .is_err()
        );
        assert!(
            grant
                .authorize(
                    &IscsiTarget {
                        lun: 1,
                        ..target.clone()
                    },
                    Some("pv"),
                    "ns",
                    true,
                    false
                )
                .is_err()
        );
        grant.namespace = Some("ns".into());
        assert!(
            grant
                .authorize(&target, Some("pv"), "ns", true, false)
                .is_err()
        );
        grant.pv_uid = None;
        assert!(grant.authorize(&target, None, "ns", true, false).is_err());
        grant.mode = "Filesystem".into();
        grant.uuid = "1a226cd3-ff94-47b1-99f7-1ba7c43d5364".into();
        grant.target.read_only = true;
        grant.authorize(&target, None, "ns", false, true)?;
        assert!(grant.authorize(&target, None, "ns", false, false).is_err());
        assert!(
            grant
                .authorize(&target, None, "other", false, true)
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn iscsi_device_wait_retries_and_cancels_without_racing_teardown() -> Result<()> {
        let root = tempfile::tempdir()?;
        let pod = root.path().join("pods/test");
        let reservation = reserve(&pod)?;
        assert!(super::super::remove_pod_dir(&pod, false, true).is_err());
        let path = root.path().join("link");
        let (tx, rx) = watch::channel(false);
        let (result, created) = tokio::join!(device(&path, rx.clone()), async {
            tokio::task::yield_now().await;
            File::create_new(&path)
        });
        created?;
        assert_eq!(result?, path.canonicalize()?);
        fs::remove_file(&path)?;
        let (result, ()) = tokio::join!(device(&path, rx), async {
            tokio::task::yield_now().await;
            tx.send_replace(true);
        });
        assert!(result.unwrap_err().to_string().contains("cancelled"));
        drop(reservation);
        assert!(super::super::remove_pod_dir(&pod, false, false).is_err());
        super::super::remove_pod_dir(&pod, false, true)?;
        assert!(!pod.exists());
        Ok(())
    }
}

// Only run on a dedicated initiator with a pre-provisioned test LUN.
#[cfg(all(test, litek8s_fixture = "iscsi"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_iscsi_publication_lifecycle() -> Result<()> {
    let path = PathBuf::from(std::env::var("LITEK8S_ISCSI_GRANT")?);
    registered::trusted(&path, false)?;
    let grant: Grant = serde_json::from_slice(&fs::read(&path)?)?;
    let target = IscsiTarget::source(&serde_json::to_value(&grant.target)?, false)
        .context("invalid fixture target")?;
    grant.authorize(&target, None, "iscsi-fixture", false, true)?;
    let root = tempfile::tempdir()?.keep();
    eprintln!("iSCSI test state {}", root.display());
    let dir = root.join("iscsi");
    fs::create_dir(&dir)?;
    fs::write(
        dir.join(format!("{}-{}.json", target.iqn, target.lun)),
        serde_json::to_vec(&grant)?,
    )?;
    let (_stop, cancel) = watch::channel(false);
    let ep = session::Endpoint::from(&target);
    let sys = Path::new("/sys");
    ensure!(ep.current(sys)?.is_none(), "test requires an idle target");
    let publish = |uid: &str| {
        let req = Request {
            pod: root.join("pods").join(uid),
            name: "data".into(),
            namespace: "iscsi-fixture".into(),
            claim: None,
            target: IscsiTarget {
                read_only: true,
                ..target.clone()
            },
            block: false,
            group: None,
            context: None,
            cancel: cancel.clone(),
        };
        tokio::task::spawn_blocking(move || {
            let guard = reserve(&req.pod)?;
            let Prepared::Media { publication, .. } = req.publish(guard)? else {
                anyhow::bail!("expected filesystem")
            };
            publication.verify(publication.identity().0)?;
            ensure!(publication.read_only(), "expected read-only mount");
            Ok::<_, anyhow::Error>(publication.target)
        })
    };
    let remove = |uid: &str| {
        let pod = root.join("pods").join(uid);
        tokio::task::spawn_blocking(move || super::remove_pod_dir(&pod, false, true))
    };
    let first = publish("one").await??;
    let session = ep.current(sys)?.context("missing session")?;
    assert_eq!(publish("one").await??, first);
    let second = publish("two").await??;
    assert_eq!(
        fs::read(first.join("litek8s-iscsi-fixture"))?,
        b"litek8s-iscsi-fixture\n"
    );
    remove("one").await??;
    assert_eq!(ep.current(sys)?, Some(session));
    assert_eq!(
        fs::read(second.join("litek8s-iscsi-fixture"))?,
        b"litek8s-iscsi-fixture\n"
    );
    remove("two").await??;
    assert!(ep.current(sys)?.is_none());
    fs::remove_dir_all(root)?;
    Ok(())
}
