//! External etcd is authoritative. The Store has no WAL in this mode. A
//! prefix watch alone updates its indexed view, and a linearizable range
//! plus watch progress establishes that current reads see committed state.

pub(crate) mod migration;
pub(crate) mod multi;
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

use super::encryption::Encryption;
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
                rustls::crypto::aws_lc_rs::default_provider(),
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
        self.txn_request(wire::Txn { compare, success }).await
    }

    async fn txn_request(&self, request: wire::Txn) -> Result<wire::TxnResponse> {
        self.rpc("/etcdserverpb.KV/Txn", request).await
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
    identity: Vec<u8>,
    human_client_ca: Vec<u8>,
    frontend_security: Vec<u8>,
    allocations: Vec<u8>,
}

impl Keys {
    fn new(prefix: &str) -> Self {
        Self {
            objects: format!("{prefix}/v1/objects/").into_bytes(),
            writer: format!("{prefix}/v1/writer").into_bytes(),
            receipt: format!("{prefix}/v1/receipt").into_bytes(),
            revision_base: format!("{prefix}/v1/revision-base").into_bytes(),
            importing: format!("{prefix}/v1/importing").into_bytes(),
            identity: format!("{prefix}/v1/identity").into_bytes(),
            human_client_ca: format!("{prefix}/v1/human-client-ca").into_bytes(),
            frontend_security: format!("{prefix}/v1/frontend-security/").into_bytes(),
            allocations: format!("{prefix}/v1/allocations").into_bytes(),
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
    encryption: Option<Arc<Encryption>>,
    cluster_id: u64,
    revision_base: u64,
    token: Vec<u8>,
    multi: Option<multi::Multi>,
    allow_shared_identity: bool,
    lease: AtomicI64,
    owns_lease: AtomicBool,
    watch_ready: AtomicBool,
    store: Weak<Store>,
    progress: Notify,
    watch_restart: Notify,
    write_lock: tokio::sync::Mutex<()>,
    runtime: tokio::runtime::Handle,
}

enum Mode {
    Single,
    Multi(multi::Options),
    Import,
    Export,
    Rewrite,
}

impl Backend {
    pub(super) async fn open(
        config: &ServerIntegrations,
        store: &Arc<Store>,
        dir: &Path,
        multi: Option<multi::Options>,
        encryption: Option<Arc<Encryption>>,
    ) -> Result<Arc<Self>> {
        Self::open_inner(
            config,
            store,
            dir,
            encryption,
            multi.map_or(Mode::Single, Mode::Multi),
        )
        .await
    }

    async fn open_inner(
        config: &ServerIntegrations,
        store: &Arc<Store>,
        dir: &Path,
        encryption: Option<Arc<Encryption>>,
        mode: Mode,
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
            encryption,
            cluster_id,
            revision_base: 0,
            token: uuid().into_bytes(),
            multi: None,
            allow_shared_identity: matches!(mode, Mode::Export | Mode::Rewrite),
            lease: AtomicI64::new(0),
            owns_lease: AtomicBool::new(false),
            watch_ready: AtomicBool::new(false),
            store: Arc::downgrade(store),
            progress: Notify::new(),
            watch_restart: Notify::new(),
            write_lock: tokio::sync::Mutex::new(()),
            runtime: tokio::runtime::Handle::current(),
        };
        let reacquire = matches!(mode, Mode::Single);
        if !matches!(mode, Mode::Multi(_)) {
            backend.acquire().await?;
        }
        let prepare = async {
            // An offline importer can set the revision base and finish
            // between the initial connection and writer acquisition.
            let base = backend
                .client
                .range(point(&backend.keys.revision_base))
                .await?;
            backend.revision(base.header)?;
            if let Some(kv) = base.kvs.first() {
                backend.revision_base = std::str::from_utf8(&kv.value)?
                    .parse::<u64>()
                    .context("invalid etcd revision base")?;
            }
            if !matches!(mode, Mode::Import) {
                let importing = backend.client.range(point(&backend.keys.importing)).await?;
                backend.revision(importing.header)?;
                ensure!(
                    importing.kvs.is_empty(),
                    "etcd import is incomplete; finish the offline import before starting the API server"
                );
            }
            let stream = if let Mode::Multi(options) = mode {
                backend.snapshot().await?;
                let base_revision = base.kvs.first().map_or(0, |kv| kv.mod_revision);
                // Only stage after read-only checks, before creating shared identity.
                crate::compatibility::record(dir, crate::compatibility::Storage::Etcd, false)?;
                backend.multi = Some(
                    multi::Multi::open(
                        &backend,
                        store,
                        dir,
                        options,
                        config,
                        base_revision,
                    )
                    .await?,
                );
                let mut stream = backend.open_watch().await?;
                backend.confirm_watch(&mut stream).await?;
                stream
            } else {
                // Large snapshots can outlast the initial lease. Renew
                // during startup without reacquiring after a lost fence.
                let initialize_view = async {
                    backend.snapshot().await?;
                    let mut stream = backend.open_watch().await?;
                    backend.confirm_watch(&mut stream).await?;
                    backend.writer_revision().await?;
                    Ok::<_, anyhow::Error>(stream)
                };
                tokio::select! {
                    result = initialize_view => result?,
                    error = backend.startup_lease_error() => return Err(error),
                }
            };
            std::fs::create_dir_all(dir)?;
            if reacquire {
                crate::compatibility::record(dir, crate::compatibility::Storage::Etcd, false)?;
            }
            if !marker_path.exists() {
                use std::io::Write;
                let mut file = std::fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&marker_path)?;
                file.write_all(marker.as_bytes())?;
                file.sync_all()?;
            } else {
                ensure!(
                    std::fs::read_to_string(&marker_path)? == marker,
                    "the data directory belongs to a different etcd cluster or prefix"
                );
            }
            backend.watch_ready.store(true, Ordering::Release);
            Ok::<_, anyhow::Error>(stream)
        };
        let result = prepare.await;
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
        if backend.multi.is_none() {
            tokio::spawn(maintain_lease(Arc::downgrade(&backend), reacquire));
        }
        tokio::spawn(watch(Arc::downgrade(&backend), stream));
        Ok(backend)
    }

