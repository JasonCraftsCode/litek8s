//! External etcd is authoritative. The Store has no WAL in this mode. A
//! prefix watch alone updates its indexed view, and a linearizable range
//! plus watch progress establishes that current reads see committed state.

pub(crate) mod migration;
mod wire;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use prost::Message;
use rustls::pki_types::pem::PemObject;
use serde_json::Value;
use tokio::sync::Notify;

use crate::integrations::{ServerIntegrations, StorageBackend};

use super::grpc::{GrpcClient, GrpcStatus};
use super::store::{Mutation, MutationKind, ObjectKey, Replicator, Store, StoreError};

const DEADLINE: Duration = Duration::from_secs(3);
const LEASE_TTL: i64 = 20;
const MARKER: &str = "etcd-backend";
const REQUIRE_LEADER: (&str, &str) = ("hasleader", "true");

struct Client {
    endpoints: Vec<GrpcClient>,
    preferred: AtomicUsize,
}

impl Client {
    fn new(config: &ServerIntegrations) -> Result<Self> {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer};
        use std::os::unix::fs::PermissionsExt;

        let ca = config.etcd_ca_file.as_deref().context("missing etcd CA")?;
        let cert = config
            .etcd_cert_file
            .as_deref()
            .context("missing etcd client certificate")?;
        let key = config
            .etcd_key_file
            .as_deref()
            .context("missing etcd client key")?;
        ensure!(
            key.metadata()?.permissions().mode() & 0o077 == 0,
            "etcd client key must be readable only by its owner"
        );
        let mut roots = rustls::RootCertStore::empty();
        for cert in CertificateDer::pem_file_iter(ca)? {
            roots.add(cert?)?;
        }
        ensure!(!roots.is_empty(), "etcd CA file contains no certificates");
        let certificates = CertificateDer::pem_file_iter(cert)?.collect::<Result<Vec<_>, _>>()?;
        let key = PrivateKeyDer::from_pem_file(key)?;
        let tls = Arc::new(
            rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_client_auth_cert(certificates, key)?,
        );
        let endpoints = config
            .etcd_endpoints
            .iter()
            .map(|ep| GrpcClient::tcp(ep, Some(tls.clone())))
            .collect::<Result<Vec<_>>>()?;
        ensure!(!endpoints.is_empty(), "no etcd endpoints");
        Ok(Self {
            endpoints,
            preferred: AtomicUsize::new(0),
        })
    }

    fn endpoint(&self) -> &GrpcClient {
        &self.endpoints[self.preferred.load(Ordering::Relaxed) % self.endpoints.len()]
    }

    fn rotate(&self) {
        self.preferred.fetch_add(1, Ordering::Relaxed);
    }

    async fn rpc<T: Message + Default>(&self, route: &str, req: impl Message) -> Result<T> {
        match self
            .endpoint()
            .unary(route, req.encode_to_vec(), DEADLINE)
            .await
        {
            Ok(data) => Ok(T::decode(data)?),
            Err(error) => {
                self.rotate();
                Err(error)
            }
        }
    }

    async fn range(&self, req: wire::Range) -> Result<wire::RangeResponse> {
        let mut result = self.rpc("/etcdserverpb.KV/Range", req.clone()).await;
        if result.is_err() && self.endpoints.len() > 1 {
            result = self.rpc("/etcdserverpb.KV/Range", req).await;
        }
        result
    }

    async fn txn(
        &self,
        compare: Vec<wire::Compare>,
        success: Vec<wire::Op>,
    ) -> Result<wire::TxnResponse> {
        self.rpc("/etcdserverpb.KV/Txn", wire::Txn { compare, success })
            .await
    }

    async fn keep_alive(&self, id: i64) -> Result<i64> {
        let mut stream = self
            .endpoint()
            .stream(
                "/etcdserverpb.Lease/LeaseKeepAlive",
                Some(wire::LeaseId { id }.encode_to_vec().into()),
                DEADLINE,
                REQUIRE_LEADER,
            )
            .await?;
        let data = tokio::time::timeout(DEADLINE, stream.recv())
            .await??
            .context("etcd closed the lease stream")?;
        stream.finish_send();
        let response = wire::LeaseKeepAliveResponse::decode(data)?;
        ensure!(response.id == id, "etcd returned a different lease");
        Ok(response.ttl)
    }
}

