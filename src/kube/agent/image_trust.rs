//! Per-workload image authorization. Only content pulls may be shared.
use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use super::crun::image::{Reference, resolve_tag};
use super::pod::PodMsg;
use super::protocol::PodIdentity;
use super::volumes::Prepared;
use super::{Agent, ImageError, ImagePull, ImagePullPolicy, PodRuntime};
use crate::kube::controllers::util::{is_active, is_deleting, s, uid};
use crate::kube::server::ApiState;
use crate::kube::store::{CommitFence, ObjectKey};
use crate::trust::{Verified, now};

pub(super) const RESOURCE: &str = "image-grant-identity";

#[derive(Serialize, Deserialize, PartialEq, Clone, Debug)]
struct Scope {
    cluster: String,
    namespace_uid: String,
    service_account_uid: String,
}

fn account(pod: &Value) -> &str {
    match s(pod, "/spec/serviceAccountName") {
        "" => "default",
        name => name,
    }
}

/// Resolve all UIDs in one fenced snapshot. No user-provided annotations,
/// registry credentials or names are used as proof of identity.
pub(super) fn lookup(
    api: &ApiState,
    node: &str,
    node_uid: Option<&str>,
    name: &str,
    identity: Option<&PodIdentity>,
    fence: &CommitFence,
) -> (Option<Value>, bool) {
    let (Some(node_uid), Some(id)) = (node_uid, identity) else { return (None, true) };
    let keys = [
        ObjectKey::new("", "nodes", "", node),
        ObjectKey::new("", "pods", &id.namespace, &id.name),
        ObjectKey::new("", "namespaces", "", "kube-system"),
        ObjectKey::new("", "namespaces", "", &id.namespace),
        ObjectKey::new("", "serviceaccounts", &id.namespace, name),
    ];
    let Some([Some(current), Some(pod), Some(cluster), Some(ns), Some(sa)]) =
        api.store().guarded_snapshot(keys, fence.revisions())
    else {
        return (None, true);
    };
    if uid(&current) != node_uid
        || uid(&pod) != id.uid
        || id.uid.is_empty()
        || !is_active(&pod)
        || s(&pod, "/spec/nodeName") != node
        || account(&pod) != name
        || [&current, &cluster, &ns, &sa].iter().any(|obj| is_deleting(obj) || uid(obj).is_empty())
    {
        return (None, true);
    }
    (Some(json!(Scope { cluster: uid(&cluster), namespace_uid: uid(&ns), service_account_uid: uid(&sa) })), false)
}

pub(crate) type Approved = Arc<Approval>;

#[derive(Debug)]
pub(crate) struct Approval {
    pub image: String,
    // The registry may have selected this immutable manifest through an
    // index that is no longer visible once the runtime pulls by manifest.
    source_index: Option<String>,
    scope: Scope,
    preloaded: bool,
}

impl Scope {
    fn permits(&self, verified: &Verified, repo: &str, digest: Option<&str>, preloaded: bool, time: u64) -> bool {
        verified.policy.grants.iter().any(|grant| {
            grant.cluster == self.cluster
                && grant.namespace_uid == self.namespace_uid
                && grant.service_account_uid == self.service_account_uid
                && grant.repository == repo
                && digest.is_none_or(|d| d == grant.digest)
                && verified.allowed(&grant.digest)
                && grant.revision == verified.policy.revision
                && time < grant.expires
                && (!preloaded || grant.preloaded)
        })
    }
}

/// Optional client-side check before releasing a suspended trusted Job.
/// The worker independently verifies the live Pod assignment on each use.
pub(crate) fn verify_run_image(
    root: &std::path::Path,
    cluster: &str,
    namespace_uid: &str,
    service_account_uid: &str,
    image: &str,
) -> Result<String> {
    let verified = Verified::load(root)?;
    let scope = Scope { cluster: cluster.into(), namespace_uid: namespace_uid.into(), service_account_uid: service_account_uid.into() };
    let approval = Approval { image: image.into(), source_index: None, scope, preloaded: false };
    approval.check(&verified, &approval.scope, now()?)?;
    Ok(verified.policy.revision)
}