    pub(crate) fn start_election(self: &Arc<Self>) {
        tokio::spawn(multi::elect(Arc::downgrade(self)));
    }

    async fn startup_lease_error(&self) -> anyhow::Error {
        let id = self.lease.load(Ordering::Acquire);
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            match self.client.keep_alive(id).await {
                Ok(ttl) if ttl > 0 => {}
                Ok(_) => return anyhow::anyhow!("etcd writer lease expired during startup"),
                Err(error) => return error.context("renew etcd writer lease during startup"),
            }
        }
    }

    async fn grant(&self) -> Result<i64> {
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
        Ok(grant.id)
    }

    async fn acquire(&self) -> Result<()> {
        let mut compare = vec![version(&self.keys.writer, 0)];
        if !self.allow_shared_identity {
            compare.push(version(&self.keys.identity, 0));
        }
        let id = self.grant().await?;
        let result = self
            .client
            .txn(
                compare,
                vec![put(&self.keys.writer, self.token.clone(), id)],
            )
            .await;
        let result = match result {
            Ok(result) if result.succeeded => result,
            other => {
                self.revoke_lease(id).await;
                self.revision(other?.header)?;
                if !self.allow_shared_identity {
                    let identity = self.client.range(point(&self.keys.identity)).await?;
                    self.revision(identity.header)?;
                    ensure!(
                        identity.kvs.is_empty(),
                        "this etcd prefix uses multi-server mode; set --etcd-api-endpoint"
                    );
                }
                bail!("another litek8s API server owns the etcd prefix writer lease");
            }
        };
        self.revision(result.header)?;
        self.lease.store(id, Ordering::Release);
        self.owns_lease.store(true, Ordering::Release);
        Ok(())
    }

    pub(crate) async fn revoke(&self) {
        if let Some(multi) = &self.multi {
            multi.stop(self).await;
            return;
        }
        self.owns_lease.store(false, Ordering::Release);
        self.revoke_lease(self.lease.swap(0, Ordering::AcqRel))
            .await;
    }

    async fn revoke_lease(&self, id: i64) {
        if id != 0 {
            let _: Result<wire::Empty> = self
                .client
                .rpc("/etcdserverpb.Lease/LeaseRevoke", wire::LeaseId { id })
                .await;
        }
    }

    pub fn ready(&self) -> bool {
        (self.multi.is_some() || self.owns_lease.load(Ordering::Acquire))
            && self.watch_ready.load(Ordering::Acquire)
    }

    pub(crate) fn multi(&self) -> Option<&multi::Multi> {
        self.multi.as_ref()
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

    async fn writer_revision(&self) -> Result<i64> {
        let result = self.client.range(point(&self.keys.writer)).await?;
        ensure!(
            result.kvs.first().is_some_and(|kv| kv.value == self.token),
            "this API server has lost its etcd writer lease"
        );
        self.revision(result.header)
    }

    pub async fn barrier(&self, minimum: Option<u64>) -> Result<Option<multi::Writer>> {
        ensure!(
            self.ready(),
            "external etcd is unavailable or its read view is catching up"
        );
        let (revision, writer) = if self.multi.is_some() {
            let result = self.client.range(point(&self.keys.writer)).await?;
            let revision = self.revision(result.header)?;
            let writer = result
                .kvs
                .into_iter()
                .next()
                .map(multi::Writer::decode)
                .transpose()?;
            (revision, writer)
        } else {
            (self.writer_revision().await?, None)
        };
        self.wait_view(self.kubernetes_rv(revision)?, minimum)
            .await?;
        Ok(writer)
    }

    async fn wait_view(&self, rv: u64, minimum: Option<u64>) -> Result<()> {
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
        let mut request = object_range(prefix, revision);
        loop {
            let (page, more) = self.object_page(&mut request).await?;
            for kv in page {
                let key = self.keys.object_key(&kv.key)?;
                let mut object = self.decode_object(&key, &kv)?;
                stamp(&mut object, self.kubernetes_rv(kv.mod_revision)?)?;
                objects.push((key, object));
            }
            if !more {
                break;
            }
        }
        Ok((objects, self.kubernetes_rv(request.revision)?))
    }

    async fn object_page(&self, request: &mut wire::Range) -> Result<(Vec<wire::KeyValue>, bool)> {
        let response = loop {
            match self.client.range(request.clone()).await {
                Ok(response) => break response,
                Err(error) if request.limit > 1 && range_too_large(&error) => request.limit /= 2,
                Err(error) => return Err(error),
            }
        };
        let revision = self.revision(response.header)?;
        if request.revision == 0 {
            request.revision = revision;
        }
        if response.more {
            let last = response
                .kvs
                .last()
                .context("empty etcd snapshot page with more results")?;
            request.key.clone_from(&last.key);
            request.key.push(0);
        }
        Ok((response.kvs, response.more))
    }

    fn decode_object(&self, key: &ObjectKey, kv: &wire::KeyValue) -> Result<Value> {
        let (bytes, _) =
            Encryption::open_etcd(self.encryption.as_deref(), key, &kv.key, &kv.value)?;
        serde_json::from_slice(&bytes).context("invalid etcd object JSON")
    }

    fn object_value(&self, key: &ObjectKey, path: &[u8], json: &[u8]) -> Result<Vec<u8>> {
        if let Some(config) = &self.encryption
            && let Some(sealed) = config.seal_etcd(key, path, json)?
        {
            return Ok(sealed);
        }
        Ok(json.to_vec())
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
        self.write_in_term(mutation, None, multi::current_term()).await
    }

    pub(crate) async fn delete_event(&self, mutation: Mutation, mirror: super::server::EventDeleteFence) -> Result<Value, StoreError> {
        self.write_in_term(mutation, Some(mirror), multi::current_term()).await
    }

    async fn write_in_term(
        &self,
        mutation: Mutation,
        mirror: Option<super::server::EventDeleteFence>,
        term: Option<i64>,
    ) -> Result<Value, StoreError> {
        let unavailable = |e: anyhow::Error| StoreError::Unavailable(e.to_string());
        let _permit = tokio::time::timeout(DEADLINE, self.write_lock.lock())
            .await
            .map_err(|_| StoreError::Unavailable("external etcd writer is busy".into()))?;
        if !self.ready() {
            return Err(StoreError::Unavailable(
                "external etcd is unavailable or its read view is catching up".into(),
            ));
        }
        let mut compare = if let Some(multi) = &self.multi {
            let term = term
                .filter(|term| {
                    multi.term() == Some(*term)
                        && mutation.term.is_none_or(|captured| i64::try_from(captured) == Ok(*term))
                })
                .ok_or(StoreError::Fenced)?;
            vec![
                modification(&self.keys.writer, term),
                value(&self.keys.writer, multi.record.clone()),
            ]
        } else {
            if mutation.term.is_some() {
                return Err(StoreError::Fenced);
            }
            vec![value(&self.keys.writer, self.token.clone())]
        };
        let store = self
            .store
            .upgrade()
            .ok_or_else(|| StoreError::Unavailable("etcd read view is closed".into()))?;
        let key = self.keys.object(&mutation.key);
        let before = store.current_rv();
        let revisions = mutation.precondition.iter().map(|(key, rv)| (key, *rv))
            .chain(mutation.guard.iter().chain(&mutation.guards).map(|guard| (&guard.key, guard.rv)));
        for (key, rv) in revisions {
            if store.resource_version_of(key) != Some(rv) {
                return Err(StoreError::Conflict);
            }
            compare.push(modification(&self.keys.object(key), self.etcd_rv(rv).map_err(|_| StoreError::Conflict)?));
        }
        if let Some(absent) = &mutation.absent {
            if store.resource_version_of(absent).is_some() {
                return Err(StoreError::Conflict);
            }
            compare.push(version(&self.keys.object(absent), 0));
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
                let bytes = self
                    .object_value(&mutation.key, &key, raw.get().as_bytes())
                    .map_err(unavailable)?;
                (
                    version(&key, 0),
                    put(&key, bytes, 0),
                    serde_json::from_str(raw.get()).map_err(|e| unavailable(e.into()))?,
                )
            }
            MutationKind::Update | MutationKind::Delete => {
                let old = current.as_ref().ok_or(StoreError::NotFound)?;
                let rv = super::store::resource_version(old).ok_or(StoreError::Conflict)?;
                if mutation.expected_rv.is_some_and(|expected| rv != expected) {
                    return Err(StoreError::Conflict);
                }
                let precondition = modification(&key, self.etcd_rv(rv).map_err(unavailable)?);
                if mutation.kind == MutationKind::Update {
                    let raw = mutation
                        .object
                        .ok_or_else(|| StoreError::Unavailable("missing object".into()))?;
                    let bytes = self
                        .object_value(&mutation.key, &key, raw.get().as_bytes())
                        .map_err(unavailable)?;
                    (
                        precondition,
                        put(&key, bytes, 0),
                        serde_json::from_str(raw.get()).map_err(|e| unavailable(e.into()))?,
                    )
                } else {
                    let op = wire::Op {
                        request: Some(wire::op::Request::Delete(wire::Delete { key: key.clone() })),
                    };
                    (precondition, op, old.clone())
                }
            }
        };
        let nonce = uuid().into_bytes();
        let mut ops = vec![op];
        let mut claims = Vec::new();
        let service = mutation.key.group.is_empty() && mutation.key.resource == "services";
        if service && mutation.kind != MutationKind::Delete
            && let Some(error) =
                super::store::introduced_service_port_conflict(&object, current.as_ref())
        {
            return Err(error);
        }
        if mutation.kind != MutationKind::Delete
            && (service || (self.multi.is_some() && allocation_resource(&mutation.key)))
        {
            claims = current_allocations(&object, &mutation.key);
            if let Some(old) = &current {
                let existing = current_allocations(old, &mutation.key);
                let changed_ports = if service {
                    super::store::changed_service_port_numbers(&object, Some(old))
                } else {
                    Default::default()
                };
                // Keep a numeric claim in the transaction when an update
                // introduces a new protocol or moves it to a health check.
                claims.retain(|claim| {
                    !existing.contains(claim) || claim.strip_prefix("port:")
                        .and_then(|port| port.parse().ok())
                        .is_some_and(|port| changed_ports.contains(&port))
                });
            }
        }
        if !claims.is_empty() {
            // Serialize allocation commits even if a previous request lost
            // its response and its transaction is still in flight.
            let result = self
                .client
                .range(point(&self.keys.allocations))
                .await
                .map_err(unavailable)?;
            let rv = self
                .kubernetes_rv(self.revision(result.header).map_err(unavailable)?)
                .map_err(unavailable)?;
            self.wait_view(rv, None).await.map_err(unavailable)?;
            check_allocations(&store, &mutation.key, &object, &claims, current.as_ref())?;
            compare.push(modification(
                &self.keys.allocations,
                result.kvs.first().map_or(0, |kv| kv.mod_revision),
            ));
            ops.push(put(&self.keys.allocations, Vec::new(), 0));
        }
        compare.push(precondition);
        // A delete-only transaction can free space during a NOSPACE alarm.
        if mutation.kind != MutationKind::Delete {
            ops.push(put(&self.keys.receipt, nonce.clone(), 0));
        }
        // The finalizer decision already observed this peer. A newer object
        // fails the revision compare; it is not a new delete target. The
        // transaction stays delete-only so a NOSPACE alarm can still free space.
        let mirror = if let Some(mirror) = mirror {
            let mirror_key = self.keys.object(&mirror.key);
            match mirror.action {
                super::server::EventDeleteAction::DeleteAt(rv) => {
                    compare.push(modification(&mirror_key, self.etcd_rv(rv).map_err(unavailable)?));
                    ops.push(wire::Op {
                        request: Some(wire::op::Request::Delete(wire::Delete { key: mirror_key.clone() })),
                    });
                    Some((mirror.key, mirror_key))
                }
                super::server::EventDeleteAction::Leave(Some(rv)) => {
                    compare.push(modification(&mirror_key, self.etcd_rv(rv).map_err(unavailable)?));
                    None
                }
                super::server::EventDeleteAction::Leave(None) => {
                    compare.push(version(&mirror_key, 0));
                    None
                }
            }
        } else {
            None
        };
        let committed = match self.client.txn(compare, ops).await {
            Ok(result) => {
                let revision = self.revision(result.header).map_err(unavailable)?;
                if !result.succeeded {
                    let through = self.kubernetes_rv(revision).map_err(unavailable)?;
                    self.wait_view(through, None).await.map_err(unavailable)?;
                    let writer = self.barrier(None).await.map_err(unavailable)?;
                    if self.multi.is_some() && writer.map(|writer| writer.term) != term {
                        return Err(StoreError::Fenced);
                    }
                    if let Err(error @ StoreError::ServicePortInUse(_, _)) =
                        check_allocations(&store, &mutation.key, &object, &claims, current.as_ref())
                    {
                        return Err(error);
                    }
                    let exists = mutation.kind == MutationKind::Create
                        && ((claims.is_empty() && mutation.precondition.is_none() && mutation.absent.is_none()
                            && mutation.guard.is_none() && mutation.guards.is_empty())
                            || store.resource_version_of(&mutation.key).is_some());
                    return Err(if exists {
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
            Err(_) if mutation.kind == MutationKind::Delete && self.multi.is_some() => {
                // The successor might delete the same object. Its watch
                // event cannot confirm that this writer's delete committed.
                return Err(indeterminate());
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
        let term = multi::current_term();
        let task = self
            .runtime
            .spawn(async move { backend.write_in_term(mutation, mirror, term).await });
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

async fn maintain_lease(backend: Weak<Backend>, reacquire: bool) {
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
                if !reacquire {
                    return;
                }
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
    let events = fragments
        .drain(..)
        .chain(response.events)
        .map(|event| {
            let kv = event.kv.context("etcd watch event has no object key")?;
            let key = backend.keys.object_key(&kv.key)?;
            let object = match event.kind {
                0 => Some(backend.decode_object(&key, &kv)?),
                1 => None,
                _ => bail!("unrecognized etcd watch event"),
            };
            Ok((key, object, backend.kubernetes_rv(kv.mod_revision)?))
        })
        .collect::<Result<Vec<_>>>()?;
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

fn object_range(prefix: Vec<u8>, revision: i64) -> wire::Range {
    wire::Range {
        range_end: prefix_end(&prefix),
        key: prefix,
        revision,
        limit: 256,
        sort_order: 1,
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
        ..Default::default()
    }
}

fn modification(key: &[u8], revision: i64) -> wire::Compare {
    wire::Compare {
        target: 2,
        key: key.to_vec(),
        value: Some(wire::compare::Value::Modification(revision)),
        ..Default::default()
    }
}

fn value(key: &[u8], bytes: Vec<u8>) -> wire::Compare {
    wire::Compare {
        target: 3,
        key: key.to_vec(),
        value: Some(wire::compare::Value::Bytes(bytes)),
        ..Default::default()
    }
}

fn uuid() -> String {
    super::server::random_uid()
}

fn allocation_resource(key: &ObjectKey) -> bool {
    key.group.is_empty() && matches!(key.resource.as_str(), "services" | "nodes")
}

fn current_allocations(object: &Value, key: &ObjectKey) -> Vec<String> {
    if key.resource == "nodes" {
        return object
            .pointer("/spec/podCIDR")
            .and_then(Value::as_str)
            .filter(|cidr| !cidr.is_empty())
            .map(str::to_owned)
            .into_iter()
            .collect();
    }
    let mut claims: Vec<String> = super::ip::service_ips(object).map(|ip| ip.to_string()).collect();
    if key.resource == "services" {
        let mut ports: Vec<String> = super::store::service_port_uses(object)
            .into_iter()
            .map(|use_| super::store::service_port_claim(use_.port))
            .collect();
        ports.sort();
        ports.dedup();
        claims.extend(ports);
    }
    claims
}

fn check_allocations(
    store: &Store,
    key: &ObjectKey,
    object: &Value,
    requested: &[String],
    previous: Option<&Value>,
) -> Result<(), StoreError> {
    if key.group.is_empty()
        && key.resource == "services"
        && let Some(error) = super::store::introduced_service_port_conflict(object, previous)
    {
        return Err(error);
    }
    for existing in store.list("", &key.resource, None).0 {
        let name = existing.pointer("/metadata/name").and_then(Value::as_str);
        let ns = existing
            .pointer("/metadata/namespace")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if name == Some(&key.name) && ns == key.namespace {
            continue;
        }
        let held = current_allocations(&existing, key);
        let Some(claim) = requested
            .iter()
            .find(|claim| held.iter().any(|have| have == *claim))
        else {
            continue;
        };
        return Err(service_port_conflict(key, object, claim).unwrap_or(StoreError::Conflict));
    }
    Ok(())
}

fn service_port_conflict(key: &ObjectKey, object: &Value, claim: &str) -> Option<StoreError> {
    if !key.group.is_empty() || key.resource != "services" {
        return None;
    }
    let port = claim.strip_prefix("port:")?.parse().ok()?;
    let use_ = super::store::service_port_uses(object)
        .into_iter()
        .find(|use_| use_.port == port)?;
    Some(StoreError::ServicePortInUse(port, use_.index))
}

fn indeterminate() -> StoreError {
    StoreError::Unavailable(
        "etcd mutation outcome is indeterminate; read the object before retrying".into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guarded_scale_status_and_background_event_keep_the_etcd_writer_fence() -> Result<()> {
        use std::convert::Infallible;
        use http_body_util::{BodyExt, StreamBody};
        use hyper::{HeaderMap, Response, body::{Bytes, Frame}, server::conn::http2, service::service_fn};
        use hyper_util::rt::{TokioExecutor, TokioIo};
        use super::super::store::{CommitFence, RevisionGuard};

        let store = Arc::new(Store::open(None)?);
        let keys = Keys::new("/fixture");
        let term = 7;
        let offset = 100;
        let crd = ObjectKey::new("apiextensions.k8s.io", "customresourcedefinitions", "", "pools.example");
        let target = ObjectKey::new("example", "pools", "default", "pool");
        let hpa = ObjectKey::new("autoscaling", "horizontalpodautoscalers", "default", "web");
        let event = ObjectKey::new("", "events", "default", "web.rescaled");
        let view = json!({"metadata": {}});
        for (key, rv) in [(&crd, 108), (&target, 109), (&hpa, 110)] {
            store.apply_external(vec![(key.clone(), Some(view.clone()), rv)]);
        }
        let multi = multi::Multi::test_writer(term)?;
        let mut writer = vec![modification(&keys.writer, term), value(&keys.writer, multi.record.clone())];
        let mut expected_status = writer.clone();
        expected_status.extend([
            modification(&keys.object(&target), 9),
            modification(&keys.object(&crd), 8),
            modification(&keys.object(&hpa), 10),
        ]);
        let event_peer = ObjectKey::new("events.k8s.io", "events", "default", "web.rescaled");
        writer.push(modification(&keys.object(&hpa), 111 - offset as i64));
        writer.push(version(&keys.object(&event_peer), 0));
        writer.push(version(&keys.object(&event), 0));
        let expected_event = writer;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let endpoint = GrpcClient::tcp(&format!("http://{}", listener.local_addr()?), None)?;
        let expected = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::from([
            (hpa.clone(), expected_status, 111),
            (event.clone(), expected_event, 112),
        ])));
        let (observed, read_view) = (expected.clone(), store.clone());
        let fixture_keys = keys.clone();
        let fixture = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let service = service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                let (expected, store, keys) = (observed.clone(), read_view.clone(), fixture_keys.clone());
                async move {
                    assert_eq!(req.uri().path(), "/etcdserverpb.KV/Txn");
                    let body = req.into_body().collect().await.unwrap().to_bytes();
                    let txn = wire::Txn::decode(&body[5..]).unwrap();
                    let (key, compare, rv) = expected.lock().unwrap().pop_front().unwrap();
                    let encode = |comparisons: Vec<wire::Compare>| {
                        comparisons.iter().map(Message::encode_to_vec).collect::<Vec<_>>()
                    };
                    assert_eq!(encode(txn.compare), encode(compare));
                    let Some(wire::op::Request::Put(put)) = &txn.success[0].request else {
                        panic!("expected a put");
                    };
                    assert_eq!(put.key, keys.object(&key));
                    store.apply_external(vec![(key, Some(serde_json::from_slice(&put.value).unwrap()), rv)]);
                    let payload = wire::TxnResponse {
                        header: Some(wire::Header { cluster_id: 1, revision: (rv - offset) as i64 }),
                        succeeded: true,
                    }.encode_to_vec();
                    let mut body = vec![0];
                    body.extend_from_slice(&(payload.len() as u32).to_be_bytes());
                    body.extend_from_slice(&payload);
                    let mut trailers = HeaderMap::new();
                    trailers.insert("grpc-status", hyper::header::HeaderValue::from_static("0"));
                    let frames = [
                        Ok::<_, Infallible>(Frame::data(Bytes::from(body))),
                        Ok(Frame::trailers(trailers)),
                    ];
                    Ok::<_, Infallible>(Response::builder()
                        .header("content-type", "application/grpc")
                        .body(StreamBody::new(futures_util::stream::iter(frames))).unwrap())
                }
            });
            http2::Builder::new(TokioExecutor::new()).serve_connection(TokioIo::new(socket), service).await
        });
        let backend = Arc::new_cyclic(|me| Backend {
            me: me.clone(), client: Client { endpoints: vec![endpoint], preferred: AtomicUsize::new(0) },
            keys, encryption: None, cluster_id: 1, revision_base: offset, token: Vec::new(), multi: Some(multi),
            allow_shared_identity: false, lease: AtomicI64::new(1), owns_lease: AtomicBool::new(true),
            watch_ready: AtomicBool::new(true), store: Arc::downgrade(&store), progress: Notify::new(),
            watch_restart: Notify::new(), write_lock: tokio::sync::Mutex::new(()),
            runtime: tokio::runtime::Handle::current(),
        });
        let payload = json!({"metadata": {}, "status": {"desiredReplicas": 3}});
        let mut status = Mutation::new(MutationKind::Update, hpa.clone(), Some(payload.clone()), Some(110)).unwrap();
        status.guard = Some(RevisionGuard { key: target, rv: 109 });
        status.guards.push(RevisionGuard { key: crd, rv: 108 });
        status.term = Some(6);
        assert_eq!(multi::in_term(term, backend.write(status.clone())).await.unwrap_err(), StoreError::Fenced);
        status.term = Some(term as u64);
        let mut stale = status.clone();
        stale.guards[0].rv -= 1;
        assert_eq!(multi::in_term(term, backend.write(stale)).await.unwrap_err(), StoreError::Conflict);
        store.set_replicator(backend.clone());
        let fence = CommitFence { guard: status.guard, guards: status.guards, term: status.term };
        let written = multi::in_term(term, async { store.update_fenced(hpa.clone(), payload, Some(110), fence) }).await.unwrap();
        assert_eq!(written["metadata"]["resourceVersion"], "111");

        let mut create = Mutation::new(MutationKind::Create, event, Some(view), None).unwrap();
        create.term = Some(term as u64);
        create.precondition = Some((hpa, 111));
        create.absent = Some(event_peer);
        assert_eq!(backend.write(create.clone()).await.unwrap_err(), StoreError::Fenced);
        let task = multi::in_term_sync(term, || {
            super::super::ha::spawn_as_leader(async move { backend.write(create).await })
        });
        assert_eq!(task.await?.unwrap()["metadata"]["resourceVersion"], "112");
        assert!(expected.lock().unwrap().is_empty());
        fixture.abort();
        Ok(())
    }

    #[test]
    fn service_port_conflicts_name_the_requested_field() {
        let store = Store::open(None).unwrap();
        store
            .create(ObjectKey::new("", "services", "default", "taken"), json!({
                "metadata": {"name": "taken", "namespace": "default"},
                "spec": {"clusterIP": "10.43.0.2", "clusterIPs": ["10.43.0.2", "fd43:43:43::2"],
                    "healthCheckNodePort": 30050, "ports": [{"port": 80, "nodePort": 30080}]}
            }))
            .unwrap();
        let key = ObjectKey::new("", "services", "default", "other");
        let incoming = json!({"spec": {"clusterIP": "10.43.0.9", "ports": [{"port": 80, "nodePort": 30050}], "healthCheckNodePort": 30081}});
        let error = check_allocations(
            &store,
            &key,
            &incoming,
            &current_allocations(&incoming, &key),
            None,
        )
        .unwrap_err();
        assert_eq!(error, StoreError::ServicePortInUse(30050, Some(0)));
        let health = json!({"spec": {"clusterIP": "10.43.0.10", "ports": [{"port": 81, "nodePort": 30082}], "healthCheckNodePort": 30080}});
        let error = check_allocations(
            &store,
            &key,
            &health,
            &current_allocations(&health, &key),
            None,
        )
        .unwrap_err();
        assert_eq!(error, StoreError::ServicePortInUse(30080, None));
        let address =
            json!({"spec": {"clusterIP": "10.43.0.2", "ports": [{"port": 82, "nodePort": 30083}]}});
        let error = check_allocations(
            &store,
            &key,
            &address,
            &current_allocations(&address, &key),
            None,
        )
        .unwrap_err();
        assert_eq!(error, StoreError::Conflict);
        let secondary = json!({"spec": {"clusterIP": "fd43:43:43:0::2",
            "clusterIPs": ["fd43:43:43:0::2", "10.43.0.9"], "ports": [{"port": 82, "nodePort": 30083}]}});
        let error = check_allocations(
            &store,
            &key,
            &secondary,
            &current_allocations(&secondary, &key),
            None,
        )
        .unwrap_err();
        assert_eq!(error, StoreError::Conflict);
        let udp = json!({"spec": {"clusterIP": "10.43.0.11", "ports": [{"port": 83, "protocol": "UDP", "nodePort": 30080}]}});
        let error = check_allocations(&store, &key, &udp, &current_allocations(&udp, &key), None)
            .unwrap_err();
        assert_eq!(error, StoreError::ServicePortInUse(30080, Some(0)));
        let matched = json!({"spec": {"clusterIP": "10.43.0.12", "ports": [{"port": 84, "nodePort": 30090}], "healthCheckNodePort": 30090}});
        let error = check_allocations(
            &store,
            &key,
            &matched,
            &current_allocations(&matched, &key),
            None,
        )
        .unwrap_err();
        assert_eq!(error, StoreError::ServicePortInUse(30090, None));
        let shared = json!({"spec": {"clusterIP": "10.43.0.13", "ports": [
            {"port": 53, "protocol": "TCP", "nodePort": 30110},
            {"port": 53, "protocol": "UDP", "nodePort": 30110}
        ]}});
        assert!(
            check_allocations(
                &store,
                &key,
                &shared,
                &current_allocations(&shared, &key),
                None
            )
            .is_ok()
        );
        assert_eq!(
            current_allocations(&shared, &key)
                .into_iter()
                .filter(|claim| claim.starts_with("port:"))
                .collect::<Vec<_>>(),
            vec!["port:30110".to_string()]
        );
        let legacy_key = ObjectKey::new("", "services", "default", "legacy");
        let legacy = json!({
            "metadata": {"name": "legacy", "namespace": "default"},
            "spec": {"clusterIP": "10.43.0.14", "ports": [{"port": 85, "nodePort": 30060}], "healthCheckNodePort": 30060}
        });
        store
            .apply(
                &Mutation::new(
                    MutationKind::Create,
                    legacy_key.clone(),
                    Some(legacy.clone()),
                    None,
                )
                .unwrap(),
            )
            .unwrap();
        let mut status = legacy.clone();
        status["status"] = json!({"loadBalancer": {}});
        assert!(check_allocations(&store, &legacy_key, &status, &[], Some(&legacy)).is_ok());
        let moved = json!({"spec": {"clusterIP": "10.43.0.14", "ports": [{"port": 85, "nodePort": 30080}], "healthCheckNodePort": 30061}});
        let error = check_allocations(
            &store,
            &legacy_key,
            &moved,
            &current_allocations(&moved, &legacy_key),
            Some(&legacy),
        )
        .unwrap_err();
        assert_eq!(error, StoreError::ServicePortInUse(30080, Some(0)));
    }
}