#[derive(Clone)]
struct Keys {
    objects: Vec<u8>,
    writer: Vec<u8>,
    receipt: Vec<u8>,
    revision_base: Vec<u8>,
    importing: Vec<u8>,
}

impl Keys {
    fn new(prefix: &str) -> Self {
        Self {
            objects: format!("{prefix}/v1/objects/").into_bytes(),
            writer: format!("{prefix}/v1/writer").into_bytes(),
            receipt: format!("{prefix}/v1/receipt").into_bytes(),
            revision_base: format!("{prefix}/v1/revision-base").into_bytes(),
            importing: format!("{prefix}/v1/importing").into_bytes(),
        }
    }

    fn object(&self, key: &ObjectKey) -> Vec<u8> {
        [
            &self.objects[..],
            format!(
                "{}/{}/{}/{}",
                key.group, key.resource, key.namespace, key.name
            )
            .as_bytes(),
        ]
        .concat()
    }

    fn object_key(&self, key: &[u8]) -> Result<ObjectKey> {
        let key = std::str::from_utf8(
            key.strip_prefix(self.objects.as_slice())
                .context("invalid etcd object prefix")?,
        )?;
        let fields: Vec<_> = key.split('/').collect();
        let [group, resource, ns, name] = fields.as_slice() else {
            bail!("invalid etcd object key");
        };
        ensure!(
            !name.is_empty() && !resource.is_empty(),
            "empty etcd object name or resource"
        );
        Ok(ObjectKey::new(group, resource, ns, name))
    }

    fn end(&self) -> Vec<u8> {
        prefix_end(&self.objects)
    }
}

fn prefix_end(prefix: &[u8]) -> Vec<u8> {
    let mut end = prefix.to_vec();
    *end.last_mut().expect("object prefix") += 1;
    end
}

pub(crate) struct Backend {
    me: Weak<Backend>,
    client: Client,
    keys: Keys,
    cluster_id: u64,
    revision_base: u64,
    token: Vec<u8>,
    lease: AtomicI64,
    owns_lease: AtomicBool,
    watch_ready: AtomicBool,
    store: Weak<Store>,
    progress: Notify,
    watch_restart: Notify,
    write_lock: tokio::sync::Mutex<()>,
    runtime: tokio::runtime::Handle,
}

impl Backend {
    pub async fn open(
        config: &ServerIntegrations,
        store: &Arc<Store>,
        dir: &Path,
    ) -> Result<Arc<Self>> {
        Self::open_inner(config, store, dir, false).await
    }

