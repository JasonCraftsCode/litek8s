//! The leased writer key selects a frontend. Its etcd mod_revision is the
//! epoch carried through request handling, including admission and writes.

use std::future::Future;
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use hyper::http::uri::Authority;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex, watch};

use crate::integrations::{CloudProvider, HpaController, LoadBalancerOwner, PodRoutesOwner, ServerIntegrations};

use super::super::{ha::net::Peers, join, sa_token::TokenSigner, store::{ObjectKey, Store}, tls::ServerTls};
use super::{Backend, modification, point, put, uuid, version, wire};

pub(crate) const TERM_HEADER: &str = "x-litek8s-etcd-writer";
/// A peer asking whether this frontend itself serves the observed writer term.
/// The answer stays local so two frontends cannot probe each other.
pub(crate) const WRITER_PROBE: &str = "x-litek8s-writer-probe";
/// Distinct from public `/readyz`. A predecessor answers this path with a
/// normal status, which the caller rejects.
pub(crate) const WRITER_READY_PATH: &str = "/litek8s/v1/etcd-writer-ready";
const POLL: Duration = Duration::from_secs(2);
const KEEPALIVE: Duration = Duration::from_secs(3);

tokio::task_local! {
    pub(super) static TERM: i64;
}

pub(crate) fn current_term() -> Option<i64> {
    TERM.try_with(|term| *term).ok()
}

pub(crate) async fn in_term<T>(term: i64, task: impl Future<Output = T>) -> T {
    TERM.scope(term, task).await
}

pub(crate) fn in_term_sync<T>(term: i64, task: impl FnOnce() -> T) -> T {
    TERM.sync_scope(term, task)
}

pub(crate) struct Options {
    pub address: String,
    pub endpoint: SocketAddr,
    pub settings: Value,
    pub inherit_hpa_controller: bool,
    pub inherit_plugins: (bool,bool),
    pub loadbalancer_owner: LoadBalancerOwner,
    pub cloud_provider: CloudProvider,
    pub pod_routes_owner: PodRoutesOwner,
    pub token: Option<String>,
    pub pod_security_baseline_on_install: bool,
}

pub(crate) struct Multi {
    pub address: String,
    pub endpoint: SocketAddr,
    pub peers: Peers,
    pub hpa_controller: HpaController,
    pub plugins: (bool,bool),
    pub pod_security_baseline_on_install: bool,
    pub(super) record: Vec<u8>,
    active: watch::Sender<Option<i64>>,
    bootstrapped: AtomicI64,
    election: Mutex<bool>,
}

#[derive(Deserialize, Serialize)]
struct Identity {
    tls: Vec<u8>,
    sa_key: Vec<u8>,
    secret: String,
    endpoint: SocketAddr,
    settings: Value,
    #[serde(default)]
    loadbalancer_owner: LoadBalancerOwner,
    #[serde(default)]
    cloud_provider: CloudProvider,
    #[serde(default)]
    pod_routes_owner: PodRoutesOwner,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pod_security_baseline_on_install: bool,
}

fn read_file(dir: &Path, name: &str) -> Result<Option<Vec<u8>>> {
    match std::fs::read(dir.join(name)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("read cluster identity file {name}")),
    }
}

impl Identity {
    fn candidate(dir: &Path, opts: &Options, has_objects: bool) -> Result<Self> {
        let local = (
            read_file(dir, "tls.json")?,
            read_file(dir, "sa.key")?,
            read_file(dir, "join-token")?,
        );
        let (tls, sa_key, token) = match local {
            (Some(tls), Some(sa_key), Some(token)) => (
                tls,
                sa_key,
                join::Token::parse(std::str::from_utf8(&token)?)?,
            ),
            (None, None, None) if !has_objects => (
                ServerTls::generate_identity()?,
                TokenSigner::generate_key()?,
                join::Token::parse(opts.token.as_deref().unwrap_or(&uuid()))?,
            ),
            _ => bail!("seed multi-server etcd with the existing tls.json, sa.key and join-token"),
        };
        let signer = TokenSigner::from_key(&sa_key)?;
        let serving = ServerTls::from_identity(&tls, &signer)?;
        let expected = join::sha256_hex(serving.ca_pem());
        ensure!(
            token.ca_hash.as_ref().is_none_or(|hash| hash == &expected),
            "join token does not match the cluster CA"
        );
        let identity = Self {
            tls,
            sa_key,
            secret: token.secret,
            endpoint: opts.endpoint,
            settings: opts.settings.clone(),
            loadbalancer_owner: opts.loadbalancer_owner,
            cloud_provider: opts.cloud_provider,
            pod_routes_owner: opts.pod_routes_owner,
            pod_security_baseline_on_install: opts.pod_security_baseline_on_install && !has_objects,
        };
        identity.check_options(opts, &serving)?;
        Ok(identity)
    }