impl Approval {
    fn check(&self, verified: &Verified, scope: &Scope, time: u64) -> Result<()> {
        let (repo, digest) = self.image.split_once('@').context("missing immutable digest")?;
        ensure!(
            digest
                .strip_prefix("sha256:")
                .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())),
            "invalid image digest"
        );
        ensure!(
            self.source_index.as_ref().is_none_or(|top| verified.allowed(top))
                && scope == &self.scope && scope.permits(verified, repo, Some(digest), self.preloaded, time),
            "no current image grant for this workload and digest"
        );
        Ok(())
    }
}

impl<R: PodRuntime> Agent<R> {
    async fn scope(&self, pod: &Value) -> Result<Scope> {
        let reply = self
            .link()
            .context("image authorization requires the API server")?
            .get_for_pod(pod, RESOURCE, "", account(pod))
            .await?
            .context("image identity unavailable")?;
        Ok(serde_json::from_value(reply)?)
    }

    pub(super) async fn approve_image(
        &self,
        pod: &Value,
        image: &str,
        policy: ImagePullPolicy,
        auth: &Option<(String, String)>,
    ) -> Result<Option<Approved>> {
        let Some(root) = &self.image_trust else { return Ok(None) };
        let reference = Reference::parse(image).map_err(|_| anyhow::anyhow!("invalid image reference"))?;
        let preloaded = policy == ImagePullPolicy::Never;
        let repository = format!("{}/{}", reference.registry, reference.repository);
        let scope = self.scope(pod).await?;
        // Check repository access before looking up a private tag, even locally.
        let policy = Verified::load(root)?;
        ensure!(
            scope.permits(&policy, &repository, reference.digest.as_deref(), preloaded, now()?),
            "no current image grant for this workload and repository"
        );
        let (digest, source_index) = match &reference.digest {
            Some(digest) => (digest.clone(), None),
            None => {
                let (top, manifest) = if preloaded {
                    self.rt.cached_image_digests(image).context("no verified local image manifest")?
                } else {
                    resolve_tag(&reference, auth.clone()).await.map_err(|_| anyhow::anyhow!("unable to resolve image tag"))?
                };
                (manifest, Some(top))
            }
        };
        let approved = Approval { image: format!("{repository}@{digest}"), source_index, scope, preloaded };
        let policy = if reference.digest.is_none() && !preloaded { Verified::load(root)? } else { policy };
        if let Some((top, selected)) = self.rt.cached_image_digests(&approved.image) {
            ensure!(policy.allowed(&top) && policy.allowed(&selected), "revoked cached image index or manifest");
        } else {
            ensure!(!preloaded, "no verified local image manifest");
        }
        approved.check(&policy, &approved.scope, now()?)?;
        Ok(Some(Arc::new(approved)))
    }

    pub(super) fn request_pod_image(
        self: &Arc<Self>,
        pod: &Value,
        image: &str,
        policy: ImagePullPolicy,
        auth: Option<(String, String)>,
        notify: &mpsc::UnboundedSender<PodMsg>,
    ) -> ImagePull {
        if self.image_trust.is_none() {
            return self.request_image(image, policy, auth, notify);
        }
        let (tx, rx) = oneshot::channel();
        let (agent, pod, image, notify) = (self.clone(), pod.clone(), image.to_owned(), notify.clone());
        tokio::spawn(async move {
            let result = match agent.approve_image(&pod, &image, policy, &auth).await {
                Ok(Some(approval)) => {
                    if tx.is_closed() {
                        return;
                    }
                    let (wake, _rx) = mpsc::unbounded_channel();
                    match agent.request_image(&approval.image, policy, auth, &wake).await {
                        Ok(Ok(_)) => Ok(Some(approval)),
                        Ok(Err(error)) => Err(ImageError {
                            reason: error.reason,
                            message: "approved image could not be fetched or found locally".into(),
                        }),
                        Err(_) => return,
                    }
                }
                Ok(None) => {
                    Err(ImageError { reason: "ImageAuthorizationFailed", message: "image policy unavailable".into() })
                }
                Err(error) => Err(ImageError { reason: "ImageAuthorizationFailed", message: error.to_string() }),
            };
            if tx.send(result).is_ok() {
                let _ = notify.send(PodMsg::Wake);
            }
        });
        rx
    }