    async fn open_inner(
        config: &ServerIntegrations,
        store: &Arc<Store>,
        dir: &Path,
        import: bool,
    ) -> Result<Arc<Self>> {
        let client = Client::new(config)?;
        let prefix = config
            .etcd_prefix
            .as_deref()
            .context("missing etcd prefix")?;
        let keys = Keys::new(prefix);
        let initial = client
            .range(point(&keys.writer))
            .await
            .context("connect to external etcd")?;
        let cluster_id = header(initial.header)?.cluster_id;
        let marker = marker_value(prefix, cluster_id);
        let marker_path = dir.join(MARKER);
        if let Ok(existing) = std::fs::read_to_string(&marker_path) {
            ensure!(
                existing == marker,
                "the data directory belongs to a different etcd cluster or prefix"
            );
        }

        let mut backend = Self {
            me: Weak::new(),
            client,
            keys,
            cluster_id,
            revision_base: 0,
            token: uuid().into_bytes(),
            lease: AtomicI64::new(0),
            owns_lease: AtomicBool::new(false),
            watch_ready: AtomicBool::new(false),
            store: Arc::downgrade(store),
            progress: Notify::new(),
            watch_restart: Notify::new(),
            write_lock: tokio::sync::Mutex::new(()),
            runtime: tokio::runtime::Handle::current(),
        };
        backend.acquire().await?;
        let result = async {
            // An offline importer can set the revision base and finish
            // between the initial connection and writer acquisition.
            let base = backend.client.range(point(&backend.keys.revision_base)).await?;
            backend.revision(base.header)?;
            if let Some(kv) = base.kvs.first() {
                backend.revision_base = std::str::from_utf8(&kv.value)?
                    .parse::<u64>()
                    .context("invalid etcd revision base")?;
            }
            if !import {
                let importing = backend.client.range(point(&backend.keys.importing)).await?;
                backend.revision(importing.header)?;
                ensure!(importing.kvs.is_empty(), "etcd import is incomplete; finish the offline import before starting the API server");
            }
            backend.snapshot().await?;
            let mut stream = backend.open_watch().await?;
            backend.confirm_watch(&mut stream).await?;
            std::fs::create_dir_all(dir)?;
            if !marker_path.exists() {
                use std::io::Write;
                let mut file = std::fs::OpenOptions::new().create_new(true).write(true).open(&marker_path)?;
                file.write_all(marker.as_bytes())?;
                file.sync_all()?;
            } else {
                ensure!(std::fs::read_to_string(&marker_path)? == marker, "the data directory belongs to a different etcd cluster or prefix");
            }
            backend.watch_ready.store(true, Ordering::Release);
            Ok::<_, anyhow::Error>(stream)
        }.await;
        let stream = match result {
            Ok(stream) => stream,
            Err(error) => {
                backend.revoke().await;
                return Err(error);
            }
        };
        let backend = Arc::new_cyclic(|me| Self {
            me: me.clone(),
            ..backend
        });
        store.set_replicator(backend.clone());
        tokio::spawn(maintain_lease(Arc::downgrade(&backend)));
        tokio::spawn(watch(Arc::downgrade(&backend), stream));
        Ok(backend)
    }

    async fn acquire(&self) -> Result<()> {
        let grant: wire::LeaseGrantResponse = self
            .client
            .rpc(
                "/etcdserverpb.Lease/LeaseGrant",
                wire::LeaseGrant { ttl: LEASE_TTL },
            )
            .await?;
        self.revision(grant.header)?;
        ensure!(
            grant.id != 0 && grant.ttl > 0 && grant.error.is_empty(),
            "etcd refused the writer lease"
        );
        let result = self
            .client
            .txn(
                vec![version(&self.keys.writer, 0)],
                vec![put(&self.keys.writer, self.token.clone(), grant.id)],
            )
            .await?;
        self.revision(result.header)?;
        ensure!(
            result.succeeded,
            "another litek8s API server owns the etcd prefix writer lease"
        );
        self.lease.store(grant.id, Ordering::Release);
        self.owns_lease.store(true, Ordering::Release);
        Ok(())
    }

    pub(crate) async fn revoke(&self) {
        self.owns_lease.store(false, Ordering::Release);
        let id = self.lease.swap(0, Ordering::AcqRel);
        if id != 0 {
            let _: Result<wire::Empty> = self
                .client
                .rpc("/etcdserverpb.Lease/LeaseRevoke", wire::LeaseId { id })
                .await;
        }
    }

    pub fn ready(&self) -> bool {
        self.owns_lease.load(Ordering::Acquire) && self.watch_ready.load(Ordering::Acquire)
    }

    fn revision(&self, h: Option<wire::Header>) -> Result<i64> {
        let h = header(h)?;
        ensure!(
            h.cluster_id == self.cluster_id,
            "etcd endpoints refer to different clusters"
        );
        Ok(h.revision)
    }

    fn kubernetes_rv(&self, revision: i64) -> Result<u64> {
        u64::try_from(revision)?
            .checked_add(self.revision_base)
            .context("external etcd resourceVersion overflow")
    }

    fn etcd_rv(&self, revision: u64) -> Result<i64> {
        Ok(revision
            .checked_sub(self.revision_base)
            .context("resourceVersion predates this etcd backend")?
            .try_into()?)
    }