    fn check_options(&self, opts: &Options, tls: &ServerTls) -> Result<()> {
        ensure!(
            self.endpoint == opts.endpoint
                && self.settings == opts.settings
                && self.loadbalancer_owner == opts.loadbalancer_owner
                && self.cloud_provider == opts.cloud_provider
                && self.pod_routes_owner == opts.pod_routes_owner,
            "multi-server etcd cluster settings differ from its stored identity"
        );
        if let Some(token) = &opts.token {
            let token = join::Token::parse(token)?;
            ensure!(
                token.secret == self.secret
                    && token
                        .ca_hash
                        .is_none_or(|hash| hash == join::sha256_hex(tls.ca_pem())),
                "--token does not match the shared etcd cluster identity"
            );
        }
        Ok(())
    }

    fn install(&self, dir: &Path, tls: &ServerTls) -> Result<()> {
        let token = join::Token::format(Some(tls.ca_pem()), &self.secret);
        for (name, bytes) in [
            ("tls.json", self.tls.as_slice()),
            ("sa.key", &self.sa_key),
            ("join-token", token.as_bytes()),
        ] {
            if let Some(existing) = read_file(dir, name)? {
                let matches = if name == "join-token" {
                    let old = join::Token::parse(std::str::from_utf8(&existing)?)?;
                    old.secret == self.secret
                        && old
                            .ca_hash
                            .is_none_or(|hash| hash == join::sha256_hex(tls.ca_pem()))
                } else {
                    existing == bytes
                };
                ensure!(
                    matches,
                    "local {name} does not match the shared etcd cluster identity"
                );
            }
        }
        std::fs::create_dir_all(dir)?;
        for (name, bytes) in [
            ("tls.json", self.tls.as_slice()),
            ("sa.key", &self.sa_key),
            ("join-token", token.as_bytes()),
        ] {
            use std::io::Write;
            let tmp = dir.join(format!(".{name}.{}.tmp", uuid()));
            let result = (|| {
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&tmp)?;
                file.write_all(bytes)?;
                file.sync_all()?;
                std::fs::rename(&tmp, dir.join(name))
            })();
            if let Err(error) = result {
                let _ = std::fs::remove_file(&tmp);
                return Err(error).with_context(|| format!("install cluster identity file {name}"));
            }
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
struct WriterRecord {
    address: String,
    instance: String,
}

const SECURITY_HEARTBEAT: Duration = Duration::from_secs(10);
const SECURITY_AVAILABLE_SECONDS: i64 = 30;
const SECURITY_RETAIN_SECONDS: i64 = 24 * 60 * 60;

#[derive(Deserialize, Serialize)]
struct FrontendSecurity {
    address: String,
    reported: i64,
    status: Value,
}

pub(crate) struct Writer {
    pub address: String,
    pub term: i64,
}

fn check_authority(address: &str) -> Result<()> {
    let authority: Authority = address.parse().context("invalid etcd frontend address")?;
    ensure!(
        !address.contains('@')
            && !authority.host().is_empty()
            && authority.port_u16().is_some_and(|port| port != 0),
        "etcd frontend address needs a host and a nonzero port"
    );
    Ok(())
}

impl Writer {
    pub(super) fn decode(kv: wire::KeyValue) -> Result<Self> {
        let WriterRecord { address, .. } =
            serde_json::from_slice(&kv.value).context("invalid etcd writer record")?;
        check_authority(&address)?;
        Ok(Self {
            address,
            term: kv.mod_revision,
        })
    }
}

impl Multi {
    pub(super) async fn open(
        backend: &Backend,
        store: &Store,
        dir: &Path,
        opts: Options,
        integrations: &ServerIntegrations,
        base_revision: i64,
    ) -> Result<Self> {
        check_authority(&opts.address)?;
        verify_single_stack(store)?;
        let keys = &backend.keys;
        let read = || async {
            let response = backend.client.range(point(&keys.identity)).await?;
            backend.revision(response.header)?;
            Ok::<_, anyhow::Error>(response.kvs.into_iter().next())
        };
        let identity: Identity = if let Some(kv) = read().await? {
            serde_json::from_slice(&kv.value)?
        } else {
            super::super::server::verify_disabled_integrations(integrations, store)?;
            let candidate = Identity::candidate(dir, &opts, store.stats().objects != 0)?;
            // A legacy writer may acquire and release its lease while we check
            // the snapshot. Require the surviving objects to be no newer than
            // that snapshot before publishing irreversible cluster settings.
            let upper_bound = backend.etcd_rv(store.current_rv())?.checked_add(1)
                .context("etcd snapshot revision overflow")?;
            let snapshot_fence = wire::Compare {
                result: 2, // LESS
                range_end: keys.end(),
                ..modification(&keys.objects, upper_bound)
            };
            let mut writes = vec![put(&keys.identity, serde_json::to_vec(&candidate)?, 0)];
            let signer = TokenSigner::from_key(&candidate.sa_key)?;
            if let Some(record) = super::super::tls::client_ca_rotation::seed_shared(dir, &candidate.tls, &signer)? {
                writes.push(put(&keys.human_client_ca, record, 0));
            }
            let result = backend
                .client
                .txn(
                    vec![
                        version(&keys.identity, 0),
                        version(&keys.human_client_ca, 0),
                        version(&keys.writer, 0),
                        version(&keys.importing, 0),
                        modification(&keys.revision_base, base_revision),
                        snapshot_fence,
                    ],
                    writes,
                )
                .await;
            if let Ok(response) = &result {
                backend.revision(response.header.clone())?;
                if response.succeeded {
                    return Self::install_shared(backend, candidate, dir, opts).await;
                }
            }
            // Resolve concurrent creation or a lost reply from the CAS.
            match read().await? {
                Some(kv) => serde_json::from_slice(&kv.value)?,
                None => {
                    result?;
                    bail!(
                        "stop the existing etcd writer, finish any offline import, and retry enabling multi-server etcd"
                    );
                }
            }
        };
        Self::install_shared(backend, identity, dir, opts).await
    }

    async fn sync_human_client_ca(backend: &Backend, dir: &Path, identity: &[u8], signer: &TokenSigner) -> Result<()> {
        use super::super::tls::client_ca_rotation as rotation;

        let _lock = rotation::lock(dir)?;
        let local = rotation::read_record(dir)?;
        let key = &backend.keys.human_client_ca;
        for _ in 0..5 {
            let response = backend.client.range(point(key)).await?;
            backend.revision(response.header)?;
            let shared = response.kvs.into_iter().next();
            let shared_bytes = shared.as_ref().map(|kv| kv.value.as_slice());
            match rotation::reconcile(identity, signer, local.as_deref(), shared_bytes)? {
                rotation::Reconcile::Unchanged => return Ok(()),
                rotation::Reconcile::Receive => return rotation::save(dir, shared_bytes.context("missing shared human client CA state")?),
                rotation::Reconcile::Publish => {
                    let fence = shared.map_or_else(|| version(key, 0), |kv| modification(key, kv.mod_revision));
                    let bytes = local.as_ref().context("missing local human client CA state")?;
                    let response = backend.client.txn(vec![fence], vec![put(key, bytes.clone(), 0)]).await?;
                    backend.revision(response.header)?;
                    if response.succeeded {
                        return Ok(());
                    }
                }
            }
        }
        bail!("human client CA rotation changed concurrently; restart this frontend")
    }

    async fn install_shared(backend: &Backend, identity: Identity, dir: &Path, opts: Options) -> Result<Self> {
        let installed = Self::install(&identity, dir, opts)?;
        let signer = TokenSigner::from_key(&identity.sa_key)?;
        Self::sync_human_client_ca(backend, dir, &identity.tls, &signer).await?;
        Ok(installed)
    }

    fn install(identity: &Identity, dir: &Path, mut opts: Options) -> Result<Self> {
        let signer = TokenSigner::from_key(&identity.sa_key)?;
        let tls = ServerTls::from_identity(&identity.tls, &signer)?;
        if opts.inherit_hpa_controller && let Some(mode) = identity.settings.get("hpa") {
            opts.settings["hpa"] = mode.clone();
        }
        for (name,inherit) in [("csi",opts.inherit_plugins.0),("dra",opts.inherit_plugins.1)] {
            if inherit {
                if let Some(value)=identity.settings.get(name) { opts.settings[name]=value.clone(); }
                else if let Some(map)=opts.settings.as_object_mut() { map.remove(name); }
            }
        }
        identity.check_options(&opts, &tls)?;
        let hpa_controller = serde_json::from_value(opts.settings["hpa"].clone())
            .context("invalid HPA controller in the shared etcd cluster identity")?;
        identity.install(dir, &tls)?;
        let peers = Peers::new(tls.ca_pem(), &hex::encode(signer.seed("etcd-frontend")))?;
        let record = serde_json::to_vec(&WriterRecord {
            address: opts.address.clone(),
            instance: uuid(),
        })?;
        Ok(Self {
            address: opts.address,
            endpoint: opts.endpoint,
            peers,
            hpa_controller,
            plugins:(opts.settings["csi"]==true,opts.settings["dra"]==true),
            pod_security_baseline_on_install: identity.pod_security_baseline_on_install,
            record,
            active: watch::Sender::new(None),
            bootstrapped: AtomicI64::new(0),
            election: Mutex::new(true),
        })
    }

    pub(crate) async fn publish_security(&self, api: &super::super::ApiState, backend: &Backend) {
        let key = [&backend.keys.frontend_security[..], self.address.as_bytes()].concat();
        let mut interval = tokio::time::interval(SECURITY_HEARTBEAT);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut failed = false;
        loop {
            interval.tick().await;
            let report = FrontendSecurity {
                address: self.address.clone(),
                reported: chrono::Utc::now().timestamp(),
                status: api.local_security(),
            };
            let bytes = serde_json::to_vec(&report).expect("JSON security report");
            let result = backend.client.txn(Vec::new(), vec![put(&key, bytes, 0)]).await
                .and_then(|response| backend.revision(response.header));
            if result.is_err() && !failed {
                eprintln!("apiserver: cannot publish the security status of this etcd frontend");
            }
            failed = result.is_err();
        }
    }

    pub(crate) async fn security_reports(&self, backend: &Backend) -> Result<(Vec<Value>, bool)> {
        let prefix = &backend.keys.frontend_security;
        let mut range = super::object_range(prefix.clone(), 0);
        let mut complete = true;
        let now = chrono::Utc::now().timestamp();
        let mut reports = Vec::new();
        loop {
            let (page, more) = backend.object_page(&mut range).await?;
            let mut retired = Vec::new();
            for kv in page {
                let record: FrontendSecurity = serde_json::from_slice(&kv.value).context("invalid etcd frontend security status")?;
                ensure!(kv.key.strip_prefix(prefix.as_slice()) == Some(record.address.as_bytes()), "invalid etcd frontend security address");
                if record.address == self.address {
                    continue;
                }
                let age = now.saturating_sub(record.reported);
                if age >= SECURITY_RETAIN_SECONDS {
                    if self.term().is_some() && retired.len() < 32 {
                        retired.push((kv.key, kv.mod_revision));
                    }
                    continue;
                }
                let available = (-SECURITY_AVAILABLE_SECONDS..SECURITY_AVAILABLE_SECONDS).contains(&age);
                complete &= available;
                reports.push(serde_json::json!({
                    "name": record.address,
                    "available": available,
                    "status": available.then_some(record.status)
                }));
            }
            if !retired.is_empty() {
                let compares = retired.iter().map(|(key, revision)| modification(key, *revision)).collect();
                let deletes = retired.into_iter().map(|(key, _)| wire::Op {
                    request: Some(wire::op::Request::Delete(wire::Delete { key })),
                }).collect();
                // A returning frontend refreshes mod_revision before publishing.
                // A CAS conflict leaves the group intact for the next scan.
                let _ = backend.client.txn(compares, deletes).await;
            }
            if !more {
                break;
            }
        }
        Ok((reports, complete))
    }

    pub(crate) fn term(&self) -> Option<i64> {
        *self.active.borrow()
    }

    #[cfg(test)]
    pub(super) fn test_writer(term: i64) -> Result<Self> {
        let tls = ServerTls::load_or_create(None, &super::super::sa_token::TokenSigner::load_or_create(None)?)?;
        Ok(Self {
            address: "localhost:6443".into(),
            endpoint: "127.0.0.1:6443".parse()?,
            peers: Peers::new(tls.ca_pem(), "fixture")?,
            hpa_controller: HpaController::default(),
            plugins:(false,false),
            pod_security_baseline_on_install: false,
            record: b"fixture-writer".to_vec(),
            active: watch::Sender::new(Some(term)),
            bootstrapped: AtomicI64::new(term),
            election: Mutex::new(true),
        })
    }

    pub(crate) fn mark_bootstrapped(&self, term: i64) {
        self.bootstrapped.store(term, Ordering::Release);
    }

    pub(crate) fn serves_term(&self, term: i64) -> bool {
        self.term() == Some(term) && self.bootstrapped.load(Ordering::Acquire) == term
    }

    pub(crate) async fn lost(&self, term: i64) {
        let _ = self
            .active
            .subscribe()
            .wait_for(|active| *active != Some(term))
            .await;
    }

    pub(super) async fn stop(&self, backend: &Backend) {
        let mut running = self.election.lock().await;
        *running = false;
        self.set_term(None);
        backend
            .revoke_lease(backend.lease.swap(0, super::Ordering::AcqRel))
            .await;
    }

    fn set_term(&self, term: Option<i64>) {
        self.active.send_if_modified(|active| {
            if *active == term {
                return false;
            }
            *active = term;
            true
        });
    }

    async fn refresh(&self, backend: &Backend, held: &mut Option<(i64, i64)>) -> Result<()> {
        let running = self.election.lock().await;
        if !*running {
            return Ok(());
        }
        if let Some((id, term)) = *held {
            // Renew only after confirming that this writer can still serve
            // from a current view. A stuck watch must let the lease expire.
            let writer = backend.barrier(None).await?;
            if writer.is_some_and(|writer| writer.term == term) {
                let ttl = backend
                    .client
                    .keep_alive(id)
                    .await
                    .inspect_err(|_| backend.client.rotate())?;
                if ttl > 0 {
                    self.set_term(Some(term));
                    return Ok(());
                }
            }
            self.set_term(None);
            *held = None;
            backend.revoke_lease(id).await;
            backend.lease.store(0, super::Ordering::Release);
        }
        if backend.barrier(None).await?.is_some() {
            return Ok(());
        }
        let id = backend.grant().await?;
        let result = backend
            .client
            .txn(
                vec![version(&backend.keys.writer, 0)],
                vec![put(&backend.keys.writer, self.record.clone(), id)],
            )
            .await;
        let term = match result {
            Ok(response) => {
                let term = backend.revision(response.header)?;
                if !response.succeeded {
                    backend.revoke_lease(id).await;
                    return Ok(());
                }
                term
            }
            Err(error) => {
                backend.revoke_lease(id).await;
                return Err(error);
            }
        };
        backend.lease.store(id, super::Ordering::Release);
        *held = Some((id, term));
        if backend
            .barrier(None)
            .await?
            .is_some_and(|writer| writer.term == term)
        {
            self.set_term(Some(term));
        }
        Ok(())
    }
}

fn verify_single_stack(store: &Store) -> Result<()> {
    let legacy = ObjectKey::new("networking.k8s.io", "servicecidrs", "", "kubernetes");
    let has_ipv6 = store.get(&legacy).is_some_and(|cidr| {
        cidr["spec"]["cidrs"].as_array().is_some_and(|ranges| {
            ranges.iter().filter_map(Value::as_str).any(|range| {
                range.split_once('/').is_some_and(|(ip, _)| ip.parse::<std::net::Ipv6Addr>().is_ok())
            })
        })
    });
    // The independent record is written only for the dual-stack profile.
    // Check it before publishing an identity on a formerly standalone prefix.
    ensure!(store.get(&join::service_network_profile_key()).is_none() && !has_ipv6,
        "the stored external dual-stack profile requires a single API server");
    Ok(())
}

pub(super) async fn elect(backend: Weak<Backend>) {
    let mut held = None;
    while let Some(backend) = backend.upgrade() {
        let multi = backend.multi.as_ref().expect("multi-server etcd");
        if let Err(error) = multi.refresh(&backend, &mut held).await {
            multi.set_term(None);
            eprintln!("apiserver: etcd writer election or renewal failed: {error:#}");
        }
        drop(backend);
        tokio::time::sleep(if held.is_some() { KEEPALIVE } else { POLL }).await;
    }
}

impl Backend {
    pub(crate) async fn run_while_writer<F, Fut>(self: Arc<Self>, make: F)
    where
        F: Fn() -> Fut,
        Fut: Future<Output = ()>,
    {
        let multi = self.multi.as_ref().expect("multi-server etcd");
        let mut active = multi.active.subscribe();
        loop {
            let Ok(term) = active
                .wait_for(Option::is_some)
                .await
                .map(|term| term.unwrap())
            else {
                return;
            };
            eprintln!("apiserver: acquired etcd writer term {term}; starting controllers");
            tokio::select! {
                _ = in_term(term, make()) => return,
                _ = multi.lost(term) => eprintln!("apiserver: lost etcd writer term {term}; stopped controllers"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_etcd_identity_keeps_the_installer_policy_across_frontends() -> Result<()> {
        let root = tempfile::tempdir()?;
        let options = |pod_security_baseline_on_install| Options {
            address: "127.0.0.1:6443".into(),
            endpoint: ([192, 0, 2, 1], 6443).into(),
            settings: json!({"hpa": "builtin"}),
            inherit_hpa_controller: false,
            inherit_plugins:(false,false),
            loadbalancer_owner: LoadBalancerOwner::Bundled,
            cloud_provider: CloudProvider::None,
            pod_routes_owner: PodRoutesOwner::Bundled,
            token: None,
            pod_security_baseline_on_install,
        };
        let fresh = Identity::candidate(root.path(), &options(true), false)?;
        let stored = serde_json::to_vec(&fresh)?;
        let shared: Identity = serde_json::from_slice(&stored)?;
        let frontend = root.path().join("direct-frontend");
        let multi = Multi::install(&shared, &frontend, Options {
            address: "127.0.0.1:7443".into(),
            ..options(false)
        })?;
        assert!(multi.pod_security_baseline_on_install);
        assert!(!Identity::candidate(&frontend, &options(true), true)?.pod_security_baseline_on_install);
        Ok(())
    }

    #[test]
    fn omitted_hpa_flag_inherits_the_existing_etcd_identity() -> Result<()> {
        let root = tempfile::tempdir()?;
        let options = |mode, inherit_hpa_controller| Options {
            address: "127.0.0.1:6443".into(),
            endpoint: ([192, 0, 2, 1], 6443).into(),
            settings: json!({"hpa": mode}),
            inherit_hpa_controller,
            inherit_plugins:(false,false),
            loadbalancer_owner: LoadBalancerOwner::Bundled,
            cloud_provider: CloudProvider::None,
            pod_routes_owner: PodRoutesOwner::Bundled,
            token: None,
            pod_security_baseline_on_install: false,
        };
        let legacy = Identity::candidate(root.path(), &options(HpaController::Disabled, false), false)?;
        let frontend = root.path().join("frontend");
        let multi = Multi::install(&legacy, &frontend, options(HpaController::Builtin, true))?;
        assert_eq!(multi.hpa_controller, HpaController::Disabled);
        let mut automatic = options(HpaController::Builtin, true);
        automatic.settings["csi"] = json!(true);
        automatic.settings["dra"] = json!(true);
        automatic.inherit_plugins = (true, true);
        let inherited = Multi::install(&legacy, &frontend, automatic)?;
        assert_eq!(inherited.plugins, (false, false));
        let mut required = options(HpaController::Disabled, false);
        required.settings["dra"] = json!(true);
        let mismatch = root.path().join("mismatch");
        assert!(Multi::install(&legacy, &mismatch, required).is_err());
        assert!(!mismatch.join("tls.json").exists());
        assert!(Multi::install(&legacy, &frontend, options(HpaController::Builtin, false)).is_err());

        let fresh = Identity::candidate(root.path(), &options(HpaController::default(), true), false)?;
        let multi = Multi::install(&fresh, &root.path().join("fresh"), options(HpaController::default(), true))?;
        assert_eq!(multi.hpa_controller, HpaController::Builtin);
        Ok(())
    }

    #[test]
    fn multi_server_identity_agrees_on_cloud_and_network_ownership() -> Result<()> {
        let root = tempfile::tempdir()?;
        let options = |loadbalancer_owner| Options {
            address: "127.0.0.1:6443".into(),
            endpoint: ([192, 0, 2, 1], 6443).into(),
            settings: json!({"clusterCIDR": "10.42.0.0/16", "hpa": "builtin"}),
            inherit_hpa_controller: false,
            inherit_plugins:(false,false),
            loadbalancer_owner,
            cloud_provider: CloudProvider::None,
            pod_routes_owner: PodRoutesOwner::Bundled,
            token: None,
            pod_security_baseline_on_install: false,
        };
        let external = options(LoadBalancerOwner::External);
        let stored = serde_json::to_value(Identity::candidate(root.path(), &external, false)?)?;
        assert_eq!(stored["loadbalancer_owner"], "external");

        let mut legacy = stored.clone();
        for field in ["loadbalancer_owner", "cloud_provider", "pod_routes_owner"] {
            legacy.as_object_mut().unwrap().remove(field);
        }
        for (stored, owner, mismatch) in [
            (legacy, LoadBalancerOwner::Bundled, LoadBalancerOwner::External),
            (stored, LoadBalancerOwner::External, LoadBalancerOwner::Bundled),
        ] {
            let dir = root.path().join(format!("{owner:?}"));
            let identity: Identity = serde_json::from_value(stored.clone())?;
            assert_eq!(identity.loadbalancer_owner, owner);
            assert_eq!(identity.cloud_provider, CloudProvider::None);
            assert_eq!(identity.pod_routes_owner, PodRoutesOwner::Bundled);
            let error = Multi::install(&identity, &dir, options(mismatch))
                .err()
                .expect("a frontend with different ownership must be rejected");
            assert!(error.to_string().contains("cluster settings differ"));
            assert!(!dir.exists(), "a mismatch must leave local identity files untouched");
            for mismatch in [
                Options { cloud_provider: CloudProvider::External, ..options(owner) },
                Options { pod_routes_owner: PodRoutesOwner::External, ..options(owner) },
            ] {
                let identity = serde_json::from_value(stored.clone())?;
                let error = Multi::install(&identity, &dir, mismatch)
                    .err()
                    .expect("a frontend with different cloud settings must be rejected");
                assert!(error.to_string().contains("cluster settings differ"));
                assert!(!dir.exists());
            }

            Multi::install(&serde_json::from_value(stored)?, &dir, options(owner))?;
            assert!(dir.join("tls.json").is_file());
        }
        Ok(())
    }

    #[test]
    fn multi_server_identity_requires_a_single_stack_prefix() -> Result<()> {
        let store = Store::open(None)?;
        verify_single_stack(&store)?;
        let service_cidr = ObjectKey::new("networking.k8s.io", "servicecidrs", "", "kubernetes");
        let cidrs = |ranges: &[&str]| json!({"metadata": {"name": "kubernetes"}, "spec": {"cidrs": ranges}});
        store.create(service_cidr.clone(), cidrs(&["10.43.0.0/16"])).unwrap();
        verify_single_stack(&store)?;
        store.update(service_cidr.clone(), cidrs(&["10.43.0.0/16", "fd43::/112"]), None).unwrap();
        assert!(verify_single_stack(&store).is_err());
        store.delete(&service_cidr, None).unwrap();
        store.create(join::service_network_profile_key(), json!({
            "metadata": {"name": "service-network"}, "profile": {"serviceCIDRs": ["10.43.0.0/16", "fd43::/112"]},
        })).unwrap();
        assert!(verify_single_stack(&store).is_err());
        Ok(())
    }
}