    pub(super) async fn recheck_images(
        &self,
        pod: &Value,
        approval: Option<&Approved>,
        volumes: &HashMap<String, Prepared>,
    ) -> Result<()> {
        let Some(root) = &self.image_trust else { return Ok(()) };
        let scope = self.scope(pod).await?;
        let verified = Verified::load(root)?;
        let time = now()?;
        let check = |approval: &Approved| -> Result<()> {
            approval.check(&verified, &scope, time)?;
            // A digest grant can name an OCI index. Resolve its platform
            // child after the pull and again on every cache and volume use.
            let (top, selected) = self.rt.cached_image_digests(&approval.image).context("image is not verified locally")?;
            ensure!(verified.allowed(&top) && verified.allowed(&selected), "revoked image index or manifest");
            Ok(())
        };
        check(approval.context("missing image approval")?)?;
        for volume in volumes.values() {
            if let Prepared::Image(_, grant) = volume {
                check(grant.as_ref().context("missing image volume approval")?)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{AgentConfig, crun::image::ImageStore, podcert_e2e::FakeRuntime, run_local};
    use super::*;
    use crate::trust::tests::signed;
    use std::time::Duration;

    async fn until(mut check: impl FnMut() -> bool) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(12), async {
            while !check() {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await?;
        Ok(())
    }

    #[test]
    fn digest_lookup_rejects_substituted_cache_metadata_and_corrupt_blobs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = ImageStore::open(dir.path())?;
        let tag = "private.example/team/app:v1";
        let entry = store.register(&[tag.into()], br#"{"rootfs":{"diff_ids":[]}}"#)?;
        let pinned = format!("private.example/team/app@{}", entry.manifest);
        assert!(store.get(&pinned).is_some());
        let mut other = store.register(&[], br#"{"config":{"User":"2000"},"rootfs":{"diff_ids":[]}}"#)?;
        other.top = entry.manifest.clone();
        store.set_key(&pinned, Some(other))?;
        assert!(store.get(&pinned).is_none());
        store.set_key(&pinned, None)?;
        std::fs::write(dir.path().join("blobs/sha256").join(entry.config.trim_start_matches("sha256:")), "{}")?;
        assert!(store.get(&pinned).is_none());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn private_cache_hit_checks_each_workload_and_each_use() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let api = Arc::new(ApiState::open(None, "127.0.0.1:6443".into(), false)?);
        let cluster = match api.get_object("", "namespaces", "", "kube-system") {
            Some(ns) => ns,
            None => api.create_object("", "namespaces", None, json!({"metadata":{"name":"kube-system"}}))?,
        };
        let tenant = |name: &str| -> Result<Scope> {
            let ns = api.create_object("", "namespaces", None, json!({"metadata":{"name":name}}))?;
            let sa = api.create_object("", "serviceaccounts", Some(name), json!({"metadata":{"name":"builder"}}))?;
            Ok(Scope { cluster: uid(&cluster), namespace_uid: uid(&ns), service_account_uid: uid(&sa) })
        };
        let first = tenant("alpha")?;
        let second = tenant("beta")?;
        let store = Arc::new(ImageStore::open(&dir.path().join("images"))?);
        let tag = "private.example/team/app:v1";
        let register = |value: &str| {
            store.register(
                &[tag.into()],
                &serde_json::to_vec(&json!({
                    "config":{"Env":[value]}, "rootfs":{"type":"layers","diff_ids":[]}
                }))?,
            )
        };
        use sha2::Digest;
        let mut entry = register("FIRST=1")?;
        let digest = entry.manifest.clone();
        let index_bytes = serde_json::to_vec(&json!({"schemaVersion":2, "manifests":[{
            "digest":digest, "platform":{"os":"linux","architecture":super::super::crun::image::host_platform().0}
        }]}))?;
        let index = format!("sha256:{}", hex::encode(sha2::Sha256::digest(&index_bytes)));
        std::fs::write(dir.path().join("images/blobs/sha256").join(index.trim_start_matches("sha256:")), index_bytes)?;
        entry.top = index.clone();
        store.set_key(tag, Some(entry))?;
        let grant = |scope: &Scope| {
            json!({
                "cluster":scope.cluster,"namespace_uid":scope.namespace_uid,"service_account_uid":scope.service_account_uid,
                "repository":"private.example/team/app","digest":digest,"revision":"r1","expires":now().unwrap()+300,"preloaded":true
            })
        };
        let mut policy = json!({"revision":"r1","expires":now()?+600,"grants":[grant(&first)]});
        let root = signed(dir.path(), policy.clone())?;
        let mut runtime = FakeRuntime::default();
        runtime.image_cache = Some(store.clone());
        runtime.image_volume_gate = Some(Arc::new(tokio::sync::Semaphore::new(1)));
        let agent = Agent::with_trust(
            runtime,
            AgentConfig {
                node_name: "worker".into(),
                root_dir: dir.path().into(),
                node: json!({"metadata":{"name":"worker"}}),
                node_ip: "10.0.0.1".into(),
                devices: Default::default(),
                enable_csi: false,
                enable_dra: false,
                service_dataplane: Default::default(),
            },
            None,
            None,
            Some(root.clone()),
        );
        let rt = agent.runtime().clone();
        tokio::spawn(run_local(api.clone(), agent.clone(), 6443));
        until(|| api.get_object("", "nodes", "", "worker").is_some()).await?;
        let create = |ns: &str, name: &str| {
            api.create_object("", "pods", Some(ns), json!({
            "metadata":{"name":name}, "spec":{"nodeName":"worker","serviceAccountName":"builder",
            "automountServiceAccountToken":false, "containers":[{"name":"app","image":tag,"imagePullPolicy":"Never"}]}
        }))
        };
        let mut alpha = create("alpha", "allowed")?;
        until(|| !rt.containers.lock().unwrap().is_empty()).await.context("alpha start")?;
        let immutable = format!("private.example/team/app@{digest}");
        assert_eq!(rt.containers.lock().unwrap().values().next().unwrap().image, immutable);
        let mut beta = create("beta", "denied")?;
        let denied = |ns: &str, name: &str| {
            api.get_object("", "pods", ns, name)
                .is_some_and(|p| s(&p, "/status/containerStatuses/0/state/waiting/reason") == "ImageAuthorizationFailed")
        };
        until(|| denied("beta", "denied")).await.context("beta denial")?;
        let mut init = beta.clone();
        init["metadata"] = json!({"name":"init"});
        init["spec"]["initContainers"] = json!([{"name":"setup","image":tag,"imagePullPolicy":"Never"}]);
        api.create_object("", "pods", Some("beta"), init)?;
        until(|| {
            api.get_object("", "pods", "beta", "init").is_some_and(|pod| {
                s(&pod, "/status/initContainerStatuses/0/state/waiting/reason") == "ImageAuthorizationFailed"
            })
        })
        .await
        .context("init denial")?;
        alpha["spec"]["ephemeralContainers"] =
            json!([{"name":"debug","image":format!("private.example/team/other@{digest}"),"imagePullPolicy":"Never"}]);
        agent.upsert(alpha);
        until(|| {
            api.get_object("", "pods", "alpha", "allowed").is_some_and(|pod| {
                s(&pod, "/status/ephemeralContainerStatuses/0/state/waiting/reason") == "ImageAuthorizationFailed"
            })
        })
        .await
        .context("debug denial")?;
        assert_eq!(rt.create_calls.lock().unwrap().len(), 1);
        beta["spec"]["volumes"] = json!([{"name":"data","image":{"reference":tag,"pullPolicy":"Never"}}]);
        assert!(agent.prepare_image_volumes(&beta, &["data".into()]).await.is_err());
        assert!(rt.image_volume_requests.lock().unwrap().is_empty());
        policy["grants"] = json!([grant(&first), grant(&second)]);
        signed(dir.path(), policy.clone())?;
        let approval = agent.approve_image(&beta, tag, ImagePullPolicy::Never, &None).await?.unwrap();
        let volumes = agent.prepare_image_volumes(&beta, &["data".into()]).await.map_err(anyhow::Error::msg)?;
        assert_eq!(rt.image_volume_requests.lock().unwrap()[0].2, immutable);
        agent.recheck_images(&beta, Some(&approval), &volumes).await?;
        let mut index_grant = grant(&second);
        index_grant["digest"] = json!(index);
        policy["grants"] = json!([grant(&first), grant(&second), index_grant]);
        signed(dir.path(), policy.clone())?;
        let pinned = format!("private.example/team/app@{index}");
        let index_approval = agent.approve_image(&beta, &pinned, ImagePullPolicy::IfNotPresent, &None).await?.unwrap();
        agent.recheck_images(&beta, Some(&index_approval), &HashMap::new()).await?;
        for revoked in [&index, &digest] {
            let mut data: Value = serde_json::from_slice(&std::fs::read(&root)?)?;
            data["revoked"] = json!([revoked]);
            std::fs::write(&root, data.to_string())?;
            assert!(agent.approve_image(&beta, &pinned, ImagePullPolicy::IfNotPresent, &None).await.is_err());
            assert!(agent.recheck_images(&beta, Some(&index_approval), &HashMap::new()).await.is_err());
            assert!(agent.recheck_images(&beta, Some(&approval), &volumes).await.is_err());
            assert!(agent.approve_image(&beta, tag, ImagePullPolicy::Never, &None).await.is_err());
            assert!(approval.check(&Verified::load(&root)?, &second, now()?).is_err());
        }
        signed(dir.path(), policy.clone())?;
        register("SECOND=1")?;
        assert!(agent.approve_image(&beta, tag, ImagePullPolicy::Never, &None).await.is_err());
        assert!(store.get(&immutable).is_none());
        policy["grants"][1]["expires"] = json!(now()?);
        signed(dir.path(), policy.clone())?;
        assert!(agent.recheck_images(&beta, Some(&approval), &volumes).await.is_err());
        policy["grants"] = json!([grant(&second)]);
        signed(dir.path(), policy)?;
        let verified = Verified::load(&root)?;
        for changed in [
            Scope { namespace_uid: "replacement".into(), ..second.clone() },
            Scope { cluster: "other-cluster".into(), ..second.clone() },
            Scope { service_account_uid: "other-account".into(), ..second.clone() },
        ] {
            let mut changed_image = Approval { image: approval.image.clone(), source_index: None, scope: changed.clone(), preloaded: true };
            assert!(changed_image.check(&verified, &changed, now()?).is_err());
            changed_image.scope = second.clone();
            assert!(changed_image.check(&verified, &changed, now()?).is_err());
        }
        let mut stale = Verified::load(&root)?;
        stale.policy.grants[0].revision = "old".into();
        assert!(approval.check(&stale, &second, now()?).is_err());
        stale.policy.grants[0].revision = stale.policy.revision.clone();
        stale.policy.grants[0].preloaded = false;
        assert!(approval.check(&stale, &second, now()?).is_err());
        let mut data: Value = serde_json::from_slice(&std::fs::read(&root)?)?;
        data["revoked"] = json!([digest]);
        std::fs::write(&root, data.to_string())?;
        assert!(agent.recheck_images(&beta, Some(&approval), &volumes).await.is_err());
        Ok(())
    }
}