    pub async fn barrier(&self, minimum: Option<u64>) -> Result<()> {
        ensure!(
            self.ready(),
            "external etcd is unavailable or its read view is catching up"
        );
        let result = self.client.range(point(&self.keys.writer)).await?;
        let rv = self.kubernetes_rv(self.revision(result.header)?)?;
        ensure!(
            result.kvs.first().is_some_and(|kv| kv.value == self.token),
            "this API server has lost its etcd writer lease"
        );
        let store = self.store.upgrade().context("etcd read view is closed")?;
        let target = rv.max(minimum.unwrap_or(0));
        if store.current_rv() < target {
            self.progress.notify_one();
            if !store.wait_for_rv(target, DEADLINE).await {
                if store.current_rv() < rv {
                    self.watch_restart.notify_one();
                }
                bail!("external etcd read view has not reached resourceVersion {target}");
            }
        }
        Ok(())
    }

    async fn snapshot(&self) -> Result<()> {
        let (objects, rv) = self.read_objects(self.keys.objects.clone(), 0).await?;
        let store = self.store.upgrade().context("etcd read view is closed")?;
        store.restore(objects, rv);
        Ok(())
    }

    /// Serve a continued list from the same etcd snapshot as its first page.
    pub(crate) async fn list_at(
        &self,
        group: &str,
        resource: &str,
        namespace: Option<&str>,
        rv: u64,
    ) -> Result<Vec<Value>, StoreError> {
        let revision = self
            .etcd_rv(rv)
            .ok()
            .filter(|&r| r > 0)
            .ok_or(StoreError::Gone)?;
        let mut prefix = self.keys.objects.clone();
        prefix.extend_from_slice(format!("{group}/{resource}/").as_bytes());
        if let Some(namespace) = namespace {
            prefix.extend_from_slice(namespace.as_bytes());
            prefix.push(b'/');
        }
        let (mut objects, _) = self.read_objects(prefix, revision).await.map_err(|error| {
            if error
                .downcast_ref::<GrpcStatus>()
                .is_some_and(|status| status.code == 11 && status.message.contains("compacted"))
            {
                StoreError::Gone
            } else {
                StoreError::Unavailable(error.to_string())
            }
        })?;
        objects.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Ok(objects.into_iter().map(|(_, object)| object).collect())
    }

    async fn read_objects(
        &self,
        prefix: Vec<u8>,
        revision: i64,
    ) -> Result<(Vec<(ObjectKey, Value)>, u64)> {
        let mut objects = Vec::new();
        let mut request = wire::Range {
            range_end: prefix_end(&prefix),
            key: prefix,
            revision,
            limit: 256,
            sort_order: 1,
        };
        loop {
            let response = match self.client.range(request.clone()).await {
                Ok(response) => response,
                Err(error) if request.limit > 1 && range_too_large(&error) => {
                    request.limit /= 2;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let revision = self.revision(response.header)?;
            if request.revision == 0 {
                request.revision = revision;
            }
            for kv in &response.kvs {
                let key = self.keys.object_key(&kv.key)?;
                let mut object: Value = serde_json::from_slice(&kv.value)?;
                stamp(&mut object, self.kubernetes_rv(kv.mod_revision)?)?;
                objects.push((key, object));
            }
            if !response.more {
                break;
            }
            request.key = response
                .kvs
                .last()
                .context("empty etcd snapshot page with more results")?
                .key
                .clone();
            request.key.push(0);
        }
        Ok((objects, self.kubernetes_rv(request.revision)?))
    }

    async fn open_watch(&self) -> Result<super::grpc::GrpcStream> {
        let store = self.store.upgrade().context("etcd read view is closed")?;
        let start_revision = self.etcd_rv(store.current_rv())? + 1;
        let request = wire::WatchRequest {
            request: Some(wire::watch::Request::Create(wire::WatchCreate {
                key: self.keys.objects.clone(),
                range_end: self.keys.end(),
                start_revision,
                fragment: true,
            })),
        };
        self.client
            .endpoint()
            .stream(
                "/etcdserverpb.Watch/Watch",
                Some(request.encode_to_vec().into()),
                DEADLINE,
                REQUIRE_LEADER,
            )
            .await
    }

    async fn confirm_watch(&self, stream: &mut super::grpc::GrpcStream) -> Result<()> {
        let data = tokio::time::timeout(DEADLINE, stream.recv())
            .await??
            .context("etcd closed the watch")?;
        let response = wire::WatchResponse::decode(data)?;
        self.revision(response.header)?;
        ensure!(
            response.created && !response.canceled,
            "etcd rejected the prefix watch"
        );
        Ok(())
    }

    pub(crate) async fn write(&self, mutation: Mutation) -> Result<Value, StoreError> {
        self.write_with_event_mirror(mutation, None).await
    }

    pub(crate) async fn delete_event(&self, mutation: Mutation, mirror: super::server::EventDeleteFence) -> Result<Value, StoreError> {
        self.write_with_event_mirror(mutation, Some(mirror)).await
    }

    async fn write_with_event_mirror(&self, mutation: Mutation, mirror: Option<super::server::EventDeleteFence>) -> Result<Value, StoreError> {
        let unavailable = |e: anyhow::Error| StoreError::Unavailable(e.to_string());
        let _permit = tokio::time::timeout(DEADLINE, self.write_lock.lock())
            .await
            .map_err(|_| StoreError::Unavailable("external etcd writer is busy".into()))?;
        if !self.ready() {
            return Err(StoreError::Unavailable(
                "external etcd is unavailable or its read view is catching up".into(),
            ));
        }
        let store = self
            .store
            .upgrade()
            .ok_or_else(|| StoreError::Unavailable("etcd read view is closed".into()))?;
        let key = self.keys.object(&mutation.key);
        let fence = value(&self.keys.writer, self.token.clone());
        let before = store.current_rv();
        let other = if let Some((key, rv)) = &mutation.precondition {
            if store.resource_version_of(key) != Some(*rv) {
                return Err(StoreError::Conflict);
            }
            Some(modification(&self.keys.object(key), self.etcd_rv(*rv).map_err(unavailable)?))
        } else {
            None
        };
        if let Some(absent) = &mutation.absent
            && store.resource_version_of(absent).is_some()
        {
            return Err(StoreError::Conflict);
        }
        let current = store.get(&mutation.key);
        let (precondition, op, mut object) = match mutation.kind {
            MutationKind::Create => {
                if current.is_some() {
                    return Err(StoreError::AlreadyExists);
                }
                let raw = mutation
                    .object
                    .ok_or_else(|| StoreError::Unavailable("missing object".into()))?;
                (
                    version(&key, 0),
                    put(&key, raw.get().as_bytes().to_vec(), 0),
                    serde_json::from_str(raw.get()).map_err(|e| unavailable(e.into()))?,
                )
            }
            MutationKind::Update | MutationKind::Delete => {
                let old = current.ok_or(StoreError::NotFound)?;
                let rv = super::store::resource_version(&old).ok_or(StoreError::Conflict)?;
                if mutation.expected_rv.is_some_and(|expected| rv != expected) {
                    return Err(StoreError::Conflict);
                }
                let precondition = modification(&key, self.etcd_rv(rv).map_err(unavailable)?);
                if mutation.kind == MutationKind::Update {
                    let raw = mutation
                        .object
                        .ok_or_else(|| StoreError::Unavailable("missing object".into()))?;
                    (
                        precondition,
                        put(&key, raw.get().as_bytes().to_vec(), 0),
                        serde_json::from_str(raw.get()).map_err(|e| unavailable(e.into()))?,
                    )
                } else {
                    let op = wire::Op {
                        request: Some(wire::op::Request::Delete(wire::Delete { key: key.clone() })),
                    };
                    (precondition, op, old)
                }
            }
        };
        let nonce = uuid().into_bytes();
        let mut ops = vec![op];
        // A delete-only transaction can free space during a NOSPACE alarm.
        if mutation.kind != MutationKind::Delete {
            ops.push(put(&self.keys.receipt, nonce.clone(), 0));
        }
        let mut compares = vec![fence, precondition];
        compares.extend(other);
        if let Some(absent) = &mutation.absent {
            compares.push(version(&self.keys.object(absent), 0));
        }
        // The finalizer decision already observed this peer. A newer object
        // fails the revision compare; it is not a new delete target. The
        // transaction stays delete-only so a NOSPACE alarm can still free space.
        let mirror = if let Some(mirror) = mirror {
            let mirror_key = self.keys.object(&mirror.key);
            match mirror.action {
                super::server::EventDeleteAction::DeleteAt(rv) => {
                    compares.push(modification(&mirror_key, self.etcd_rv(rv).map_err(unavailable)?));
                    ops.push(wire::Op {
                        request: Some(wire::op::Request::Delete(wire::Delete { key: mirror_key.clone() })),
                    });
                    Some((mirror.key, mirror_key))
                }
                super::server::EventDeleteAction::Leave(Some(rv)) => {
                    compares.push(modification(&mirror_key, self.etcd_rv(rv).map_err(unavailable)?));
                    None
                }
                super::server::EventDeleteAction::Leave(None) => {
                    compares.push(version(&mirror_key, 0));
                    None
                }
            }
        } else {
            None
        };
        let committed = match self.client.txn(compares, ops).await {
            Ok(result) => {
                let revision = self.revision(result.header).map_err(unavailable)?;
                if !result.succeeded {
                    self.barrier(None).await.map_err(unavailable)?;
                    return Err(if mutation.kind == MutationKind::Create
                        && ((mutation.precondition.is_none() && mutation.absent.is_none())
                            || store.resource_version_of(&mutation.key).is_some())
                    {
                        StoreError::AlreadyExists
                    } else {
                        StoreError::Conflict
                    });
                }
                self.kubernetes_rv(revision).map_err(unavailable)?
            }
            Err(error)
                if error
                    .downcast_ref::<GrpcStatus>()
                    .is_some_and(|status| matches!(status.code, 3 | 7 | 9 | 16)) =>
            {
                return Err(unavailable(error));
            }
            Err(_) if mutation.kind == MutationKind::Delete => {
                let response = self
                    .client
                    .range(point(&key))
                    .await
                    .map_err(|_| indeterminate())?;
                let revision = self
                    .revision(response.header)
                    .map_err(|_| indeterminate())?;
                let through = self.kubernetes_rv(revision).map_err(|_| indeterminate())?;
                if !response.kvs.is_empty() {
                    return Err(indeterminate());
                }
                if let Some((_, key)) = &mirror {
                    let response = self.client.range(point(key)).await.map_err(|_| indeterminate())?;
                    self.revision(response.header).map_err(|_| indeterminate())?;
                    if !response.kvs.is_empty() {
                        return Err(indeterminate());
                    }
                }
                self.progress.notify_one();
                if !store.wait_for_rv(through, DEADLINE).await {
                    self.watch_restart.notify_one();
                    return Err(indeterminate());
                }
                let deleted = store
                    .deletion_revision(&mutation.key, before, through)
                    .ok_or_else(indeterminate)?;
                if let Some((mirror, _)) = &mirror
                    && store.deletion_revision(mirror, before, through) != Some(deleted)
                {
                    return Err(indeterminate());
                }
                deleted
            }
            Err(_) => {
                // The write might have committed. The receipt is written in
                // the same transaction and the local writer is serialized.
                // Never send the same mutation a second time.
                let receipt = self
                    .client
                    .range(point(&self.keys.receipt))
                    .await
                    .map_err(|_| indeterminate())?;
                self.revision(receipt.header).map_err(|_| indeterminate())?;
                let revision = receipt
                    .kvs
                    .first()
                    .filter(|kv| kv.value == nonce)
                    .ok_or_else(indeterminate)?
                    .mod_revision;
                eprintln!(
                    "apiserver: etcd confirmed committed transaction after losing its response (revision {revision})"
                );
                self.kubernetes_rv(revision).map_err(unavailable)?
            }
        };
        self.progress.notify_one();
        if !store.wait_for_rv(committed, DEADLINE).await {
            self.watch_restart.notify_one();
            return Err(StoreError::Unavailable(
                "etcd committed the mutation but the API read view has not caught up".into(),
            ));
        }
        stamp(&mut object, committed).map_err(unavailable)?;
        Ok(object)
    }

    pub(crate) fn delete_event_blocking(&self, mutation: Mutation, mirror: super::server::EventDeleteFence) -> Result<Value, StoreError> {
        self.write_blocking(mutation, Some(mirror))
    }

    fn write_blocking(&self, mutation: Mutation, mirror: Option<super::server::EventDeleteFence>) -> Result<Value, StoreError> {
        let backend = self
            .me
            .upgrade()
            .ok_or_else(|| StoreError::Unavailable("etcd is shutting down".into()))?;
        let task = self
            .runtime
            .spawn(async move { backend.write_with_event_mirror(mutation, mirror).await });
        let result = if tokio::runtime::Handle::try_current().is_ok() {
            tokio::task::block_in_place(|| self.runtime.block_on(task))
        } else {
            self.runtime.block_on(task)
        };
        result.map_err(|_| StoreError::Unavailable("etcd writer stopped".into()))?
    }
}

impl Replicator for Backend {
    fn replicate(&self, mutation: Mutation) -> Result<Value, StoreError> {
        self.write_blocking(mutation, None)
    }
}

async fn maintain_lease(backend: Weak<Backend>) {
    loop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let Some(backend) = backend.upgrade() else {
            return;
        };
        let id = backend.lease.load(Ordering::Acquire);
        if id == 0 {
            return;
        }
        match backend.client.keep_alive(id).await {
            Ok(ttl) if ttl > 0 => backend.owns_lease.store(true, Ordering::Release),
            Ok(_) => {
                backend.owns_lease.store(false, Ordering::Release);
                let _lock = backend.write_lock.lock().await;
                if let Err(error) = backend.acquire().await {
                    eprintln!("apiserver: etcd writer lease unavailable: {error:#}");
                }
            }
            Err(error) => {
                backend.owns_lease.store(false, Ordering::Release);
                backend.client.rotate();
                eprintln!("apiserver: etcd keepalive failed: {error:#}");
            }
        }
    }
}

async fn watch(backend: Weak<Backend>, mut stream: super::grpc::GrpcStream) {
    let mut fragments = Vec::new();
    loop {
        let Some(active) = backend.upgrade() else {
            return;
        };
        let received = tokio::select! {
            received = stream.recv() => received.and_then(|data| data.context("etcd closed the watch")),
            _ = active.watch_restart.notified() => Err(anyhow::anyhow!("etcd watch did not catch up to a confirmed revision")),
            _ = active.progress.notified() => {
                let request = wire::WatchRequest { request: Some(wire::watch::Request::Progress(wire::Empty {})) };
                match tokio::time::timeout(DEADLINE, stream.send(request.encode_to_vec())).await {
                    Ok(Ok(())) => continue,
                    _ => Err(anyhow::anyhow!("etcd watch progress request failed")),
                }
            }
            _ = tokio::time::sleep(Duration::from_secs(10)) => continue,
        };
        let result = received.and_then(|data| apply_watch(&active, wire::WatchResponse::decode(data)?, &mut fragments));
        match &result {
            Ok(false) => continue,
            Ok(true) => {
                eprintln!("apiserver: etcd watch history compacted, rebuilding the read view")
            }
            Err(error) => eprintln!("apiserver: etcd watch disconnected: {error:#}"),
        }
        fragments.clear();
        active.watch_ready.store(false, Ordering::Release);
        active.client.rotate();
        let mut rebuild = result.unwrap_or(false);
        drop(active);
        if !rebuild {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        loop {
            let Some(active) = backend.upgrade() else {
                return;
            };
            let reconnect = async {
                if rebuild {
                    active.snapshot().await?;
                    rebuild = false;
                }
                let mut stream = active.open_watch().await?;
                let data = tokio::time::timeout(DEADLINE, stream.recv())
                    .await??
                    .context("etcd closed the watch")?;
                let response = wire::WatchResponse::decode(data)?;
                if response.compact_revision != 0 {
                    rebuild = true;
                    bail!("etcd watch revision was compacted");
                }
                active.revision(response.header)?;
                ensure!(
                    response.created && !response.canceled,
                    "etcd rejected the prefix watch"
                );
                Ok::<_, anyhow::Error>(stream)
            }
            .await;
            match reconnect {
                Ok(connected) => {
                    stream = connected;
                    active.watch_ready.store(true, Ordering::Release);
                    active.progress.notify_one();
                    break;
                }
                Err(error) => {
                    eprintln!("apiserver: etcd watch reconnect failed: {error:#}");
                    active.client.rotate();
                }
            }
            drop(active);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

fn apply_watch(backend: &Backend, mut response: wire::WatchResponse, fragments: &mut Vec<wire::Event>) -> Result<bool> {
    if response.compact_revision != 0 {
        // etcd can cancel a historical watch with a zero header revision.
        // The replacement snapshot must still verify the cluster identity.
        return Ok(true);
    }
    ensure!(
        !response.canceled,
        "etcd canceled the watch: {}",
        response.cancel_reason
    );
    let revision = backend.revision(response.header)?;
    if response.fragment {
        fragments.append(&mut response.events);
        return Ok(false);
    }
    let store = backend
        .store
        .upgrade()
        .context("etcd read view is closed")?;
    if fragments.is_empty() && response.events.is_empty() && !response.created {
        store.external_progress(backend.kubernetes_rv(revision)?);
        return Ok(false);
    }
    let events = fragments.drain(..).chain(response.events).map(|event| {
        let kv = event.kv.context("etcd watch event has no object key")?;
        let key = backend.keys.object_key(&kv.key)?;
        let object = match event.kind {
            0 => Some(serde_json::from_slice(&kv.value)?),
            1 => None,
            _ => bail!("unrecognized etcd watch event"),
        };
        Ok((key, object, backend.kubernetes_rv(kv.mod_revision)?))
    }).collect::<Result<Vec<_>>>()?;
    store.apply_external(events);
    Ok(false)
}

fn marker_value(prefix: &str, cluster_id: u64) -> String {
    format!("v1\n{prefix}\n{cluster_id}\n")
}

pub(crate) fn validate_data_dir(dir: Option<&Path>, config: &ServerIntegrations) -> Result<()> {
    if let Some(dir) = dir {
        let marked = dir.join(MARKER).exists();
        if config.storage_backend == StorageBackend::Etcd {
            ensure!(
                !dir.join("objects.wal").exists(),
                "the data directory has a WAL; use an offline cutover and a new identity directory"
            );
            if marked {
                let marker = std::fs::read_to_string(dir.join(MARKER))?;
                ensure!(
                    marker.lines().nth(1) == config.etcd_prefix.as_deref(),
                    "the data directory belongs to a different etcd prefix"
                );
            }
        } else {
            ensure!(
                !marked,
                "the data directory belongs to external etcd; use an offline reverse export and a new data directory"
            );
        }
    }
    Ok(())
}

fn stamp(object: &mut Value, rv: u64) -> Result<()> {
    let meta = object
        .get_mut("metadata")
        .and_then(Value::as_object_mut)
        .context("stored object has no metadata")?;
    meta.insert("resourceVersion".into(), Value::String(rv.to_string()));
    Ok(())
}

fn header(header: Option<wire::Header>) -> Result<wire::Header> {
    let header = header.context("etcd response has no header")?;
    ensure!(
        header.revision > 0 && header.cluster_id != 0,
        "etcd response header has no revision or cluster ID"
    );
    Ok(header)
}

fn point(key: &[u8]) -> wire::Range {
    wire::Range {
        key: key.to_vec(),
        ..Default::default()
    }
}

fn range_too_large(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<GrpcStatus>()
        .is_some_and(|status| status.code == 8)
        || error.chain().any(|cause| {
            cause
                .to_string()
                .contains("gRPC response exceeds the message limit")
        })
}

fn put(key: &[u8], value: Vec<u8>, lease: i64) -> wire::Op {
    wire::Op {
        request: Some(wire::op::Request::Put(wire::Put {
            key: key.to_vec(),
            value,
            lease,
        })),
    }
}

fn version(key: &[u8], version: i64) -> wire::Compare {
    wire::Compare {
        target: 0,
        key: key.to_vec(),
        value: Some(wire::compare::Value::Version(version)),
    }
}

fn modification(key: &[u8], revision: i64) -> wire::Compare {
    wire::Compare {
        target: 2,
        key: key.to_vec(),
        value: Some(wire::compare::Value::Modification(revision)),
    }
}

fn value(key: &[u8], bytes: Vec<u8>) -> wire::Compare {
    wire::Compare {
        target: 3,
        key: key.to_vec(),
        value: Some(wire::compare::Value::Bytes(bytes)),
    }
}

fn uuid() -> String {
    super::server::random_uid()
}

fn indeterminate() -> StoreError {
    StoreError::Unavailable(
        "etcd mutation outcome is indeterminate; read the object before retrying".into(),
    )
}
