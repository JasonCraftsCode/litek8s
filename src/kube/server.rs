//! HTTP front end of the Kubernetes-compatible API server.
//!
//! Serves discovery, the generic object API (get/list/watch/create/update/
//! patch/delete/deletecollection) for every registered resource type, the
//! `status` and `scale` subresources, the streaming pod subresources (`log`,
//! `exec`, `attach`, `portforward`, see `pod_streams`), and the node agent
//! connection endpoint. Objects are stored as JSON in [`Store`]; the
//! controllers and node agents act on them.
//!
//! Not yet: authentication and authorization (any client is admin), schema
//! validation, managedFields, and admission webhooks for writes made by the
//! in-process controllers.

use std::collections::{HashMap, HashSet, VecDeque};
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use base64::Engine;
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, Limited, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::header::{ACCEPT, CONTENT_TYPE, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc};

use super::admission;
use super::agent::AgentHub;
use super::defaults;
use super::discovery;
use super::join;
use super::metrics::{self, Metrics};
use super::openapi;
use super::patch;
use super::protobuf;
use super::registry::{Registry, ResourceType};
use super::sa_token::BoundObjectRef;
use super::selector::{FieldSelector, LabelSelector};
use super::store::{Mutation, MutationKind, ObjectKey, Store, StoreError, WatchEvent, resource_version};
use super::table;
use super::tls;

pub(crate) type Body = UnsyncBoxBody<Bytes, std::io::Error>;

const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
/// How long a list continue token stays valid (etcd's default compaction
/// interval in the API server).
const CONTINUE_TTL_SECS: i64 = 300;
const DEFAULT_WATCH_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const SERVICE_CIDR_PREFIX: &str = "10.43";
const KUBERNETES_SERVICE_IP: &str = "10.43.0.1";
/// 30000-32767.
const NODE_PORTS: i64 = 2768;

pub struct ApiServerConfig {
    pub listen: SocketAddr,
    /// Where the object WAL lives; `None` keeps everything in memory.
    pub data_dir: Option<PathBuf>,
    /// Optional Kubernetes EncryptionConfiguration for the standalone WAL.
    pub encryption_provider_config: Option<PathBuf>,
    /// Write a kubeconfig pointing at this server here.
    pub kubeconfig_out: Option<PathBuf>,
    /// Log one line per request to stderr.
    pub log_requests: bool,
    /// Run this machine as a node (controllers always run).
    pub run_node: bool,
    /// The local node's name (default: the hostname).
    pub node_name: Option<String>,
    /// Where the local node agent keeps pod files.
    pub node_dir: Option<PathBuf>,
    /// UDP address for cluster DNS (pods use port 53); `None` disables it.
    pub cluster_dns: Option<SocketAddr>,
    /// Also serve the API on this port of the listen address, so pods reach
    /// it at `https://kubernetes.default.svc` (port 443) as in Kubernetes.
    pub in_cluster_port: Option<u16>,
    /// The container runtime of the local node.
    pub runtime: super::agent::RuntimeChoice,
    pub node_integrations: super::agent::NodeIntegrationOptions,
    pub integrations: crate::integrations::ServerIntegrations,
    /// The local node's address (default: the source address of the
    /// default route).
    pub node_ip: Option<std::net::IpAddr>,
    /// The local node's public address (its overlay endpoint; behind 1:1
    /// NAT such as a cloud VM's).
    pub node_external_ip: Option<std::net::IpAddr>,
    /// The local node listens on LoadBalancer Services' own ports (80, 443),
    /// like k3s's servicelb (the dev sandbox publishes them on the host).
    pub loadbalancer_ports: bool,
    /// The address joining nodes use for this server (default: `node_ip`),
    /// for the printed join command.
    pub advertise_address: Option<String>,
    /// Pod network: the cluster CIDR and the size of each node's block.
    pub network: join::ClusterNetwork,
    /// The join secret (or a whole token); default: kept in the data dir.
    pub token: Option<String>,
    /// Heartbeat grace and default eviction delays.
    pub lifecycle: super::controllers::NodeLifecycle,
    /// UDP port of the WireGuard pod overlay; `None` disables the overlay.
    pub wireguard_port: Option<u16>,
    /// Serve on this already-bound listener instead of binding `listen`
    /// (the dev sandbox binds it on the host before entering its network
    /// namespace).
    pub listener: Option<std::net::TcpListener>,
    /// Serve the API on this address too (a dev cluster's cell address,
    /// where its other nodes join).
    pub extra_listen: Option<SocketAddr>,
    /// NodePorts are allocated from 30000 + this offset on (wrapping).
    pub node_port_offset: u16,
    /// The directory whose disk use `GET /litek8s/v1/disk` explains
    /// (default: `data_dir`).
    pub disk_root: Option<PathBuf>,
    /// Serve the Docker API with the local node's crun runtime.
    pub docker: Option<crate::docker::Settings>,
    /// Start a new HA cluster with this server as its first member (moving
    /// a single server's objects into it).
    pub cluster_init: bool,
    /// Join the HA cluster of this server (`https://host:port`); needs the
    /// cluster's token.
    pub join_server: Option<String>,
    /// HA: the port of the Raft listener (default: the API port + 1).
    pub raft_port: Option<u16>,
    /// HA: serve Raft on this already-bound listener (tests).
    pub raft_listener: Option<std::net::TcpListener>,
    /// Built-in metrics, logs and alerts (`None`: off). Its data goes to
    /// `<data_dir>/obs` unless the config names a directory.
    pub obs: Option<crate::obs::server::ObsConfig>,
    /// Also serve the Prometheus HTTP API at the root of this address.
    pub prometheus_listen: Option<SocketAddr>,
    /// AlwaysAllow (no credentials needed), RBAC, or RBAC-audit (decide,
    /// log, allow).
    pub authorization_mode: super::rbac::Mode,
    /// Bearer authentication settings, including the optional Kubernetes behavior.
    pub token_auth: super::token_auth::TokenAuthConfig,
}

/// Loads an image archive into the local node (`litek8s dev load`).
pub(crate) struct ImageLoader {
    /// Where uploads are staged (on the image store's filesystem).
    pub staging: PathBuf,
    pub load: Box<dyn Fn(PathBuf) -> futures_util::future::BoxFuture<'static, Result<Vec<String>>> + Send + Sync>,
}

pub struct ApiState {
    store: Arc<Store>,
    pub(crate) node_integrations: super::agent::NodeIntegrationOptions,
    integrations: crate::integrations::ServerIntegrations,
    etcd: Option<Arc<super::etcd::Backend>>,
    /// Set in HA mode: this server's part of the replicated control plane.
    ha: std::sync::OnceLock<Arc<super::ha::Cluster>>,
    pub(crate) registry: Registry,
    server_address: String,
    log_requests: bool,
    /// Node agents connected to this server; pod log/exec/port-forward
    /// requests are relayed through them.
    pub(crate) hub: Arc<AgentHub>,
    /// The bound cluster DNS address, when the resolver is running.
    pub(crate) cluster_dns: std::sync::OnceLock<IpAddr>,
    /// What node agents are told when they connect (cluster DNS, where pods
    /// reach this server) is settled. `serve` starts listening before its
    /// local node and DNS are up, and agents that dial in meanwhile wait.
    pub(crate) agents_welcome: tokio::sync::watch::Sender<bool>,
    /// Serves `https://` on the same port when set (in-cluster clients).
    tls: Option<tls::ServerTls>,
    /// ClusterIPs and nodePorts handed out but maybe not stored yet. Helm
    /// creates a chart's Services concurrently; each allocation looks at the
    /// stored Services, so without this two could get the same address.
    allocated: std::sync::Mutex<Vec<(String, std::time::Instant)>>,
    /// The secret of join tokens; node agents authenticate with it.
    join_secret: String,
    /// Serializes pod CIDR allocation.
    join_lock: std::sync::Mutex<()>,
    /// One namespace cascade at a time, including controller retries.
    namespace_cleanup: std::sync::Mutex<()>,
    pub(crate) network: join::ClusterNetwork,
    /// Where NodePort allocation starts in 30000-32767 (several local dev
    /// clusters share the host's ports: each starts somewhere else).
    pub(crate) node_port_offset: u16,
    /// What `GET /litek8s/v1/disk` walks.
    pub(crate) disk_root: Option<PathBuf>,
    /// The local node agent's directory when it is not inside `disk_root`
    /// (a server installed with `install server`): walked too.
    pub(crate) node_disk_root: Option<PathBuf>,
    pub(crate) lifecycle: super::controllers::NodeLifecycle,
    pub(crate) metrics: Metrics,
    /// Where pods on other nodes reach this server over the pod overlay
    /// (the local node's pod gateway and the in-cluster port), once known.
    pub(crate) overlay_endpoint: std::sync::OnceLock<(String, u16)>,
    /// Signs service account tokens.
    signer: super::sa_token::TokenSigner,
    /// The port pods on this host reach the API at (the in-cluster one).
    pod_port: std::sync::atomic::AtomicU16,
    /// Imports image archives into the local node, when there is one.
    pub(crate) image_loader: std::sync::OnceLock<ImageLoader>,
    /// kube-apiserver's request counters, also served at `/metrics`.
    request_metrics: super::metrics::RequestMetrics,
    /// Parsed CRDs by name. Every custom resource read, write and watch
    /// event needs its CRD and schema, and some are megabytes when parsed
    /// (Argo CD's Application): share one copy per CRD resourceVersion.
    crd_cache: std::sync::Mutex<HashMap<String, CachedCrd>>,
    /// Metrics, log search and alerts, when on (crate::obs).
    pub(crate) obs: std::sync::OnceLock<Arc<crate::obs::server::Obs>>,
    /// `--authorization-mode` and the audit log's bookkeeping.
    pub(crate) authz: super::authn::Authz,
    /// This state, for the admission of its own writes (`admit_internal`),
    /// which calls webhooks with an `Arc`. Set by [`ApiState::adopt`].
    me: std::sync::OnceLock<std::sync::Weak<ApiState>>,
    /// The RBAC objects, compiled.
    pub(crate) rbac: super::rbac::Cache,
}

struct CachedCrd {
    rv: u64,
    crd: Arc<Value>,
    /// `openAPIV3Schema` by version name.
    schemas: HashMap<String, Option<Arc<Value>>>,
}

enum UpdateAction {
    Delete,
    Write,
    Unchanged(Value),
}

impl ApiState {
    pub fn open(data_dir: Option<&Path>, server_address: String, log_requests: bool) -> Result<Self> {
        let state = Self::open_with(Arc::new(Store::open(data_dir)?), data_dir, server_address, log_requests)?;
        state.bootstrap()?;
        Ok(state)
    }

    /// Open the state around `store` without writing the objects every
    /// cluster has (an HA server's leader does that, once Raft runs).
    pub fn open_with(store: Arc<Store>, data_dir: Option<&Path>, server_address: String, log_requests: bool) -> Result<Self> {
        if let Some(dir) = data_dir {
            std::fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
        }
        let signer = super::sa_token::TokenSigner::load_or_create(data_dir)?;
        let tls = match tls::ServerTls::load_or_create(data_dir, signer.seed("client-ca")) {
            Ok(tls) => Some(tls),
            Err(error) => {
                eprintln!("apiserver: TLS disabled: {error:#}");
                None
            }
        };
        let state = Self {
            store,
            node_integrations: Default::default(),
            integrations: Default::default(),
            etcd: None,
            ha: std::sync::OnceLock::new(),
            registry: Registry::with_builtins(),
            server_address,
            log_requests,
            hub: Arc::new(AgentHub::default()),
            cluster_dns: std::sync::OnceLock::new(),
            agents_welcome: tokio::sync::watch::Sender::new(true),
            tls,
            allocated: std::sync::Mutex::default(),
            join_secret: join::server_secret(data_dir, None)?,
            join_lock: std::sync::Mutex::default(),
            namespace_cleanup: std::sync::Mutex::default(),
            network: join::ClusterNetwork::default(),
            node_port_offset: 0,
            disk_root: None,
            node_disk_root: None,
            lifecycle: super::controllers::NodeLifecycle::default(),
            metrics: Metrics::default(),
            overlay_endpoint: std::sync::OnceLock::new(),
            signer,
            pod_port: std::sync::atomic::AtomicU16::new(0),
            image_loader: std::sync::OnceLock::new(),
            request_metrics: Default::default(),
            crd_cache: Default::default(),
            obs: std::sync::OnceLock::new(),
            authz: Default::default(),
            me: Default::default(),
            rbac: Default::default(),
        };
        Ok(state)
    }

    pub(crate) fn integrations(&self) -> &crate::integrations::ServerIntegrations {
        &self.integrations
    }

    pub(crate) fn storage_ready(&self) -> bool {
        self.store.write_ready() && self.etcd.as_ref().is_none_or(|backend| backend.ready())
    }

    /// `--authorization-mode` (before serving).
    pub fn set_authorization_mode(&mut self, mode: super::rbac::Mode) {
        self.authz.mode = mode;
    }

    /// Load bearer authentication settings before serving.
    pub fn configure_token_auth(&mut self, config: &super::token_auth::TokenAuthConfig) -> Result<()> {
        self.authz.tokens = super::token_auth::TokenAuth::load(config)?;
        Ok(())
    }

    /// Register the stored CRDs' resource types.
    pub(crate) fn register_stored_crds(&self) {
        let _cache = self.crd_cache.lock().unwrap();
        let (crds, _) = self
            .store
            .list(CRD_GROUP, CRD_RESOURCE, None);
        let types = crds.iter().filter_map(|crd| match super::registry::crd_types(crd) {
            Ok(types) => Some(types),
            Err(error) => {
                eprintln!("apiserver: skipping stored CRD: {error:#}");
                None
            }
        }).flatten().collect();
        self.registry.replace_custom(types);
    }

    fn sync_crd_registration(&self, crd: &Value) {
        let name = name_of(crd);
        let key = ObjectKey::new(CRD_GROUP, CRD_RESOURCE, "", &name);
        let mut cache = self.crd_cache.lock().unwrap();
        // A cleanup delete and a new create can publish side effects in a
        // different order from the writes. Register the current definition.
        if let Some(current) = self.store.get(&key) {
            if let Err(error) = self.registry.register_crd(&current) {
                eprintln!("apiserver: failed to register CRD {name}: {error:#}");
            }
        } else if let Ok(types) = super::registry::crd_types(crd) {
            self.registry.unregister_crd(&types[0].group, &types[0].plural);
        }
        cache.remove(&name);
    }

    /// Re-register stored CRDs and create the objects every cluster has.
    fn bootstrap(&self) -> Result<()> {
        self.register_stored_crds();
        if self.integrations().enable_rollout_policy {
            self.ensure(
                &self.builtin("apiextensions.k8s.io", "customresourcedefinitions"),
                None,
                super::controllers::rollout::policy_crd(),
            )?;
        }
        let ns_type = self.builtin("", "namespaces");
        for ns in ["default", "kube-system", "kube-public", "kube-node-lease"] {
            self.ensure(&ns_type, None, json!({"metadata": {"name": ns}}))?;
        }
        let (namespaces, _) = self.store.list("", "namespaces", None);
        for ns in &namespaces {
            if let Some(name) = ns.pointer("/metadata/name").and_then(Value::as_str) {
                self.ensure_default_service_account(name)?;
            }
        }
        self.ensure(
            &self.builtin("", "services"),
            Some("default"),
            json!({
                "metadata": {"name": "kubernetes", "labels": {"component": "apiserver", "provider": "kubernetes"}},
                "spec": {
                    "clusterIP": KUBERNETES_SERVICE_IP,
                    "ports": [{"name": "https", "port": 443, "protocol": "TCP", "targetPort": 6443}],
                },
            }),
        )?;
        if self.integrations.local_provisioner == crate::integrations::LocalProvisioner::Enabled {
            self.ensure(
                &self.builtin("storage.k8s.io", "storageclasses"),
                None,
                json!({
                    "metadata": {
                        "name": defaults::DEFAULT_STORAGE_CLASS,
                        "annotations": {"storageclass.kubernetes.io/is-default-class": "true"},
                    },
                    "provisioner": "litek8s.dev/local-path",
                    "reclaimPolicy": "Delete",
                    "volumeBindingMode": "WaitForFirstConsumer",
                }),
            )?;
        }
        self.ensure(
            &self.builtin("", "services"),
            Some("kube-system"),
            json!({
                "metadata": {"name": "kube-dns", "labels": {"k8s-app": "kube-dns", "kubernetes.io/name": "CoreDNS"}},
                "spec": {
                    "clusterIP": "10.43.0.10",
                    "ports": [
                        {"name": "dns", "port": 53, "protocol": "UDP", "targetPort": 53},
                        {"name": "dns-tcp", "port": 53, "protocol": "TCP", "targetPort": 53},
                    ],
                },
            }),
        )?;
        let pc = self.builtin("scheduling.k8s.io", "priorityclasses");
        for (name, value) in [("system-cluster-critical", 2_000_000_000), ("system-node-critical", 2_000_001_000)] {
            self.ensure(&pc, None, json!({"metadata": {"name": name}, "value": value}))?;
        }
        for (plural, obj) in super::rbac::bootstrap_objects() {
            self.ensure(&self.builtin(super::rbac::GROUP, plural), None, obj)?;
        }
        for (plural, ns, obj) in super::rbac::bootstrap_namespaced() {
            self.ensure(&self.builtin(super::rbac::GROUP, plural), Some(ns), obj)?;
        }
        super::rbac::reconcile_aggregation(self);
        Ok(())
    }

    /// The `default/kubernetes` Endpoints and EndpointSlice: where pods reach
    /// this API server. Also the default ServiceCIDR.
    fn publish_api_endpoints(&self, ip: &str, port: u16) -> Result<()> {
        self.publish_api_endpoints_of(&[ip.to_string()], port)
    }

    /// [`publish_api_endpoints`] for several API servers (HA).
    fn publish_api_endpoints_of(&self, ips: &[String], port: u16) -> Result<()> {
        let addresses: Vec<Value> = ips.iter().map(|ip| json!({"ip": ip})).collect();
        let subsets = json!([{"addresses": addresses, "ports": [{"name": "https", "port": port, "protocol": "TCP"}]}]);
        let key = ObjectKey::new("", "endpoints", "default", "kubernetes");
        match self.store.get(&key) {
            Some(cur) if cur.get("subsets") == Some(&subsets) => {}
            Some(mut cur) => {
                cur["subsets"] = subsets;
                let rv = resource_version(&cur);
                self.store.update(key, cur, rv).map_err(|e| anyhow::anyhow!("{e:?}"))?;
            }
            None => self.ensure(
                &self.builtin("", "endpoints"),
                Some("default"),
                json!({"metadata": {"name": "kubernetes", "labels": {"endpointslice.kubernetes.io/skip-mirror": "true"}}, "subsets": subsets}),
            )?,
        }
        let slice = json!({
            "metadata": {"name": "kubernetes", "labels": {"kubernetes.io/service-name": "kubernetes", "endpointslice.kubernetes.io/managed-by": "endpointslice-controller.k8s.io"}},
            "addressType": "IPv4",
            "endpoints": ips.iter().map(|ip| json!({"addresses": [ip], "conditions": {"ready": true, "serving": true, "terminating": false}})).collect::<Vec<_>>(),
            "ports": [{"name": "https", "port": port, "protocol": "TCP"}],
        });
        let skey = ObjectKey::new("discovery.k8s.io", "endpointslices", "default", "kubernetes");
        match self.store.get(&skey) {
            Some(cur) if cur.get("endpoints") == slice.get("endpoints") && cur.get("ports") == slice.get("ports") => {}
            Some(mut cur) => {
                cur["endpoints"] = slice["endpoints"].clone();
                cur["ports"] = slice["ports"].clone();
                let rv = resource_version(&cur);
                self.store.update(skey, cur, rv).map_err(|e| anyhow::anyhow!("{e:?}"))?;
            }
            None => self.ensure(&self.builtin("discovery.k8s.io", "endpointslices"), Some("default"), slice)?,
        }
        self.ensure(
            &self.builtin("networking.k8s.io", "servicecidrs"),
            None,
            json!({"metadata": {"name": "kubernetes"}, "spec": {"cidrs": [format!("{SERVICE_CIDR_PREFIX}.0.0/16")]}}),
        )?;
        let ckey = ObjectKey::new("networking.k8s.io", "servicecidrs", "", "kubernetes");
        if let Some(mut cidr) = self.store.get(&ckey).filter(|c| c.pointer("/status/conditions").is_none()) {
            cidr["status"] = json!({"conditions": [{"type": "Ready", "status": "True", "reason": "", "message": "Kubernetes Service CIDR is ready", "lastTransitionTime": now_rfc3339()}]});
            let rv = resource_version(&cidr);
            let _ = self.store.update(ckey, cidr, rv);
        }
        Ok(())
    }

    fn builtin(&self, group: &str, plural: &str) -> ResourceType {
        self.registry
            .find(group, "v1", plural)
            .unwrap_or_else(|| panic!("built-in resource {plural} is not registered"))
    }

    /// Create an object unless one with that name exists.
    fn ensure(&self, rt: &ResourceType, ns: Option<&str>, mut obj: Value) -> Result<()> {
        let name = obj["metadata"]["name"].as_str().unwrap_or_default().to_string();
        let key = key_for(rt, ns, &name);
        if self.store.get(&key).is_some() {
            return Ok(());
        }
        self.prepare_create(rt, ns, &mut obj, false)
            .map_err(|e| anyhow::anyhow!(e.message))?;
        match self.store.create(key, obj) {
            Ok(stored) => self
                .after_write(rt, &stored, None)
                .map_err(|error| anyhow::anyhow!("bootstrap create failed: {error:?}")),
            Err(StoreError::AlreadyExists) => Ok(()),
            Err(other) => Err(anyhow::anyhow!("bootstrap create failed: {other:?}")),
        }
    }

    fn ensure_default_service_account(&self, namespace: &str) -> Result<()> {
        self.ensure(
            &self.builtin("", "serviceaccounts"),
            Some(namespace),
            json!({"metadata": {"name": "default"}}),
        )
    }
}

pub async fn serve(mut config: ApiServerConfig) -> Result<()> {
    use crate::integrations::StorageBackend;
    let ha_mode = config.cluster_init || config.join_server.is_some() || config.data_dir.as_deref().is_some_and(super::ha::is_member);
    super::encryption::validate_backend(
        config.encryption_provider_config.as_deref(),
        config.data_dir.as_deref(),
        config.integrations.storage_backend,
        ha_mode,
    )?;
    config.integrations.validate(config.data_dir.as_deref(), ha_mode)?;
    if config.run_node {
        config.node_integrations.validate(config.runtime)?;
        config.node_integrations.check_node_host(config.runtime)?;
    } else {
        config.node_integrations.validate_network_profile()?;
    }
    super::etcd::validate_data_dir(config.data_dir.as_deref(), &config.integrations)?;
    let external = config.integrations.storage_backend == StorageBackend::Etcd;
    let listener = match config.listener.take() {
        Some(l) => {
            l.set_nonblocking(true)?;
            TcpListener::from_std(l)?
        }
        None => TcpListener::bind(config.listen)
            .await
            .with_context(|| format!("failed to bind apiserver on {}", config.listen))?,
    };
    let addr = listener.local_addr()?;
    let client_addr = if addr.ip().is_unspecified() {
        SocketAddr::new([127, 0, 0, 1].into(), addr.port())
    } else {
        addr
    };
    if ha_mode && config.data_dir.is_none() {
        anyhow::bail!("--cluster-init and --server need --data-dir (the Raft log and snapshots live there)");
    }
    if let (Some(server), Some(dir)) = (&config.join_server, &config.data_dir) {
        if !super::ha::is_member(dir) {
            let token = config.token.as_deref().context("--server needs the cluster's --token")?;
            super::ha::fetch_bootstrap(dir, server, token).await?;
            eprintln!("apiserver: got the cluster's certificates and keys from {server}");
        }
    }
    let store = Arc::new(match (&config.encryption_provider_config, &config.data_dir) {
        (Some(policy), Some(dir)) => Store::open_encrypted(dir, policy)?,
        _ => Store::open(if ha_mode || external { None } else { config.data_dir.as_deref() })?,
    });
    let etcd = if external {
        Some(super::etcd::Backend::open(&config.integrations, &store, config.data_dir.as_deref().unwrap()).await?)
    } else {
        None
    };
    if !ha_mode && !config.integrations.enable_csi
        && let Err(error) = super::controllers::csi::verify_disabled(&store)
    {
        if let Some(backend) = &etcd {
            backend.revoke().await;
        }
        return Err(error);
    }
    let mut state = match ApiState::open_with(store, config.data_dir.as_deref(), client_addr.to_string(), config.log_requests) {
        Ok(state) => state,
        Err(error) => {
            if let Some(backend) = &etcd {
                backend.revoke().await;
            }
            return Err(error);
        }
    };
    state.node_integrations = config.node_integrations.clone();
    state.integrations = config.integrations;
    state.etcd = etcd;
    if !ha_mode && let Err(error) = state.bootstrap() {
        if let Some(backend) = &state.etcd {
            backend.revoke().await;
        }
        return Err(error);
    }
    if config.token.is_some() && !(ha_mode && config.join_server.is_some()) {
        state.join_secret = join::server_secret(config.data_dir.as_deref(), config.token.as_deref())?;
    }
    state.network = config.network.clone();
    state.node_port_offset = config.node_port_offset;
    state.disk_root = config.disk_root.clone().or_else(|| config.data_dir.clone());
    // The node agent's directory, when it lies outside the one walked above.
    state.node_disk_root = config
        .run_node
        .then(|| config.node_dir.clone().or_else(|| config.data_dir.as_ref().map(|d| d.join("node-agent"))))
        .flatten()
        .filter(|n| state.disk_root.as_ref().is_none_or(|root| !n.starts_with(root)));
    state.lifecycle = config.lifecycle.clone();
    state.set_authorization_mode(config.authorization_mode);
    state.configure_token_auth(&config.token_auth)?;
    state.agents_welcome.send_replace(false);
    let state = Arc::new(state);
    state.adopt();
    let token = state.join_token();
    if let Some(dir) = &config.data_dir {
        // The whole token (with the CA hash); reading it back yields the secret.
        let path = dir.join("join-token");
        std::fs::write(&path, &token).with_context(|| format!("failed to write {}", path.display()))?;
        write_private(&dir.join("agent-token"), &state.agent_token())?;
    }
    let node_ip = config.node_ip.map(|ip| ip.to_string()).unwrap_or_else(super::agent::local_ip);
    if let Some(path) = &config.kubeconfig_out {
        match state.tls() {
            Some(tls) => write_admin_kubeconfig(path, tls, client_addr)?,
            None => write_kubeconfig(path, &format!("http://{client_addr}"))?,
        }
        eprintln!("apiserver: wrote kubeconfig to {}", path.display());
    }
    match config.authorization_mode {
        super::rbac::Mode::AlwaysAllow => eprintln!("apiserver: listening on http://{addr} and https (authorization mode AlwaysAllow: no authentication, every client is an administrator)"),
        mode => {
            let mut authn = vec!["service account tokens".to_string(), "client certificates".to_string()];
            authn.extend(state.authz.tokens.describe());
            eprintln!("apiserver: listening on https://{addr} (authorization mode {}: {})", mode.as_str(), authn.join(", "));
        }
    }
    if state.authz.tokens.kubernetes_authentication {
        eprintln!("apiserver: Kubernetes v1.33 token authentication enabled");
    }
    let node_name = config.node_name.clone().unwrap_or_else(super::agent::default_node_name);
    let mut main_listener = Some(listener);
    let mut serving = None;
    if ha_mode {
        let dir = config.data_dir.clone().unwrap_or_default();
        let advertise = config.advertise_address.clone().unwrap_or_else(|| node_ip.clone());
        let (adv_host, adv_port) = match advertise.rsplit_once(':') {
            Some((h, p)) if !advertise.starts_with('[') && advertise.matches(':').count() == 1 => (h.to_string(), p.parse().unwrap_or(addr.port())),
            _ => (advertise.clone(), addr.port()),
        };
        // Raft has a listener of its own (by default the API port + 1),
        // served on the Raft runtime: heartbeats never wait for API work.
        let raft_listener = match config.raft_listener.take() {
            Some(l) => l,
            None => {
                let raft_addr = SocketAddr::new(addr.ip(), config.raft_port.unwrap_or(addr.port().wrapping_add(1)));
                std::net::TcpListener::bind(raft_addr).with_context(|| format!("failed to bind the raft listener on {raft_addr}"))?
            }
        };
        let raft_port = raft_listener.local_addr()?.port();
        let opts = super::ha::Options {
            data_dir: dir,
            name: node_name.clone(),
            advertise: format!("{adv_host}:{adv_port}"),
            advertise_raft: format!("{adv_host}:{raft_port}"),
            cluster_init: config.cluster_init,
            join: config.join_server.clone(),
        };
        let ca = state.tls().map(|t| t.ca_pem().to_string()).context("HA needs TLS between servers, and TLS is disabled")?;
        let cluster = super::ha::Cluster::start(&opts, state.store_arc(), &ca, state.join_secret()).await?;
        state.store.set_replicator(cluster.clone());
        let _ = state.ha.set(cluster.clone());
        raft_listener.set_nonblocking(true)?;
        cluster.runtime().spawn(serve_raft_listener(state.clone(), raft_listener));
        // Serve before asking to join: the leader adds us through the API.
        serving = Some(tokio::spawn(serve_listener(state.clone(), main_listener.take().unwrap())));
        if let Some(server) = &opts.join {
            cluster.join(server).await?;
        }
        eprintln!("apiserver: HA member {} ({:x}) at {}; catching up", cluster.name, cluster.id, cluster.addr);
        loop {
            match cluster.read_barrier().await {
                Ok(()) => break,
                Err(e) => {
                    eprintln!("apiserver: waiting for the cluster: {e}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
        if !state.integrations.enable_csi
            && let Err(error) = super::controllers::csi::verify_disabled(state.store())
        {
            if let Some(serving) = serving.take() {
                serving.abort();
            }
            return Err(error);
        }
        state.register_stored_crds();
        tokio::spawn(follow_crds(state.clone()));
        let leader_state = state.clone();
        tokio::spawn(cluster.clone().run_while_leader(move || leader_tasks(leader_state.clone())));
    } else {
        if external {
            tokio::spawn(follow_crds(state.clone()));
        }
        tokio::spawn(super::controllers::run(state.clone()));
        tokio::spawn(expire_events(state.clone()));
        tokio::spawn(super::rbac::run_aggregation(state.clone()));
    }
    if let Some(extra) = config.extra_listen {
        let l = TcpListener::bind(extra).await.with_context(|| format!("failed to bind apiserver on {extra}"))?;
        tokio::spawn(serve_listener(state.clone(), l));
    }
    super::metrics::spawn_memory_trim();
    if let Some(mut obs) = config.obs.take() {
        if obs.dir.is_none() {
            obs.dir = config.data_dir.as_ref().map(|d| d.join("obs"));
        }
        match crate::obs::server::start(&state, obs) {
            Ok(obs) => {
                if let Some(addr) = config.prometheus_listen {
                    match TcpListener::bind(addr).await {
                        Ok(l) => {
                            eprintln!("apiserver: Prometheus API on http://{addr}");
                            tokio::spawn(crate::obs::api::serve_prometheus(obs, l));
                        }
                        Err(e) => eprintln!("apiserver: cannot serve the Prometheus API on {addr}: {e}"),
                    }
                }
            }
            Err(e) => eprintln!("apiserver: observability disabled: {e:#}"),
        }
    }
    tokio::spawn(super::aggregator::run(state.clone()));

    // The local node comes first: where pods reach this host (Docker's
    // host-gateway, crun's bridge address) decides where DNS and the in-cluster port can listen.
    let agent = if config.run_node {
        let node_dir = config
            .node_dir
            .clone()
            .or_else(|| config.data_dir.as_ref().map(|d| d.join("node-agent")));
        let node_name = node_name.clone();
        let previous = node_dir.as_deref().and_then(super::agent::saved_pod_cidr);
        let pod_cidr = state.allocate_local_pod_cidr(&node_name, previous.as_deref()).await?;
        join::mark_control_plane(&state, &node_name);
        let network = super::agent::NodeNetwork {
            pod_cidr,
            cluster_cidr: state.network.cluster_cidr.clone(),
            node_ip: node_ip.clone(),
            wireguard_port: config.wireguard_port.filter(|_| config.node_integrations.pod_network == super::agent::PodNetworkMode::Builtin),
            external_ip: config.node_external_ip.map(|ip| ip.to_string()),
            loadbalancer_ports: config.loadbalancer_ports,
        };
        match super::agent::node_agent_with_integrations(config.runtime, Some(node_name), node_dir, network, None, config.node_integrations).await {
            Ok(agent) => Some(agent),
            Err(error) => {
                eprintln!("apiserver: not running a local node: {error:#}");
                None
            }
        }
    } else {
        None
    };
    let gateway: Option<std::net::IpAddr> = match &agent {
        Some(agent) => agent.resolve_host("host-gateway").await.and_then(|ip| ip.parse().ok()),
        None => None,
    };

    if let Some(dns_addr) = config.cluster_dns {
        // The wildcard address may be taken (systemd-resolved holds
        // 127.0.0.53:53); the gateway address is all pods need.
        let mut socket = super::dns::bind(dns_addr).await;
        if socket.is_none() {
            if let Some(ip) = gateway {
                socket = super::dns::bind(SocketAddr::new(ip, dns_addr.port())).await;
            }
        }
        if let Some(socket) = socket {
            if let Ok(addr) = socket.local_addr() {
                let _ = state.cluster_dns.set(addr.ip());
                // macOS's mDNSResponder holds tcp *:53; a loopback bind is
                // more specific (a VM-backed Docker forwards pods there).
                let mut tcp = TcpListener::bind(addr).await;
                if tcp.is_err() && addr.ip().is_unspecified() {
                    tcp = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], addr.port()))).await;
                }
                match tcp {
                    Ok(tcp) => {
                        tokio::spawn(super::dns::serve_tcp(state.clone(), tcp));
                    }
                    Err(e) => eprintln!("apiserver: cluster DNS over TCP disabled: cannot listen on tcp {addr}: {e}"),
                }
            }
            tokio::spawn(super::dns::serve(state.clone(), socket));
        }
    }

    // The port pods use: the in-cluster one when it could be bound.
    let mut pod_port = addr.port();
    if let Some(port) = config.in_cluster_port.filter(|p| *p != addr.port()) {
        pod_port = bind_in_cluster(&state, addr, gateway, port).await.unwrap_or(addr.port());
    } else if let Some(ip) = gateway.filter(|_| addr.ip().is_loopback()) {
        // Pods cannot reach a loopback-only listener on a Linux host.
        if let Ok(extra) = TcpListener::bind(SocketAddr::new(ip, addr.port())).await {
            tokio::spawn(serve_listener(state.clone(), extra));
        }
    }
    // Pods on other nodes reach this server (and its DNS) through the
    // overlay at the local node's pod gateway.
    if let (Some(agent), Some(gw)) = (&agent, gateway) {
        if agent.has_overlay() {
            let _ = state.overlay_endpoint.set((gw.to_string(), pod_port));
        }
    }
    let advertise = config.advertise_address.clone().unwrap_or_else(|| node_ip.clone());
    eprintln!("apiserver: join nodes with: litek8s agent --join https://{advertise}:{} --token {}", addr.port(), state.agent_token());
    if let (Some(agent), Some(settings)) = (&agent, config.docker.take()) {
        match agent.runtime().image_store() {
            Some(images) => match crate::docker::start(settings, images).await {
                Ok(_) => eprintln!("apiserver: Docker API ready"),
                Err(e) => eprintln!("apiserver: Docker API disabled: {e:#}"),
            },
            None => eprintln!("apiserver: Docker API disabled: it needs the crun runtime"),
        }
    }
    state.pod_port.store(pod_port, std::sync::atomic::Ordering::Relaxed);
    let api_ip = gateway.map(|g| g.to_string()).unwrap_or_else(super::agent::local_ip);
    if state.ha().is_some() {
        // Pods on other nodes reach this server over the overlay, else at
        // the node's address.
        let ip = state.overlay_endpoint.get().map(|(ip, _)| ip.clone()).unwrap_or_else(|| node_ip.clone());
        tokio::spawn(renew_server_lease(state.clone(), ip, pod_port));
    } else if let Err(e) = state.publish_api_endpoints(&api_ip, pod_port) {
        eprintln!("apiserver: failed to publish the kubernetes endpoints: {e:#}");
    }
    // Cluster DNS, the overlay endpoint and the pod port are known.
    state.agents_welcome.send_replace(true);
    if let Some(agent) = agent {
        eprintln!("apiserver: running local node {}", agent.config().node_name);
        let rt = agent.runtime().clone();
        let _ = state.image_loader.set(ImageLoader {
            staging: rt.image_staging_dir(),
            load: Box::new(move |path| {
                let rt = rt.clone();
                Box::pin(async move { rt.import_images(path).await })
            }),
        });
        tokio::spawn(super::agent::run_local(state.clone(), agent, pod_port));
    }
    match (serving, main_listener) {
        (Some(task), _) => task.await?,
        (None, Some(listener)) if external => {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            let result = tokio::select! {
                result = serve_listener(state.clone(), listener) => result,
                _ = tokio::signal::ctrl_c() => Ok(()),
                _ = term.recv() => Ok(()),
            };
            state.etcd.as_ref().unwrap().revoke().await;
            result
        }
        (None, Some(listener)) => serve_listener(state, listener).await,
        (None, None) => Ok(()),
    }
}

/// What only the leader runs (HA): the objects every cluster has, the
/// controllers, Event expiry and the `kubernetes` Service's endpoints.
async fn leader_tasks(state: Arc<ApiState>) {
    if let Err(e) = state.bootstrap() {
        eprintln!("apiserver: bootstrap objects: {e:#}");
    }
    tokio::join!(
        super::controllers::run(state.clone()),
        expire_events(state.clone()),
        publish_server_endpoints(state.clone()),
        super::rbac::run_aggregation(state.clone()),
    );
}

/// Each server's Lease in kube-system: where pods reach it (HA).
const SERVER_LEASE_PREFIX: &str = "litek8s-apiserver-";
const SERVER_ENDPOINT_ANNOTATION: &str = "litek8s.dev/pod-endpoint";
const SERVER_LEASE_SECS: i64 = 30;

/// Keep this server's Lease fresh (HA), as kube-apiserver's identity leases.
async fn renew_server_lease(state: Arc<ApiState>, ip: String, port: u16) {
    let Some(cluster) = state.ha() else { return };
    let name = format!("{SERVER_LEASE_PREFIX}{}", cluster.name);
    let mut tick = tokio::time::interval(Duration::from_secs(10));
    loop {
        tick.tick().await;
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
        let endpoint = format!("{ip}:{port}");
        let result = match state.get_object("coordination.k8s.io", "leases", "kube-system", &name) {
            Some(mut lease) => {
                lease["spec"]["renewTime"] = json!(now);
                lease["metadata"]["annotations"][SERVER_ENDPOINT_ANNOTATION] = json!(endpoint);
                state.update_object("coordination.k8s.io", "leases", lease).map(|_| ())
            }
            None => {
                let lease = json!({
                    "apiVersion": "coordination.k8s.io/v1",
                    "kind": "Lease",
                    "metadata": {"name": name, "namespace": "kube-system", "labels": {"apiserver.kubernetes.io/identity": "kube-apiserver"}, "annotations": {SERVER_ENDPOINT_ANNOTATION: endpoint}},
                    "spec": {"holderIdentity": cluster.name, "leaseDurationSeconds": SERVER_LEASE_SECS, "renewTime": now, "acquireTime": now},
                });
                state.create_object("coordination.k8s.io", "leases", Some("kube-system"), lease).map(|_| ())
            }
        };
        if let Err(e) = result {
            if state.log_requests {
                eprintln!("apiserver: renewing this server's lease: {e}");
            }
        }
    }
}

/// The `kubernetes` Service's endpoints: every server whose Lease is fresh
/// (HA, leader only).
async fn publish_server_endpoints(state: Arc<ApiState>) {
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    loop {
        tick.tick().await;
        let (leases, _) = state.store.list("coordination.k8s.io", "leases", Some("kube-system"));
        let now = chrono::Utc::now();
        let mut endpoints: Vec<(String, u16)> = leases
            .iter()
            .filter(|l| name_of(l).starts_with(SERVER_LEASE_PREFIX))
            .filter(|l| {
                l.pointer("/spec/renewTime")
                    .and_then(Value::as_str)
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                    .is_some_and(|t| (now - t.with_timezone(&chrono::Utc)).num_seconds() < SERVER_LEASE_SECS)
            })
            .filter_map(|l| l.pointer(&format!("/metadata/annotations/{}", SERVER_ENDPOINT_ANNOTATION.replace('/', "~1"))).and_then(Value::as_str).map(str::to_string))
            .filter_map(|e| e.rsplit_once(':').and_then(|(ip, port)| Some((ip.to_string(), port.parse().ok()?))))
            .collect();
        endpoints.sort();
        let Some(port) = endpoints.first().map(|(_, p)| *p) else { continue };
        let ips: Vec<String> = endpoints.into_iter().filter(|(_, p)| *p == port).map(|(ip, _)| ip).collect();
        if let Err(e) = state.publish_api_endpoints_of(&ips, port) {
            eprintln!("apiserver: failed to publish the kubernetes endpoints: {e:#}");
        }
    }
}

/// Keep the resource types of CRDs in step with the store (HA: CRDs
/// created through another server reach this one through the log).
async fn follow_crds(state: Arc<ApiState>) {
    loop {
        let Ok(sub) = state.store.subscribe(None) else { return };
        let mut live = sub.live;
        state.register_stored_crds();
        loop {
            match live.recv().await {
                Ok(event) if event.key.group == CRD_GROUP && event.key.resource == CRD_RESOURCE => {
                    state.sync_crd_registration(&event.object);
                }
                Ok(_) => {}
                // Fell behind, or a snapshot replaced the state: resync.
                Err(_) => break,
            }
        }
    }
}

/// Serve the API on `port` for pods. On a Linux host pods reach the host at
/// the Docker gateway address, so that is tried first; with a VM-backed
/// Docker they arrive through loopback.
async fn bind_in_cluster(state: &Arc<ApiState>, addr: SocketAddr, gateway: Option<std::net::IpAddr>, port: u16) -> Option<u16> {
    let serve_also_on = |listener: TcpListener, loopback_only: bool| {
        tokio::spawn(serve_listener_filtered(state.clone(), listener, loopback_only));
    };
    let mut bound = false;
    if let Some(ip) = gateway.filter(|_| addr.ip().is_loopback()) {
        if let Ok(l) = TcpListener::bind(SocketAddr::new(ip, port)).await {
            serve_also_on(l, false);
            bound = true;
        }
    }
    match TcpListener::bind(SocketAddr::new(addr.ip(), port)).await {
        Ok(l) => {
            serve_also_on(l, false);
            return Some(port);
        }
        // macOS lets unprivileged processes bind low ports only on the
        // wildcard address. Keep the API as private as the main listener:
        // when that is loopback, accept loopback peers only.
        Err(_) if addr.ip().is_loopback() && !bound => {
            match TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], port))).await {
                Ok(l) => {
                    serve_also_on(l, true);
                    return Some(port);
                }
                Err(e) => eprintln!("apiserver: in-cluster port {port} unavailable ({e}); pods use {}", addr.port()),
            }
        }
        Err(e) if !bound => eprintln!("apiserver: in-cluster port {port} unavailable ({e}); pods use {}", addr.port()),
        Err(_) => {}
    }
    bound.then_some(port)
}

/// Accept connections on an already-bound listener (used by tests).
pub async fn serve_listener(state: Arc<ApiState>, listener: TcpListener) -> Result<()> {
    serve_listener_filtered(state, listener, false).await
}

async fn serve_listener_filtered(state: Arc<ApiState>, listener: TcpListener, loopback_only: bool) -> Result<()> {
    loop {
        let (stream, peer) = listener.accept().await?;
        if loopback_only && !peer.ip().is_loopback() {
            continue;
        }
        let _ = stream.set_nodelay(true);
        let state = state.clone();
        tokio::spawn(async move {
            // TLS and plain HTTP share the port: a TLS ClientHello starts
            // with 0x16, an HTTP request with a method name.
            let mut first = [0u8; 1];
            let is_tls = matches!(stream.peek(&mut first).await, Ok(1)) && first[0] == 0x16;
            let serve_with = |conn: super::authn::Conn| {
                let conn = Arc::new(conn);
                let service_state = state.clone();
                service_fn(move |req| {
                    let state = service_state.clone();
                    let conn = conn.clone();
                    async move { Ok::<_, Infallible>(handle(state, req, &conn).await) }
                })
            };
            match state.tls().filter(|_| is_tls) {
                Some(tls) => {
                    let tls_stream = match tls.accept(crate::kube::tls::OneMessagePerRecord::new(stream)).await {
                        Ok(s) => s,
                        Err(e) => {
                            if state.log_requests {
                                eprintln!("apiserver: TLS handshake failed: {e}");
                            }
                            return;
                        }
                    };
                    let service = serve_with(super::authn::Conn::from_certificates(tls_stream.get_ref().1.peer_certificates()));
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(tls_stream), service)
                        .with_upgrades()
                        .await;
                }
                None => {
                    let service = serve_with(super::authn::Conn::default());
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .with_upgrades()
                        .await;
                }
            }
        });
    }
}

/// Accept other servers' Raft connections (on the Raft runtime).
async fn serve_raft_listener(state: Arc<ApiState>, listener: std::net::TcpListener) {
    let Ok(listener) = TcpListener::from_std(listener) else { return };
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let _ = stream.set_nodelay(true);
        let state = state.clone();
        tokio::spawn(async move {
            let Some(tls) = state.tls() else { return };
            let Ok(tls_stream) = tls.accept_raft(stream).await else { return };
            let service = service_fn(move |req| {
                let state = state.clone();
                async move { Ok::<_, Infallible>(super::ha::serve(&state, req).await) }
            });
            let _ = http1::Builder::new().serve_connection(TokioIo::new(tls_stream), service).await;
        });
    }
}

/// A kubeconfig for `system:admin` (client certificate, group
/// `system:masters`) at `https://<addr>`, readable by its owner only.
pub(crate) fn write_admin_kubeconfig(path: &Path, tls: &tls::ServerTls, addr: SocketAddr) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // The serving certificate names loopback; other addresses are checked
    // against the in-cluster name.
    let name = (!addr.ip().is_loopback()).then_some(join::SERVER_NAME);
    let host = match addr.ip() {
        std::net::IpAddr::V6(ip) => format!("[{ip}]"),
        ip => ip.to_string(),
    };
    let config = tls.admin_kubeconfig(&format!("https://{host}:{}", addr.port()), name)?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, config).with_context(|| format!("failed to write {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("failed to write {}", path.display()))
}

/// Write `data` to `path`, readable by its owner only.
fn write_private(path: &Path, data: &str) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data).with_context(|| format!("failed to write {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, path).with_context(|| format!("failed to write {}", path.display()))
}

pub fn write_kubeconfig(path: &Path, server: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let config = format!(
        "apiVersion: v1\nkind: Config\nclusters:\n- name: litek8s\n  cluster:\n    server: {server}\n\
         contexts:\n- name: litek8s\n  context:\n    cluster: litek8s\n    user: litek8s\n\
         current-context: litek8s\nusers:\n- name: litek8s\n  user: {{}}\n"
    );
    std::fs::write(path, config).with_context(|| format!("failed to write {}", path.display()))
}

// ---------------------------------------------------------------------------
// Request plumbing

pub(crate) struct Req {
    method: Method,
    path: String,
    query: HashMap<String, String>,
    raw_query: String,
    accept: String,
    content_type: String,
    body: Bytes,
    headers: hyper::HeaderMap,
    upgrade: std::sync::Mutex<Option<hyper::upgrade::OnUpgrade>>,
    /// Who sent it (`None`: no credentials, authorization mode AlwaysAllow).
    pub(crate) user: Option<super::rbac::UserInfo>,
}

impl Req {
    pub(crate) fn q(&self, key: &str) -> Option<&str> {
        self.query.get(key).map(String::as_str).filter(|v| !v.is_empty())
    }

    /// Every value of a repeated query parameter (`command=a&command=b`).
    pub(crate) fn query_all(&self, key: &str) -> Vec<String> {
        self.raw_query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .filter(|(k, _)| percent_decode(k) == key)
            .map(|(_, v)| percent_decode(v))
            .collect()
    }

    pub(crate) fn header(&self, name: &str) -> &str {
        self.headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default()
    }

    /// Every value of a header that may repeat or be comma-separated
    /// (`X-Stream-Protocol-Version`).
    pub(crate) fn header_all(&self, name: &str) -> Vec<String> {
        self.headers
            .get_all(name)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect()
    }

    pub(crate) fn method(&self) -> &Method {
        &self.method
    }

    pub(crate) fn raw_query(&self) -> &str {
        &self.raw_query
    }

    pub(crate) fn headers(&self) -> &hyper::HeaderMap {
        &self.headers
    }

    pub(crate) fn body(&self) -> &Bytes {
        &self.body
    }

    pub(crate) fn take_upgrade(&self) -> Option<hyper::upgrade::OnUpgrade> {
        self.upgrade.lock().unwrap().take()
    }

    fn clone_with_query(&self, query: HashMap<String, String>) -> Self {
        Self {
            method: self.method.clone(),
            path: self.path.clone(),
            query,
            raw_query: self.raw_query.clone(),
            accept: self.accept.clone(),
            content_type: self.content_type.clone(),
            body: self.body.clone(),
            headers: self.headers.clone(),
            upgrade: std::sync::Mutex::new(None),
            user: self.user.clone(),
        }
    }

    fn dry_run(&self) -> bool {
        self.q("dryRun").is_some()
    }

    /// Metadata-only clients (client-go's metadata informers).
    fn wants_partial(&self) -> bool {
        self.accept.contains("as=PartialObjectMetadata")
    }

    fn wants_table(&self) -> bool {
        self.accept.contains("as=Table")
    }
}

#[derive(Debug)]
pub(crate) struct ApiError {
    pub(crate) code: StatusCode,
    pub(crate) reason: &'static str,
    pub(crate) message: String,
    details: Option<Value>,
    /// `metadata` of the Status (an expired list's fresh continue token).
    list_meta: Option<Value>,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code.as_u16())
    }
}

impl std::error::Error for ApiError {}

impl ApiError {
    pub(crate) fn new(code: StatusCode, reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            reason,
            message: message.into(),
            details: None,
            list_meta: None,
        }
    }

    pub(crate) fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub(crate) fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "BadRequest", message)
    }

    fn invalid(rt: &ResourceType, name: &str, message: impl Into<String>) -> Self {
        let mut e = Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid",
            format!("{} \"{name}\" is invalid: {}", qualified_kind(rt), message.into()),
        );
        e.details = Some(json!({"name": name, "group": rt.group, "kind": rt.kind}));
        e
    }

    /// 422 Invalid with one cause per field error (`path: Reason: detail`),
    /// which kubectl prints.
    fn invalid_fields(rt: &ResourceType, name: &str, errs: &[String]) -> Self {
        let mut e = Self::invalid(rt, name, super::validation::join(errs));
        let causes: Vec<Value> = errs
            .iter()
            .map(|err| {
                let (field, message) = err.split_once(": ").unwrap_or(("", err.as_str()));
                let reason = if message.starts_with("Required value") {
                    "FieldValueRequired"
                } else if message.starts_with("Unsupported value") {
                    "FieldValueNotSupported"
                } else if message.starts_with("Forbidden") {
                    "FieldValueForbidden"
                } else if message.starts_with("Too long") {
                    "FieldValueTooLong"
                } else if message.starts_with("Too many") {
                    "FieldValueTooMany"
                } else {
                    "FieldValueInvalid"
                };
                json!({"reason": reason, "message": message, "field": field})
            })
            .collect();
        if let Some(d) = e.details.as_mut() {
            d["causes"] = json!(causes);
        }
        e
    }

    fn not_found_path() -> Self {
        Self::new(StatusCode::NOT_FOUND, "NotFound", "the server could not find the requested resource")
    }

    fn from_store(error: StoreError, rt: &ResourceType, name: &str) -> Self {
        let q = qualified(rt);
        let mut e = match error {
            StoreError::NotFound => Self::new(StatusCode::NOT_FOUND, "NotFound", format!("{q} \"{name}\" not found")),
            StoreError::AlreadyExists => {
                Self::new(StatusCode::CONFLICT, "AlreadyExists", format!("{q} \"{name}\" already exists"))
            }
            StoreError::Conflict => Self::new(
                StatusCode::CONFLICT,
                "Conflict",
                format!(
                    "Operation cannot be fulfilled on {q} \"{name}\": the object has been modified; \
                     please apply your changes to the latest version and try again"
                ),
            ),
            StoreError::Gone => Self::new(StatusCode::GONE, "Expired", "too old resource version"),
            StoreError::Unavailable(message) => Self::new(
                StatusCode::GATEWAY_TIMEOUT,
                "Timeout",
                format!("the write to {q} \"{name}\" may not have been applied: {message}"),
            ),
        };
        e.details = Some(json!({"name": name, "group": rt.group, "kind": rt.plural}));
        e
    }

    fn into_response(self) -> Response<Body> {
        let mut status = json!({
            "kind": "Status",
            "apiVersion": "v1",
            "metadata": {},
            "status": "Failure",
            "message": self.message,
            "reason": self.reason,
            "code": self.code.as_u16(),
        });
        if let Some(details) = self.details {
            status["details"] = details;
        }
        if let Some(m) = self.list_meta {
            status["metadata"] = m;
        }
        json_response(self.code, &status)
    }
}

fn qualified(rt: &ResourceType) -> String {
    if rt.group.is_empty() {
        rt.plural.clone()
    } else {
        format!("{}.{}", rt.plural, rt.group)
    }
}

/// `Kind.group` (`Kind` for the core group), as upstream names the object in
/// Invalid errors.
fn qualified_kind(rt: &ResourceType) -> String {
    if rt.group.is_empty() { rt.kind.clone() } else { format!("{}.{}", rt.kind, rt.group) }
}

pub(crate) fn full(bytes: impl Into<Bytes>) -> Body {
    Full::new(bytes.into()).map_err(|never| match never {}).boxed_unsync()
}

fn json_response(code: StatusCode, value: &Value) -> Response<Body> {
    json_response_typed(code, value, "application/json")
}

fn json_response_typed(code: StatusCode, value: &Value, content_type: &'static str) -> Response<Body> {
    let mut resp = Response::new(full(serde_json::to_vec(value).unwrap_or_default()));
    *resp.status_mut() = code;
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    resp
}

fn bytes_response(body: Vec<u8>, content_type: &'static str) -> Response<Body> {
    let mut resp = Response::new(full(body));
    resp.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    resp
}

/// Builds an OpenAPI document on the blocking pool: it takes a few
/// milliseconds and waits for other OpenAPI requests (`openapi::render`).
async fn openapi_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.expect("OpenAPI document")
}

/// A per-group-version OpenAPI v3 document. Asked for with the current hash
/// (the URL `/openapi/v3` lists), it never changes, so clients may cache it
/// (kubectl's disk cache does), as the API server allows.
async fn openapi_v3_response(state: &Arc<ApiState>, req: &Req, group: &str, version: &str) -> Result<Response<Body>, ApiError> {
    let crds = state.crds();
    let hash = openapi::registry_hash(&state.registry, &crds);
    let (st, group, version) = (state.clone(), group.to_string(), version.to_string());
    let doc = openapi_blocking(move || openapi::openapi_group_version(&st.registry, &crds, &group, &version))
        .await
        .ok_or_else(ApiError::not_found_path)?;
    let mut resp = bytes_response(doc, "application/json");
    if req.q("hash") == Some(hash.as_str()) {
        resp.headers_mut().insert(hyper::header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=31536000, immutable"));
    }
    if let Ok(etag) = HeaderValue::from_str(&format!("\"{hash}\"")) {
        resp.headers_mut().insert(hyper::header::ETAG, etag);
    }
    Ok(resp)
}

fn text_response(body: &'static str) -> Response<Body> {
    let mut resp = Response::new(full(body));
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    resp
}

fn parse_query(raw: Option<&str>) -> HashMap<String, String> {
    raw.unwrap_or_default()
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect()
}

fn percent_decode(s: &str) -> String {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                (Some(hi), Some(lo)) => {
                    out.push(hi << 4 | lo);
                    i += 2;
                }
                _ => out.push(b'%'),
            },
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn handle(state: Arc<ApiState>, mut req: Request<Incoming>, conn: &super::authn::Conn) -> Response<Body> {
    let started = Instant::now();
    if req.uri().path().starts_with(super::ha::net::PREFIX) {
        return super::ha::serve(&state, req).await;
    }
    let query = parse_query(req.uri().query());
    if let Some(backend) = &state.etcd {
        let path = req.uri().path();
        // Authentication and authorization look up persisted RBAC objects,
        // so they need the same current view as the ensuing handler.
        if !matches!(path, "/healthz" | "/livez" | "/version" | "/cacerts" | "/litek8s/v1/integrations") {
            let minimum = query.get("resourceVersion").and_then(|rv| rv.parse().ok());
            if let Err(error) = backend.barrier(minimum).await {
                return ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", error.to_string()).into_response();
            }
        }
    }
    let user = match super::authn::check(&state, req.method(), req.uri().path(), &query, req.headers(), conn).await {
        Ok(user) => user,
        Err(e) => {
            if state.log_requests {
                eprintln!("apiserver: {} {} -> {}", req.method(), req.uri().path(), e.code.as_u16());
            }
            return e.into_response();
        }
    };
    let upgrade = req
        .headers()
        .contains_key(hyper::header::UPGRADE)
        .then(|| hyper::upgrade::on(&mut req));
    let (parts, body) = req.into_parts();
    let path = parts.uri.path().to_string();
    if path == IMAGES_PATH && parts.method == Method::POST {
        return load_images(&state, body).await;
    }
    if (path == DISK_PATH || path == CPU_PATH || path == MEMORY_PATH) && parts.method == Method::GET {
        let what = path.rsplit('/').next().unwrap_or_default().to_string();
        // Decoded like every other query parameter: kubectl sends `node=%2A` for `*`.
        let node = parse_query(parts.uri.query()).remove("node");
        return match node.as_deref() {
            // Every node: one document per node, measured in parallel.
            Some("*") => json_response(StatusCode::OK, &Value::Array(machine_reports(&state, &what).await)),
            Some(n) if n != super::agent::default_node_name() => match remote_machine_report(&state, n, &what).await {
                Ok(v) => json_response(StatusCode::OK, &v),
                Err(e) => ApiError::new(StatusCode::NOT_FOUND, "NotFound", &format!("{e:#}")).into_response(),
            },
            _ => match local_machine_report(&state, &what).await {
                Some(v) => json_response(StatusCode::OK, &v),
                None => ApiError::new(StatusCode::NOT_FOUND, "NotFound", "this API server keeps no data on disk").into_response(),
            },
        };
    }
    let header = |name| {
        parts
            .headers
            .get(name)
            .and_then(|v: &HeaderValue| v.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    let body = match Limited::new(body, MAX_BODY_BYTES).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(_) => {
            return ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "RequestEntityTooLarge", "request body too large")
                .into_response();
        }
    };
    let req = Req {
        method: parts.method.clone(),
        path: path.clone(),
        query,
        raw_query: parts.uri.query().unwrap_or_default().to_string(),
        accept: header(ACCEPT),
        content_type: header(CONTENT_TYPE),
        body,
        headers: parts.headers.clone(),
        upgrade: std::sync::Mutex::new(upgrade),
        user,
    };
    if let Some(resp) = crate::obs::api::route(&state, &req.method, &path, &req.raw_query, &req.body, &req.content_type).await {
        return resp;
    }
    let mut resp = match route(&state, &path, &req).await {
        Ok(resp) => resp,
        Err(error) => error.into_response(),
    };
    if let Some(cluster) = state.ha() {
        // A write another server forwarded: tell it how far to catch up.
        if parts.headers.contains_key(super::ha::net::FORWARDED_HEADER) {
            resp.headers_mut().insert(super::ha::net::APPLIED_HEADER, HeaderValue::from(cluster.last_applied()));
        }
        // Which server answered (debugging histories): name, role, applied.
        if !resp.headers().contains_key(super::ha::net::SERVED_BY_HEADER) {
            let role = if cluster.is_leader() { "leader" } else { "follower" };
            if let Ok(v) = HeaderValue::from_str(&format!("{} {role} {}", cluster.name, cluster.last_applied())) {
                resp.headers_mut().insert(super::ha::net::SERVED_BY_HEADER, v);
            }
        }
    }
    let code = resp.status().as_u16();
    let watch = path.contains("/watch/") || matches!(req.q("watch"), Some("true" | "1"));
    if !watch && !path.starts_with("/apis/agent.litek8s.dev/") && path != "/metrics" {
        state.metrics.observe(Metrics::verb(&parts.method, false, request_names_object(&path)), started.elapsed());
    }
    if state.log_requests {
        eprintln!(
            "apiserver: {} {}{} -> {} ({} µs) {}",
            parts.method,
            path,
            parts.uri.query().map(|q| format!("?{q}")).unwrap_or_default(),
            code,
            started.elapsed().as_micros(),
            header(hyper::header::USER_AGENT),
        );
    }
    let info = super::metrics::request_info(&req.method, &path, &req.query, &req.content_type, parts.headers.contains_key(hyper::header::UPGRADE));
    let (resp_parts, body) = resp.into_parts();
    Response::from_parts(resp_parts, state.request_metrics.observe(info, code, body))
}

/// Whether a resource path names one object (`get`) rather than a
/// collection (`list`): `.../<resource>/<name>[/<subresource>]`.
fn request_names_object(path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let rest = match segs.as_slice() {
        ["api", _, rest @ ..] => rest,
        ["apis", _, _, rest @ ..] => rest,
        _ => return false,
    };
    match rest {
        ["namespaces", _, _, _, ..] => true,
        ["namespaces", _] => true,
        [first, _, ..] if *first != "namespaces" => true,
        _ => false,
    }
}

/// litek8s's own endpoint for loading image archives into the local node
/// (`litek8s dev load`), like `kind load image-archive`.
pub const IMAGES_PATH: &str = "/litek8s/v1/images";
/// Where this server's node's memory goes (litek8s, pods, cache) and the
/// machine's meminfo: what `litek8s ui` explains its memory figure with.
pub const MEMORY_PATH: &str = "/litek8s/v1/memory";
/// CPU time of this server's node by owner (litek8s, each pod and
/// container), cumulative, and the machine's /proc/stat.
pub const CPU_PATH: &str = "/litek8s/v1/cpu";
/// Disk use of this server's node by category (images, layers, volumes,
/// logs, objects, ...), from a walk at most once a minute.
pub const DISK_PATH: &str = "/litek8s/v1/disk";

/// This server's machine (`what`: cpu, memory or disk).
async fn local_machine_report(state: &Arc<ApiState>, what: &str) -> Option<Value> {
    let name = super::agent::default_node_name();
    let v = match what {
        "disk" => {
            // A server that runs pods keeps them in its node agent's
            // directory, which `install` puts beside the data directory
            // (/var/lib/litek8s/{apiserver,node-agent}): both are its disk.
            let mut parts = vec![crate::dev::disk::cached(state.disk_root.clone()?, name.clone()).await];
            if let Some(dir) = state.node_disk_root.clone() {
                parts.push(crate::dev::disk::cached(dir, name.clone()).await);
            }
            serde_json::to_value(crate::dev::disk::merge(&parts, &name))
        }
        "cpu" => serde_json::to_value(tokio::task::spawn_blocking(move || crate::dev::cpu::this_node(&name)).await.ok()?),
        _ => serde_json::to_value(tokio::task::spawn_blocking(move || crate::dev::memory::this_node(&name)).await.ok()?),
    };
    v.ok()
}

/// Another node's machine, measured by its agent.
async fn remote_machine_report(state: &Arc<ApiState>, node: &str, what: &str) -> Result<Value> {
    use super::agent::hub::StreamEvent;
    if !state.hub.nodes_with_feature(super::agent::protocol::MACHINE_FEATURE).iter().any(|n| n == node) {
        anyhow::bail!("node {node:?} is not connected or its litek8s is too old to report its machine");
    }
    let what_owned = what.to_string();
    let mut h = state.hub.open_stream(node, move |stream| super::agent::protocol::Message::MachineReport { stream, what: what_owned }).await?;
    // A disk walk can take a while the first time; the rest is a few files.
    let limit = if what == "disk" { 30 } else { 3 };
    let mut buf = Vec::new();
    let read = async {
        while let Some(ev) = h.events.recv().await {
            match ev {
                StreamEvent::Data { bytes, .. } => buf.extend_from_slice(&bytes),
                StreamEvent::Done { error: Some(e), .. } => anyhow::bail!("{e}"),
                StreamEvent::Done { .. } => break,
            }
        }
        Ok(())
    };
    tokio::time::timeout(std::time::Duration::from_secs(limit), read).await.map_err(|_| anyhow::anyhow!("node {node:?} did not answer in {limit}s"))??;
    Ok(serde_json::from_slice(&buf)?)
}

/// Every node's machine: this server's, then each agent's, in parallel. A
/// node that fails is `{"node": name, "error": ...}`.
async fn machine_reports(state: &Arc<ApiState>, what: &str) -> Vec<Value> {
    let local = super::agent::default_node_name();
    let others: Vec<String> = state.hub.nodes_with_feature(super::agent::protocol::MACHINE_FEATURE).into_iter().filter(|n| *n != local).collect();
    let (mine, theirs) = tokio::join!(
        local_machine_report(state, what),
        futures_util::future::join_all(others.iter().map(|n| remote_machine_report(state, n, what))),
    );
    let mut out: Vec<Value> = mine.into_iter().collect();
    for (n, r) in others.iter().zip(theirs) {
        out.push(r.unwrap_or_else(|e| serde_json::json!({"node": n, "error": format!("{e:#}")})));
    }
    out
}

/// Stream an uploaded image archive to disk (it can be far larger than an
/// API request body) and import it.
async fn load_images(state: &Arc<ApiState>, mut body: Incoming) -> Response<Body> {
    use tokio::io::AsyncWriteExt;
    let Some(loader) = state.image_loader.get() else {
        return ApiError::new(StatusCode::NOT_FOUND, "NotFound", "this server runs no local node to load images into").into_response();
    };
    let _ = std::fs::create_dir_all(&loader.staging);
    let mut name = [0u8; 8];
    OsRng.fill_bytes(&mut name);
    let path = loader.staging.join(format!("upload-{}.tar", hex::encode(name)));
    let result: Result<Vec<String>> = async {
        let mut file = tokio::fs::File::create(&path).await.with_context(|| format!("failed to create {}", path.display()))?;
        while let Some(frame) = body.frame().await {
            if let Ok(data) = frame?.into_data() {
                file.write_all(&data).await?;
            }
        }
        file.flush().await?;
        drop(file);
        (loader.load)(path.clone()).await
    }
    .await;
    let _ = tokio::fs::remove_file(&path).await;
    match result {
        Ok(images) => json_response(StatusCode::OK, &json!({"images": images})),
        Err(e) => ApiError::new(StatusCode::BAD_REQUEST, "BadRequest", &format!("{e:#}")).into_response(),
    }
}

/// Lease annotation naming the server a node's agent is connected to (HA).
pub(crate) const NODE_SERVER_ANNOTATION: &str = "litek8s.dev/server";

/// HA routing before the request is served here: writes go to the leader,
/// pod streams to the server the pod's node is connected to, and
/// "most recent" reads pass the read barrier first.
async fn ha_route(state: &Arc<ApiState>, cluster: &super::ha::Cluster, path: &str, req: &Req) -> Result<Option<Response<Body>>, ApiError> {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let forwarded = !req.header(super::ha::net::FORWARDED_HEADER).is_empty();
    let (core, group, rest): (bool, &str, &[&str]) = match segs.as_slice() {
        ["api", _, rest @ ..] => (true, "", rest),
        ["apis", group, _, rest @ ..] => (false, group, rest),
        _ => return Ok(None),
    };
    if let (true, ["namespaces", ns, "pods", name, sub, ..]) = (core, rest) {
        if matches!(*sub, "log" | "exec" | "attach" | "portforward" | "proxy") {
            let name = name.split(':').find(|p| !p.is_empty() && *p != "http" && *p != "https").unwrap_or_default();
            if forwarded {
                return Ok(None);
            }
            if let Some(pod) = state.get_object("", "pods", ns, name) {
                let node = pod.pointer("/spec/nodeName").and_then(Value::as_str).unwrap_or_default();
                if !node.is_empty() && !state.hub.is_connected(node) {
                    if let Some(addr) = state.node_server_addr(node) {
                        return state.forward_to(&addr, req, None, false).await.map(Some).map_err(|(e, _)| e);
                    }
                }
            }
            return Ok(None);
        }
    }
    let write = matches!(req.method, Method::POST | Method::PUT | Method::PATCH | Method::DELETE);
    // A write handled here reads the current state first (to answer 404,
    // to merge a patch): that read must be linearizable too. A deposed
    // leader cut off from the others would otherwise answer from a stale
    // state.
    let barrier = || async {
        // 503: nothing was done (a write was not applied); clients retry.
        cluster.read_barrier().await.map(|_| None).map_err(|e| {
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", format!("cannot confirm the latest state with the cluster: {e}"))
        })
    };
    if write {
        if forwarded {
            return barrier().await;
        }
        // To the leader; through an election, to the next one. A request
        // that may have reached a leader is not sent again.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            if cluster.is_leader() {
                return barrier().await;
            }
            let now = tokio::time::Instant::now();
            match cluster.leader_addr() {
                Some(addr) => match state.forward_to(&addr, req, None, true).await {
                    Err((_, true)) if now < deadline => {}
                    result => return result.map(Some).map_err(|(e, _)| e),
                },
                // No leader known: an election. Store writes made here
                // wait for one too.
                None if now >= deadline => return barrier().await,
                None => {}
            }
            let mut metrics = cluster.raft.metrics();
            let _ = tokio::time::timeout(Duration::from_millis(300), metrics.changed()).await;
        }
    }
    if req.method == Method::GET && !rest.is_empty() && group != "agent.litek8s.dev" {
        match req.q("resourceVersion") {
            None => {
                barrier().await?;
            }
            Some("0") => {}
            Some(rv) => {
                if let Ok(rv) = rv.parse::<u64>() {
                    if !state.store.wait_for_rv(rv, Duration::from_secs(3)).await {
                        return Err(ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Timeout", format!("Too large resource version: {rv}, current: {}", state.store.current_rv())));
                    }
                }
            }
        }
    }
    Ok(None)
}

async fn route(state: &Arc<ApiState>, path: &str, req: &Req) -> Result<Response<Body>, ApiError> {
    if let Some(cluster) = state.ha() {
        if let Some(resp) = ha_route(state, &cluster, path, req).await? {
            return Ok(resp);
        }
    }
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let get = req.method == Method::GET;
    let aggregated = req
        .accept
        .replace(' ', "")
        .contains("g=apidiscovery.k8s.io;v=v2;as=APIGroupDiscoveryList");
    const AGGREGATED_TYPE: &str = "application/json;g=apidiscovery.k8s.io;v=v2;as=APIGroupDiscoveryList";
    match segs.as_slice() {
        ["litek8s", "v1", "integrations"] if get => Ok(json_response(StatusCode::OK, &json!({
            "storageBackend": if state.ha().is_some() { json!("raft") } else { json!(state.integrations.storage_backend) },
            "storageReady": state.storage_ready(),
            "podNetwork": state.node_integrations.pod_network,
            "policyProvider": state.node_integrations.policy_provider,
            "networkProfile": state.node_integrations.network_profile(),
            "localProvisioner": state.integrations.local_provisioner,
            "enableCsi": state.integrations.enable_csi,
            "hpaController": state.integrations.hpa_controller,
            "enableRolloutPolicy": state.integrations.enable_rollout_policy,
        }))),
        ["version"] if get => Ok(json_response(StatusCode::OK, &discovery::version())),
        ["readyz", ..] if get && state.ha().is_some_and(|c| !c.ready()) => {
            Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", "this server has no cluster leader"))
        }
        ["readyz", ..] if get && !state.storage_ready() => {
            Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", "API storage is not ready"))
        }
        [probe, ..] if get && matches!(*probe, "healthz" | "livez" | "readyz") => Ok(text_response("ok")),
        ["api"] if get && aggregated => Ok(json_response_typed(
            StatusCode::OK,
            &discovery::aggregated(&state.registry, true),
            AGGREGATED_TYPE,
        )),
        ["api"] if get => Ok(json_response(StatusCode::OK, &discovery::api_versions(&state.server_address))),
        ["apis"] if get && aggregated => Ok(json_response_typed(
            StatusCode::OK,
            &discovery::aggregated(&state.registry, false),
            AGGREGATED_TYPE,
        )),
        ["apis"] if get => Ok(json_response(StatusCode::OK, &discovery::group_list(&state.registry))),
        ["api", "v1"] if get => Ok(json_response(
            StatusCode::OK,
            &discovery::resource_list(&state.registry, "", "v1"),
        )),
        ["apis", group] if get => discovery::group(&state.registry, group)
            .map(|g| json_response(StatusCode::OK, &g))
            .ok_or_else(ApiError::not_found_path),
        ["apis", group, version] if get => {
            if state.registry.has_group_version(group, version) {
                Ok(json_response(
                    StatusCode::OK,
                    &discovery::resource_list(&state.registry, group, version),
                ))
            } else {
                Err(ApiError::not_found_path())
            }
        }
        ["openapi", "v3"] if get => Ok(json_response(StatusCode::OK, &openapi::openapi_root(&state.registry, &state.crds()))),
        ["openapi", "v3", "api", version] if get => openapi_v3_response(state, req, "", version).await,
        ["openapi", "v3", "apis", group, version] if get => openapi_v3_response(state, req, group, version).await,
        // client-go's OpenAPISchema() (kubectl, Argo CD) asks for the gnostic
        // protobuf form.
        ["openapi", "v2"] if get && req.accept.contains("protobuf") => {
            let crds = state.crds();
            Ok(bytes_response(openapi_blocking(move || openapi::openapi_v2_protobuf(&crds)).await, openapi::PROTOBUF_TYPE))
        }
        ["openapi", "v2"] if get => {
            let crds = state.crds();
            Ok(bytes_response(openapi_blocking(move || openapi::openapi_v2(&crds)).await, "application/json"))
        }
        ["apis", "agent.litek8s.dev", "v1", "connect"] if get => agent_connect(state, req),
        ["apis", "agent.litek8s.dev", "v1", "join"] if req.method == Method::POST => {
            join::handle_join(state, req.header("authorization"), req.header(join::PASSWORD_HEADER), &req.body)
                .map(|v| json_response(StatusCode::OK, &v))
        }
        // The cluster CA, public, so joining nodes can check it against the
        // hash in their token (as k3s serves it).
        ["cacerts"] if get => match state.tls() {
            Some(tls) => {
                let mut resp = Response::new(full(tls.ca_pem().to_string()));
                resp.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
                Ok(resp)
            }
            None => Err(ApiError::not_found_path()),
        },
        ["metrics"] if get => {
            let mut resp = Response::new(full(state.render_metrics()));
            resp.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("text/plain; version=0.0.4"));
            Ok(resp)
        }
        [".well-known", "openid-configuration"] if get => Ok(json_response(StatusCode::OK, &super::sa_token::openid_configuration())),
        ["openid", "v1", "jwks"] if get => Ok(json_response_typed(StatusCode::OK, &state.openid_jwks(), "application/jwk-set+json")),
        ["api", "v1", rest @ ..] => resource_request(state, req, "", "v1", rest).await,
        ["apis", group, version, rest @ ..] => resource_request(state, req, group, version, rest).await,
        _ => Err(ApiError::not_found_path()),
    }
}

struct Target {
    rt: ResourceType,
    namespace: Option<String>,
    name: Option<String>,
    sub: Option<String>,
}

fn resolve_target(state: &ApiState, group: &str, version: &str, rest: &[&str]) -> Result<Target, ApiError> {
    let find = |plural: &str| state.registry.find(group, version, plural);
    let (namespace, rest) = match rest {
        ["namespaces", ns, plural, tail @ ..] if find(plural).is_some_and(|rt| rt.namespaced) => {
            (Some(ns.to_string()), [&[*plural][..], tail].concat())
        }
        other => (None, other.to_vec()),
    };
    let (plural, name, sub) = match rest.as_slice() {
        [plural] => (*plural, None, None),
        [plural, name] => (*plural, Some(name.to_string()), None),
        [plural, name, sub] => (*plural, Some(name.to_string()), Some(sub.to_string())),
        _ => return Err(ApiError::not_found_path()),
    };
    let rt = find(plural).ok_or_else(ApiError::not_found_path)?;
    if rt.namespaced && namespace.is_none() && name.is_some() {
        return Err(ApiError::not_found_path());
    }
    Ok(Target { rt, namespace, name, sub })
}

fn key_for(rt: &ResourceType, ns: Option<&str>, name: &str) -> ObjectKey {
    ObjectKey::new(&rt.group, &rt.plural, if rt.namespaced { ns.unwrap_or("") } else { "" }, name)
}

fn parse_body(req: &Req) -> Result<Value, ApiError> {
    if req.body.is_empty() {
        return Err(ApiError::bad_request("the request body is empty"));
    }
    if protobuf::is_protobuf(&req.body) {
        return protobuf::decode(&req.body).map_err(|e| ApiError::bad_request(format!("{e:#}")));
    }
    if req.content_type.contains("yaml") {
        serde_yaml::from_slice(&req.body).map_err(|e| ApiError::bad_request(format!("invalid YAML body: {e}")))
    } else {
        serde_json::from_slice(&req.body).map_err(|e| ApiError::bad_request(format!("invalid JSON body: {e}")))
    }
}

fn token_request_invalid(name: &str, field: &str, message: &str) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "Invalid",
        format!("TokenRequest.authentication.k8s.io {name:?} is invalid: {field}: {message}"),
    )
    .with_details(json!({
        "name": name, "group": "authentication.k8s.io", "kind": "TokenRequest",
        "causes": [{"reason": "FieldValueInvalid", "field": field, "message": message}]
    }))
}

fn validate_token_request(obj: &Value, namespace: &str, account: &str, expiration: i64) -> Result<(), ApiError> {
    if obj.pointer("/metadata/namespace").and_then(Value::as_str).is_some_and(|actual| !actual.is_empty() && actual != namespace) {
        return Err(ApiError::bad_request("the namespace of the provided object does not match the namespace sent on the request"));
    }
    if let Some(name) = obj.pointer("/metadata/name").and_then(Value::as_str).filter(|name| !name.is_empty() && *name != account) {
        return Err(token_request_invalid(account, "metadata.name", &format!("Invalid value: {name:?}: must match the service account name if specified")));
    }
    let message = if expiration < 600 {
        "may not specify a duration less than 10 minutes"
    } else if expiration > 1 << 32 {
        "may not specify a duration larger than 2^32 seconds"
    } else {
        return Ok(());
    };
    Err(token_request_invalid("", "spec.expirationSeconds", &format!("Invalid value: {expiration}: {message}")))
}

async fn resource_request(
    state: &Arc<ApiState>,
    req: &Req,
    group: &str,
    version: &str,
    rest: &[&str],
) -> Result<Response<Body>, ApiError> {
    // A group version an APIService delegates to an extension API server.
    if let Some(api) = super::aggregator::service_for(state, group, version) {
        return super::aggregator::proxy(state, &api, &req.path, req).await;
    }
    if group == crate::obs::resource_metrics::GROUP && version == crate::obs::resource_metrics::VERSION {
        return state.resource_metrics(req, rest);
    }
    // Legacy `/api/v1/watch/...` form.
    let (legacy_watch, rest) = match rest {
        ["watch", tail @ ..] => (true, tail),
        other => (false, other),
    };
    if group.is_empty() {
        // `.../pods/<name>[:port]/proxy/<path>`: the rest of the URL is the
        // path on the pod, trailing slash included.
        let proxied = |tail: &[&str]| {
            let mut p = format!("/{}", tail.join("/"));
            if req.path.ends_with('/') && !tail.is_empty() {
                p.push('/');
            }
            p
        };
        let bare_proxy = matches!(rest, ["namespaces", _, "pods" | "services", _, "proxy"]);
        if bare_proxy && !req.path.ends_with('/') && matches!(req.method, Method::GET | Method::HEAD) {
            // Like the API server: `.../proxy` redirects to `.../proxy/`.
            let mut location = format!("{}/", req.path);
            if !req.raw_query.is_empty() {
                location.push('?');
                location.push_str(&req.raw_query);
            }
            let mut resp = Response::new(full(Bytes::new()));
            *resp.status_mut() = StatusCode::MOVED_PERMANENTLY;
            resp.headers_mut().insert(hyper::header::LOCATION, HeaderValue::from_str(&location).map_err(|e| ApiError::bad_request(e.to_string()))?);
            return Ok(resp);
        }
        match rest {
            ["namespaces", ns, "pods", name, "proxy", tail @ ..] => {
                return super::proxy::pod(state, ns, name, &proxied(tail), req).await;
            }
            ["namespaces", ns, "services", name, "proxy", tail @ ..] => {
                return super::proxy::service(state, ns, name, &proxied(tail), req).await;
            }
            _ => {}
        }
    }
    let target = resolve_target(state, group, version, rest)?;
    let ns = target.namespace.as_deref();
    let rt = &target.rt;
    match (&req.method, target.name.as_deref(), target.sub.as_deref()) {
        (&Method::GET, None, None) => {
            if legacy_watch || matches!(req.q("watch"), Some("true" | "1")) {
                state.watch(rt, ns, req)
            } else {
                state.list(rt, ns, req).await
            }
        }
        (&Method::GET, Some(name), None) if legacy_watch => {
            let mut query = req.query.clone();
            query.insert("fieldSelector".into(), format!("metadata.name={name}"));
            state.watch(rt, ns, &req.clone_with_query(query))
        }
        (&Method::POST, None, None) if is_review(rt) => state.review(rt, ns, req).await,
        (&Method::GET, Some(name), Some("log")) if is_pods(rt) => {
            super::pod_streams::log(state, ns.unwrap_or_default(), name, req).await
        }
        (&Method::GET | &Method::POST, Some(name), Some(sub @ ("exec" | "attach"))) if is_pods(rt) => {
            // CONNECT admission (webhooks may deny exec/attach).
            let truthy = |k: &str| matches!(req.q(k), Some("true" | "1"));
            let kind = if sub == "exec" { "PodExecOptions" } else { "PodAttachOptions" };
            let mut opts = json!({"kind": kind, "apiVersion": "v1", "stdin": truthy("stdin"), "stdout": truthy("stdout"), "stderr": truthy("stderr"), "tty": truthy("tty")});
            if let Some(c) = req.q("container") {
                opts["container"] = json!(c);
            }
            if sub == "exec" {
                opts["command"] = json!(req.query_all("command"));
            }
            let attrs = admission::Attributes {
                rt,
                operation: "CONNECT",
                namespace: ns.unwrap_or_default(),
                name,
                sub: Some(sub),
                old: None,
                dry_run: false,
                user: req.user.as_ref(),
            };
            admission::admit(state, &attrs, opts).await?;
            super::pod_streams::exec(state, ns.unwrap_or_default(), name, req, sub == "attach").await
        }
        (&Method::GET | &Method::POST, Some(name), Some("portforward")) if is_pods(rt) => {
            super::pod_streams::port_forward(state, ns.unwrap_or_default(), name, req).await
        }
        (&Method::POST, Some(name), Some("binding")) if is_pods(rt) => state.bind(ns.unwrap_or_default(), name, req),
        (&Method::POST, Some(name), Some("token")) if rt.group.is_empty() && rt.plural == "serviceaccounts" => {
            state.token_request(ns.unwrap_or_default(), name, req)
        }
        (&Method::POST, Some(name), Some("eviction")) if is_pods(rt) => {
            let key = key_for(rt, ns, name);
            let old = self_get(state, &key, rt, name)?;
            state.check_disruption_budgets(ns.unwrap_or_default(), &old)?;
            let gone = state.delete_object(rt, &key, old, None).map_err(|e| ApiError::from_store(e, rt, name))?;
            let _ = gone;
            Ok(json_response(StatusCode::CREATED, &json!({"kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Success", "code": 201})))
        }
        (&Method::POST, None, None) => {
            if rt.namespaced && ns.is_none() {
                return Err(ApiError::not_found_path());
            }
            state.create(rt, ns, req).await
        }
        (&Method::DELETE, None, None) => state.delete_collection(rt, ns, req).await,
        (&Method::GET, Some(name), None | Some("status")) => state.get(rt, ns, name, req).await,
        (&Method::GET, Some(name), Some("ephemeralcontainers")) if is_pods(rt) => state.get(rt, ns, name, req).await,
        (&Method::PUT, Some(name), None | Some("status") | Some("finalize")) => {
            state.update(rt, ns, name, target.sub.as_deref(), req).await
        }
        (&Method::GET, Some(name), Some("approval")) if rt.plural == "certificatesigningrequests" => state.get(rt, ns, name, req).await,
        (&Method::PUT, Some(name), Some("approval")) if rt.plural == "certificatesigningrequests" => {
            state.update(rt, ns, name, Some("status"), req).await
        }
        (&Method::PATCH, Some(name), Some("approval")) if rt.plural == "certificatesigningrequests" => {
            state.patch(rt, ns, name, Some("status"), req).await
        }
        (&Method::PUT, Some(name), Some("ephemeralcontainers")) if is_pods(rt) => {
            state.update(rt, ns, name, target.sub.as_deref(), req).await
        }
        (&Method::PATCH, Some(name), None | Some("status")) => {
            state.patch(rt, ns, name, target.sub.as_deref(), req).await
        }
        (&Method::PATCH, Some(name), Some("ephemeralcontainers")) if is_pods(rt) => {
            state.patch(rt, ns, name, target.sub.as_deref(), req).await
        }
        (&Method::DELETE, Some(name), None) => state.delete(rt, ns, name, req).await,
        (m, Some(name), Some("scale")) if rt.has_scale => state.scale(rt, ns, name, m, req),
        (_, _, Some(sub)) => Err(ApiError::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "MethodNotAllowed",
            format!("the {sub} subresource of {} is not supported by this server yet", rt.plural),
        )),
        _ => Err(ApiError::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "MethodNotAllowed",
            "the server does not allow this method on the requested resource",
        )),
    }
}

fn is_pods(rt: &ResourceType) -> bool {
    rt.group.is_empty() && rt.plural == "pods"
}

fn versioned_builtin(rt: &ResourceType) -> bool {
    super::certificates::versioned(rt) || super::controllers::hpa::api::versioned(rt)
}

fn serve_builtin(rt: &ResourceType, object: Value) -> Value {
    if super::controllers::hpa::api::versioned(rt) {
        super::controllers::hpa::api::serve_as(rt, object)
    } else {
        super::certificates::serve_as(rt, object)
    }
}

/// Access and token reviews are answered without storing the review object.
fn is_review(rt: &ResourceType) -> bool {
    matches!(rt.group.as_str(), "authorization.k8s.io" | "authentication.k8s.io")
}

fn self_get(state: &ApiState, key: &ObjectKey, rt: &ResourceType, name: &str) -> Result<Value, ApiError> {
    state.store.get(key).ok_or_else(|| ApiError::from_store(StoreError::NotFound, rt, name))
}

/// Until `serve` has settled what agents are told (bounded: a server whose
/// startup hangs still takes its nodes).
pub(crate) async fn wait_agents_welcome(state: &ApiState) {
    let mut rx = state.agents_welcome.subscribe();
    if tokio::time::timeout(Duration::from_secs(60), rx.wait_for(|ready| *ready)).await.is_err() {
        eprintln!("apiserver: welcoming a node before cluster DNS and the overlay endpoint are known");
    }
}

/// Where pods on an agent's node reach this server: over the pod overlay
/// when there is one, else at the address the agent dialed (`Host`).
fn agent_api_endpoint(state: &ApiState, host_header: &str) -> (String, u16) {
    let (mut api_host, mut api_port) = match (state.overlay_endpoint.get(), host_header.rsplit_once(':')) {
        (Some((host, port)), _) => (host.clone(), *port),
        (None, Some((h, p))) => (h.trim_matches(['[', ']']).to_string(), p.parse().unwrap_or(6443)),
        (None, None) => (host_header.to_string(), 80),
    };
    // An agent on this host (dialing loopback): its pods reach the server
    // the way the local node's do, at the runtime's host gateway.
    let pod_port = state.pod_port.load(std::sync::atomic::Ordering::Relaxed);
    if (api_host == "127.0.0.1" || api_host == "localhost" || api_host == "::1") && pod_port != 0 {
        api_host = "host-gateway".into();
        api_port = pod_port;
    }
    (api_host, api_port)
}

/// A node agent dialing in: upgrade the connection to the agent protocol.
fn agent_connect(state: &Arc<ApiState>, req: &Req) -> Result<Response<Body>, ApiError> {
    if !req.header("upgrade").eq_ignore_ascii_case(super::agent::protocol::PROTOCOL_VERSION) {
        return Err(ApiError::bad_request(format!("expected Upgrade: {}", super::agent::protocol::PROTOCOL_VERSION)));
    }
    let node = req.q("node").unwrap_or_default().to_string();
    join::authorize(state, req.header("authorization"), &node, req.header(join::PASSWORD_HEADER))?;
    let on_upgrade = req.take_upgrade().ok_or_else(|| ApiError::bad_request("connection cannot be upgraded"))?;
    let host_header = req.header("host").to_string();
    let servers = join::server_list(state);
    let state = state.clone();
    tokio::spawn(async move {
        let Ok(upgraded) = on_upgrade.await else { return };
        // What the agent is told (and, from it, every pod it starts: their
        // resolver, where they reach the API) must not be what this server
        // looked like before its DNS was up.
        wait_agents_welcome(&state).await;
        let (api_host, api_port) = agent_api_endpoint(&state, &host_header);
        if let Err(e) = AgentHub::serve_agent(state, TokioIo::new(upgraded), api_host, api_port, Some(node)).await {
            eprintln!("apiserver: agent connection failed: {e:#}");
        }
    });
    let mut resp = Response::new(full(Bytes::new()));
    *resp.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    resp.headers_mut().insert(hyper::header::UPGRADE, HeaderValue::from_static(super::agent::protocol::PROTOCOL_VERSION));
    resp.headers_mut().insert(hyper::header::CONNECTION, HeaderValue::from_static("Upgrade"));
    if let Ok(v) = HeaderValue::from_str(&servers.join(",")) {
        if !servers.is_empty() {
            resp.headers_mut().insert(join::SERVERS_HEADER, v);
        }
    }
    Ok(resp)
}

// ---------------------------------------------------------------------------
// Verbs

/// A 429 eviction refusal with the DisruptionBudget cause clients look for.
fn disruption_error(message: String) -> ApiError {
    let mut e = ApiError::new(StatusCode::TOO_MANY_REQUESTS, "TooManyRequests", message.clone());
    e.details = Some(json!({"causes": [{"reason": "DisruptionBudget", "message": message}]}));
    e
}

fn now_rfc3339() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub(crate) fn random_uid() -> String {
    let mut b = [0u8; 16];
    OsRng.fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b);
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// The suffix alphabet Kubernetes uses for generateName (no vowels, no
/// look-alike digits).
fn random_suffix() -> String {
    const ALPHABET: &[u8] = b"bcdfghjklmnpqrstvwxz2456789";
    (0..5)
        .map(|_| ALPHABET[(OsRng.next_u32() as usize) % ALPHABET.len()] as char)
        .collect()
}

fn meta(obj: &Value) -> &Map<String, Value> {
    static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    obj.get("metadata")
        .and_then(Value::as_object)
        .unwrap_or_else(|| EMPTY.get_or_init(Map::new))
}

fn name_of(obj: &Value) -> String {
    meta(obj).get("name").and_then(Value::as_str).unwrap_or_default().to_string()
}

fn has_finalizers(obj: &Value) -> bool {
    meta(obj)
        .get("finalizers")
        .and_then(Value::as_array)
        .is_some_and(|f| !f.is_empty())
}

pub(crate) use super::events::GROUPS as EVENT_GROUPS;
pub(crate) use super::events::same_identity as same_event_identity;
use super::events::{self, other_group as event_mirror_group, peer as event_peer, pending_delete as event_delete_pending};

fn copy_event_deletion_meta(peer: &Value, target_meta: &mut serde_json::Map<String, Value>) {
    for field in ["deletionTimestamp", "deletionGracePeriodSeconds"] {
        if let Some(value) = meta(peer).get(field) {
            target_meta.insert(field.into(), value.clone());
        }
    }
}

fn finalizer_list(obj: &Value) -> Vec<Value> {
    meta(obj).get("finalizers").and_then(Value::as_array).cloned().unwrap_or_default()
}

fn list_contains(items: &[Value], item: &Value) -> bool {
    items.iter().any(|other| other == item)
}

/// Reconcile `target` finalizers with a newer peer, relative to the object
/// the request started from. A benign write echoes `old` and adopts the
/// peer's additions and removals. A request removes a finalizer only when
/// that finalizer was in `old` and is absent from the request; that removal
/// wins over the peer. Additions the request did not see stay.
fn carry_event_peer_finalizers(old: &Value, peer: &Value, target: &mut Value) {
    let old_items = finalizer_list(old);
    let peer_items = finalizer_list(peer);
    let request_items = finalizer_list(target);
    let reconciled = if request_items == old_items {
        peer_items
    } else {
        let mut reconciled = Vec::new();
        for item in &request_items {
            let removed_by_peer = list_contains(&old_items, item) && !list_contains(&peer_items, item);
            if !removed_by_peer && !list_contains(&reconciled, item) {
                reconciled.push(item.clone());
            }
        }
        for item in &peer_items {
            let added_by_peer = !list_contains(&old_items, item);
            let removed_by_request = list_contains(&old_items, item) && !list_contains(&request_items, item);
            if added_by_peer && !removed_by_request && !list_contains(&reconciled, item) {
                reconciled.push(item.clone());
            }
        }
        reconciled
    };
    let metadata = target["metadata"].as_object_mut().unwrap();
    if reconciled.is_empty() {
        metadata.remove("finalizers");
    } else {
        metadata.insert("finalizers".into(), Value::Array(reconciled));
    }
}

/// One same-UID peer observation. Create, update, patch and delete carry this
/// value through admission to the commit instead of reading the peer again.
#[derive(Clone, Debug)]
struct EventPeerView {
    key: ObjectKey,
    /// Store revision of `key`. `None` means the key was absent.
    revision: Option<u64>,
    same: Option<Value>,
    peer_authoritative: bool,
}

impl EventPeerView {
    fn absent(key: ObjectKey) -> Self {
        Self { key, revision: None, same: None, peer_authoritative: false }
    }

    fn from_entry(key: ObjectKey, event: &Value, entry: Option<(u64, Value)>) -> Result<Self, StoreError> {
        let Some((revision, peer)) = entry else { return Ok(Self::absent(key)) };
        let same = same_event_identity(event, &peer).then_some(peer);
        if same.as_ref().is_some_and(|peer| resource_version(peer) != Some(revision)) {
            return Err(StoreError::Conflict);
        }
        let group = event_mirror_group(&key.group, &key.resource).ok_or(StoreError::Conflict)?;
        let peer_authoritative = events::use_peer(group, Some(event), same.as_ref());
        Ok(Self { key, revision: Some(revision), same, peer_authoritative })
    }
}

/// The logical owner and the storage observations for finalizing it.
pub(crate) struct EventGcOwner {
    pub(crate) object: Value,
    key: ObjectKey,
    peer: EventPeerView,
}

struct PreparedUpdate {
    object: Value,
    peer: Option<EventPeerView>,
}

type PeerMutationGuard = (Option<(ObjectKey, u64)>, Option<ObjectKey>);

/// The peer observed for one Event delete decision. The paired delete uses
/// this revision and does not adopt a newer object.
///
/// The peer revision is `Mutation::precondition` (or `absent` when the peer
/// key was empty). Baseline `9957e58` ignores both fields, so a Raft leader
/// refuses the proposal unless every member has published that it enforces
/// them. Local and etcd commits check the observation in the same mutation
/// as the write.
#[derive(Clone, Debug)]
pub(crate) struct EventDeleteFence {
    pub(crate) key: ObjectKey,
    pub(crate) action: EventDeleteAction,
    /// Same-UID peer at `action`'s revision. Later reads are not a substitute.
    same: Option<Value>,
    /// The peer supplies the logical payload and finalizers.
    peer_authoritative: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum EventDeleteAction {
    /// Delete the same-UID peer only while it remains at this revision.
    DeleteAt(u64),
    /// Do not delete the peer key. `None` means it was absent; `Some` is a
    /// different event that must remain at that revision.
    Leave(Option<u64>),
}

fn event_followup_error(error: StoreError) -> StoreError {
    match error {
        StoreError::Conflict | StoreError::AlreadyExists | StoreError::NotFound => StoreError::Unavailable(
            "the Event write committed, but a concurrent change interrupted synchronization of its API representations".into(),
        ),
        error => error,
    }
}

pub(crate) const CRD_GROUP: &str = "apiextensions.k8s.io";
pub(crate) const CRD_RESOURCE: &str = "customresourcedefinitions";
const CRD_CLEANUP: &str = "customresourcecleanup.apiextensions.k8s.io";

fn is_crd(rt: &ResourceType) -> bool {
    !rt.custom && rt.group == CRD_GROUP && rt.plural == CRD_RESOURCE
}

fn crd_key(rt: &ResourceType) -> ObjectKey {
    ObjectKey::new(CRD_GROUP, CRD_RESOURCE, "", &format!("{}.{}", rt.plural, rt.group))
}

fn has_crd_cleanup_finalizer(crd: &Value) -> bool {
    meta(crd).get("finalizers").and_then(Value::as_array)
        .is_some_and(|f| f.iter().any(|entry| entry == CRD_CLEANUP))
}

fn set_crd_termination(crd: &mut Value, status: &str, reason: &str, message: &str) {
    use super::controllers::util;
    let mut conditions = util::conditions_of(crd);
    util::set_condition(&mut conditions, "Terminating", status, reason, message);
    if let Some(condition) = conditions.iter_mut().find(|c| c["type"] == "Terminating").and_then(Value::as_object_mut) {
        condition.remove("lastUpdateTime");
    }
    if !crd["status"].is_object() {
        crd["status"] = json!({});
    }
    crd["status"]["conditions"] = json!(conditions);
}

fn mark_crd_for_cleanup(mut crd: Value) -> Value {
    if !super::controllers::util::is_deleting(&crd) {
        crd["metadata"]["deletionTimestamp"] = json!(now_rfc3339());
    }
    if !has_crd_cleanup_finalizer(&crd) {
        let mut finalizers = meta(&crd).get("finalizers").and_then(Value::as_array).cloned().unwrap_or_default();
        finalizers.push(json!(CRD_CLEANUP));
        crd["metadata"]["finalizers"] = json!(finalizers);
    }
    set_crd_termination(&mut crd, "True", "InstanceDeletionPending", "CustomResourceDefinition marked for deletion; CustomResource deletion will begin soon");
    crd
}

/// Everything but metadata and status, to decide whether `generation` moves.
fn spec_part(obj: &Value) -> Value {
    let mut v = obj.clone();
    if let Some(m) = v.as_object_mut() {
        m.remove("metadata");
        m.remove("status");
    }
    v
}

impl ApiState {
    async fn list(&self, rt: &ResourceType, ns: Option<&str>, req: &Req) -> Result<Response<Body>, ApiError> {
        let labels = LabelSelector::parse(req.q("labelSelector").unwrap_or_default())
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let fields = FieldSelector::parse(req.q("fieldSelector").unwrap_or_default())
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let continuation = list_continuation(req)?;
        let exact = match &continuation {
            Some(cursor) => cursor.rv,
            None if req.q("resourceVersionMatch") == Some("Exact")
                || (req.q("resourceVersionMatch").is_none() && list_limit(req).is_some()) =>
            {
                req.q("resourceVersion").and_then(|value| value.parse().ok()).filter(|rv| *rv > 0)
            }
            None => None,
        };
        let historical = self.etcd.as_ref().zip(exact);
        let event_group = event_mirror_group(&rt.group, &rt.plural);
        if event_group.is_none() && historical.is_none() && !rt.custom && !versioned_builtin(rt) && !req.wants_table() && !req.wants_partial() {
            return self.list_stored(rt, ns, req, &labels, &fields, continuation);
        }
        let (items, rv) = if let Some((backend, rv)) = historical {
            let namespace = if rt.namespaced { ns } else { Some("") };
            let at = |group| backend.list_at(group, &rt.plural, namespace, rv);
            let items = at(&rt.group).await.map_err(|error| ApiError::from_store(error, rt, ""))?;
            let items = if let Some(other) = event_group {
                let peer = at(other).await.map_err(|error| ApiError::from_store(error, rt, ""))?;
                events::list(&rt.group, items, peer)
            } else {
                items
            };
            (items, rv)
        } else if event_group.is_some() {
            self.store.list_events(&rt.group, ns)
        } else if let Some(name) = fields.exact_name().filter(|_| ns.is_some() || !rt.namespaced) {
            let found = self.store.get(&key_for(rt, ns, name));
            (found.into_iter().collect(), self.store.current_rv())
        } else {
            self.store.list(&rt.group, &rt.plural, if rt.namespaced { ns } else { None })
        };
        // Custom resources are selected as the requested version.
        let mut items = if rt.custom { self.served_as(rt, items).await? } else { items };
        items.retain(|o| labels.matches(o) && fields.matches(o));
        let mut list_rv = rv;
        let (cont, remaining) = paginate(&mut items, item_order, req, continuation, &mut list_rv);
        let items = if rt.custom { items } else { self.served_as(rt, items).await? };

        if req.wants_table() {
            let include = req.q("includeObject") != Some("None");
            let mut t = table::build(rt, items, list_rv, include);
            if let Some(c) = cont {
                t["metadata"]["continue"] = json!(c);
            }
            return Ok(json_response(StatusCode::OK, &t));
        }
        let mut list_meta = json!({"resourceVersion": list_rv.to_string()});
        if let Some(c) = cont {
            list_meta["continue"] = json!(c);
            list_meta["remainingItemCount"] = json!(remaining.unwrap_or(0));
        }
        if req.wants_partial() {
            let items: Vec<Value> = items.iter().map(partial_metadata).collect();
            return Ok(json_response(
                StatusCode::OK,
                &list_value("PartialObjectMetadataList".into(), "meta.k8s.io/v1".into(), list_meta, items),
            ));
        }
        Ok(json_response(StatusCode::OK, &list_value(rt.list_kind(), rt.api_version(), list_meta, items)))
    }

    /// A list of a built-in resource served as stored: the store keeps each
    /// object as compact JSON, so the items are copied into the response
    /// without being parsed and serialized again. Only selectors parse, and
    /// a label selector alone only `metadata.labels`.
    fn list_stored(&self, rt: &ResourceType, ns: Option<&str>, req: &Req, labels: &LabelSelector, fields: &FieldSelector, continuation: Option<ListContinuation>) -> Result<Response<Body>, ApiError> {
        let (mut items, rv) = match fields.exact_name() {
            Some(name) if ns.is_some() || !rt.namespaced => {
                let key = key_for(rt, ns, name);
                let found = self.store.get_raw(&key).map(|j| (key, j));
                (found.into_iter().collect(), self.store.current_rv())
            }
            _ => self.store.list_raw(&rt.group, &rt.plural, if rt.namespaced { ns } else { None }),
        };
        if !labels.is_empty() || !fields.is_empty() {
            items.retain(|(_, json)| stored_selected(json, labels, fields));
        }
        let mut list_rv = rv;
        let (cont, remaining) = paginate(&mut items, |(k, _)| (&k.namespace, &k.name), req, continuation, &mut list_rv);
        let mut list_meta = json!({"resourceVersion": list_rv.to_string()});
        if let Some(c) = cont {
            list_meta["continue"] = json!(c);
            list_meta["remainingItemCount"] = json!(remaining.unwrap_or(0));
        }
        // Keys in the order serde_json writes a json!() object (sorted), so
        // the bytes are the same as the general path's.
        let mut out = Vec::with_capacity(items.iter().map(|(_, j)| j.len() + 1).sum::<usize>() + 256);
        out.extend_from_slice(br#"{"apiVersion":"#);
        serde_json::to_writer(&mut out, &rt.api_version()).unwrap_or_default();
        out.extend_from_slice(br#","items":["#);
        for (i, (_, json)) in items.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            out.extend_from_slice(json);
        }
        out.extend_from_slice(br#"],"kind":"#);
        serde_json::to_writer(&mut out, &rt.list_kind()).unwrap_or_default();
        out.extend_from_slice(br#","metadata":"#);
        serde_json::to_writer(&mut out, &list_meta).unwrap_or_default();
        out.push(b'}');
        Ok(bytes_response(out, "application/json"))
    }

    /// `metrics.k8s.io/v1beta1` (NodeMetrics, PodMetrics: get and list)
    /// from the built-in observability store, while its Local APIService
    /// is in place (see obs/resource_metrics.rs).
    fn resource_metrics(&self, req: &Req, rest: &[&str]) -> Result<Response<Body>, ApiError> {
        use crate::obs::resource_metrics as rm;
        let (Some(obs), true) = (self.obs.get(), self.registry.has_group_version(rm::GROUP, rm::VERSION)) else {
            return Err(ApiError::not_found_path());
        };
        let (ns, plural, name) = match rest {
            ["nodes"] => (None, "nodes", None),
            ["nodes", name] => (None, "nodes", Some(*name)),
            ["pods"] => (None, "pods", None),
            ["namespaces", ns, "pods"] => (Some(*ns), "pods", None),
            ["namespaces", ns, "pods", name] => (Some(*ns), "pods", Some(*name)),
            _ => return Err(ApiError::not_found_path()),
        };
        if req.method != Method::GET || matches!(req.q("watch"), Some("true" | "1")) {
            return Err(ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "MethodNotAllowed", "the server does not allow this method on the requested resource"));
        }
        let labels = LabelSelector::parse(req.q("labelSelector").unwrap_or_default()).map_err(|e| ApiError::bad_request(e.to_string()))?;
        let fields = FieldSelector::parse(req.q("fieldSelector").unwrap_or_default()).map_err(|e| ApiError::bad_request(e.to_string()))?;
        let now = crate::obs::tsdb::now_ms();
        let interval = obs.config.interval.as_millis() as i64;
        let objects = |plural: &str, ns: Option<&str>| -> Vec<Value> {
            match name {
                Some(n) => self.store.get(&ObjectKey::new("", plural, ns.unwrap_or_default(), n)).into_iter().collect(),
                None => self.store.list("", plural, ns).0,
            }
        };
        let (kind, items): (&str, Vec<Value>) = if plural == "nodes" {
            let usage = rm::nodes(&obs.db, now, interval);
            let items = objects("nodes", None)
                .iter()
                .filter(|n| labels.matches(n))
                .filter_map(|n| usage.get(n.pointer("/metadata/name")?.as_str()?).map(|u| rm::node_metrics(n, u, now)))
                .filter(|m| fields.matches(m))
                .collect();
            ("NodeMetrics", items)
        } else {
            let usage = rm::containers(&obs.db, now, interval, ns);
            let items = objects("pods", ns)
                .iter()
                .filter(|p| labels.matches(p))
                .filter_map(|p| {
                    let key = (p.pointer("/metadata/namespace")?.as_str()?.to_string(), p.pointer("/metadata/name")?.as_str()?.to_string());
                    usage.get(&key).map(|c| rm::pod_metrics(p, c, now))
                })
                .filter(|m| fields.matches(m))
                .collect();
            ("PodMetrics", items)
        };
        if let Some(name) = name {
            let shown = ns.map(|ns| format!("{ns}/{name}")).unwrap_or_else(|| name.to_string());
            return match items.into_iter().next() {
                Some(item) => Ok(json_response(StatusCode::OK, &item)),
                None => {
                    let mut e = ApiError::new(StatusCode::NOT_FOUND, "NotFound", format!("{}.{} \"{shown}\" not found", kind.to_lowercase(), rm::GROUP));
                    e.details = Some(json!({"name": shown, "group": rm::GROUP, "kind": plural}));
                    Err(e)
                }
            };
        }
        if req.wants_table() {
            return Ok(json_response(StatusCode::OK, &rm::table(kind, &items)));
        }
        Ok(json_response(
            StatusCode::OK,
            &list_value(format!("{kind}List"), format!("{}/{}", rm::GROUP, rm::VERSION), json!({}), items),
        ))
    }

    async fn review(self: &Arc<Self>, rt: &ResourceType, ns: Option<&str>, req: &Req) -> Result<Response<Body>, ApiError> {
        // Reviews have no object metadata to show as a table.
        if (req.wants_table() || req.wants_partial()) && !req.accept.contains("application/json,") && !req.accept.ends_with("application/json") {
            return Err(ApiError::new(
                StatusCode::NOT_ACCEPTABLE,
                "NotAcceptable",
                format!("only the following media types are accepted: application/json, application/yaml, application/vnd.kubernetes.protobuf"),
            ));
        }
        let mut obj = parse_body(req)?;
        let kubernetes = self.authz.tokens.kubernetes_authentication;
        if !kubernetes && obj.is_null() {
            obj = json!({});
        }
        if !obj.is_object() {
            return Err(ApiError::bad_request("expected a review object"));
        }
        obj["kind"] = json!(rt.kind);
        obj["apiVersion"] = json!(rt.api_version());
        if !obj.get("metadata").is_some_and(Value::is_object) {
            obj["metadata"] = json!({});
        }
        obj["metadata"]["creationTimestamp"] = Value::Null;
        // Without credentials under AlwaysAllow: the administrator, as
        // before authentication existed.
        let me = req.user.clone().unwrap_or_else(|| super::rbac::UserInfo {
            username: tls::ADMIN_USER.into(),
            groups: vec![super::rbac::MASTERS.into(), super::rbac::AUTHENTICATED.into()],
            ..Default::default()
        });
        let mode = self.authz.mode;
        let spec = obj.get("spec").cloned().unwrap_or_else(|| json!({}));
        obj["status"] = match rt.kind.as_str() {
            "TokenReview" if kubernetes => self.review_token(&spec).await?,
            "TokenReview" => self.review_legacy_token(&spec),
            "SelfSubjectRulesReview" => {
                let ns = spec.get("namespace").and_then(Value::as_str).unwrap_or_default();
                super::rbac::review_rules(self, mode, &me, ns)
            }
            "SelfSubjectReview" => json!({"userInfo": me.to_json()}),
            "SelfSubjectAccessReview" => super::rbac::review_access(self, mode, &me, &spec, None),
            "LocalSubjectAccessReview" => {
                let ns = ns.unwrap_or_default();
                let named = spec.pointer("/resourceAttributes/namespace").and_then(Value::as_str).unwrap_or_default();
                if spec.get("resourceAttributes").is_none() || named != ns {
                    return Err(ApiError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "Invalid",
                        format!("spec.resourceAttributes.namespace must match the request's namespace {ns:?}"),
                    ));
                }
                super::rbac::review_access(self, mode, &super::rbac::spec_user(&spec), &spec, Some(ns))
            }
            _ => super::rbac::review_access(self, mode, &super::rbac::spec_user(&spec), &spec, None),
        };
        Ok(json_response(StatusCode::CREATED, &obj))
    }

    /// RBAC's escalation check on a write of a role or binding.
    fn check_rbac_escalation(self: &Arc<Self>, rt: &ResourceType, ns: Option<&str>, obj: &Value, req: &Req) -> Result<(), ApiError> {
        let mode = self.authz.mode;
        if rt.group != super::rbac::GROUP || mode == super::rbac::Mode::AlwaysAllow {
            return Ok(());
        }
        let Some(user) = &req.user else { return Ok(()) };
        match super::rbac::check_escalation(self, user, &rt.plural, ns.unwrap_or_default(), obj) {
            Ok(()) => Ok(()),
            Err(message) if mode == super::rbac::Mode::RbacAudit => {
                eprintln!("apiserver: RBAC-audit: DENY escalation: {} {:?}: {message}", qualified(rt), name_of(obj));
                Ok(())
            }
            Err(message) => Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden", format!("{} {:?} is forbidden: {message}", qualified(rt), name_of(obj)))),
        }
    }

    /// `pods/binding`: what an external scheduler posts.
    fn bind(&self, ns: &str, name: &str, req: &Req) -> Result<Response<Body>, ApiError> {
        let binding = parse_body(req)?;
        let node = binding.pointer("/target/name").and_then(Value::as_str).unwrap_or_default();
        if node.is_empty() {
            return Err(ApiError::bad_request("binding target name is required"));
        }
        let rt = self.builtin("", "pods");
        let mut pod = self
            .store
            .get(&key_for(&rt, Some(ns), name))
            .ok_or_else(|| ApiError::from_store(StoreError::NotFound, &rt, name))?;
        if pod.pointer("/spec/nodeName").and_then(Value::as_str).is_some_and(|n| !n.is_empty()) {
            return Err(ApiError::new(StatusCode::CONFLICT, "Conflict", format!("pod {name} is already assigned to a node")));
        }
        pod["spec"]["nodeName"] = json!(node);
        self.update_object("", "pods", pod)?;
        Ok(json_response(StatusCode::CREATED, &json!({"kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Success", "code": 201})))
    }

    /// Custom resources as the requested version (CRD conversion).
    async fn served_as(&self, rt: &ResourceType, objects: Vec<Value>) -> Result<Vec<Value>, ApiError> {
        if !rt.custom {
            // Built-in types served in two versions from one object.
            return Ok(objects.into_iter().map(|o| serve_builtin(rt, o)).collect());
        }
        let Some(crd) = self.crd(rt) else {
            return Ok(objects);
        };
        let mut objects = admission::convert_objects(self, &crd, objects, &rt.api_version()).await?;
        // Defaults of the served version apply on reads too.
        if let Some(schema) = self.crd_schema(rt) {
            for o in objects.iter_mut() {
                super::fields::apply_defaults(o, &schema);
            }
        }
        Ok(objects)
    }

    /// The version custom resources are stored as.
    fn storage_version(&self, rt: &ResourceType) -> Option<(Arc<Value>, String)> {
        let crd = self.crd(rt)?;
        let v = crd
            .pointer("/spec/versions")?
            .as_array()?
            .iter()
            .find(|v| v.get("storage").and_then(Value::as_bool) == Some(true))?
            .get("name")?
            .as_str()?
            .to_string();
        Some((crd, format!("{}/{v}", rt.group)))
    }

    /// Custom resources are stored in their CRD's storage version.
    async fn to_storage(&self, rt: &ResourceType, obj: Value) -> Result<Value, ApiError> {
        if super::controllers::hpa::api::versioned(rt) {
            return Ok(super::controllers::hpa::api::canonical(obj));
        }
        if !rt.custom {
            return Ok(obj);
        }
        let mut obj = obj;
        self.prune_custom(rt, &mut obj);
        match self.storage_version(rt) {
            Some((crd, version)) if version != rt.api_version() => {
                let mut out = admission::convert_objects(self, &crd, vec![obj], &version).await?;
                Ok(out.remove(0))
            }
            _ => Ok(obj),
        }
    }

    async fn get(&self, rt: &ResourceType, ns: Option<&str>, name: &str, req: &Req) -> Result<Response<Body>, ApiError> {
        let key = key_for(rt, ns, name);
        let obj = self.get_logical_object(&key)
            .ok_or_else(|| ApiError::from_store(StoreError::NotFound, rt, name))?;
        let obj = self.served_as(rt, vec![obj]).await?.remove(0);
        if req.wants_table() {
            let rv = resource_version(&obj).unwrap_or(0);
            return Ok(json_response(StatusCode::OK, &table::build(rt, vec![obj], rv, true)));
        }
        if req.wants_partial() {
            return Ok(json_response(StatusCode::OK, &partial_metadata(&obj)));
        }
        Ok(json_response(StatusCode::OK, &obj))
    }

    async fn create(self: &Arc<Self>, rt: &ResourceType, ns: Option<&str>, req: &Req) -> Result<Response<Body>, ApiError> {
        let precondition = self.crd_create_precondition(rt)?;
        let mut obj = parse_body(req)?;
        self.strict_fields(rt, req, &obj, false)?;
        let generated = meta(&obj).get("name").and_then(Value::as_str).unwrap_or_default().is_empty();
        let incoming = obj.pointer("/metadata/managedFields").cloned();
        self.prepare_create(rt, ns, &mut obj, true)?;
        let name = name_of(&obj);
        let attrs = admission::Attributes {
            rt,
            operation: "CREATE",
            namespace: ns.unwrap_or_default(),
            name: &name,
            sub: None,
            old: None,
            dry_run: req.dry_run(),
            user: req.user.as_ref(),
        };
        let mut obj = admission::admit(self, &attrs, obj).await?;
        self.check_rbac_escalation(rt, ns, &obj, req)?;
        if is_pods(rt) {
            // Mutating webhooks may add containers: default them too.
            for field in ["initContainers", "containers"] {
                if let Some(list) = obj.pointer_mut(&format!("/spec/{field}")) {
                    defaults::containers(list);
                }
            }
        }
        self.track_fields(rt, None, &mut obj, incoming, req, None);
        if req.dry_run() {
            return Ok(json_response(StatusCode::CREATED, &obj));
        }
        let mut obj = self.to_storage(rt, obj).await?;
        let mut attempt = 0;
        loop {
            let name = name_of(&obj);
            let key = key_for(rt, ns, &name);
            let committed = self.commit_http_create(key, obj.clone(), precondition.clone()).await;
            match committed {
                Ok(stored) => {
                    self.after_create(rt, &stored).map_err(|e| ApiError::from_store(e, rt, &name))?;
                    let stored = self.served_as(rt, vec![stored]).await?.remove(0);
                    return Ok(json_response(StatusCode::CREATED, &stored));
                }
                Err(StoreError::AlreadyExists) if generated && attempt < 5 => {
                    attempt += 1;
                    let base = meta(&obj).get("generateName").and_then(Value::as_str).unwrap_or_default().to_string();
                    obj["metadata"]["name"] = json!(format!("{base}{}", random_suffix()));
                }
                Err(e) => return Err(ApiError::from_store(e, rt, &name)),
            }
        }
    }

    async fn update(
        self: &Arc<Self>,
        rt: &ResourceType,
        ns: Option<&str>,
        name: &str,
        sub: Option<&str>,
        req: &Req,
    ) -> Result<Response<Body>, ApiError> {
        let obj = parse_body(req)?;
        self.strict_fields(rt, req, &obj, false)?;
        let (key, old, peer) = self.observe_api_object(key_for(rt, ns, name))
            .map_err(|e| ApiError::from_store(e, rt, name))?
            .ok_or_else(|| ApiError::from_store(StoreError::NotFound, rt, name))?;
        let old = self.served_as(rt, vec![old]).await?.remove(0);
        let expected = meta(&obj)
            .get("resourceVersion")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.parse::<u64>().map_err(|_| ApiError::bad_request("invalid resourceVersion")))
            .transpose()?;
        // An unconditional PUT prepared before termination may otherwise
        // overwrite the persisted cleanup state.
        let expected = expected.or_else(|| (is_crd(rt) || event_peer(&key).is_some()).then(|| resource_version(&old)).flatten());
        let incoming = obj.pointer("/metadata/managedFields").cloned();
        if peer.is_some() && expected != resource_version(&old) {
            return Err(ApiError::from_store(StoreError::Conflict, rt, name));
        }
        let prepared = self.prepare_update_with_peer(rt, &old, obj, sub, name, peer)?;
        let new = prepared.object;
        let attrs = admission::Attributes {
            rt,
            operation: "UPDATE",
            namespace: ns.unwrap_or_default(),
            name,
            sub,
            old: Some(&old),
            dry_run: req.dry_run(),
            user: req.user.as_ref(),
        };
        let mut new = admission::admit(self, &attrs, new).await?;
        self.check_rbac_escalation(rt, ns, &new, req)?;
        self.track_fields(rt, Some(&old), &mut new, incoming, req, sub);
        if req.dry_run() {
            self.validate_cleanup_update(&key, &old, &new).map_err(|e| ApiError::from_store(e, rt, name))?;
            return Ok(json_response(StatusCode::OK, &new));
        }
        let new = self.to_storage(rt, new).await?;
        let storage_rt = self.event_storage_type(rt, &key);
        let new = self.event_api_version(&storage_rt, new);
        let stored = self
            .commit_http_update(&storage_rt, key, new, expected, prepared.peer.as_ref())
            .await
            .map_err(|e| ApiError::from_store(e, rt, name))?;
        let stored = self.event_api_version(rt, stored);
        let stored = self.served_as(rt, vec![stored]).await?.remove(0);
        Ok(json_response(StatusCode::OK, &stored))
    }

    async fn patch(
        self: &Arc<Self>,
        rt: &ResourceType,
        ns: Option<&str>,
        name: &str,
        sub: Option<&str>,
        req: &Req,
    ) -> Result<Response<Body>, ApiError> {
        let ct = req.content_type.split(';').next().unwrap_or_default().trim();
        let is_apply = ct == "application/apply-patch+yaml" || ct == "application/apply-patch+cbor";
        let body: Value = if is_apply || ct.contains("yaml") {
            serde_yaml::from_slice(&req.body).map_err(|e| ApiError::bad_request(format!("invalid patch: {e}")))?
        } else {
            serde_json::from_slice(&req.body).map_err(|e| ApiError::bad_request(format!("invalid patch: {e}")))?
        };
        if is_apply {
            self.strict_fields(rt, req, &body, true)?;
        }
        let key = key_for(rt, ns, name);
        let explicit_rv = body
            .pointer("/metadata/resourceVersion")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<u64>().ok());

        for _ in 0..8 {
            let Some((storage_key, old, peer)) = self.observe_api_object(key.clone())
                .map_err(|e| ApiError::from_store(e, rt, name))? else {
                if is_apply && sub.is_none() {
                    // Server-side apply creates missing objects.
                    let precondition = self.crd_create_precondition(rt)?;
                    let (mut obj, entries) = self.apply_config(rt, None, &body, req, sub)?;
                    if name_of(&obj).is_empty() {
                        obj["metadata"]["name"] = json!(name);
                    }
                    self.prepare_create(rt, ns, &mut obj, true)?;
                    let attrs = admission::Attributes {
                        rt,
                        operation: "CREATE",
                        namespace: ns.unwrap_or_default(),
                        name,
                        sub: None,
                        old: None,
                        dry_run: req.dry_run(),
                        user: req.user.as_ref(),
                    };
                    let mut obj = admission::admit(self, &attrs, obj).await?;
                    self.check_rbac_escalation(rt, ns, &obj, req)?;
                    set_managed_fields(&mut obj, entries);
                    if req.dry_run() {
                        return Ok(json_response(StatusCode::CREATED, &obj));
                    }
                    let obj = self.to_storage(rt, obj).await?;
                    let stored = self
                        .commit_http_create(key.clone(), obj, precondition)
                        .await
                        .map_err(|e| ApiError::from_store(e, rt, name))?;
                    self.after_create(rt, &stored).map_err(|e| ApiError::from_store(e, rt, name))?;
                    let stored = self.served_as(rt, vec![stored]).await?.remove(0);
                    return Ok(json_response(StatusCode::CREATED, &stored));
                }
                return Err(ApiError::from_store(StoreError::NotFound, rt, name));
            };
            let stored_rv = resource_version(&old);
            if peer.is_some() && explicit_rv.is_some() && explicit_rv != stored_rv {
                return Err(ApiError::from_store(StoreError::Conflict, rt, name));
            }
            let old = self.served_as(rt, vec![old]).await?.remove(0);
            let mut target = old.clone();
            let mut applied: Option<Vec<super::managed::Entry>> = None;
            match ct {
                "application/json-patch+json" => patch::json_patch(&mut target, &body)
                    .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "Invalid", e.to_string()))?,
                "application/merge-patch+json" => patch::merge_patch(&mut target, &body),
                "application/strategic-merge-patch+json" => {
                    if rt.custom {
                        return Err(ApiError::new(
                            StatusCode::UNSUPPORTED_MEDIA_TYPE,
                            "UnsupportedMediaType",
                            "strategic merge patch is not supported for custom resources; use --type merge",
                        ));
                    }
                    patch::strategic_merge_patch(&mut target, &body)
                }
                _ if is_apply => {
                    let (merged, entries) = self.apply_config(rt, Some(&old), &body, req, sub)?;
                    target = merged;
                    applied = Some(entries);
                }
                other => {
                    return Err(ApiError::new(
                        StatusCode::UNSUPPORTED_MEDIA_TYPE,
                        "UnsupportedMediaType",
                        format!("unsupported patch content type `{other}`"),
                    ));
                }
            }
            let incoming = target
                .pointer("/metadata/managedFields")
                .cloned()
                .filter(|m| Some(m) != old.pointer("/metadata/managedFields"));
            let prepared = self.prepare_update_with_peer(rt, &old, target, sub, name, peer)?;
            let new = prepared.object;
            let attrs = admission::Attributes {
                rt,
                operation: "UPDATE",
                namespace: ns.unwrap_or_default(),
                name,
                sub,
                old: Some(&old),
                dry_run: req.dry_run(),
                user: req.user.as_ref(),
            };
            let mut new = admission::admit(self, &attrs, new).await?;
            self.check_rbac_escalation(rt, ns, &new, req)?;
            match applied {
                Some(entries) => set_managed_fields(&mut new, entries),
                None => self.track_fields(rt, Some(&old), &mut new, incoming, req, sub),
            }
            if req.dry_run() {
                self.validate_cleanup_update(&key, &old, &new).map_err(|e| ApiError::from_store(e, rt, name))?;
                return Ok(json_response(StatusCode::OK, &new));
            }
            let new = self.to_storage(rt, new).await?;
            let expected = explicit_rv.or(stored_rv);
            let storage_rt = self.event_storage_type(rt, &storage_key);
            let new = self.event_api_version(&storage_rt, new);
            match self
                .commit_http_update(&storage_rt, storage_key, new, expected, prepared.peer.as_ref())
                .await
            {
                Ok(stored) => {
                    let stored = self.event_api_version(rt, stored);
                    let stored = self.served_as(rt, vec![stored]).await?.remove(0);
                    return Ok(json_response(StatusCode::OK, &stored));
                }
                // Lost a race with another writer: re-read and re-apply.
                Err(StoreError::Conflict) if explicit_rv.is_none() => continue,
                Err(e) => return Err(ApiError::from_store(e, rt, name)),
            }
        }
        Err(ApiError::from_store(StoreError::Conflict, rt, name))
    }

    async fn commit_http_create(
        &self,
        mut key: ObjectKey,
        mut obj: Value,
        precondition: Option<(ObjectKey, u64)>,
    ) -> Result<Value, StoreError> {
        let group = Self::event_create_storage(&mut key, &mut obj);
        let absent = event_peer(&key);
        let mut mutation = Mutation::new(MutationKind::Create, key.clone(), Some(obj), None)?;
        mutation.precondition = precondition;
        mutation.absent = absent.clone();
        let result = if let Some(backend) = &self.etcd {
            backend.write(mutation).await
        } else {
            self.store.commit_mutation(mutation)
        };
        let stored = result.map_err(|error| self.map_event_create_conflict(error, absent.as_ref()))?;
        self.finish_create(stored, group.as_deref(), absent)
    }

    fn finish_create(&self, stored: Value, group: Option<&str>, absent: Option<ObjectKey>) -> Result<Value, StoreError> {
        if let Some(group) = group {
            let view = absent.map(EventPeerView::absent);
            self.mirror_event("", &stored, view.as_ref()).map_err(event_followup_error)?;
            return Ok(events::convert(group, stored));
        }
        Ok(stored)
    }

    fn map_event_create_conflict(&self, error: StoreError, alternate: Option<&ObjectKey>) -> StoreError {
        if error == StoreError::Conflict
            && alternate.is_some_and(|key| self.store.resource_version_of(key).is_some())
        {
            StoreError::AlreadyExists
        } else {
            error
        }
    }

    fn crd_create_precondition(&self, rt: &ResourceType) -> Result<Option<(ObjectKey, u64)>, ApiError> {
        if !rt.custom {
            return Ok(None);
        }
        let crd = self.crd(rt).ok_or_else(ApiError::not_found_path)?;
        if super::controllers::util::is_deleting(&crd) {
            return Err(ApiError::new(
                StatusCode::METHOD_NOT_ALLOWED,
                "MethodNotAllowed",
                "create not allowed while custom resource definition is terminating",
            ));
        }
        // Check this same revision at the storage commit, after admission
        // and version conversion. Cleanup can otherwise miss a late create.
        Ok(Some((crd_key(rt), resource_version(&crd).ok_or_else(ApiError::not_found_path)?)))
    }

    async fn delete(self: &Arc<Self>, rt: &ResourceType, ns: Option<&str>, name: &str, req: &Req) -> Result<Response<Body>, ApiError> {
        let (key, old, view) = self.observe_api_object(key_for(rt, ns, name))
            .map_err(|e| ApiError::from_store(e, rt, name))?
            .ok_or_else(|| ApiError::from_store(StoreError::NotFound, rt, name))?;
        let opts: Value = if req.body.is_empty() {
            Value::Null
        } else {
            parse_body(req).unwrap_or(Value::Null)
        };
        if let Some(uid) = opts.pointer("/preconditions/uid").and_then(Value::as_str) {
            if meta(&old).get("uid").and_then(Value::as_str) != Some(uid) {
                return Err(ApiError::from_store(StoreError::Conflict, rt, name));
            }
        }
        let expected = opts
            .pointer("/preconditions/resourceVersion")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok());
        let observed = resource_version(&old);
        if expected.is_some() && expected != observed {
            return Err(ApiError::from_store(StoreError::Conflict, rt, name));
        }
        // Admission can run while another request replaces the object.
        // Commit only against the object whose UID and contents were checked.
        let expected = expected.or(observed);
        let dry_run = req.dry_run() || opts.get("dryRun").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
        let attrs = admission::Attributes {
            rt,
            operation: "DELETE",
            namespace: ns.unwrap_or_default(),
            name,
            sub: None,
            old: Some(&old),
            dry_run,
            user: req.user.as_ref(),
        };
        admission::admit(self, &attrs, old.clone()).await?;
        if is_crd(rt) && !super::controllers::util::is_deleting(&old) {
            let stored = if dry_run {
                mark_crd_for_cleanup(old)
            } else {
                self.delete_object(rt, &key, old, expected).map_err(|e| ApiError::from_store(e, rt, name))?
            };
            let status = if opts.get("orphanDependents").and_then(Value::as_bool) == Some(false) {
                StatusCode::ACCEPTED
            } else {
                StatusCode::OK
            };
            return Ok(json_response(status, &stored));
        }
        if dry_run {
            return Ok(json_response(StatusCode::OK, &old));
        }
        let policy = opts.get("propagationPolicy").and_then(Value::as_str).or(req.q("propagationPolicy"));
        let orphan = policy == Some("Orphan") || opts.get("orphanDependents").and_then(Value::as_bool) == Some(true);
        // Foreground: the object stays, marked, until the garbage collector
        // has deleted its blocking dependents. Orphan: until it has dropped
        // the dependents' references (also of ones created meanwhile).
        let finalizer = if policy == Some("Foreground") { Some("foregroundDeletion") } else if orphan { Some("orphan") } else { None };
        let storage_rt = self.event_storage_type(rt, &key);
        let old = self.event_api_version(&storage_rt, old);
        let pending_event = self.etcd.is_none() && event_peer(&key).is_some() && event_delete_pending(&old);
        if let (Some(finalizer), false) = (finalizer, is_pods(rt) || pending_event) {
            let mut marked = old.clone();
            if let Some(view) = &view && let Some(peer) = &view.same {
                if self.etcd.is_none() && event_delete_pending(peer) {
                    return Err(ApiError::from_store(StoreError::Conflict, rt, name));
                }
                if !super::controllers::util::is_deleting(&marked)
                    && super::controllers::util::is_deleting(peer)
                {
                    copy_event_deletion_meta(peer, marked["metadata"].as_object_mut().unwrap());
                }
                if view.peer_authoritative {
                    carry_event_peer_finalizers(&old, peer, &mut marked);
                }
            }
            if !meta(&marked).contains_key("deletionTimestamp") {
                marked["metadata"]["deletionTimestamp"] = json!(now_rfc3339());
                marked["metadata"]["deletionGracePeriodSeconds"] = json!(0);
            }
            let fins = marked["metadata"].as_object_mut().unwrap().entry("finalizers").or_insert_with(|| json!([]));
            if let Some(list) = fins.as_array_mut() {
                if !list.iter().any(|f| f == finalizer) {
                    list.push(json!(finalizer));
                }
            }
            let fence = view
                .as_ref()
                .map(|view| self.fence_from_view(view))
                .transpose()
                .map_err(|e| ApiError::from_store(e, rt, name))?;
            let stored = self
                .mark_for_deletion(&key, marked, expected, None, fence.as_ref())
                .map_err(|e| ApiError::from_store(e, rt, name))?;
            return Ok(json_response(StatusCode::OK, &self.event_api_version(rt, stored)));
        }
        let grace = opts
            .get("gracePeriodSeconds")
            .and_then(Value::as_i64)
            .or_else(|| req.q("gracePeriodSeconds").and_then(|g| g.parse().ok()));
        if orphan {
            self.orphan_dependents(&old);
        }
        let result = self
            .delete_object_observed(&storage_rt, &key, old, expected, grace, None, view.as_ref())
            .map_err(|e| ApiError::from_store(e, rt, name))?;
        Ok(json_response(StatusCode::OK, &self.event_api_version(rt, result)))
    }

    async fn delete_collection(&self, rt: &ResourceType, ns: Option<&str>, req: &Req) -> Result<Response<Body>, ApiError> {
        let labels = LabelSelector::parse(req.q("labelSelector").unwrap_or_default())
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let fields = FieldSelector::parse(req.q("fieldSelector").unwrap_or_default())
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let is_event = event_mirror_group(&rt.group, &rt.plural).is_some();
        let (items, _) = if is_event {
            self.store.list_events(&rt.group, ns)
        } else {
            self.store.list(&rt.group, &rt.plural, if rt.namespaced { ns } else { None })
        };
        // Custom resources are selected as the requested version.
        let items = if rt.custom { self.served_as(rt, items).await? } else { items };
        let mut deleted = Vec::new();
        for obj in items.into_iter().filter(|o| labels.matches(o) && fields.matches(o)) {
            if req.dry_run() {
                deleted.push(obj);
                continue;
            }
            let o_ns = meta(&obj).get("namespace").and_then(Value::as_str).map(str::to_string);
            let key = key_for(rt, o_ns.as_deref(), &name_of(&obj));
            let result = if is_event {
                match self.observe_api_object(key.clone()) {
                    Ok(Some((physical, current, peer)))
                        if same_event_identity(&obj, &current) && resource_version(&obj) == resource_version(&current) =>
                    {
                        let storage_rt = self.event_storage_type(rt, &physical);
                        let expected = resource_version(&current);
                        let current = self.event_api_version(&storage_rt, current);
                        self.delete_object_observed(&storage_rt, &physical, current, expected, None, None, peer.as_ref())
                    }
                    Ok(Some(_)) => Err(StoreError::Conflict),
                    Ok(None) => Err(StoreError::NotFound),
                    Err(error) => Err(error),
                }
            } else {
                self.delete_object(rt, &key, obj, None)
            };
            match result {
                Ok(item) => deleted.push(self.event_api_version(rt, item)),
                // A concurrent deletion already removed this item.
                Err(StoreError::NotFound) => {}
                Err(error) => return Err(ApiError::from_store(error, rt, &key.name)),
            }
        }
        Ok(json_response(
            StatusCode::OK,
            &json!({"kind": rt.list_kind(), "apiVersion": rt.api_version(), "metadata": {}, "items": deleted}),
        ))
    }

    /// Delete honouring finalizers, with cascades for namespaces and CRDs.
    fn delete_object(
        &self,
        rt: &ResourceType,
        key: &ObjectKey,
        old: Value,
        expected: Option<u64>,
    ) -> Result<Value, StoreError> {
        let expected = expected.or_else(|| resource_version(&old));
        self.delete_object_grace(rt, key, old, expected, None, None)
    }

    fn delete_object_grace(
        &self,
        rt: &ResourceType,
        key: &ObjectKey,
        old: Value,
        expected: Option<u64>,
        grace: Option<i64>,
        precondition: Option<(ObjectKey, u64)>,
    ) -> Result<Value, StoreError> {
        self.delete_object_observed(rt, key, old, expected, grace, precondition, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn delete_object_observed(
        &self,
        rt: &ResourceType,
        key: &ObjectKey,
        old: Value,
        expected: Option<u64>,
        grace: Option<i64>,
        precondition: Option<(ObjectKey, u64)>,
        peer: Option<&EventPeerView>,
    ) -> Result<Value, StoreError> {
        if is_pods(rt) {
            if let Some(marked) = self.graceful_pod_delete(key, &old, expected, grace)? {
                return Ok(marked);
            }
        }
        if rt.group.is_empty() && rt.plural == "namespaces" {
            return self.delete_namespace(key, old, expected);
        }
        if is_crd(rt) && (!super::controllers::util::is_deleting(&old)
            || (!has_crd_cleanup_finalizer(&old) && self.crd_has_instances(&old)?))
        {
            return self.store.update(key.clone(), mark_crd_for_cleanup(old), expected);
        }
        let fence = match peer {
            Some(peer) => Some(self.fence_from_view(peer)?),
            None => self.event_delete_fence(key, &old)?,
        };
        if let Some(fence) = fence.as_ref() {
            let mut marked = old.clone();
            if let Some(peer) = &fence.same {
                if fence.peer_authoritative {
                    marked = events::convert(&key.group, peer.clone());
                }
                if super::controllers::util::is_deleting(&old) {
                    copy_event_deletion_meta(&old, marked["metadata"].as_object_mut().unwrap());
                } else if super::controllers::util::is_deleting(peer) {
                    copy_event_deletion_meta(peer, marked["metadata"].as_object_mut().unwrap());
                }
            }
            if has_finalizers(&marked) {
                if super::controllers::util::is_deleting(&old) {
                    return self.sync_event_deletion(key, &old, peer).map_err(event_followup_error);
                }
                if !meta(&marked).contains_key("deletionTimestamp") {
                    marked["metadata"]["deletionTimestamp"] = json!(now_rfc3339());
                    marked["metadata"]["deletionGracePeriodSeconds"] = json!(0);
                }
                return self.mark_for_deletion(key, marked, expected, precondition, Some(fence));
            }
            return self.delete_event_fenced(key, marked, expected, fence);
        }
        if has_finalizers(&old) {
            if meta(&old).contains_key("deletionTimestamp") {
                return Ok(old);
            }
            let mut marked = old;
            marked["metadata"]["deletionTimestamp"] = json!(now_rfc3339());
            marked["metadata"]["deletionGracePeriodSeconds"] = json!(0);
            return self.mark_for_deletion(key, marked, expected, precondition, None);
        }
        let gone = self.store.mutate(MutationKind::Delete, key.clone(), None, expected, precondition)?;
        self.after_delete(rt, &gone);
        Ok(gone)
    }

    fn mark_for_deletion(
        &self,
        key: &ObjectKey,
        marked: Value,
        expected: Option<u64>,
        precondition: Option<(ObjectKey, u64)>,
        fence: Option<&EventDeleteFence>,
    ) -> Result<Value, StoreError> {
        let (precondition, absent) = match fence.map(|fence| &fence.action) {
            Some(EventDeleteAction::DeleteAt(rv) | EventDeleteAction::Leave(Some(rv))) => {
                (Some((fence.unwrap().key.clone(), *rv)), None)
            }
            Some(EventDeleteAction::Leave(None)) => {
                (precondition, Some(fence.unwrap().key.clone()))
            }
            None => (precondition, None),
        };
        let stored = self.commit_guarded(
            MutationKind::Update,
            key.clone(),
            Some(marked),
            expected,
            precondition,
            absent,
        )?;
        if event_mirror_group(&key.group, &key.resource).is_some() {
            let peer = fence.map(|fence| EventPeerView {
                key: fence.key.clone(),
                revision: match fence.action {
                    EventDeleteAction::DeleteAt(rv) | EventDeleteAction::Leave(Some(rv)) => {
                        Some(rv)
                    }
                    EventDeleteAction::Leave(None) => None,
                },
                same: fence.same.clone(),
                peer_authoritative: false,
            });
            self.mirror_event(&key.group, &stored, peer.as_ref())
                .map_err(event_followup_error)?;
        }
        Ok(stored)
    }

    fn delete_namespace(&self, key: &ObjectKey, old: Value, expected: Option<u64>) -> Result<Value, StoreError> {
        use super::controllers::csi;
        let _cascade = self.namespace_cleanup.try_lock().map_err(|_| StoreError::Conflict)?;
        let current = self.store.resource_version_of(key).ok_or(StoreError::NotFound)?;
        if expected.or_else(|| resource_version(&old)) != Some(current) {
            return Err(StoreError::Conflict);
        }
        let mut marked = old.clone();
        if !meta(&old).contains_key("deletionTimestamp") {
            marked["metadata"]["deletionTimestamp"] = json!(now_rfc3339());
        }
        marked["status"]["phase"] = json!("Terminating");
        if marked != old {
            // Fence the admitted namespace identity before touching any
            // contents. New requests cannot create in the terminating namespace.
            marked = self.store.update(key.clone(), marked, Some(current))?;
        }
        let children = self.store.objects_in_namespace(&key.name);
        let protected = self.integrations.enable_csi
            && children.iter().any(|(key, object)| csi::protected_child(key, object));
        if protected {
            let mut finalizers = meta(&marked).get("finalizers").and_then(Value::as_array).cloned().unwrap_or_default();
            if !finalizers.iter().any(|entry| entry == csi::NAMESPACE_PROTECTION) {
                finalizers.push(json!(csi::NAMESPACE_PROTECTION));
                let expected = resource_version(&marked);
                marked["metadata"]["finalizers"] = json!(finalizers);
                marked = self.store.update(key.clone(), marked, expected)?;
            }
            return Ok(marked);
        }
        for (child, object) in children {
            let _ = self.store.delete(&child, resource_version(&object));
        }
        if self.store.keys_in_namespace(&key.name).is_empty() {
            match self.store.delete(key, resource_version(&marked)) {
                Ok(gone) => return Ok(gone),
                Err(StoreError::Conflict) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(marked)
    }

    pub(crate) fn resume_namespace_deletion(&self, namespace: Value) -> Result<bool, ApiError> {
        let name = name_of(&namespace);
        let key = ObjectKey::new("", "namespaces", "", &name);
        let expected = resource_version(&namespace);
        self.delete_namespace(&key, namespace, expected)
            .map_err(|error| ApiError::from_store(error, &self.builtin("", "namespaces"), &name))?;
        Ok(self.store.resource_version_of(&key).is_some())
    }

    fn crd_instance_type(&self, crd: &Value) -> Result<Option<ResourceType>, StoreError> {
        let types = super::registry::crd_types(crd)
            .map_err(|e| StoreError::Unavailable(format!("invalid stored CRD {}: {e}", name_of(crd))))?;
        let rt = types.into_iter().next().unwrap();
        // An overlapping built-in shares these storage keys.
        Ok((!self.registry.find_plural(&rt.group, &rt.plural).is_some_and(|r| !r.custom && !r.aggregated))
            .then_some(rt))
    }

    fn crd_has_instances(&self, crd: &Value) -> Result<bool, StoreError> {
        Ok(self.crd_instance_type(crd)?
            .is_some_and(|rt| !self.store.keys_of_resource(&rt.group, &rt.plural).is_empty()))
    }

    pub(crate) fn reconcile_crd_cleanup(&self, name: &str) -> Result<super::controllers::Requeue, ApiError> {
        let rt = self.builtin(CRD_GROUP, CRD_RESOURCE);
        let key = ObjectKey::new(CRD_GROUP, CRD_RESOURCE, "", name);
        let Some(mut crd) = self.store.get(&key) else { return Ok(None) };
        if !super::controllers::util::is_deleting(&crd) {
            return Ok(None);
        }
        let api_error = |e| ApiError::from_store(e, &rt, name);
        let expected = resource_version(&crd);
        if !has_crd_cleanup_finalizer(&crd) {
            // A CRD already terminating on upgrade may only have a
            // foreground or user finalizer.
            if self.crd_has_instances(&crd).map_err(api_error)? {
                self.store.update(key, mark_crd_for_cleanup(crd), expected).map_err(api_error)?;
            }
            return Ok(None);
        }
        let instances = self.crd_instance_type(&crd).map_err(api_error)?;
        if let Some(instance) = &instances {
            let parent_rv = expected.ok_or_else(|| api_error(StoreError::Conflict))?;
            for child in self.store.keys_of_resource(&instance.group, &instance.plural) {
                let Some(old) = self.store.get(&child) else { continue };
                let child_rv = resource_version(&old);
                let parent = Some((key.clone(), parent_rv));
                match self.delete_object_grace(instance, &child, old, child_rv, None, parent) {
                    Ok(_) | Err(StoreError::NotFound) => {}
                    Err(error) => return Err(ApiError::from_store(error, instance, &child.name)),
                }
            }
            if !self
                .store
                .keys_of_resource(&instance.group, &instance.plural)
                .is_empty()
            {
                set_crd_termination(
                    &mut crd,
                    "True",
                    "InstanceDeletionInProgress",
                    "CustomResource deletion is in progress",
                );
                self.commit_update(&rt, key, crd, expected, None)
                    .map_err(api_error)?;
                return Ok(Some(Duration::from_secs(1)));
            }
        }
        if instances.is_some() {
            set_crd_termination(&mut crd, "False", "InstanceDeletionCompleted", "removed all instances");
        } else {
            set_crd_termination(&mut crd, "False", "OverlappingBuiltInResource", "instances overlap with built-in resources in storage");
        }
        crd["metadata"]["finalizers"]
            .as_array_mut()
            .unwrap()
            .retain(|f| f != CRD_CLEANUP);
        self.commit_update(&rt, key, crd, expected, None)
            .map_err(api_error)?;
        Ok(None)
    }

    /// A running pod is not removed right away: it gets a deletionTimestamp
    /// `grace` seconds ahead, its node stops the containers, then the node
    /// confirms ([`Self::finish_pod_deletion`]). `None` means delete now.
    fn graceful_pod_delete(
        &self,
        key: &ObjectKey,
        old: &Value,
        expected: Option<u64>,
        grace: Option<i64>,
    ) -> Result<Option<Value>, StoreError> {
        let node = old.pointer("/spec/nodeName").and_then(Value::as_str).unwrap_or_default();
        let phase = old.pointer("/status/phase").and_then(Value::as_str).unwrap_or_default();
        let grace = grace
            .or_else(|| old.pointer("/spec/terminationGracePeriodSeconds").and_then(Value::as_i64))
            .unwrap_or(30)
            .max(0);
        let node_ready = !node.is_empty()
            && self.store.get(&ObjectKey::new("", "nodes", "", node)).is_some_and(|n| {
                n.pointer("/status/conditions")
                    .and_then(Value::as_array)
                    .is_some_and(|cs| cs.iter().any(|c| c["type"] == "Ready" && c["status"] == "True"))
            });
        if grace == 0 || !node_ready || matches!(phase, "Succeeded" | "Failed") {
            return Ok(None);
        }
        let current = meta(old).get("deletionGracePeriodSeconds").and_then(Value::as_i64);
        if meta(old).contains_key("deletionTimestamp") && current.is_some_and(|c| c <= grace) {
            return Ok(Some(old.clone()));
        }
        let at = chrono::Utc::now() + chrono::Duration::seconds(grace);
        let mut marked = old.clone();
        marked["metadata"]["deletionTimestamp"] = json!(at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        marked["metadata"]["deletionGracePeriodSeconds"] = json!(grace);
        self.store.update(key.clone(), marked, expected).map(Some)
    }

    /// A stopped Pod can relinquish storage before its object is deleted.
    pub(crate) fn finish_pod_deletion(&self, node: &str, ns: &str, name: &str, uid: &str, csi_released: bool) {
        use super::controllers::{csi, util};
        let key = ObjectKey::new("", "pods", ns, name);
        let rt = self.builtin("", "pods");
        for _ in 0..4 {
            let Some(mut pod) = self.store.get(&key) else { return };
            if meta(&pod).get("uid").and_then(Value::as_str) != Some(uid)
                || pod.pointer("/spec/nodeName").and_then(Value::as_str) != Some(node)
            {
                return;
            }
            let deleting = util::is_deleting(&pod);
            let expected = resource_version(&pod);
            let result = if csi::pod_protected(&pod) {
                if !csi_released || (!deleting && !util::is_terminal(&pod)) {
                    return;
                }
                pod["metadata"]["finalizers"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|f| f != csi::POD_PROTECTION);
                self.commit_update(&rt, key.clone(), pod, expected, None)
            } else if deleting && !has_finalizers(&pod) {
                self.store.delete(&key, expected)
            } else {
                return;
            };
            if !matches!(result, Err(StoreError::Conflict)) {
                return;
            }
        }
    }

    /// Drop the ownerReferences other objects hold to `owner`, so the
    /// garbage collector leaves them alone (`--cascade=orphan`).
    fn orphan_dependents(&self, owner: &Value) {
        let Some(uid) = meta(owner).get("uid").and_then(Value::as_str) else { return };
        let ns = meta(owner).get("namespace").and_then(Value::as_str).unwrap_or_default();
        for (key, mut obj) in self.store.objects_in_namespace(ns) {
            let Some(refs) = obj.pointer_mut("/metadata/ownerReferences").and_then(Value::as_array_mut) else { continue };
            let before = refs.len();
            refs.retain(|r| r.get("uid").and_then(Value::as_str) != Some(uid));
            if refs.len() != before {
                let rv = resource_version(&obj);
                let _ = self.store.update(key, obj, rv);
            }
        }
    }

    /// Store an update; an object that is being deleted and has just lost its
    /// last finalizer is removed instead.
    fn commit_update(
        &self,
        rt: &ResourceType,
        key: ObjectKey,
        new: Value,
        expected: Option<u64>,
        peer: Option<&EventPeerView>,
    ) -> Result<Value, StoreError> {
        match self.update_action(&key, &new, expected)? {
            UpdateAction::Delete => {
                // Finalizers were reconciled with the peer observed while the
                // request was prepared. A newer object conflicts instead of
                // becoming the delete target.
                if event_peer(&key).is_some() {
                    let peer = peer.ok_or(StoreError::Conflict)?;
                    let fence = self.fence_from_view(peer)?;
                    return self.delete_event_fenced(&key, new, expected, &fence);
                }
                let gone = self.store.delete(&key, expected)?;
                self.after_delete(rt, &gone);
                Ok(gone)
            }
            UpdateAction::Write => {
                let (precondition, absent) = self.peer_mutation_guard(None, peer)?;
                let stored = self.commit_guarded(
                    MutationKind::Update,
                    key,
                    Some(new),
                    expected,
                    precondition,
                    absent,
                )?;
                self.after_write(rt, &stored, peer)?;
                Ok(stored)
            }
            UpdateAction::Unchanged(current) => self.confirm_unchanged_event(&key, current, peer),
        }
    }

    /// Ordinary async API updates await etcd directly. The synchronous
    /// controller API uses the same mutation and watches its commit too.
    async fn commit_http_update(
        &self,
        rt: &ResourceType,
        key: ObjectKey,
        new: Value,
        expected: Option<u64>,
        peer: Option<&EventPeerView>,
    ) -> Result<Value, StoreError> {
        let Some(backend) = &self.etcd else {
            return self.commit_update(rt, key.clone(), new, expected, peer);
        };
        let action = self.update_action(&key, &new, expected)?;
        let fence = if matches!(action, UpdateAction::Delete) && event_peer(&key).is_some() {
            Some(self.fence_from_view(peer.ok_or(StoreError::Conflict)?)?)
        } else {
            None
        };
        let (kind, mut object) = match action {
            UpdateAction::Delete => (MutationKind::Delete, None),
            UpdateAction::Write => (MutationKind::Update, Some(new)),
            UpdateAction::Unchanged(current) => return self.confirm_unchanged_event(&key, current, peer),
        };
        if event_peer(&key).is_some() && let Some(object) = &mut object {
            events::strip_provenance(object);
        }
        let mut mutation = Mutation::new(kind, key, object, expected)?;
        if fence.is_none() {
            let (precondition, absent) = self.peer_mutation_guard(None, peer)?;
            mutation.precondition = precondition;
            mutation.absent = absent;
        }
        if let Some(fence) = fence {
            return backend.delete_event(mutation, fence).await;
        }
        let stored = backend.write(mutation).await?;
        if kind == MutationKind::Delete {
            self.after_delete(rt, &stored);
        } else {
            self.after_write(rt, &stored, peer)?;
        }
        Ok(stored)
    }

    fn confirm_unchanged_event(
        &self,
        key: &ObjectKey,
        current: Value,
        peer: Option<&EventPeerView>,
    ) -> Result<Value, StoreError> {
        if let Some(peer) = peer {
            let (own, alternate) = self.store.event_pair(key, &peer.key);
            if own.map(|(rv, _)| rv) != resource_version(&current)
                || alternate.map(|(rv, _)| rv) != peer.revision
            {
                return Err(StoreError::Conflict);
            }
        }
        Ok(current)
    }

    fn validate_crd_finalizer_update(&self, current: &Value, new: &Value) -> Result<(), StoreError> {
        if meta(current).get("deletionTimestamp") != meta(new).get("deletionTimestamp")
            || (super::controllers::util::is_deleting(current)
                && !has_crd_cleanup_finalizer(new)
                && self.crd_has_instances(current)?)
        {
            return Err(StoreError::Conflict);
        }
        Ok(())
    }

    fn validate_cleanup_update(&self, key: &ObjectKey, current: &Value, new: &Value) -> Result<(), StoreError> {
        if key.group == CRD_GROUP && key.resource == CRD_RESOURCE {
            self.validate_crd_finalizer_update(current, new)?;
        }
        if self.etcd.is_none()
            && let Some(peer) = event_peer(key)
        {
            let pending = event_delete_pending(current)
                || self.store.get(&peer).is_some_and(|peer| same_event_identity(current, &peer) && event_delete_pending(&peer));
            if pending && (!event_delete_pending(new) || !same_event_identity(current, new)) {
                return Err(StoreError::Conflict);
            }
        }
        Ok(())
    }

    fn update_action(&self, key: &ObjectKey, new: &Value, expected: Option<u64>) -> Result<UpdateAction, StoreError> {
        let current = self.store.get(key);
        if let Some(current) = current.as_ref() {
            self.validate_cleanup_update(key, current, new)?;
        }
        // Only the namespace deleter can finalize a namespace.
        if !(key.group.is_empty() && key.resource == "namespaces")
            && meta(new).contains_key("deletionTimestamp") && !has_finalizers(new)
        {
            return Ok(UpdateAction::Delete);
        }
        // A write that changes nothing is not a write: no new
        // resourceVersion, no watch event (watchers would react to it).
        if let Some(mut current) = current {
            let expected_ok = expected.is_none_or(|rv| resource_version(&current) == Some(rv));
            if event_peer(key).is_some() {
                events::strip_provenance(&mut current);
            }
            if expected_ok && same_content(&current, new) {
                return Ok(UpdateAction::Unchanged(current));
            }
        }
        Ok(UpdateAction::Write)
    }

    fn scale(
        &self,
        rt: &ResourceType,
        ns: Option<&str>,
        name: &str,
        method: &Method,
        req: &Req,
    ) -> Result<Response<Body>, ApiError> {
        let key = key_for(rt, ns, name);
        // Like GuaranteedUpdate, an unconditional change retries while
        // controllers keep writing the object.
        for attempt in 0..64 {
            let old = self
                .store
                .get(&key)
                .ok_or_else(|| ApiError::from_store(StoreError::NotFound, rt, name))?;
            let current = scale_of(&old);
            let desired = match *method {
                Method::GET => return Ok(json_response(StatusCode::OK, &current)),
                Method::PUT => parse_body(req)?,
                Method::PATCH => {
                    let body: Value = serde_json::from_slice(&req.body)
                        .map_err(|e| ApiError::bad_request(format!("invalid patch: {e}")))?;
                    let mut s = current.clone();
                    if req.content_type.starts_with("application/json-patch+json") {
                        patch::json_patch(&mut s, &body).map_err(|e| ApiError::bad_request(e.to_string()))?;
                    } else {
                        patch::merge_patch(&mut s, &body);
                    }
                    s
                }
                _ => {
                    return Err(ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "MethodNotAllowed", "unsupported verb on scale"));
                }
            };
            let mut new = self.prepare_scale_update(rt, &old, &desired, name)?;
            self.track_fields(rt, Some(&old), &mut new, None, req, Some("scale"));
            if req.dry_run() {
                return Ok(json_response(StatusCode::OK, &scale_of(&new)));
            }
            // A resourceVersion in the request is a precondition; without one
            // the change applies to whatever is current.
            let explicit = desired
                .pointer("/metadata/resourceVersion")
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty() && *method == Method::PUT)
                .and_then(|v| v.parse::<u64>().ok());
            match self.commit_update(
                rt,
                key.clone(),
                new,
                explicit.or(resource_version(&old)),
                None,
            ) {
                Ok(stored) => return Ok(json_response(StatusCode::OK, &scale_of(&stored))),
                Err(StoreError::Conflict) if explicit.is_none() && attempt < 63 => continue,
                Err(e) => return Err(ApiError::from_store(e, rt, name)),
            }
        }
        Err(ApiError::from_store(StoreError::Conflict, rt, name))
    }

    fn prepare_scale_update(&self, rt: &ResourceType, old: &Value, scale: &Value, name: &str) -> Result<Value, ApiError> {
        let replicas = scale.pointer("/spec/replicas").and_then(Value::as_i64)
            .ok_or_else(|| ApiError::bad_request("scale needs spec.replicas"))?;
        let mut updated = old.clone();
        updated["spec"]["replicas"] = json!(replicas);
        Ok(self.prepare_update(rt, old, updated, None, name)?.object)
    }

    /// Apply the autoscaler's decision through the scale subresource,
    /// with the target version the calculation used as a precondition.
    pub(crate) fn update_hpa_scale(&self, plural: &str, old: &Value, replicas: i64) -> Result<(), ApiError> {
        let rt = self.internal_rt("apps", plural)?;
        let name = name_of(old);
        let ns = meta(old).get("namespace").and_then(Value::as_str).unwrap_or_default();
        let expected = resource_version(old).ok_or_else(|| ApiError::from_store(StoreError::Conflict, &rt, &name))?;
        let current = scale_of(old);
        let mut desired = current.clone();
        desired["spec"]["replicas"] = json!(replicas);
        let desired = self.admit_internal(&rt, "UPDATE", ns, &name, Some("scale"), Some(&current), desired)?;
        if desired.pointer("/spec/replicas").and_then(Value::as_i64) != Some(replicas) {
            return Err(ApiError::bad_request("admission changed the autoscaler's replica decision"));
        }
        let mut new = self.prepare_scale_update(&rt, old, &desired, &name)?;
        self.track_fields_as(
            &rt,
            Some(old),
            &mut new,
            None,
            "horizontal-pod-autoscaler",
            Some("scale"),
        );
        self.commit_update(
            &rt,
            key_for(&rt, Some(ns), &name),
            new,
            Some(expected),
            None,
        )
        .map(|_| ())
        .map_err(|e| ApiError::from_store(e, &rt, &name))
    }

    // -----------------------------------------------------------------------
    // Admission-like defaulting and invariants

    fn prepare_create(
        &self,
        rt: &ResourceType,
        ns: Option<&str>,
        obj: &mut Value,
        check_namespace: bool,
    ) -> Result<(), ApiError> {
        if !rt.custom {
            super::fields::drop_typed_nulls(&rt.group, &rt.plural, obj);
        }
        let Some(map) = obj.as_object_mut() else {
            return Err(ApiError::bad_request("the request body must be a JSON object"));
        };
        if let Some(kind) = map.get("kind").and_then(Value::as_str) {
            if kind != rt.kind {
                return Err(ApiError::bad_request(format!(
                    "the kind `{kind}` of the object does not match the expected `{}` for this endpoint",
                    rt.kind
                )));
            }
        }
        map.insert("kind".into(), json!(rt.kind));
        map.insert("apiVersion".into(), json!(rt.api_version()));
        let meta = map.entry("metadata").or_insert_with(|| json!({}));
        let Some(meta) = meta.as_object_mut() else {
            return Err(ApiError::bad_request("metadata must be an object"));
        };
        let mut name = meta.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
        if name.is_empty() {
            match meta.get("generateName").and_then(Value::as_str) {
                Some(base) if !base.is_empty() => {
                    name = format!("{base}{}", random_suffix());
                    meta.insert("name".into(), json!(name));
                }
                _ => return Err(ApiError::invalid(rt, "", "metadata.name: Required value: name or generateName is required")),
            }
        }
        if name.contains('/') || name.contains('%') || name == "." || name == ".." {
            return Err(ApiError::invalid(rt, &name, "metadata.name: Invalid value: may not contain '/' or '%'"));
        }
        if rt.namespaced {
            let ns = ns.ok_or_else(|| ApiError::bad_request("a namespace is required for this resource"))?;
            if let Some(body_ns) = meta.get("namespace").and_then(Value::as_str) {
                if !body_ns.is_empty() && body_ns != ns {
                    return Err(ApiError::bad_request(
                        "the namespace of the provided object does not match the namespace sent on the request",
                    ));
                }
            }
            meta.insert("namespace".into(), json!(ns));
            if check_namespace {
                let ns_key = ObjectKey::new("", "namespaces", "", ns);
                match self.store.get(&ns_key) {
                    None => {
                        return Err(ApiError::new(
                            StatusCode::NOT_FOUND,
                            "NotFound",
                            format!("namespaces \"{ns}\" not found"),
                        ));
                    }
                    Some(n) if n.get("metadata").is_some_and(|m| m.get("deletionTimestamp").is_some()) => {
                        return Err(ApiError::new(
                            StatusCode::FORBIDDEN,
                            "Forbidden",
                            format!("unable to create new content in namespace {ns} because it is being terminated"),
                        ));
                    }
                    Some(_) => {}
                }
            }
        } else {
            meta.remove("namespace");
        }
        meta.insert("uid".into(), json!(random_uid()));
        meta.insert("creationTimestamp".into(), json!(now_rfc3339()));
        for transient in ["resourceVersion", "deletionTimestamp", "deletionGracePeriodSeconds", "managedFields", "selfLink"] {
            meta.remove(transient);
        }
        if rt.has_status {
            meta.insert("generation".into(), json!(1));
            map.remove("status");
        }
        self.default_by_kind(rt, obj, None)?;
        self.enforce_crd_schema(rt, obj, None)?;
        let errs = super::validation::validate(&rt.group, &rt.kind, obj, None);
        if !errs.is_empty() {
            return Err(ApiError::invalid_fields(rt, &name_of(obj), &errs));
        }
        if let (true, Some(ns)) = (rt.namespaced, ns) {
            if let Some(msg) = super::quota::exceeded(&self.store, &rt.group, &rt.plural, ns, obj) {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "Forbidden",
                    format!("{} \"{}\" is forbidden: {msg}", qualified(rt), name_of(obj)),
                ));
            }
        }
        Ok(())
    }

    fn prepare_update(
        &self,
        rt: &ResourceType,
        old: &Value,
        new: Value,
        sub: Option<&str>,
        url_name: &str,
    ) -> Result<PreparedUpdate, ApiError> {
        let ns = meta(old).get("namespace").and_then(Value::as_str);
        let key = key_for(rt, ns, url_name);
        let peer = self.observe_event_peer(&key, old)
            .map_err(|err| ApiError::from_store(err, rt, url_name))?;
        self.prepare_update_with_peer(rt, old, new, sub, url_name, peer)
    }

    fn prepare_update_with_peer(
        &self,
        rt: &ResourceType,
        old: &Value,
        mut new: Value,
        sub: Option<&str>,
        url_name: &str,
        peer: Option<EventPeerView>,
    ) -> Result<PreparedUpdate, ApiError> {
        if !new.is_object() {
            return Err(ApiError::bad_request("the request body must be a JSON object"));
        }
        if !rt.custom {
            super::fields::drop_typed_nulls(&rt.group, &rt.plural, &mut new);
        }
        let body_name = name_of(&new);
        if !body_name.is_empty() && body_name != url_name {
            return Err(ApiError::bad_request(format!(
                "the name of the object ({body_name}) does not match the name on the URL ({url_name})"
            )));
        }
        if sub == Some("ephemeralcontainers") {
            // Only spec.ephemeralContainers changes through this subresource.
            let mut result = old.clone();
            let mut ecs = new.pointer("/spec/ephemeralContainers").cloned().unwrap_or_else(|| json!([]));
            let ns = meta(old).get("namespace").and_then(Value::as_str).unwrap_or_default();
            let namespace = self.store.get(&ObjectKey::new("", "namespaces", "", ns));
            if super::podsecurity::untrusted(namespace.as_ref()) {
                super::podsecurity::harden_ephemeral(&mut ecs);
            }
            defaults::containers(&mut ecs);
            if result.pointer("/spec/ephemeralContainers") != Some(&ecs) {
                result["spec"]["ephemeralContainers"] = ecs;
                let level = super::podsecurity::enforced(namespace.as_ref());
                let violations = super::podsecurity::violations(level, &result);
                if !violations.is_empty() {
                    return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden", format!("pods \"{url_name}\" is forbidden: {}", super::podsecurity::message(level, &violations))));
                }
                let generation = meta(old).get("generation").and_then(Value::as_i64).unwrap_or(1);
                result["metadata"]["generation"] = json!(generation + 1);
            }
            return Ok(PreparedUpdate {
                object: result,
                peer: None,
            });
        }
        if sub == Some("status") {
            let mut result = old.clone();
            // Status writes may change labels and annotations too.
            for field in ["labels", "annotations"] {
                match new.pointer(&format!("/metadata/{field}")) {
                    Some(v) if !v.is_null() => result["metadata"][field] = v.clone(),
                    _ => {
                        if let Some(m) = result.get_mut("metadata").and_then(Value::as_object_mut) {
                            m.remove(field);
                        }
                    }
                }
            }
            match new.get("status") {
                Some(status) => result["status"] = status.clone(),
                None => {
                    if let Some(m) = result.as_object_mut() {
                        m.remove("status");
                    }
                }
            }
            if super::controllers::hpa::api::versioned(rt) && rt.version == "v1" {
                super::controllers::hpa::api::preserve_subresource_annotations(old, &mut result, true);
            }
            self.enforce_crd_schema(rt, &mut result, Some(old))?;
            if rt.group == super::certificates::GROUP && rt.kind == "PodCertificateRequest" {
                let errs = super::certificates::validate_pcr_status(&result, old, chrono::Utc::now().timestamp());
                if !errs.is_empty() {
                    return Err(ApiError::invalid_fields(rt, url_name, &errs));
                }
            }
            return Ok(PreparedUpdate {
                object: result,
                peer: None,
            });
        }
        new["kind"] = json!(rt.kind);
        new["apiVersion"] = json!(rt.api_version());
        if !new.get("metadata").is_some_and(Value::is_object) {
            new["metadata"] = json!({});
        }
        let mut old_meta = meta(old).clone();
        if let Some(view) = &peer && let Some(mirror) = &view.same {
            if !super::controllers::util::is_deleting(old)
                && super::controllers::util::is_deleting(mirror)
            {
                copy_event_deletion_meta(mirror, &mut old_meta);
            }
            // A lagging write keeps the finalizer changes it actually made.
            // Newer peer removals and additions survive a label-only update.
            if view.peer_authoritative {
                carry_event_peer_finalizers(old, mirror, &mut new);
            }
        }
        {
            let m = new["metadata"].as_object_mut().unwrap();
            m.insert("name".into(), json!(url_name));
            for preserved in ["uid", "creationTimestamp", "namespace", "deletionTimestamp", "deletionGracePeriodSeconds"] {
                match old_meta.get(preserved) {
                    Some(v) => m.insert(preserved.into(), v.clone()),
                    None => m.remove(preserved),
                };
            }
            m.remove("resourceVersion");
            m.remove("managedFields");
        }
        if rt.has_status {
            match old.get("status") {
                Some(status) => new["status"] = status.clone(),
                None => {
                    new.as_object_mut().unwrap().remove("status");
                }
            }
            let generation = old_meta.get("generation").and_then(Value::as_i64).unwrap_or(1);
            let hpa = super::controllers::hpa::api::versioned(rt);
            // Binding a pod to its node is not a spec change.
            let comparable = |o: &Value| {
                let mut v = if hpa { spec_part(&super::controllers::hpa::api::canonical(o.clone())) } else { spec_part(o) };
                if is_pods(rt) {
                    if let Some(spec) = v.get_mut("spec").and_then(Value::as_object_mut) {
                        spec.remove("nodeName");
                    }
                }
                v
            };
            if hpa && rt.version == "v1" {
                super::controllers::hpa::api::preserve_subresource_annotations(old, &mut new, false);
            }
            let bumped = if comparable(old) != comparable(&new) { generation + 1 } else { generation };
            new["metadata"]["generation"] = json!(bumped);
        }
        self.default_by_kind(rt, &mut new, Some(old))?;
        self.enforce_crd_schema(rt, &mut new, Some(old))?;
        let mut errs = super::validation::validate(&rt.group, &rt.kind, &new, Some(old));
        if !errs.is_empty() {
            // Ratcheting: what the stored object already got wrong (stored
            // before a check existed) does not block its updates, its
            // controller's status writes among them.
            let before = super::validation::validate(&rt.group, &rt.kind, old, None);
            errs.retain(|e| !before.contains(e));
        }
        if !errs.is_empty() {
            return Err(ApiError::invalid_fields(rt, url_name, &errs));
        }
        Ok(PreparedUpdate { object: new, peer })
    }

    /// A signed token for a service account, optionally bound to an object.
    pub(crate) fn mint_token(
        &self,
        ns: &str,
        sa: &str,
        audiences: Vec<String>,
        expiration: i64,
        bound: Option<BoundObjectRef<'_>>,
    ) -> Result<(String, i64), ApiError> {
        let kubernetes = self.authz.tokens.kubernetes_authentication;
        let rt = self.builtin("", "serviceaccounts");
        let account = self
            .store
            .get(&key_for(&rt, Some(ns), sa))
            .ok_or_else(|| ApiError::from_store(StoreError::NotFound, &rt, sa))?;
        let uid = |o: &Value| meta(o).get("uid").and_then(Value::as_str).unwrap_or_default().to_string();
        let mut binding = super::sa_token::Binding::default();
        if let Some(bound) = bound.filter(|bound| kubernetes || matches!(bound.kind, "Pod" | "Secret")) {
            let (plural, namespace) = match (bound.kind, kubernetes && bound.api_version.contains('/')) {
                ("Pod", false) => ("pods", ns),
                ("Secret", false) => ("secrets", ns),
                ("Node", false) => ("nodes", ""),
                _ => return Err(ApiError::bad_request(format!("cannot bind token to {} {}", bound.api_version, bound.kind))),
            };
            let object = self.store.get(&ObjectKey::new("", plural, namespace, bound.name))
                .ok_or_else(|| ApiError::from_store(StoreError::NotFound, &self.builtin("", plural), bound.name))?;
            let object_uid = uid(&object);
            if kubernetes && bound.uid.is_some_and(|wanted| !wanted.is_empty() && wanted != object_uid) {
                return Err(ApiError::new(StatusCode::CONFLICT, "Conflict", "the UID in the bound object reference does not match the UID in record")
                    .with_details(json!({"name": bound.name, "kind": bound.kind})));
            }
            let reference = (bound.name.to_owned(), object_uid);
            match plural {
                "pods" => {
                    if kubernetes && object.pointer("/spec/serviceAccountName").and_then(Value::as_str) != Some(sa) {
                        return Err(ApiError::bad_request(format!("cannot bind token for serviceaccount {sa:?} to pod running with different serviceaccount name")));
                    }
                    binding.pod = Some(reference);
                    if let Some(node) = object.pointer("/spec/nodeName").and_then(Value::as_str).filter(|node| !node.is_empty()) {
                        if let Some(node_obj) = self.store.get(&ObjectKey::new("", "nodes", "", node)) {
                            binding.node = Some((node.to_owned(), uid(&node_obj)));
                        } else if kubernetes {
                            binding.node = Some((node.to_owned(), String::new()));
                        }
                    }
                }
                "nodes" => binding.node = Some(reference),
                _ => binding.secret = Some(reference),
            }
        }
        let audiences = if audiences.is_empty() {
            super::sa_token::DEFAULT_AUDIENCES.iter().map(|a| a.to_string()).collect()
        } else {
            audiences
        };
        let extend = kubernetes && binding.pod.is_some()
            && expiration == super::sa_token::PROJECTED_TOKEN_LIFETIME
            && audiences.iter().all(|audience| super::sa_token::DEFAULT_AUDIENCES.contains(&audience.as_str()));
        let lifetime = if extend { super::sa_token::EXTENDED_PROJECTED_TOKEN_LIFETIME } else { expiration };
        let mut claims = super::sa_token::claims(ns, sa, &uid(&account), &audiences, lifetime, &binding);
        let refresh_at = claims["iat"].as_i64().unwrap_or_default() + expiration;
        if extend {
            claims["kubernetes.io"]["warnafter"] = json!(refresh_at);
        }
        Ok((self.signer.sign(&claims), refresh_at))
    }

    /// `serviceaccounts/<name>/token` (TokenRequest).
    fn token_request(&self, ns: &str, sa: &str, req: &Req) -> Result<Response<Body>, ApiError> {
        let kubernetes = self.authz.tokens.kubernetes_authentication;
        #[derive(Default, serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Spec<'a> {
            audiences: Option<Vec<String>>,
            expiration_seconds: Option<i64>,
            #[serde(borrow)]
            bound_object_ref: Option<BoundObjectRef<'a>>,
        }
        let mut tr = if !kubernetes && req.body.is_empty() { json!({}) } else { parse_body(req)? };
        if !kubernetes && tr.is_null() {
            tr = json!({});
        }
        if !tr.is_object() {
            return Err(ApiError::bad_request("expected a TokenRequest object"));
        }
        let spec = if kubernetes {
            Option::<Spec<'_>>::deserialize(&tr["spec"])
                .map_err(|e| ApiError::bad_request(format!("invalid TokenRequest spec: {e}")))?
                .unwrap_or_default()
        } else {
            let reference = &tr["spec"]["boundObjectRef"];
            let kind = reference["kind"].as_str().unwrap_or_default();
            Spec {
                audiences: tr["spec"]["audiences"].as_array().map(|audiences| audiences.iter().filter_map(Value::as_str).map(str::to_owned).collect()),
                expiration_seconds: Some(tr["spec"]["expirationSeconds"].as_i64().unwrap_or(3600).max(600)),
                bound_object_ref: (!kind.is_empty()).then_some(BoundObjectRef {
                    api_version: "", kind, name: reference["name"].as_str().unwrap_or_default(), uid: None,
                }),
            }
        };
        let mut audiences = spec.audiences.unwrap_or_default();
        if audiences.is_empty() {
            audiences.extend(super::sa_token::DEFAULT_AUDIENCES.map(str::to_owned));
        }
        let expiration = spec.expiration_seconds.unwrap_or(3600);
        if kubernetes {
            validate_token_request(&tr, ns, sa, expiration)?;
        }
        let now = chrono::Utc::now();
        let (token, refresh_at) = self.mint_token(ns, sa, audiences.clone(), expiration, spec.bound_object_ref)?;
        tr["kind"] = json!("TokenRequest");
        tr["apiVersion"] = json!("authentication.k8s.io/v1");
        if !tr.get("metadata").is_some_and(Value::is_object) {
            tr["metadata"] = json!({});
        }
        tr["metadata"]["name"] = json!(sa);
        tr["metadata"]["namespace"] = json!(ns);
        tr["metadata"]["creationTimestamp"] = if kubernetes { json!(now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)) } else { Value::Null };
        tr["spec"]["audiences"] = json!(audiences);
        tr["spec"]["expirationSeconds"] = json!(expiration);
        let expires_at = if kubernetes { refresh_at.min(now.timestamp() + expiration) } else { refresh_at };
        let at = chrono::DateTime::from_timestamp(expires_at, 0).unwrap_or_default();
        tr["status"] = json!({"token": token, "expirationTimestamp": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)});
        Ok(json_response(StatusCode::CREATED, &tr))
    }

    fn review_legacy_token(&self, spec: &Value) -> Value {
        let token = spec["token"].as_str().unwrap_or_default();
        let wanted: Vec<&str> = spec["audiences"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        match self.authenticate_service_account(token, &wanted) {
            Ok(identity) => json!({"authenticated": true, "user": identity.user, "audiences": identity.audiences}),
            Err(error) => json!({"authenticated": false, "user": {}, "error": error}),
        }
    }

    async fn review_token(&self, spec: &Value) -> Result<Value, ApiError> {
        let token = spec["token"].as_str().filter(|token| !token.is_empty())
            .ok_or_else(|| ApiError::bad_request("token is required for TokenReview in authentication"))?;
        let wanted = Option::<Vec<&str>>::deserialize(&spec["audiences"]).map_err(|e| ApiError::bad_request(format!("invalid TokenReview audiences: {e}")))?.unwrap_or_default();
        let wanted = if wanted.is_empty() { &super::sa_token::DEFAULT_AUDIENCES[..] } else { wanted.as_slice() };
        // Upstream reviews a synthetic request bearing only this credential.
        let header = format!("Bearer {token}");
        let Some(token) = super::authn::bearer_token(&header) else {
            return Ok(json!({"user": {}}));
        };
        match super::authn::authenticate_bearer(self, token, wanted, None).await {
            Ok(identity) => Ok(json!({"authenticated": true, "user": identity.user, "audiences": identity.audiences})),
            Err(error) => Ok(json!({"user": {}, "error": error})),
        }
    }

    pub(crate) fn authenticate_service_account(&self, token: &str, wanted: &[&str]) -> Result<super::token_auth::AuthenticatedToken, String> {
        let kubernetes = self.authz.tokens.kubernetes_authentication;
        let claims = self.signer.verify(token, kubernetes).ok_or("invalid bearer token")?;
        let s = |p: &str| claims.pointer(p).and_then(Value::as_str).unwrap_or_default();
        let ns = s("/kubernetes.io/namespace");
        let token_aud: Vec<&str> = claims["aud"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let audiences = if !kubernetes && wanted.is_empty() {
            token_aud.iter().map(|audience| (*audience).to_owned()).collect()
        } else {
            super::token_auth::audience_intersection(&token_aud, wanted)
        };
        if kubernetes && audiences.is_empty() {
            return Err("token is not valid for the requested audiences".into());
        }
        let invalid_if_deleted_before = chrono::Utc::now() - chrono::Duration::seconds(super::sa_token::VALIDATION_LEEWAY);
        let valid = |plural, namespace, reference: &Value| {
            let Some(name) = reference["name"].as_str() else { return false };
            let Some(uid) = reference["uid"].as_str() else { return false };
            self.store.get(&ObjectKey::new("", plural, namespace, name)).is_some_and(|object| {
                meta(&object).get("uid").and_then(Value::as_str) == Some(uid)
                    && (!kubernetes || meta(&object).get("deletionTimestamp").and_then(Value::as_str)
                        .and_then(|timestamp| chrono::DateTime::parse_from_rfc3339(timestamp).ok())
                        .is_none_or(|timestamp| timestamp >= invalid_if_deleted_before))
            })
        };
        let binding = &claims["kubernetes.io"];
        let pod_bound = !binding["pod"].is_null();
        if !valid("serviceaccounts", ns, &binding["serviceaccount"]) {
            return Err("service account token has been invalidated".into());
        }
        if pod_bound && !valid("pods", ns, &binding["pod"]) {
            return Err(if kubernetes { "service account token has been invalidated" } else { "service account token has been invalidated: pod no longer exists" }.into());
        }
        if kubernetes && ((!binding["secret"].is_null() && !valid("secrets", ns, &binding["secret"]))
            // For a Pod-bound token the node claim is informational.
            || (!pod_bound && !binding["node"].is_null() && !valid("nodes", "", &binding["node"])))
        {
            return Err("service account token has been invalidated".into());
        }
        if audiences.is_empty() {
            return Err("token audiences is invalid for the target audiences".into());
        }
        let user = super::rbac::UserInfo::from_json(&super::sa_token::user_of(&claims));
        Ok(super::token_auth::AuthenticatedToken { user, audiences })
    }

    pub(crate) fn openid_jwks(&self) -> Value {
        self.signer.jwks()
    }

    /// Custom resources lose fields their schema does not declare (also
    /// those mutating webhooks added) before they are stored.
    fn prune_custom(&self, rt: &ResourceType, obj: &mut Value) {
        if let Some(schema) = self.crd_schema(rt) {
            super::fields::prune(obj, &schema);
        }
    }

    /// Eviction: refuse when a PodDisruptionBudget covering the pod allows
    /// no more disruptions; otherwise use one of its allowed disruptions.
    fn check_disruption_budgets(&self, ns: &str, pod: &Value) -> Result<(), ApiError> {
        if matches!(pod.pointer("/status/phase").and_then(Value::as_str), Some("Succeeded" | "Failed")) {
            return Ok(());
        }
        let (pdbs, _) = self.store.list("policy", "poddisruptionbudgets", Some(ns));
        let too_many = |msg: String| ApiError::new(StatusCode::TOO_MANY_REQUESTS, "TooManyRequests", msg);
        for pdb in pdbs {
            let Some(sel) = LabelSelector::from_object(pdb.pointer("/spec/selector")) else { continue };
            if sel.is_empty() || !sel.matches(pod) {
                continue;
            }
            let observed = pdb.pointer("/status/observedGeneration").and_then(Value::as_i64);
            let generation = pdb.pointer("/metadata/generation").and_then(Value::as_i64).unwrap_or(1);
            if observed.is_none_or(|o| o < generation) {
                return Err(too_many("Cannot evict pod as it would violate the pod's disruption budget. The disruption budget is still being processed by the server.".into()));
            }
            let allowed = pdb.pointer("/status/disruptionsAllowed").and_then(Value::as_i64).unwrap_or(0);
            let ready = pod.pointer("/status/conditions").and_then(Value::as_array).is_some_and(|cs| cs.iter().any(|c| c["type"] == "Ready" && c["status"] == "True"));
            let healthy_enough = pdb.pointer("/status/currentHealthy").and_then(Value::as_i64).unwrap_or(0)
                >= pdb.pointer("/status/desiredHealthy").and_then(Value::as_i64).unwrap_or(0);
            if !ready && healthy_enough {
                continue;
            }
            if allowed <= 0 {
                return Err(disruption_error(format!(
                    "Cannot evict pod as it would violate the pod's disruption budget. The disruption budget {} needs {} healthy pods and has {} currently",
                    name_of(&pdb),
                    pdb.pointer("/status/desiredHealthy").and_then(Value::as_i64).unwrap_or(0),
                    pdb.pointer("/status/currentHealthy").and_then(Value::as_i64).unwrap_or(0)
                )));
            }
            let mut updated = pdb.clone();
            updated["status"]["disruptionsAllowed"] = json!(allowed - 1);
            if !updated["status"].get("disruptedPods").is_some_and(Value::is_object) {
                updated["status"]["disruptedPods"] = json!({});
            }
            updated["status"]["disruptedPods"][name_of(pod)] = json!(now_rfc3339());
            self.update_status("policy", "poddisruptionbudgets", updated)?;
        }
        Ok(())
    }

    /// The structural schema of a custom resource's version.
    /// A custom resource's CRD, shared from the cache while unchanged.
    fn crd(&self, rt: &ResourceType) -> Option<Arc<Value>> {
        self.cached_crd(rt, |c| c.crd.clone())
    }

    fn crd_schema(&self, rt: &ResourceType) -> Option<Arc<Value>> {
        self.cached_crd(rt, |c| {
            let crd = c.crd.clone();
            c.schemas
                .entry(rt.version.clone())
                .or_insert_with(|| {
                    crd.pointer("/spec/versions")?
                        .as_array()?
                        .iter()
                        .find(|v| v.get("name").and_then(Value::as_str) == Some(rt.version.as_str()))?
                        .pointer("/schema/openAPIV3Schema")
                        .filter(|s| s.is_object())
                        .map(|s| Arc::new(s.clone()))
                })
                .clone()
        })
        .flatten()
    }

    fn cached_crd<T>(&self, rt: &ResourceType, f: impl FnOnce(&mut CachedCrd) -> T) -> Option<T> {
        if !rt.custom {
            return None;
        }
        let name = format!("{}.{}", rt.plural, rt.group);
        let key = crd_key(rt);
        let Some(rv) = self.store.resource_version_of(&key) else {
            self.crd_cache.lock().unwrap().remove(&name);
            return None;
        };
        let mut cache = self.crd_cache.lock().unwrap();
        if cache.get(&name).is_none_or(|c| c.rv != rv) {
            let crd = self.store.get(&key)?;
            let rv = resource_version(&crd).unwrap_or(rv);
            cache.insert(name.clone(), CachedCrd { rv, crd: Arc::new(crd), schemas: HashMap::new() });
        }
        cache.get_mut(&name).map(f)
    }

    /// The manager of a non-apply write: `?fieldManager=`, else the client's
    /// user agent up to the first '/'.
    fn manager_of(req: &Req) -> String {
        if let Some(m) = req.q("fieldManager") {
            return m.to_string();
        }
        let ua = req.headers.get(hyper::header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let name = ua.split('/').next().unwrap_or_default();
        name.chars().take(128).collect()
    }

    /// Record the fields a write (create, update, non-apply patch) changes
    /// in `new`'s managedFields. `incoming` is the managedFields the request
    /// itself carried: `[{}]` clears them, other non-empty values replace
    /// the stored ones as the starting point.
    fn track_fields(&self, rt: &ResourceType, old: Option<&Value>, new: &mut Value, incoming: Option<Value>, req: &Req, sub: Option<&str>) {
        self.track_fields_as(rt, old, new, incoming, &Self::manager_of(req), sub);
    }

    /// [`Self::track_fields`] for a named manager (the in-process
    /// controllers write as `kube-controller-manager`).
    fn track_fields_as(&self, rt: &ResourceType, old: Option<&Value>, new: &mut Value, incoming: Option<Value>, manager: &str, sub: Option<&str>) {
        let base = match incoming.as_ref().and_then(Value::as_array) {
            Some(list) if list.len() == 1 && list[0].as_object().is_some_and(|m| m.is_empty()) => {
                if let Some(m) = new.get_mut("metadata").and_then(Value::as_object_mut) {
                    m.remove("managedFields");
                }
                return;
            }
            Some(list) if !list.is_empty() => super::managed::decode(&json!({"metadata": {"managedFields": list}})),
            _ => old.map(super::managed::decode).unwrap_or_default(),
        };
        let schema = self.crd_schema(rt);
        let ty = match &schema {
            Some(s) => super::managed::Ty::CrdRoot(s),
            None if rt.custom => super::managed::Ty::Deduced,
            None => super::managed::Ty::BuiltinRoot,
        };
        let now = now_rfc3339();
        let api_version = rt.api_version();
        let request = super::managed::Request {
            manager,
            api_version: &api_version,
            scope: super::managed::Scope { subresource: sub.unwrap_or_default(), has_status: rt.has_status },
            now: &now,
        };
        let empty = json!({});
        let mut stripped_old = old.cloned().unwrap_or_else(|| empty.clone());
        let mut stripped_new = new.clone();
        for v in [&mut stripped_old, &mut stripped_new] {
            if let Some(m) = v.get_mut("metadata").and_then(Value::as_object_mut) {
                m.remove("managedFields");
            }
        }
        let entries = super::managed::update(&stripped_old, &stripped_new, base, &request, ty);
        set_managed_fields(new, entries);
    }

    /// Server-side apply: merge `config` into `live` (`None` creates) with
    /// field ownership; 409 on conflicts unless `?force=true`.
    fn apply_config(&self, rt: &ResourceType, live: Option<&Value>, config: &Value, req: &Req, sub: Option<&str>) -> Result<(Value, Vec<super::managed::Entry>), ApiError> {
        let Some(manager) = req.q("fieldManager") else {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Invalid",
                "PatchOptions.meta.k8s.io \"\" is invalid: fieldManager: Required value: is required for apply patch",
            ));
        };
        if config.pointer("/metadata/managedFields").is_some_and(|m| !m.is_null()) {
            return Err(ApiError::bad_request("metadata.managedFields must be nil"));
        }
        let schema = self.crd_schema(rt);
        let ty = match &schema {
            Some(s) => super::managed::Ty::CrdRoot(s),
            None if rt.custom => super::managed::Ty::Deduced,
            None => super::managed::Ty::BuiltinRoot,
        };
        let now = now_rfc3339();
        let api_version = rt.api_version();
        let request = super::managed::Request {
            manager,
            api_version: &api_version,
            scope: super::managed::Scope { subresource: sub.unwrap_or_default(), has_status: rt.has_status },
            now: &now,
        };
        let base = live.map(super::managed::decode).unwrap_or_default();
        let mut live = live.cloned();
        if let Some(m) = live.as_mut().and_then(|l| l.get_mut("metadata")).and_then(Value::as_object_mut) {
            m.remove("managedFields");
        }
        let force = req.q("force") == Some("true");
        let mut result = super::managed::apply(live.as_ref(), config, base.clone(), &request, force, ty);
        // Moving from client-side to server-side apply: conflicts only with
        // kubectl-client-side-apply over fields its last-applied
        // configuration set are not conflicts (the API server's
        // lastAppliedManager).
        if let Err(super::managed::ApplyError::Conflicts(c)) = &result {
            let last_applied = live
                .as_ref()
                .and_then(|l| l.pointer("/metadata/annotations/kubectl.kubernetes.io~1last-applied-configuration"))
                .and_then(Value::as_str)
                .and_then(|s| serde_json::from_str::<Value>(s).ok());
            if let Some(last) = last_applied.and_then(|l| super::managed::to_set(&l, ty).ok()) {
                let owned = last.paths().into_iter().map(|p| super::managed::path_string(&p)).collect::<Vec<_>>();
                let only_csa = c.0.iter().all(|(m, p)| m.starts_with("\"kubectl-client-side-apply\" using") && owned.contains(p));
                if only_csa {
                    result = super::managed::apply(live.as_ref(), config, base, &request, true, ty);
                }
            }
        }
        result.map_err(|e| match e {
            super::managed::ApplyError::Invalid(msg) => ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "Invalid", msg),
            super::managed::ApplyError::Conflicts(c) => {
                let mut err = ApiError::new(StatusCode::CONFLICT, "Conflict", c.message());
                err.details = Some(json!({"causes": c.causes()}));
                err
            }
        })
    }

    /// Custom resources: drop fields the schema does not declare, fill in
    /// defaults, drop nulls the schema does not allow, then validate the
    /// values and the `x-kubernetes-validations` rules (transition rules
    /// and ratcheting against `old` on updates).
    fn enforce_crd_schema(&self, rt: &ResourceType, obj: &mut Value, old: Option<&Value>) -> Result<(), ApiError> {
        let Some(schema) = self.crd_schema(rt) else { return Ok(()) };
        super::fields::prune(obj, &schema);
        super::fields::apply_defaults(obj, &schema);
        super::crd_schema::prune_nulls(obj, &schema);
        let errs = super::crd_schema::validate(obj, old, &schema);
        if !errs.is_empty() {
            return Err(ApiError::invalid_fields(rt, &name_of(obj), &errs));
        }
        Ok(())
    }

    /// `fieldValidation=Strict`: reject duplicate fields in the body and
    /// fields the type does not have.
    fn strict_fields(&self, rt: &ResourceType, req: &Req, obj: &Value, apply: bool) -> Result<(), ApiError> {
        if req.q("fieldValidation") != Some("Strict") || protobuf::is_protobuf(&req.body) {
            return Ok(());
        }
        let yaml = apply || req.content_type.contains("yaml");
        if yaml {
            let dups = super::fields::yaml_duplicates(&req.body);
            if !dups.is_empty() {
                return Err(ApiError::bad_request(format!("error decoding YAML: yaml: unmarshal errors:\n  {}", dups.join("\n  "))));
            }
        }
        let unknown = match self.crd_schema(rt) {
            Some(schema) => super::fields::unknown_by_schema(obj, &schema),
            None if rt.custom => Vec::new(),
            None => protobuf::unknown_fields(&rt.api_version(), &rt.kind, obj).unwrap_or_default(),
        };
        if apply {
            if !unknown.is_empty() {
                let errs: Vec<String> = unknown.iter().map(|p| format!(".{p}: field not declared in schema")).collect();
                return Err(ApiError::bad_request(format!("failed to create typed patch object: {}", errs.join(", "))));
            }
            return Ok(());
        }
        let mut errs: Vec<String> = unknown.iter().map(|p| format!("unknown field \"{p}\"")).collect();
        if !yaml {
            errs.extend(super::fields::json_duplicates(&req.body).iter().map(|p| format!("duplicate field \"{p}\"")));
        }
        if !errs.is_empty() {
            return Err(ApiError::bad_request(format!("strict decoding error: {}", errs.join(", "))));
        }
        Ok(())
    }

    /// Admission for a new pod: RuntimeClass (must exist; adds its overhead
    /// and scheduling constraints) and LimitRanger.
    fn admit_pod(&self, rt: &ResourceType, ns: &str, pod: &mut Value) -> Result<(), ApiError> {
        let name = name_of(pod);
        let forbidden = |msg: String| {
            ApiError::new(StatusCode::FORBIDDEN, "Forbidden", format!("pods \"{name}\" is forbidden: {msg}"))
        };
        let class = pod.pointer("/spec/runtimeClassName").and_then(Value::as_str).unwrap_or_default().to_string();
        if !class.is_empty() {
            let Some(rc) = self.store.get(&ObjectKey::new("node.k8s.io", "runtimeclasses", "", &class)) else {
                return Err(forbidden(format!("pod rejected: RuntimeClass \"{class}\" not found")));
            };
            if let Some(fixed) = rc.pointer("/overhead/podFixed") {
                if pod.pointer("/spec/overhead").is_some_and(|o| o != fixed) {
                    return Err(forbidden("pod rejected: Pod's Overhead doesn't match RuntimeClass's defined Overhead".into()));
                }
                pod["spec"]["overhead"] = fixed.clone();
            }
            if let Some(sel) = rc.pointer("/scheduling/nodeSelector").and_then(Value::as_object) {
                let spec = pod["spec"].as_object_mut().unwrap();
                let ns_sel = spec.entry("nodeSelector").or_insert_with(|| json!({}));
                for (k, v) in sel {
                    if ns_sel.get(k).is_some_and(|cur| cur != v) {
                        return Err(forbidden(format!("conflict: runtimeClass.scheduling.nodeSelector[{k}] = {v}; pod.spec.nodeSelector[{k}] = {}", ns_sel[k])));
                    }
                    ns_sel[k] = v.clone();
                }
            }
            if let Some(tols) = rc.pointer("/scheduling/tolerations").and_then(Value::as_array) {
                let list = pod["spec"].as_object_mut().unwrap().entry("tolerations").or_insert_with(|| json!([]));
                if let Some(list) = list.as_array_mut() {
                    for t in tols {
                        if !list.contains(t) {
                            list.push(t.clone());
                        }
                    }
                }
            }
        }
        // Priority: the PriorityClass's value (or the global default's).
        let class_name = pod.pointer("/spec/priorityClassName").and_then(Value::as_str).unwrap_or_default().to_string();
        let class = if class_name.is_empty() {
            self.store.list("scheduling.k8s.io", "priorityclasses", None).0.into_iter().find(|c| c.get("globalDefault") == Some(&json!(true)))
        } else {
            Some(
                self.store
                    .get(&ObjectKey::new("scheduling.k8s.io", "priorityclasses", "", &class_name))
                    .ok_or_else(|| forbidden(format!("no PriorityClass with name {class_name} was found")))?,
            )
        };
        if let Some(class) = class {
            pod["spec"]["priority"] = class.get("value").cloned().unwrap_or(json!(0));
            pod["spec"]["priorityClassName"] = json!(name_of(&class));
            if let Some(p) = class.get("preemptionPolicy") {
                pod["spec"]["preemptionPolicy"] = p.clone();
            }
        }
        let (ranges, _) = self.store.list("", "limitranges", Some(ns));
        let errs = super::validation::apply_limit_ranges(pod, &ranges);
        if !errs.is_empty() {
            return Err(forbidden(super::validation::join(&errs)));
        }
        let namespace = self.store.get(&ObjectKey::new("", "namespaces", "", ns));
        if super::podsecurity::untrusted(namespace.as_ref()) {
            super::podsecurity::default_resources(pod);
        }
        let level = super::podsecurity::enforced(namespace.as_ref());
        let violations = super::podsecurity::violations(level, pod);
        if !violations.is_empty() {
            return Err(forbidden(super::podsecurity::message(level, &violations)));
        }
        if let Some(spec) = pod.get("spec").and_then(Value::as_object) {
            let qos = defaults::qos_class(spec);
            pod["status"]["qosClass"] = json!(qos);
        }
        let _ = rt;
        Ok(())
    }

    /// Per-kind defaults the real apiserver applies (a small subset).
    fn default_by_kind(&self, rt: &ResourceType, obj: &mut Value, old: Option<&Value>) -> Result<(), ApiError> {
        let name = name_of(obj);
        match (rt.group.as_str(), rt.kind.as_str()) {
            ("", "Namespace") => {
                if !obj["metadata"].get("labels").is_some_and(Value::is_object) {
                    obj["metadata"]["labels"] = json!({});
                }
                obj["metadata"]["labels"]["kubernetes.io/metadata.name"] = json!(name);
                if let Some(msg) = super::podsecurity::invalid_namespace_label(obj) {
                    return Err(ApiError::invalid_fields(rt, &name, &[msg]));
                }
                if old.is_none() {
                    obj["spec"]["finalizers"] = json!(["kubernetes"]);
                    obj["status"] = json!({"phase": "Active"});
                }
            }
            ("", "Secret") => {
                if let Some(Value::Object(string_data)) = obj.as_object_mut().and_then(|m| m.remove("stringData")) {
                    let data = obj
                        .as_object_mut()
                        .unwrap()
                        .entry("data")
                        .or_insert_with(|| json!({}));
                    for (k, v) in string_data {
                        let raw = v.as_str().unwrap_or_default();
                        data[k] = json!(base64::engine::general_purpose::STANDARD.encode(raw));
                    }
                }
                if obj.get("type").and_then(Value::as_str).unwrap_or_default().is_empty() {
                    obj["type"] = json!("Opaque");
                }
            }
            ("", "Service") => self.default_service(obj, old),
            ("autoscaling", "HorizontalPodAutoscaler") => super::controllers::hpa::api::defaults(obj),
            (super::certificates::GROUP, "PodCertificateRequest") if old.is_none() => super::certificates::default_pcr(obj),
            ("", "Node") => {
                // The API server stamps when a NoExecute taint was added.
                let old_taints: Vec<Value> = old.and_then(|o| o.pointer("/spec/taints")).and_then(Value::as_array).cloned().unwrap_or_default();
                if let Some(taints) = obj.pointer_mut("/spec/taints").and_then(Value::as_array_mut) {
                    for t in taints.iter_mut().filter(|t| t.get("effect").and_then(Value::as_str) == Some("NoExecute")) {
                        if t.get("timeAdded").is_some_and(|v| !v.is_null()) {
                            continue;
                        }
                        let same = |o: &Value| o.get("key") == t.get("key") && o.get("value") == t.get("value") && o.get("effect") == t.get("effect");
                        let added = old_taints.iter().find(|o| same(o)).and_then(|o| o.get("timeAdded").cloned()).unwrap_or_else(|| json!(now_rfc3339()));
                        t["timeAdded"] = added;
                    }
                }
            }
            ("", "Pod") => {
                if old.is_none() {
                    let ns = meta(obj).get("namespace").and_then(Value::as_str).unwrap_or_default().to_string();
                    let sa_name = obj
                        .pointer("/spec/serviceAccountName")
                        .or_else(|| obj.pointer("/spec/serviceAccount"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("default")
                        .to_string();
                    let sa = self.store.get(&ObjectKey::new("", "serviceaccounts", &ns, &sa_name));
                    let namespace = self.store.get(&ObjectKey::new("", "namespaces", "", &ns));
                    if super::podsecurity::untrusted(namespace.as_ref()) {
                        super::podsecurity::harden(obj, namespace.as_ref());
                    } else if let Some(a) = obj.pointer_mut("/metadata/annotations").and_then(Value::as_object_mut) {
                        a.remove(super::podsecurity::ISOLATION);
                    }
                    defaults::pod_on_create(obj, sa.as_ref(), &random_suffix(), (self.lifecycle.not_ready_toleration_secs, self.lifecycle.unreachable_toleration_secs));
                    self.admit_pod(rt, &ns, obj)?;
                } else if let Some(old) = old {
                    super::podsecurity::keep_annotations(obj, old);
                }
            }
            ("", "PersistentVolumeClaim") => {
                defaults::pvc(obj, old);
                if old.is_none() && obj.pointer("/spec/storageClassName").is_none_or(Value::is_null) {
                    let classes = self.store.list("storage.k8s.io", "storageclasses", None).0;
                    let default = classes.iter().filter(|class| {
                        ["storageclass.kubernetes.io~1is-default-class", "storageclass.beta.kubernetes.io~1is-default-class"]
                            .iter().any(|key| class.pointer(&format!("/metadata/annotations/{key}")).and_then(Value::as_str) == Some("true"))
                    }).max_by(|left, right| {
                        left.pointer("/metadata/creationTimestamp").and_then(Value::as_str)
                            .cmp(&right.pointer("/metadata/creationTimestamp").and_then(Value::as_str))
                            .then_with(|| name_of(right).cmp(&name_of(left)))
                    });
                    if let Some(class) = default {
                        obj["spec"]["storageClassName"] = json!(name_of(class));
                    }
                }
            }
            ("", "PersistentVolume") if old.is_none() => {
                if obj.pointer("/status/phase").is_none() {
                    obj["status"] = json!({"phase": if obj.pointer("/spec/claimRef").is_some() { "Bound" } else { "Available" }});
                }
            }
            ("batch", "Job") => {
                defaults::job(obj, old);
                defaults::job_pod_template(obj, "/spec/template");
            }
            ("batch", "CronJob") => {
                defaults::cronjob(obj);
                defaults::job_pod_template(obj, "/spec/jobTemplate/spec/template");
            }
            ("apps", "DaemonSet") => {
                defaults::daemonset(obj);
                defaults::pod_template(obj, "/spec/template");
            }
            ("apps", "Deployment") => {
                defaults::pod_template(obj, "/spec/template");
                let spec = obj.as_object_mut().unwrap().entry("spec").or_insert_with(|| json!({}));
                if spec.get("replicas").is_none() {
                    spec["replicas"] = json!(1);
                }
                // As SetDefaults_Deployment: a RollingUpdate strategy always
                // has both bounds (Helm's readiness check dereferences them).
                if !spec.get("strategy").is_some_and(Value::is_object) {
                    spec["strategy"] = json!({});
                }
                let strategy = &mut spec["strategy"];
                if strategy.get("type").and_then(Value::as_str).is_none_or(str::is_empty) {
                    strategy["type"] = json!("RollingUpdate");
                }
                if strategy["type"] == "RollingUpdate" {
                    if !strategy.get("rollingUpdate").is_some_and(Value::is_object) {
                        strategy["rollingUpdate"] = json!({});
                    }
                    for key in ["maxSurge", "maxUnavailable"] {
                        if strategy["rollingUpdate"].get(key).is_none_or(Value::is_null) {
                            strategy["rollingUpdate"][key] = json!("25%");
                        }
                    }
                }
                if spec.get("revisionHistoryLimit").is_none() {
                    spec["revisionHistoryLimit"] = json!(10);
                }
                if spec.get("progressDeadlineSeconds").is_none() {
                    spec["progressDeadlineSeconds"] = json!(600);
                }
            }
            ("apps", "StatefulSet") => {
                defaults::statefulset(obj);
                defaults::pod_template(obj, "/spec/template");
            }
            ("", "ReplicationController") => {
                defaults::pod_template(obj, "/spec/template");
                let spec = obj.as_object_mut().unwrap().entry("spec").or_insert_with(|| json!({}));
                if spec.get("replicas").is_none() {
                    spec["replicas"] = json!(1);
                }
                let labels = spec.pointer("/template/metadata/labels").cloned();
                if spec.get("selector").is_none_or(|s| s.as_object().is_none_or(|m| m.is_empty())) {
                    if let Some(labels) = labels {
                        spec["selector"] = labels;
                    }
                }
            }
            ("apps", "ReplicaSet") => {
                defaults::pod_template(obj, "/spec/template");
                let spec = obj.as_object_mut().unwrap().entry("spec").or_insert_with(|| json!({}));
                if spec.get("replicas").is_none() {
                    spec["replicas"] = json!(1);
                }
            }
            ("apiextensions.k8s.io", "CustomResourceDefinition") => {
                let types = super::registry::crd_types(obj).map_err(|e| ApiError::invalid(rt, &name, e.to_string()))?;
                if !obj.pointer("/spec/conversion").is_some_and(Value::is_object) {
                    obj["spec"]["conversion"] = json!({"strategy": "None"});
                }
                let expected = format!("{}.{}", types[0].plural, types[0].group);
                if name != expected {
                    return Err(ApiError::invalid(
                        rt,
                        &name,
                        format!("metadata.name: Invalid value: must be spec.names.plural+\".\"+spec.group ({expected})"),
                    ));
                }
                let errs = super::crd_schema::validate_crd(obj, old);
                if !errs.is_empty() {
                    return Err(ApiError::invalid_fields(rt, &name, &errs));
                }
                let versions: Vec<Value> = obj.pointer("/spec/versions").and_then(Value::as_array).cloned().unwrap_or_default();
                let storage: Vec<&str> = versions
                    .iter()
                    .filter(|v| v.get("storage").and_then(Value::as_bool) == Some(true))
                    .filter_map(|v| v.get("name").and_then(Value::as_str))
                    .collect();
                if storage.len() != 1 {
                    return Err(ApiError::invalid_fields(
                        rt,
                        &name,
                        &[format!("spec.versions: Invalid value: {}: must have exactly one version marked as storage version", serde_json::to_string(&versions).unwrap_or_default())],
                    ));
                }
                // storedVersions lists every version objects may still be
                // stored in: it only grows here, and shrinks only through
                // status updates (after a storage migration).
                let mut stored: Vec<Value> = old
                    .and_then(|o| o.pointer("/status/storedVersions"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if !stored.iter().any(|v| v == storage[0]) {
                    stored.push(json!(storage[0]));
                }
                let names: Vec<&str> = versions.iter().filter_map(|v| v.get("name").and_then(Value::as_str)).collect();
                let missing: Vec<String> = stored
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|v| !names.contains(v))
                    .map(|v| {
                        format!(
                            "status.storedVersions[{}]: Invalid value: \"{v}\": missing from spec.versions; {v} was previously a storage version, and must remain in spec.versions until a storage migration ensures no data remains persisted in {v} and removes {v} from status.storedVersions",
                            stored.iter().position(|s| s == v).unwrap_or(0)
                        )
                    })
                    .collect();
                if !missing.is_empty() {
                    return Err(ApiError::invalid_fields(rt, &name, &missing));
                }
                let now = now_rfc3339();
                let conditions = old.and_then(|o| o.pointer("/status/conditions")).cloned().unwrap_or_else(|| {
                    json!([
                        {"type": "NamesAccepted", "status": "True", "reason": "NoConflicts", "message": "no conflicts found", "lastTransitionTime": now},
                        {"type": "Established", "status": "True", "reason": "InitialNamesAccepted", "message": "the initial names have been accepted", "lastTransitionTime": now},
                    ])
                });
                obj["status"] = json!({
                    "acceptedNames": obj["spec"]["names"].clone(),
                    "storedVersions": stored,
                    "conditions": conditions,
                });
            }
            _ => {}
        }
        Ok(())
    }

    fn default_service(&self, obj: &mut Value, old: Option<&Value>) {
        let spec = obj.as_object_mut().unwrap().entry("spec").or_insert_with(|| json!({}));
        if spec.get("type").and_then(Value::as_str).unwrap_or_default().is_empty() {
            spec["type"] = json!("ClusterIP");
        }
        let svc_type = spec["type"].as_str().unwrap_or("ClusterIP").to_string();
        if let Some(ports) = spec.get_mut("ports").and_then(Value::as_array_mut) {
            for port in ports {
                if port.get("protocol").is_none() {
                    port["protocol"] = json!("TCP");
                }
                // Unset, 0 or "" (protobuf clients always send one) means the port.
                if port.get("targetPort").is_none_or(|t| *t == json!(0) || *t == json!("")) {
                    port["targetPort"] = port.get("port").cloned().unwrap_or(Value::Null);
                }
            }
        }
        // Fields the new type does not use go (dropTypeDependentFields).
        if svc_type != "NodePort" && svc_type != "LoadBalancer" {
            if let Some(ports) = spec.get_mut("ports").and_then(Value::as_array_mut) {
                for port in ports {
                    if let Some(m) = port.as_object_mut() {
                        m.remove("nodePort");
                    }
                }
            }
            if let Some(m) = spec.as_object_mut() {
                m.remove("healthCheckNodePort");
            }
        }
        if svc_type == "ExternalName" {
            if let Some(m) = spec.as_object_mut() {
                for f in ["clusterIP", "clusterIPs", "ipFamilies", "ipFamilyPolicy"] {
                    m.remove(f);
                }
            }
            return;
        }
        // Keep the allocated ClusterIP across updates that omit it.
        let old_ip = old.and_then(|o| o.pointer("/spec/clusterIP")).cloned();
        let current = spec.get("clusterIP").and_then(Value::as_str).unwrap_or_default().to_string();
        if current.is_empty() {
            let ip = match old_ip {
                Some(Value::String(ip)) if !ip.is_empty() => ip,
                _ => self.allocate_cluster_ip(),
            };
            spec["clusterIP"] = json!(ip);
        }
        let ip = spec["clusterIP"].clone();
        spec["clusterIPs"] = json!([ip]);
        if spec["clusterIP"] != json!("None") {
            spec["ipFamilies"] = json!(["IPv4"]);
            spec["ipFamilyPolicy"] = json!("SingleStack");
        }
        if spec.get("sessionAffinity").is_none() {
            spec["sessionAffinity"] = json!("None");
        }
        if svc_type == "NodePort" || svc_type == "LoadBalancer" {
            let old_ports: Vec<Value> = old
                .and_then(|o| o.pointer("/spec/ports"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut allocated = self.recent_allocations();
            let mut used = self.used_node_ports();
            used.extend(allocated.iter().filter_map(|(a, _)| a.strip_prefix("port:")?.parse::<i64>().ok()));
            if let Some(ports) = spec.get_mut("ports").and_then(Value::as_array_mut) {
                for port in ports {
                    if port.get("nodePort").and_then(Value::as_i64).unwrap_or(0) != 0 {
                        continue;
                    }
                    let reuse = old_ports
                        .iter()
                        .find(|p| p.get("port") == port.get("port"))
                        .and_then(|p| p.get("nodePort"))
                        .and_then(Value::as_i64);
                    let np = reuse.unwrap_or_else(|| {
                        let start = self.node_port_offset as i64 % NODE_PORTS;
                        let np = (0..NODE_PORTS).map(|i| 30000 + (start + i) % NODE_PORTS).find(|p| !used.contains(p)).unwrap_or(30000);
                        used.push(np);
                        allocated.push((format!("port:{np}"), std::time::Instant::now()));
                        np
                    });
                    port["nodePort"] = json!(np);
                }
            }
        }
        if old.is_none() {
            obj["status"] = json!({"loadBalancer": {}});
        }
    }

    /// The recent allocations, locked: allocate while holding it. Entries
    /// expire after a minute, long after the Service is stored or rejected.
    fn recent_allocations(&self) -> std::sync::MutexGuard<'_, Vec<(String, std::time::Instant)>> {
        let mut allocated = self.allocated.lock().unwrap();
        allocated.retain(|(_, at)| at.elapsed() < std::time::Duration::from_secs(60));
        allocated
    }

    fn allocate_cluster_ip(&self) -> String {
        let mut allocated = self.recent_allocations();
        let (services, _) = self.store.list("", "services", None);
        let mut used: Vec<String> = services
            .iter()
            .filter_map(|s| s.pointer("/spec/clusterIP").and_then(Value::as_str).map(str::to_string))
            .collect();
        used.extend(allocated.iter().filter_map(|(a, _)| a.strip_prefix("ip:").map(str::to_string)));
        for n in 10u32..65_000 {
            let ip = format!("{SERVICE_CIDR_PREFIX}.{}.{}", n / 256, n % 256);
            if !used.contains(&ip) {
                allocated.push((format!("ip:{ip}"), std::time::Instant::now()));
                return ip;
            }
        }
        format!("{SERVICE_CIDR_PREFIX}.255.254")
    }

    fn used_node_ports(&self) -> Vec<i64> {
        let (services, _) = self.store.list("", "services", None);
        services
            .iter()
            .flat_map(|s| {
                s.pointer("/spec/ports")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
            })
            .filter_map(|p| p.get("nodePort").and_then(Value::as_i64))
            .collect()
    }

    fn after_write(
        &self,
        rt: &ResourceType,
        stored: &Value,
        peer: Option<&EventPeerView>,
    ) -> Result<(), StoreError> {
        if rt.group == super::rbac::GROUP {
            self.rbac.invalidate();
        }
        match (rt.group.as_str(), rt.plural.as_str()) {
            (CRD_GROUP, CRD_RESOURCE) if is_crd(rt) => self.sync_crd_registration(stored),
            ("", "namespaces") => {
                let _ = self.ensure_default_service_account(&name_of(stored));
            }
            ("" | "events.k8s.io", "events") => {
                // The primary write is already committed. In particular, a
                // PATCH must not reapply its operations after a mirror conflict.
                self.mirror_event(&rt.group, stored, peer)
                    .map_err(event_followup_error)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Both Event APIs create the core key first. The store's normal create
    /// check therefore reserves the logical name across both APIs and all
    /// frontends without adding a new Raft mutation format.
    fn event_create_storage(key: &mut ObjectKey, obj: &mut Value) -> Option<String> {
        event_peer(key)?;
        events::strip_provenance(obj);
        let group = std::mem::take(&mut key.group);
        if !group.is_empty() {
            *obj = events::convert("", std::mem::take(obj));
        }
        Some(group)
    }

    fn after_create(&self, rt: &ResourceType, stored: &Value) -> Result<(), StoreError> {
        if event_mirror_group(&rt.group, &rt.plural).is_some() {
            return Ok(());
        }
        self.after_write(rt, stored, None)
    }

    /// core/v1 and events.k8s.io/v1 Events are one resource in Kubernetes:
    /// each write is mirrored, converted, into the other group.
    fn mirror_event(
        &self,
        group: &str,
        stored: &Value,
        observed: Option<&EventPeerView>,
    ) -> Result<(), StoreError> {
        let other_group = event_mirror_group(group, "events").ok_or(StoreError::Conflict)?;
        let mut mirrored = events::convert(other_group, stored.clone());
        let ns = meta(stored).get("namespace").and_then(Value::as_str).unwrap_or_default();
        let name = name_of(stored);
        let key = ObjectKey::new(other_group, "events", ns, &name);
        let source_key = ObjectKey::new(group, "events", ns, &name);
        let revision = resource_version(stored).ok_or(StoreError::Conflict)?;
        let precondition = Some((source_key.clone(), revision));
        mirrored["metadata"].as_object_mut().unwrap().remove("resourceVersion");
        let view = match observed {
            Some(view) if view.key == key => view.clone(),
            Some(_) => return Err(StoreError::Conflict),
            None => self.observe_event_peer(&source_key, stored)?.ok_or(StoreError::Conflict)?,
        };
        let Some(peer_revision) = view.revision else {
            events::mark_mirror(&mut mirrored, revision);
            return self.store.create_checked(key, mirrored, precondition).map(|_| ());
        };
        let mut current = view.same.ok_or(StoreError::Conflict)?;
        events::strip_provenance(&mut current);
        if same_content(&current, &mirrored) {
            return Ok(());
        }
        if event_delete_pending(&current)
            || (super::controllers::util::is_deleting(&current)
                && !super::controllers::util::is_deleting(stored))
        {
            return Err(StoreError::Conflict);
        }
        events::mark_mirror(&mut mirrored, revision);
        self.store
            .mutate(MutationKind::Update, key, Some(mirrored), Some(peer_revision), precondition)
            .map(|_| ())
    }

    /// One observation of the Event's peer. `Ok(None)` is not an Event.
    /// A same-UID peer whose revision cannot be established is a conflict:
    /// callers must not fall through to a single-key delete.
    fn event_delete_fence(
        &self,
        key: &ObjectKey,
        event: &Value,
    ) -> Result<Option<EventDeleteFence>, StoreError> {
        let Some(view) = self.observe_event_peer(key, event)? else {
            return Ok(None);
        };
        Ok(Some(self.fence_from_view(&view)?))
    }

    fn observe_api_object(&self, key: ObjectKey) -> Result<Option<(ObjectKey, Value, Option<EventPeerView>)>, StoreError> {
        let Some(peer_key) = event_peer(&key) else {
            return Ok(self.store.get(&key).map(|obj| (key, obj, None)));
        };
        let group = key.group.clone();
        Ok(self.observe_event_storage(key, peer_key)?
            .map(|(key, old, peer)| (key, events::convert(&group, old), Some(peer))))
    }

    fn observe_event_storage(
        &self,
        mut key: ObjectKey,
        mut peer_key: ObjectKey,
    ) -> Result<Option<(ObjectKey, Value, EventPeerView)>, StoreError> {
        let (mut own, mut peer) = self.store.event_pair(&key, &peer_key);
        if events::use_peer(&key.group, own.as_ref().map(|(_, o)| o), peer.as_ref().map(|(_, o)| o)) {
            std::mem::swap(&mut key, &mut peer_key);
            std::mem::swap(&mut own, &mut peer);
        }
        let Some((revision, old)) = own else { return Ok(None) };
        if resource_version(&old) != Some(revision) {
            return Err(StoreError::Conflict);
        }
        let view = EventPeerView::from_entry(peer_key, &old, peer)?;
        Ok(Some((key, old, view)))
    }

    fn event_storage_type(&self, rt: &ResourceType, key: &ObjectKey) -> ResourceType {
        if rt.group == key.group { rt.clone() } else { self.builtin(&key.group, "events") }
    }

    fn event_api_version(&self, rt: &ResourceType, stored: Value) -> Value {
        if event_mirror_group(&rt.group, &rt.plural).is_some() {
            events::convert(&rt.group, stored)
        } else {
            stored
        }
    }

    fn observe_event_peer(
        &self,
        key: &ObjectKey,
        event: &Value,
    ) -> Result<Option<EventPeerView>, StoreError> {
        let Some(peer_key) = event_peer(key) else {
            return Ok(None);
        };
        let (_, entry) = self.store.event_pair(key, &peer_key);
        EventPeerView::from_entry(peer_key, event, entry).map(Some)
    }

    fn fence_from_view(
        &self,
        view: &EventPeerView,
    ) -> Result<EventDeleteFence, StoreError> {
        let action = match &view.same {
            Some(peer) => {
                EventDeleteAction::DeleteAt(resource_version(peer).ok_or(StoreError::Conflict)?)
            }
            None => EventDeleteAction::Leave(view.revision),
        };
        Ok(EventDeleteFence {
            key: view.key.clone(),
            action,
            same: view.same.clone(),
            peer_authoritative: view.peer_authoritative,
        })
    }

    /// The observation's peer check, plus a caller precondition when the
    /// peer key was absent (the caller check is not an Event peer).
    fn peer_mutation_guard(
        &self,
        caller: Option<(ObjectKey, u64)>,
        peer: Option<&EventPeerView>,
    ) -> Result<PeerMutationGuard, StoreError> {
        let Some(peer) = peer else {
            return Ok((caller, None));
        };
        match peer.revision {
            Some(rv) => Ok((Some((peer.key.clone(), rv)), None)),
            None => Ok((caller, Some(peer.key.clone()))),
        }
    }

    fn commit_guarded(
        &self,
        kind: MutationKind,
        key: ObjectKey,
        mut object: Option<Value>,
        expected: Option<u64>,
        precondition: Option<(ObjectKey, u64)>,
        absent: Option<ObjectKey>,
    ) -> Result<Value, StoreError> {
        if event_peer(&key).is_some() && let Some(object) = &mut object {
            events::strip_provenance(object);
        }
        let mut mutation = Mutation::new(kind, key, object, expected)?;
        mutation.precondition = precondition;
        mutation.absent = absent;
        self.store.commit_mutation(mutation)
    }

    fn delete_event_fenced(
        &self, key: &ObjectKey, mut event: Value, expected: Option<u64>, fence: &EventDeleteFence,
    ) -> Result<Value, StoreError> {
        if let Some(backend) = &self.etcd {
            let mutation = Mutation::new(MutationKind::Delete, key.clone(), None, expected)?;
            return backend.delete_event_blocking(mutation, fence.clone());
        }
        let current = self.store.get(key).ok_or(StoreError::NotFound)?;
        let revision = resource_version(&current).ok_or(StoreError::Conflict)?;
        if expected.is_some_and(|expected| expected != revision) || !same_event_identity(&current, &event) {
            return Err(StoreError::Conflict);
        }
        if !super::controllers::util::is_deleting(&event) {
            event["metadata"]["deletionTimestamp"] = json!(now_rfc3339());
            event["metadata"]["deletionGracePeriodSeconds"] = json!(0);
        }
        // Keep the requested Event as the durable cleanup record until its
        // mirror is gone. A stopped writer can resume from this object.
        // The marker carries the peer observation: a finalizer added after
        // the decision conflicts this write instead of becoming the older copy.
        let wrote = !same_content(&current, &event);
        let marked = if wrote {
            let (precondition, absent) = match fence.action {
                EventDeleteAction::DeleteAt(rv) | EventDeleteAction::Leave(Some(rv)) => {
                    (Some((fence.key.clone(), rv)), None)
                }
                EventDeleteAction::Leave(None) => (None, Some(fence.key.clone())),
            };
            self.commit_guarded(
                MutationKind::Update,
                key.clone(),
                Some(event),
                Some(revision),
                precondition,
                absent,
            )?
        } else {
            current
        };
        // A peer-revision conflict before the cleanup record is written is a
        // conflict. After that write, the primary is already committed.
        self.finish_event_delete_fenced(key, marked, fence).map_err(|error| if wrote { event_followup_error(error) } else { error })
    }

    /// Re-observe and finish. Production commits pass the preparation fence
    /// instead; this remains for tests that intentionally look again.
    #[cfg(test)]
    fn finish_event_delete(&self, key: &ObjectKey, event: Value) -> Result<Value, StoreError> {
        let fence = self
            .event_delete_fence(key, &event)?
            .ok_or(StoreError::Conflict)?;
        self.finish_event_delete_fenced(key, event, &fence)
    }

    fn finish_event_delete_fenced(&self, key: &ObjectKey, event: Value, fence: &EventDeleteFence) -> Result<Value, StoreError> {
        let revision = resource_version(&event).ok_or(StoreError::Conflict)?;
        let result = (|| {
            match fence.action {
                EventDeleteAction::DeleteAt(peer_rv) => {
                    match self.store.mutate(
                        MutationKind::Delete, fence.key.clone(), None, Some(peer_rv), Some((key.clone(), revision)),
                    ) {
                        Ok(_) | Err(StoreError::NotFound) => {}
                        Err(error) => return Err(error),
                    }
                    // The peer delete committed only at the observed revision.
                    // The primary delete fails if that key was recreated.
                    self.commit_guarded(
                        MutationKind::Delete,
                        key.clone(),
                        None,
                        Some(revision),
                        None,
                        Some(fence.key.clone()),
                    )
                }
                // A different event, or no peer, stays. The check is the same
                // mutation as the primary delete.
                EventDeleteAction::Leave(Some(peer_rv)) => self.commit_guarded(
                    MutationKind::Delete,
                    key.clone(),
                    None,
                    Some(revision),
                    Some((fence.key.clone(), peer_rv)),
                    None,
                ),
                EventDeleteAction::Leave(None) => self.commit_guarded(
                    MutationKind::Delete,
                    key.clone(),
                    None,
                    Some(revision),
                    None,
                    Some(fence.key.clone()),
                ),
            }
        })();
        match result {
            // Another cleanup can finish between this request's marker and its
            // final deletes. A replacement has a different UID and is untouched.
            Err(StoreError::NotFound | StoreError::Conflict)
                if self.store.get(key).is_none_or(|current| !same_event_identity(&event, &current)) => Ok(event),
            result => result,
        }
    }

    fn sync_event_deletion(
        &self,
        key: &ObjectKey,
        event: &Value,
        observed: Option<&EventPeerView>,
    ) -> Result<Value, StoreError> {
        let view = match observed {
            Some(view) => view.clone(),
            None => self.observe_event_peer(key, event)?.ok_or(StoreError::Conflict)?,
        };
        if view.revision.is_some() && view.same.is_none() {
            return Ok(event.clone());
        }
        let mut event = event.clone();
        if let Some(peer) = &view.same {
            let peer_deleting = super::controllers::util::is_deleting(peer);
            if view.peer_authoritative
                && (!peer_deleting || finalizer_list(&event) != finalizer_list(peer))
            {
                // Keep the authoritative payload and finalizers when
                // propagating the other copy's durable deletion intent. Both observations
                // must still hold when the source is updated.
                let mut reconciled = events::convert(&key.group, peer.clone());
                copy_event_deletion_meta(&event, reconciled["metadata"].as_object_mut().unwrap());
                let (precondition, absent) = self.peer_mutation_guard(None, Some(&view))?;
                event = self.commit_guarded(
                    MutationKind::Update,
                    key.clone(),
                    Some(reconciled),
                    resource_version(&event),
                    precondition,
                    absent,
                )?;
                if event_delete_pending(&event) {
                    return Ok(event);
                }
            }
            // A pending peer is handled by the deletion reconciler with its
            // own observation, which decides whether to restore finalizers.
            if event_delete_pending(peer)
                || (peer_deleting && finalizer_list(&event) == finalizer_list(peer))
            {
                return Ok(event);
            }
        }
        self.mirror_event(&key.group, &event, Some(&view))?;
        Ok(event)
    }

    pub(crate) fn reconcile_event_delete(&self, ns: &str, name: &str) -> Result<super::controllers::Requeue, ApiError> {
        for group in EVENT_GROUPS {
            let key = ObjectKey::new(group, "events", ns, name);
            if let Some(event) = self.store.get(&key).filter(super::controllers::util::is_deleting) {
                let result = if event_delete_pending(&event) {
                    let fence = match self.event_delete_fence(&key, &event) {
                        Ok(Some(fence)) => fence,
                        Ok(None) => {
                            return Err(ApiError::from_store(
                                StoreError::Conflict,
                                &self.builtin(group, "events"),
                                name,
                            ));
                        }
                        Err(error) => {
                            return Err(ApiError::from_store(
                                error,
                                &self.builtin(group, "events"),
                                name,
                            ));
                        }
                    };
                    if let Some(peer) = fence.same.as_ref()
                        .filter(|peer| fence.peer_authoritative && has_finalizers(peer))
                    {
                        let EventDeleteAction::DeleteAt(peer_rv) = fence.action else {
                            return Err(ApiError::from_store(StoreError::Conflict, &self.builtin(group, "events"), name));
                        };
                        let mut updated = events::convert(group, peer.clone());
                        copy_event_deletion_meta(&event, updated["metadata"].as_object_mut().unwrap());
                        self.commit_guarded(
                            MutationKind::Update,
                            key,
                            Some(updated),
                            resource_version(&event),
                            Some((fence.key.clone(), peer_rv)),
                            None,
                        )
                        .map(|_| ())
                    } else if self.etcd.is_some() {
                        let expected = resource_version(&event);
                        self.delete_event_fenced(&key, event, expected, &fence).map(|_| ())
                    } else {
                        self.finish_event_delete_fenced(&key, event, &fence).map(|_| ())
                    }
                } else {
                    self.sync_event_deletion(&key, &event, None).map(|_| ())
                };
                result.map_err(|error| ApiError::from_store(error, &self.builtin(group, "events"), name))?;
            }
        }
        Ok(None)
    }

    fn after_delete(&self, rt: &ResourceType, gone: &Value) {
        if rt.group == super::rbac::GROUP {
            self.rbac.invalidate();
        }
        if is_crd(rt) {
            self.sync_crd_registration(gone);
        }
    }

    // -----------------------------------------------------------------------
    // Watch

    fn watch(self: &Arc<Self>, rt: &ResourceType, ns: Option<&str>, req: &Req) -> Result<Response<Body>, ApiError> {
        let labels = LabelSelector::parse(req.q("labelSelector").unwrap_or_default())
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let fields = FieldSelector::parse(req.q("fieldSelector").unwrap_or_default())
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let send_initial = req.q("sendInitialEvents") == Some("true");
        let since = match req.q("resourceVersion") {
            None | Some("0") => None,
            Some(_) if send_initial => None,
            Some(raw) => Some(raw.parse::<u64>().map_err(|_| ApiError::bad_request("invalid resourceVersion"))?),
        };
        let filter_ns = if rt.namespaced { ns.map(str::to_string) } else { None };
        let is_event = event_mirror_group(&rt.group, &rt.plural).is_some();
        let watch_resource = if is_event { events::WATCH_RESOURCE.into() } else { rt.plural.clone() };
        let list = || {
            if is_event {
                self.store.list_events(&rt.group, filter_ns.as_deref())
            } else {
                self.store.list(&rt.group, &rt.plural, filter_ns.as_deref())
            }
        };
        let selective = !labels.is_empty() || req.q("fieldSelector").is_some();
        // With a selector, an object that stops matching is DELETED for the
        // watcher and one that starts matching is ADDED: track which match.
        let resumed = since.is_some();
        let classify = {
            let (labels, fields) = (labels.clone(), fields.clone());
            move |e: &WatchEvent, seen: &mut std::collections::HashMap<String, bool>| -> Option<&'static str> {
                let now = labels.matches(&e.object) && fields.matches(&e.object);
                if !selective {
                    return now.then(|| e.event.as_str());
                }
                let id = format!("{}/{}", e.key.namespace, e.key.name);
                // Resumed from a resourceVersion, the state back then is
                // unknown: take an object's first event at face value.
                let before = seen.get(&id).copied().unwrap_or(resumed && now);
                match (e.event, before, now) {
                    (super::store::EventType::Deleted, _, _) => {
                        seen.insert(id, false);
                        (before || now).then_some("DELETED")
                    }
                    (_, false, true) => {
                        seen.insert(id, true);
                        Some("ADDED")
                    }
                    (_, true, true) => {
                        seen.insert(id, true);
                        Some(e.event.as_str())
                    }
                    (_, true, false) => {
                        seen.insert(id, false);
                        Some("DELETED")
                    }
                    (_, false, false) => {
                        seen.insert(id, false);
                        None
                    }
                }
            }
        };
        let mut seen: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
        if selective && !resumed {
            let (items, _) = list();
            for o in items.iter().filter(|o| labels.matches(o) && fields.matches(o)) {
                seen.insert(item_cursor(o), true);
            }
        }

        let wanted = {
            let (group, plural, filter_ns) = (rt.group.clone(), watch_resource, filter_ns.clone());
            move |k: &ObjectKey| k.group == group && k.resource == plural && filter_ns.as_ref().is_none_or(|ns| &k.namespace == ns)
        };
        let mut initial: VecDeque<Value> = VecDeque::new();
        let (subscription, floor) = match since {
            Some(rv) => match self.store.subscribe_for(Some(rv), &wanted) {
                Ok(sub) => (sub, rv),
                // Like kube-apiserver: a resourceVersion older than the
                // history fails as an ERROR event on a 200 stream, not as a
                // 410 response. client-go's RetryWatcher (Argo CD's cluster
                // cache) relists on the event, but retries the same version
                // forever on a 410 response.
                Err(StoreError::Gone) => {
                    let mut line = serde_json::to_vec(&expired_event(rv, self.store.current_rv())).unwrap_or_default();
                    line.push(b'\n');
                    let mut resp = Response::new(full(line));
                    resp.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                    return Ok(resp);
                }
                Err(e) => return Err(ApiError::from_store(e, rt, "")),
            },
            None => {
                // Subscribe before listing so nothing falls in between; events
                // already covered by the list are skipped by rv below.
                let sub = self.store.subscribe(None).map_err(|e| ApiError::from_store(e, rt, ""))?;
                let (items, list_rv) = list();
                // Custom resources are converted (then selected) in the task.
                for obj in items.into_iter().filter(|o| rt.custom || (labels.matches(o) && fields.matches(o))) {
                    initial.push_back(json!({"type": "ADDED", "object": obj}));
                }
                if send_initial {
                    initial.push_back(json!({"type": "BOOKMARK", "object": {
                        "kind": rt.kind, "apiVersion": rt.api_version(),
                        "metadata": {"resourceVersion": list_rv.to_string(), "annotations": {"k8s.io/initial-events-end": "true"}},
                    }}));
                }
                (sub, list_rv)
            }
        };

        let timeout = req
            .q("timeoutSeconds")
            .and_then(|t| t.parse::<u64>().ok())
            .map(Duration::from_secs)
            .unwrap_or(DEFAULT_WATCH_TIMEOUT);
        let bookmarks = req.q("allowWatchBookmarks") == Some("true");
        let as_table = req.wants_table();
        let as_partial = req.wants_partial();
        let rt = rt.clone();
        let (tx, rx) = mpsc::channel::<Bytes>(64);
        let open_watch = self.metrics.watch_started();
        let state = self.clone();
        let (sel_labels, sel_fields) = (labels.clone(), fields.clone());

        tokio::spawn(async move {
            let _open_watch = open_watch;
            // Custom resources as the watched version (CRD conversion).
            let view = |e: &WatchEvent| {
                let state = state.clone();
                let rt = rt.clone();
                let object = e.object.clone();
                let (rv, key, event) = (e.rv, e.key.clone(), e.event);
                async move {
                    let object = if rt.custom && key.group == rt.group && key.resource == rt.plural {
                        state.served_as(&rt, vec![object.clone()]).await.map(|mut v| v.remove(0)).unwrap_or(object)
                    } else {
                        object
                    };
                    WatchEvent { rv, key, event, object }
                }
            };
            let mut initial = initial;
            if rt.custom {
                let mut kept = VecDeque::new();
                for mut ev in initial {
                    if ev["type"] == "ADDED" {
                        let obj = ev["object"].take();
                        let obj = state.served_as(&rt, vec![obj.clone()]).await.map(|mut v| v.remove(0)).unwrap_or(obj);
                        if !(sel_labels.matches(&obj) && sel_fields.matches(&obj)) {
                            continue;
                        }
                        if selective {
                            seen.insert(item_cursor(&obj), true);
                        }
                        ev["object"] = obj;
                    }
                    kept.push_back(ev);
                }
                initial = kept;
            }
            let encode = |mut event: Value| -> Bytes {
                if versioned_builtin(&rt) && event["type"] != "ERROR" && event["type"] != "BOOKMARK" {
                    event["object"] = serve_builtin(&rt, event["object"].take());
                }
                if event["type"] == "ERROR" {
                    // A Status, sent as is.
                } else if as_table && event["type"] != "BOOKMARK" {
                    let obj = event["object"].take();
                    let rv = resource_version(&obj).unwrap_or(0);
                    event["object"] = table::build(&rt, vec![obj], rv, true);
                } else if as_partial {
                    event["object"] = partial_metadata(&event["object"]);
                }
                let mut line = serde_json::to_vec(&event).unwrap_or_default();
                line.push(b'\n');
                Bytes::from(line)
            };
            // Live delivery, replay and lag recovery all stop at the same
            // identity transition and require a fresh list.
            let send_change = async |e: &WatchEvent, seen: &mut std::collections::HashMap<String, bool>| {
                if !wanted(&e.key) {
                    return true;
                }
                if e.event == super::store::EventType::Invalidated {
                    if e.object.as_array().is_some_and(|objects| {
                        objects.iter().any(|object| sel_labels.matches(object) && sel_fields.matches(object))
                    }) {
                        let status = watch_expired(format!("Event identity changed at resource version {}. Relist to resume.", e.rv));
                        let _ = tx.send(encode(status)).await;
                        return false;
                    }
                    // Neither identity matched. Record that fact so a later
                    // matching update is ADDED even on a resumed watch.
                    seen.insert(format!("{}/{}", e.key.namespace, e.key.name), false);
                    return true;
                }
                if let Some(kind) = classify(e, seen) {
                    let event = json!({"type": kind, "object": e.object});
                    return tx.send(encode(event)).await.is_ok();
                }
                true
            };
            for event in initial {
                if tx.send(encode(event)).await.is_err() {
                    return;
                }
            }
            let mut last_rv = floor;
            let super::store::Subscription { backlog, live } = subscription;
            for e in &backlog {
                last_rv = last_rv.max(e.rv);
                if e.rv > floor {
                    let converted;
                    let e = if rt.custom && e.key.resource == rt.plural && e.key.group == rt.group {
                        converted = view(e).await;
                        &converted
                    } else {
                        e
                    };
                    if !send_change(e, &mut seen).await {
                        return;
                    }
                }
            }
            // Not kept for the life of the watch. This backlog was copied under
            // the store lock with the live receiver, so its highest revision
            // has no unpublished sibling.
            drop(backlog);
            let mut seen_rv = last_rv;
            let mut skip_through = last_rv;
            let mut sent_rv = last_rv;
            let mut last_bookmark = 0u64;
            let mut delivery_rv = last_rv;
            let mut delivered = HashSet::new();
            let mut live = live;
            let deadline = tokio::time::Instant::now() + timeout;
            let mut tick = tokio::time::interval(Duration::from_secs(if bookmarks { 30 } else { 5 }));
            tick.tick().await;
            loop {
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => return,
                    _ = tick.tick() => {
                        if tx.is_closed() {
                            return;
                        }
                        if bookmarks {
                            // Advertise only a closed revision. A quiescent
                            // receiver has consumed every event published so
                            // far, including the previous same-revision batch.
                            // etcd can also advance through unrelated revisions
                            // without broadcasting object changes.
                            match state.store.bookmark_progress(&live) {
                                Ok(Some(current)) => {
                                    close_watch_revision(&mut seen_rv, &mut skip_through, current);
                                }
                                Ok(None) => {}
                                Err(_) if state.etcd.is_some() => {
                                    let _ = tx.send(encode(expired_event(sent_rv, state.store.current_rv()))).await;
                                    return;
                                }
                                Err(_) => {}
                            }
                            let Some(bookmark_rv) = monotonic_bookmark(skip_through, sent_rv, last_bookmark) else {
                                continue;
                            };
                            last_rv = bookmark_rv;
                            last_bookmark = bookmark_rv;
                            let bookmark = json!({"type": "BOOKMARK", "object": {
                                "kind": rt.kind, "apiVersion": rt.api_version(),
                                "metadata": {"resourceVersion": bookmark_rv.to_string()},
                            }});
                            if tx.send(encode(bookmark)).await.is_err() {
                                return;
                            }
                        }
                    }
                    received = live.recv() => match received {
                        Ok(e) => {
                            if e.rv <= skip_through || watch_already_delivered(delivery_rv, &delivered, e.rv, &e.key, e.event) {
                                continue;
                            }
                            let converted;
                            let e = if rt.custom && e.key.resource == rt.plural && e.key.group == rt.group {
                                converted = view(&e).await;
                                &converted
                            } else {
                                &*e
                            };
                            // A sibling at e.rv may still be unpublished. Close only
                            // the previous revision; a bookmark waits until it can
                            // advance past every event this watch has sent.
                            note_watch_revision(&mut seen_rv, &mut skip_through, e.rv);
                            note_watch_delivery(&mut delivery_rv, &mut delivered, e.rv, &e.key, e.event);
                            sent_rv = sent_rv.max(e.rv);
                            if !send_change(e, &mut seen).await {
                                return;
                            }
                        }
                        // Fell behind the live feed (a burst of writes):
                        // catch up from the history, or end the watch if it
                        // no longer reaches back; clients then re-list.
                        // Resume from the closed revision, not the open one.
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            let Ok(caught_up) = state.store.subscribe_for(Some(skip_through), &wanted) else {
                                let _ = tx.send(encode(expired_event(skip_through, state.store.current_rv()))).await;
                                return;
                            };
                            live = caught_up.live;
                            let mut snapshot_rv = skip_through;
                            for e in &caught_up.backlog {
                                if e.rv <= skip_through || watch_already_delivered(delivery_rv, &delivered, e.rv, &e.key, e.event) {
                                    continue;
                                }
                                snapshot_rv = snapshot_rv.max(e.rv);
                                let converted;
                                let e = if rt.custom && e.key.resource == rt.plural && e.key.group == rt.group {
                                    converted = view(e).await;
                                    &converted
                                } else {
                                    &**e
                                };
                                note_watch_revision(&mut seen_rv, &mut skip_through, e.rv);
                                note_watch_delivery(&mut delivery_rv, &mut delivered, e.rv, &e.key, e.event);
                                sent_rv = sent_rv.max(e.rv);
                                if !send_change(e, &mut seen).await {
                                    return;
                                }
                            }
                            match state.store.bookmark_progress(&live) {
                                Ok(Some(current)) => close_watch_revision(&mut seen_rv, &mut skip_through, current.max(snapshot_rv)),
                                // A same-revision event may already be queued.
                                // Leave the snapshot's highest revision open.
                                Ok(None) => seen_rv = seen_rv.max(snapshot_rv),
                                Err(_) => {
                                    let _ = tx.send(encode(expired_event(skip_through, state.store.current_rv()))).await;
                                    return;
                                }
                            }
                            last_rv = sent_rv.max(skip_through);
                        }
                        Err(broadcast::error::RecvError::Closed) => {
                            if state.etcd.is_some() {
                                let _ = tx.send(encode(expired_event(last_rv, state.store.current_rv()))).await;
                            }
                            return;
                        }
                    },
                }
            }
        });

        let stream = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|bytes| (Ok::<_, std::io::Error>(Frame::data(bytes)), rx))
        });
        let mut resp = Response::new(StreamBody::new(stream).boxed_unsync());
        resp.headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        Ok(resp)
    }
}

/// How long an Event is kept after it was last recorded (kube-apiserver's
/// `--event-ttl` default). Controllers like Argo CD's record several per
/// sync; without a TTL they pile up in memory and in the object log.
const EVENT_TTL: Duration = Duration::from_secs(3600);

async fn expire_events(state: Arc<ApiState>) {
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    loop {
        tick.tick().await;
        state.expire_events_before(chrono::Utc::now() - chrono::Duration::from_std(EVENT_TTL).unwrap_or_default());
    }
}

impl ApiState {
    fn expire_events_before(&self, cutoff: chrono::DateTime<chrono::Utc>) {
        // Deleting the core/v1 Event also deletes its events.k8s.io mirror.
        for event in self.store.list("", "events", None).0 {
            if event_last_seen(&event).is_some_and(|t| t < cutoff) {
                let ns = meta(&event).get("namespace").and_then(Value::as_str).unwrap_or_default().to_string();
                let _ = self.delete_named("", "events", &ns, &name_of(&event));
            }
        }
    }
}

/// When a core/v1 Event was last recorded: the latest of its timestamps.
fn event_last_seen(event: &Value) -> Option<chrono::DateTime<chrono::Utc>> {
    ["/lastTimestamp", "/eventTime", "/series/lastObservedTime", "/firstTimestamp", "/metadata/creationTimestamp"]
        .iter()
        .filter_map(|p| event.pointer(p).and_then(Value::as_str))
        .filter_map(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&chrono::Utc))
        .max()
}

// An Event name can lose one UID and expose another in the same commit.
fn watch_already_delivered(
    open_rv: u64,
    delivered: &HashSet<(ObjectKey, super::store::EventType)>,
    event_rv: u64,
    key: &ObjectKey,
    kind: super::store::EventType,
) -> bool {
    event_rv == open_rv && delivered.contains(&(key.clone(), kind))
}

fn note_watch_delivery(
    open_rv: &mut u64,
    delivered: &mut HashSet<(ObjectKey, super::store::EventType)>,
    event_rv: u64,
    key: &ObjectKey,
    kind: super::store::EventType,
) {
    if event_rv != *open_rv {
        delivered.clear();
        *open_rv = event_rv;
    }
    delivered.insert((key.clone(), kind));
}

/// A bookmark may repeat the last advertised revision. It may not move
/// backwards from an event the client has already been sent.
fn monotonic_bookmark(closed: u64, sent_rv: u64, last_bookmark: u64) -> Option<u64> {
    if closed < sent_rv {
        None
    } else {
        (closed >= last_bookmark).then_some(closed)
    }
}

/// Record a live watch event. `closed_rv` stays strictly behind `event_rv`
/// so a same-revision sibling that has not been broadcast is still delivered
/// on resume. A later revision closes the previous one: it was broadcast
/// only after that revision's batch.
fn note_watch_revision(seen_rv: &mut u64, closed_rv: &mut u64, event_rv: u64) {
    if event_rv > *seen_rv {
        *closed_rv = (*closed_rv).max(*seen_rv);
        *seen_rv = event_rv;
    }
}

/// The receiver is quiescent through `through`, or a history snapshot taken
/// under the store lock has every event of that revision.
fn close_watch_revision(seen_rv: &mut u64, closed_rv: &mut u64, through: u64) {
    *seen_rv = (*seen_rv).max(through);
    *closed_rv = (*closed_rv).max(through);
}

/// The watch event that ends a watch whose resourceVersion is too old.
fn expired_event(rv: u64, current: u64) -> Value {
    watch_expired(format!("too old resource version: {rv} ({current})"))
}

fn watch_expired(message: String) -> Value {
    json!({"type": "ERROR", "object": {
        "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
        "message": message, "reason": "Expired", "code": 410,
    }})
}

// ---------------------------------------------------------------------------
// In-process API for controllers, the scheduler and the agent hub. Same
// defaulting and invariants as HTTP requests, without the HTTP.

impl ApiState {
    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn store_arc(&self) -> Arc<Store> {
        self.store.clone()
    }

    /// This server's part of an HA control plane, if it is one.
    pub fn ha(&self) -> Option<Arc<super::ha::Cluster>> {
        self.ha.get().cloned()
    }

    /// Whether this server runs the cluster's singletons (and writes their
    /// status): always on a single server, the leader in HA.
    pub(crate) fn leads(&self) -> bool {
        self.ha.get().is_none_or(|c| c.is_leader())
    }

    /// The pod CIDR of a server's own node: allocated by the leader in HA,
    /// so two servers never hand out the same block.
    async fn allocate_local_pod_cidr(&self, node: &str, previous: Option<&str>) -> Result<String> {
        if let Some(cluster) = self.ha() {
            if let Some(addr) = cluster.leader_addr() {
                let v: Value = cluster
                    .peers
                    .call_json(&addr, Method::POST, "/podcidr", &json!({"node": node, "requested": previous}), Duration::from_secs(30))
                    .await?;
                // The Node the leader just wrote, here too (it gets labeled next).
                let _ = cluster.read_barrier().await;
                return v["cidr"].as_str().map(str::to_string).context("the leader allocated no pod CIDR");
            }
        }
        join::allocate_pod_cidr(self, node, previous).map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// The server a node's agent is connected to (HA), from its Lease.
    pub(crate) fn node_server_addr(&self, node: &str) -> Option<String> {
        let cluster = self.ha()?;
        let lease = self.get_object("coordination.k8s.io", "leases", "kube-node-lease", node)?;
        let server = lease.pointer("/metadata/annotations").and_then(|a| a.get(NODE_SERVER_ANNOTATION)).and_then(Value::as_str)?;
        if server == cluster.name {
            return None;
        }
        cluster.server_addr(server)
    }

    /// Relay a request to another server (HA): a write to the leader (the
    /// answer waits until this server has applied it, so a read here right
    /// after sees it), or a pod stream to the server its node is connected
    /// to (logs, exec, port-forward: streamed, upgrades spliced).
    /// Errors say whether the request surely never reached `addr` (then it
    /// can be retried elsewhere).
    pub(crate) async fn forward_to(&self, addr: &str, req: &Req, path: Option<String>, write: bool) -> Result<Response<Body>, (ApiError, bool)> {
        use super::ha::net::{APPLIED_HEADER, FORWARDED_HEADER};
        let cluster = self.ha().ok_or_else(|| (ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", "not a cluster member"), true))?;
        let path = path.unwrap_or_else(|| req.path.clone());
        let uri = if req.raw_query.is_empty() { path } else { format!("{path}?{}", req.raw_query) };
        let upgrading = req.headers.contains_key(hyper::header::UPGRADE);
        let build = || -> Result<Request<super::ha::net::ClientBody>> {
            let mut builder = Request::builder().method(req.method.clone()).uri(&uri);
            for (k, v) in req.headers.iter() {
                let hop = matches!(k.as_str(), "host" | "content-length" | "transfer-encoding" | "keep-alive" | "te" | "trailer" | "proxy-connection")
                    || (k.as_str() == "connection" && !upgrading)
                    || k.as_str() == super::authn::FORWARDED_USER_HEADER
                    || k.as_str() == super::authn::FORWARDED_AUTH_HEADER;
                if !hop {
                    builder = builder.header(k, v);
                }
            }
            // Who the client is, as authenticated here (a client
            // certificate does not travel with the request).
            if let Some(user) = &req.user {
                let encoded = base64::engine::general_purpose::STANDARD.encode(serde_json::to_vec(user)?);
                builder = builder.header(super::authn::FORWARDED_USER_HEADER, encoded).header(super::authn::FORWARDED_AUTH_HEADER, cluster.peers.secret());
            }
            Ok(builder.header(hyper::header::HOST, addr).header(FORWARDED_HEADER, &cluster.name).body(super::ha::net::body(req.body.clone()))?)
        };
        let unreachable = |e: anyhow::Error| {
            // 503 when the request surely never got there; else it may
            // have been applied (504, as an etcd timeout).
            let not_sent = super::ha::net::not_sent(&e);
            let error = if not_sent {
                ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", format!("cannot reach the API server at {addr}: {e:#}"))
            } else {
                ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Timeout", format!("no answer from the API server at {addr}: {e:#}"))
            };
            (error, not_sent)
        };
        if write {
            let (mut parts, bytes) = cluster.peers.send(addr, Duration::from_secs(60), build).await.map_err(unreachable)?;
            if let Some(index) = parts.headers.get(APPLIED_HEADER).and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()) {
                cluster.wait_applied(index, Duration::from_secs(10)).await;
            }
            parts.headers.remove(hyper::header::TRANSFER_ENCODING);
            parts.headers.remove(hyper::header::CONTENT_LENGTH);
            return Ok(Response::from_parts(parts, full(bytes)));
        }
        let upgrade = req.take_upgrade();
        let mut resp = cluster.peers.open(addr, build().map_err(unreachable)?).await.map_err(unreachable)?;
        if resp.status() == StatusCode::SWITCHING_PROTOCOLS {
            let peer = hyper::upgrade::on(&mut resp);
            if let Some(client) = upgrade {
                tokio::spawn(async move {
                    if let (Ok(p), Ok(c)) = (peer.await, client.await) {
                        let (mut p, mut c) = (TokioIo::new(p), TokioIo::new(c));
                        let _ = tokio::io::copy_bidirectional(&mut p, &mut c).await;
                    }
                });
            }
            let (parts, _) = resp.into_parts();
            return Ok(Response::from_parts(parts, full(Bytes::new())));
        }
        let (parts, body) = resp.into_parts();
        Ok(Response::from_parts(parts, body.map_err(std::io::Error::other).boxed_unsync()))
    }

    pub(crate) fn resource(&self, group: &str, plural: &str) -> Option<ResourceType> {
        self.registry.find_plural(group, plural)
    }

    fn crds(&self) -> Vec<Value> {
        self.store.list("apiextensions.k8s.io", "customresourcedefinitions", None).0
    }

    pub(crate) fn resource_for_kind(&self, group: &str, kind: &str) -> Option<ResourceType> {
        self.registry.find_kind(group, kind)
    }

    /// Let this state's own writes call admission webhooks (they need an
    /// `Arc` of it).
    pub(crate) fn adopt(self: &Arc<Self>) {
        let _ = self.me.set(Arc::downgrade(self));
    }

    /// Admission of a write this server makes itself (controllers,
    /// bootstrap objects), as kube-controller-manager's writes go through
    /// the API: the ValidatingAdmissionPolicies and webhooks that match.
    /// Webhooks are awaited on this thread (`block_in_place`), so a
    /// controller waits for them as it would for an API call.
    #[allow(clippy::too_many_arguments)]
    fn admit_internal(&self, rt: &ResourceType, operation: &'static str, ns: &str, name: &str, sub: Option<&str>, old: Option<&Value>, obj: Value) -> Result<Value, ApiError> {
        let user = super::rbac::UserInfo { username: INTERNAL_USER.into(), ..Default::default() }.authenticated();
        let attrs = admission::Attributes { rt, operation, namespace: ns, name, sub, old, dry_run: false, user: Some(&user) };
        if !admission::webhooks_configured(self) {
            admission::validating_policies(self, &attrs, &obj)?;
            return Ok(obj);
        }
        let me = self.me.get().and_then(std::sync::Weak::upgrade);
        let handle = tokio::runtime::Handle::try_current().ok().filter(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
        let (Some(me), Some(handle)) = (me, handle) else {
            // Only tests run the server this way.
            admission::validating_policies(self, &attrs, &obj)?;
            return Ok(obj);
        };
        tokio::task::block_in_place(|| handle.block_on(admission::admit(&me, &attrs, obj)))
    }

    fn internal_rt(&self, group: &str, plural: &str) -> Result<ResourceType, ApiError> {
        self.resource(group, plural).ok_or_else(ApiError::not_found_path)
    }

    pub(crate) fn get_object(&self, group: &str, plural: &str, ns: &str, name: &str) -> Option<Value> {
        self.store.get(&ObjectKey::new(group, plural, ns, name))
    }

    /// Create an object; `metadata.generateName` is honoured.
    pub(crate) fn create_object(&self, group: &str, plural: &str, ns: Option<&str>, mut obj: Value) -> Result<Value, ApiError> {
        let rt = self.internal_rt(group, plural)?;
        let precondition = self.crd_create_precondition(&rt)?;
        let generated = name_of(&obj).is_empty();
        self.prepare_create(&rt, ns, &mut obj, true)?;
        let name = name_of(&obj);
        let mut obj = self.admit_internal(&rt, "CREATE", ns.unwrap_or_default(), &name, None, None, obj)?;
        if is_pods(&rt) {
            for field in ["initContainers", "containers"] {
                if let Some(list) = obj.pointer_mut(&format!("/spec/{field}")) {
                    defaults::containers(list);
                }
            }
        }
        self.track_fields_as(&rt, None, &mut obj, None, CONTROLLER_MANAGER, None);
        for _ in 0..5 {
            let name = name_of(&obj);
            let mut key = key_for(&rt, ns, &name);
            let mut input = obj.clone();
            let group = Self::event_create_storage(&mut key, &mut input);
            let absent = event_peer(&key);
            let committed = self
                .commit_guarded(MutationKind::Create, key, Some(input), None, precondition.clone(), absent.clone())
                .map_err(|error| self.map_event_create_conflict(error, absent.as_ref()));
            match committed {
                Ok(stored) => {
                    let stored = self.finish_create(stored, group.as_deref(), absent)
                        .map_err(|error| ApiError::from_store(error, &rt, &name))?;
                    self.after_create(&rt, &stored).map_err(|e| ApiError::from_store(e, &rt, &name))?;
                    return Ok(stored);
                }
                Err(StoreError::AlreadyExists) if generated => {
                    let base = meta(&obj).get("generateName").and_then(Value::as_str).unwrap_or_default().to_string();
                    obj["metadata"]["name"] = json!(format!("{base}{}", random_suffix()));
                }
                Err(e) => return Err(ApiError::from_store(e, &rt, &name)),
            }
        }
        Err(ApiError::from_store(StoreError::AlreadyExists, &rt, &name_of(&obj)))
    }

    /// Replace an object's spec and metadata (status is kept), guarded by
    /// the resourceVersion `obj` carries.
    pub(crate) fn update_object(&self, group: &str, plural: &str, obj: Value) -> Result<Value, ApiError> {
        self.internal_update(group, plural, obj, None)
    }

    pub(crate) fn get_logical_object(&self, key: &ObjectKey) -> Option<Value> {
        let Some(peer) = event_peer(key) else { return self.store.get(key) };
        let (own, peer) = self.store.event_pair(key, &peer);
        events::logical(&key.group, own.as_ref().map(|(_, object)| object), peer.as_ref().map(|(_, object)| object))
    }

    /// GC can be queued by either physical row. Resolve the policy and UID
    /// from the same logical view as GET and keep the observed peer fence.
    pub(crate) fn event_gc_owner(&self, key: ObjectKey, peer: ObjectKey) -> Result<Option<EventGcOwner>, ApiError> {
        let rt = self.builtin(&key.group, "events");
        let name = key.name.clone();
        let Some((key, old, peer)) = self.observe_event_storage(key, peer)
            .map_err(|err| ApiError::from_store(err, &rt, &name))?
        else { return Ok(None) };
        if key.group != rt.group && peer.same.is_none() {
            // The queued row is gone. A same-name Event in the other group
            // has its own queue entry and may have a different UID.
            return Ok(None);
        }
        Ok(events::logical(&key.group, Some(&old), peer.same.as_ref())
            .map(|object| EventGcOwner { object, key, peer }))
    }

    pub(crate) fn remove_event_finalizer(&self, owner: EventGcOwner, finalizer: &str) -> Result<Value, ApiError> {
        let EventGcOwner { object: old, key, peer } = owner;
        let rt = self.builtin(&key.group, "events");
        let expected = resource_version(&old);
        let mut done = old.clone();
        if let Some(finalizers) = done.pointer_mut("/metadata/finalizers").and_then(Value::as_array_mut) {
            finalizers.retain(|entry| entry.as_str() != Some(finalizer));
        }
        let prepared = self.prepare_update_with_peer(&rt, &old, done, None, &key.name, Some(peer))?;
        let new = self.admit_internal_update(&rt, &key.namespace, &key.name, &old, prepared.object, None)?;
        let name = key.name.clone();
        self.commit_update(&rt, key, new, expected, prepared.peer.as_ref())
            .map_err(|err| ApiError::from_store(err, &rt, &name))
    }

    /// Replace an object's status, guarded by the resourceVersion `obj` carries.
    pub(crate) fn update_status(&self, group: &str, plural: &str, obj: Value) -> Result<Value, ApiError> {
        self.internal_update(group, plural, obj, Some("status"))
    }

    fn internal_update(&self, group: &str, plural: &str, obj: Value, sub: Option<&str>) -> Result<Value, ApiError> {
        let rt = self.internal_rt(group, plural)?;
        let name = name_of(&obj);
        let ns = meta(&obj).get("namespace").and_then(Value::as_str).map(str::to_string);
        let key = key_for(&rt, ns.as_deref(), &name);
        let old = self
            .store
            .get(&key)
            .ok_or_else(|| ApiError::from_store(StoreError::NotFound, &rt, &name))?;
        let old = if super::controllers::hpa::api::versioned(&rt) {
            serve_builtin(&rt, old)
        } else {
            old
        };
        let expected = resource_version(&obj).or_else(|| {
            (is_crd(&rt) || event_peer(&key).is_some())
                .then(|| resource_version(&old))
                .flatten()
        });
        let prepared = self.prepare_update(&rt, &old, obj, sub, &name)?;
        let new = self.admit_internal_update(&rt, ns.as_deref().unwrap_or_default(), &name, &old, prepared.object, sub)?;
        self.commit_update(&rt, key, new, expected, prepared.peer.as_ref())
            .map_err(|e| ApiError::from_store(e, &rt, &name))
    }

    fn admit_internal_update(
        &self, rt: &ResourceType, ns: &str, name: &str, old: &Value, obj: Value, sub: Option<&str>,
    ) -> Result<Value, ApiError> {
        let mut new = self.admit_internal(rt, "UPDATE", ns, name, sub, Some(old), obj)?;
        self.track_fields_as(rt, Some(old), &mut new, None, CONTROLLER_MANAGER, sub);
        Ok(new)
    }

    /// Delete an object (background propagation: the garbage collector
    /// removes dependents).
    pub(crate) fn delete_named(&self, group: &str, plural: &str, ns: &str, name: &str) -> Result<Value, ApiError> {
        let rt = self.internal_rt(group, plural)?;
        let key = key_for(&rt, Some(ns), name);
        let old = self
            .store
            .get(&key)
            .ok_or_else(|| ApiError::from_store(StoreError::NotFound, &rt, name))?;
        self.admit_internal(&rt, "DELETE", ns, name, None, Some(&old), old.clone())?;
        self.delete_object(&rt, &key, old, None)
            .map_err(|e| ApiError::from_store(e, &rt, name))
    }

    pub(crate) fn tls(&self) -> Option<&tls::ServerTls> {
        self.tls.as_ref()
    }

    pub(crate) fn join_secret(&self) -> &str {
        &self.join_secret
    }

    pub(crate) fn join_lock(&self) -> &std::sync::Mutex<()> {
        &self.join_lock
    }

    pub(crate) fn cluster_network(&self) -> &join::ClusterNetwork {
        &self.network
    }

    /// A join token for this server.
    pub fn join_token(&self) -> String {
        join::Token::format(self.tls.as_ref().map(|t| t.ca_pem()), &self.join_secret)
    }

    /// The agent token: joins nodes, not servers, and is no admin credential.
    pub fn agent_token(&self) -> String {
        join::Token::format_agent(self.tls.as_ref().map(|t| t.ca_pem()), &self.join_secret)
    }

    /// `/metrics`
    pub(crate) fn render_metrics(&self) -> String {
        let mut out = String::new();
        self.metrics.render(&mut out);
        out.push_str(&self.request_metrics.render());
        if self.integrations().enable_rollout_policy {
            super::controllers::rollout::render_metrics(self, &mut out);
        }
        let st = self.store.stats();
        metrics::gauge(&mut out, "litek8s_store_objects", st.objects);
        metrics::gauge(&mut out, "litek8s_store_resource_version", st.resource_version);
        metrics::gauge(&mut out, "litek8s_store_wal_records", st.wal_records);
        metrics::gauge(&mut out, "litek8s_store_wal_bytes", st.wal_bytes);
        metrics::gauge(&mut out, "litek8s_store_compactions_total", st.compactions);
        metrics::gauge(&mut out, "litek8s_store_history_entries", st.history_entries);
        metrics::gauge(&mut out, "litek8s_store_history_bytes", st.history_bytes);
        metrics::gauge(&mut out, "litek8s_store_feed_receivers", st.feed_receivers);
        metrics::gauge(&mut out, "litek8s_agent_connections", self.hub.connected_count());
        metrics::gauge(&mut out, "litek8s_agent_streams", self.hub.stream_count());
        metrics::gauge(&mut out, "litek8s_process_resident_bytes", metrics::rss_bytes());
        out
    }
}

impl ApiError {
    pub(crate) fn is_conflict(&self) -> bool {
        self.code == StatusCode::CONFLICT && self.reason == "Conflict"
    }

    pub(crate) fn is_not_found(&self) -> bool {
        self.code == StatusCode::NOT_FOUND
    }

    pub(crate) fn is_forbidden(&self) -> bool {
        self.code == StatusCode::FORBIDDEN
    }

    pub(crate) fn is_already_exists(&self) -> bool {
        self.reason == "AlreadyExists"
    }
}

/// Equal apart from the resourceVersion.
/// The field manager of writes the in-process controllers make.
const CONTROLLER_MANAGER: &str = "kube-controller-manager";
/// Who the server's own writes are, to admission (kube-controller-manager's user).
const INTERNAL_USER: &str = "system:kube-controller-manager";

/// Store managedFields on an object (none if empty).
fn set_managed_fields(obj: &mut Value, entries: Vec<super::managed::Entry>) {
    let Some(m) = obj.get_mut("metadata").and_then(Value::as_object_mut) else { return };
    if entries.is_empty() {
        m.remove("managedFields");
    } else {
        m.insert("managedFields".into(), super::managed::encode(entries));
    }
}

fn same_content(a: &Value, b: &Value) -> bool {
    let strip = |v: &Value| {
        let mut v = v.clone();
        if let Some(m) = v.get_mut("metadata").and_then(Value::as_object_mut) {
            m.remove("resourceVersion");
        }
        v
    };
    strip(a) == strip(b)
}

fn partial_metadata(obj: &Value) -> Value {
    json!({
        "kind": "PartialObjectMetadata",
        "apiVersion": "meta.k8s.io/v1",
        "metadata": obj.get("metadata").cloned().unwrap_or_else(|| json!({})),
    })
}

/// A List object built from owned items. `json!({"items": items})` would
/// copy every item (serde_json::to_value) before serializing it.
fn list_value(kind: String, api_version: String, metadata: Value, items: Vec<Value>) -> Value {
    let mut list = serde_json::Map::with_capacity(4);
    list.insert("kind".into(), Value::String(kind));
    list.insert("apiVersion".into(), Value::String(api_version));
    list.insert("metadata".into(), metadata);
    list.insert("items".into(), Value::Array(items));
    Value::Object(list)
}

/// Whether a stored object passes the list's selectors.
fn stored_selected(json: &[u8], labels: &LabelSelector, fields: &FieldSelector) -> bool {
    if fields.is_empty() {
        #[derive(serde::Deserialize)]
        struct Labels {
            #[serde(default)]
            metadata: Meta,
        }
        #[derive(serde::Deserialize, Default)]
        struct Meta {
            #[serde(default)]
            labels: Option<Value>,
        }
        return serde_json::from_slice::<Labels>(json).is_ok_and(|o| labels.matches_labels(o.metadata.labels.as_ref()));
    }
    let obj: Value = serde_json::from_slice(json).unwrap_or(Value::Null);
    labels.matches(&obj) && fields.matches(&obj)
}

struct ListContinuation {
    after: String,
    issued: i64,
    rv: Option<u64>,
}

fn list_continuation(req: &Req) -> Result<Option<ListContinuation>, ApiError> {
    let Some(token) = req.q("continue") else { return Ok(None) };
    let b64 = base64::engine::general_purpose::STANDARD;
    let now = chrono::Utc::now().timestamp();
        let raw = b64
            .decode(token)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .ok_or_else(|| ApiError::bad_request("invalid continue token"))?;
        let (after, at, token_rv) = match serde_json::from_str::<Value>(&raw) {
            Ok(t) if t.is_object() => (
                t.get("start").and_then(Value::as_str).unwrap_or_default().to_string(),
                t.get("t").and_then(Value::as_i64).unwrap_or(now),
                t.get("rv").and_then(Value::as_u64),
            ),
            _ => (raw, now, None),
        };
        if now.saturating_sub(at) > CONTINUE_TTL_SECS {
            let fresh = b64.encode(json!({"start": after, "t": now}).to_string());
            let mut e = ApiError::new(
                StatusCode::GONE,
                "Expired",
                "The provided continue parameter is too old to display a consistent list result. You can start a new list without the continue parameter, or use the continue token in this response to retrieve the remainder of the results. Continuing with the provided token results in an inconsistent list - objects that were created, modified, or deleted between the time the first chunk was returned and now may show up in the list.",
            );
            e.list_meta = Some(json!({"continue": fresh}));
            return Err(e);
        }
    Ok(Some(ListContinuation { after, issued: at, rv: token_rv }))
}

fn list_limit(req: &Req) -> Option<usize> {
    req.q("limit").and_then(|l| l.parse::<usize>().ok()).filter(|l| *l > 0)
}

/// Page items in store order and carry the first page's revision forward.
fn paginate<T>(items: &mut Vec<T>, cursor: impl Fn(&T) -> (&str, &str), req: &Req, continuation: Option<ListContinuation>, list_rv: &mut u64) -> (Option<String>, Option<usize>) {
    let b64 = base64::engine::general_purpose::STANDARD;
    let issued = if let Some(continuation) = continuation {
        if let Some(rv) = continuation.rv {
            *list_rv = rv;
        }
        let after = continuation.after.split_once('/').unwrap_or(("", &continuation.after));
        items.retain(|o| cursor(o) > after);
        continuation.issued
    } else {
        chrono::Utc::now().timestamp()
    };
    let mut cont = None;
    let mut remaining = None;
    if let Some(limit) = list_limit(req) {
        if items.len() > limit {
            remaining = Some(items.len() - limit);
            items.truncate(limit);
            cont = items.last().map(|o| {
                let (ns, name) = cursor(o);
                b64.encode(json!({"start": format!("{ns}/{name}"), "t": issued, "rv": *list_rv}).to_string())
            });
        }
    }
    (cont, remaining)
}

fn item_cursor(obj: &Value) -> String {
    let (ns, name) = item_order(obj);
    format!("{ns}/{name}")
}

fn item_order(obj: &Value) -> (&str, &str) {
    let m = meta(obj);
    (
        m.get("namespace").and_then(Value::as_str).unwrap_or_default(),
        m.get("name").and_then(Value::as_str).unwrap_or_default()
    )
}

/// The `autoscaling/v1` Scale view of a workload.
fn scale_of(obj: &Value) -> Value {
    let m = meta(obj);
    let selector = obj
        .pointer("/spec/selector/matchLabels")
        .and_then(Value::as_object)
        .map(|labels| {
            labels
                .iter()
                .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or_default()))
                .collect::<Vec<_>>()
                .join(",")
        })
        .unwrap_or_default();
    json!({
        "kind": "Scale",
        "apiVersion": "autoscaling/v1",
        "metadata": {
            "name": m.get("name"),
            "namespace": m.get("namespace"),
            "uid": m.get("uid"),
            "resourceVersion": m.get("resourceVersion"),
            "creationTimestamp": m.get("creationTimestamp"),
        },
        "spec": {"replicas": obj.pointer("/spec/replicas").and_then(Value::as_i64).unwrap_or(0)},
        "status": {
            "replicas": obj.pointer("/status/replicas").and_then(Value::as_i64).unwrap_or(0),
            "selector": selector,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn crd_wal_cleanup_resumes_after_a_child_append_fails() -> anyhow::Result<()> {
        use crate::kube::controllers::{self, util};

        let dir = tempfile::tempdir()?;
        let open = || ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false);
        let definition = json!({
            "metadata": {"name": "widgets.example.dev"},
            "spec": {
                "group": "example.dev", "scope": "Namespaced",
                "names": {"plural": "widgets", "kind": "Widget"},
                "versions": [{"name": "v1", "served": true, "storage": true}],
            },
        });
        let name = "widgets.example.dev";
        let child = ObjectKey::new("example.dev", "widgets", "kube-system", "retained");
        let removed = ObjectKey::new("example.dev", "widgets", "default", "removed");
        let pending_create;
        let retained;
        let marked;
        {
            let api = open()?;
            api.create_object(CRD_GROUP, CRD_RESOURCE, None, definition.clone())?;
            let resource = api.resource(&child.group, &child.resource).unwrap();
            pending_create = api.crd_create_precondition(&resource)?;
            api.create_object(&removed.group, &removed.resource, Some(&removed.namespace),
                json!({"metadata":{"name":removed.name}}))?;
            retained = api.create_object(&child.group, &child.resource, Some(&child.namespace),
                json!({"metadata":{"name":child.name}}))?;

            marked = api.delete_named(CRD_GROUP, CRD_RESOURCE, "", name)?;
            assert!(has_crd_cleanup_finalizer(&marked));
            assert!(util::is_deleting(&marked));
            assert_eq!(util::condition(&marked, "Terminating").unwrap()["reason"], "InstanceDeletionPending");
            let late = ObjectKey::new("example.dev", "widgets", "default", "late");
            assert_eq!(api.store.create_checked(late, json!({"metadata":{"name":"late"}}), pending_create.clone()), Err(StoreError::Conflict));

            let mark_rv = resource_version(&marked).unwrap();
            api.store.make_wal_appender_read_only_at(mark_rv + 2);
            let failure = api.reconcile_crd_cleanup(name).unwrap_err();
            assert_eq!(failure.code, StatusCode::GATEWAY_TIMEOUT);
            assert_eq!(failure.details.unwrap()["name"], child.name);
            assert!(!api.storage_ready());
            assert_eq!(api.store.current_rv(), mark_rv + 1);
            assert!(api.store.get(&removed).is_none());
            assert_eq!(api.store.get(&child), Some(retained.clone()));
            assert_eq!(api.delete_named(CRD_GROUP, CRD_RESOURCE, "", name)?, marked);
        }

        let previous = {
            let api = Arc::new(open()?);
            assert_eq!(api.get_object(CRD_GROUP, CRD_RESOURCE, "", name), Some(marked.clone()));
            assert!(api.resource(&child.group, &child.resource).is_some());
            assert!(api.store.get(&removed).is_none());
            assert_eq!(api.store.get(&child), Some(retained));
            let controllers = tokio::spawn(controllers::run(api.clone()));
            tokio::time::timeout(Duration::from_secs(5), async {
                while api.get_object(CRD_GROUP, CRD_RESOURCE, "", name).is_some() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await?;
            controllers.abort();
            let _ = controllers.await;
            assert!(api.store.get(&child).is_none());
            Arc::downgrade(&api)
        };

        tokio::time::timeout(Duration::from_secs(5), async {
            while previous.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
        }).await.context("the restarted API server did not release the WAL")?;
        let api = open()?;
        assert!(api.get_object(CRD_GROUP, CRD_RESOURCE, "", name).is_none());
        api.create_object(CRD_GROUP, CRD_RESOURCE, None, definition)?;
        assert_eq!(api.store.create_checked(child.clone(), json!({"metadata":{"name":"retained"}}),
            pending_create), Err(StoreError::Conflict));
        assert!(api.store.keys_of_resource("example.dev", "widgets").is_empty());
        let stale_parent = Some((ObjectKey::new(CRD_GROUP, CRD_RESOURCE, "", name), resource_version(&marked).unwrap()));
        let resource = api.resource(&child.group, &child.resource).unwrap();
        for finalizers in [json!([]), json!(["example.dev/hold"])] {
            let replacement = api.create_object(&child.group, &child.resource, Some(&child.namespace),
                json!({"metadata":{"name":child.name, "finalizers":finalizers}}))?;
            assert_eq!(api.delete_object_grace(&resource, &child, replacement.clone(), resource_version(&replacement), None, stale_parent.clone()),
                Err(StoreError::Conflict));
            assert_eq!(api.store.get(&child), Some(replacement));
            api.store.delete(&child, None).unwrap();
        }
        Ok(())
    }

    #[test]
    fn event_mirror_must_create_if_the_observed_peer_was_absent() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let core = ObjectKey::new("", "events", "default", "event");
        let alternate = event_peer(&core).unwrap();
        let event = api.store.create(core.clone(), json!({
            "apiVersion":"v1", "kind":"Event",
            "metadata":{"name":"event", "namespace":"default", "uid":"same"}
        })).unwrap();
        let observed = api.observe_event_peer(&core, &event).unwrap().unwrap();
        let mut new_peer = events::convert(&alternate.group, event.clone());
        new_peer["metadata"]["finalizers"] = json!(["example.dev/late"]);
        let new_peer = api.store.create(alternate.clone(), new_peer).unwrap();
        assert_eq!(api.mirror_event("", &event, Some(&observed)), Err(StoreError::AlreadyExists));
        assert_eq!(api.store.get(&alternate), Some(new_peer));
        Ok(())
    }

    #[test]
    fn event_deletion_recovery_preserves_newer_peer_finalizers() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let api = ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false)?;
        let core = ObjectKey::new("", "events", "default", "held");
        let alternate = event_peer(&core).unwrap();
        let mut event = api.create_object("", "events", Some("default"), json!({
            "metadata":{"name":"held", "finalizers":["example.dev/original"]}
        }))?;
        event["metadata"]["deletionTimestamp"] = json!(now_rfc3339());
        let marked = api.store.update(core.clone(), event.clone(), resource_version(&event)).unwrap();
        let mut peer = api.store.get(&alternate).unwrap();
        peer["metadata"]["finalizers"] = json!(["example.dev/original", "example.dev/new"]);
        api.store.update(alternate.clone(), peer, None).unwrap();
        drop(api);

        let api = ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false)?;
        let observed = api.observe_event_peer(&core, &marked).unwrap().unwrap();
        let mut newer = api.store.get(&alternate).unwrap();
        newer["metadata"]["finalizers"] = json!(["example.dev/original", "example.dev/new", "example.dev/later"]);
        api.store.update(alternate.clone(), newer, None).unwrap();
        assert_eq!(api.sync_event_deletion(&core, &marked, Some(&observed)), Err(StoreError::Conflict));

        let mut newer_source = marked.clone();
        newer_source["metadata"]["labels"] = json!({"changed": "after-observation"});
        api.store.update(core.clone(), newer_source, resource_version(&marked)).unwrap();
        // Recreate the earlier ordering without changing the Event identity.
        let newer = api.store.get(&alternate).unwrap();
        api.store.update(alternate.clone(), newer, None).unwrap();
        let observed = api.observe_event_peer(&core, &marked).unwrap().unwrap();
        assert_eq!(api.sync_event_deletion(&core, &marked, Some(&observed)), Err(StoreError::Conflict));
        api.reconcile_event_delete("default", "held")?;
        for key in [&core, &alternate] {
            let object = api.store.get(key).unwrap();
            assert_eq!(object["metadata"]["deletionTimestamp"], marked["metadata"]["deletionTimestamp"]);
            assert_eq!(object["metadata"]["finalizers"], json!(["example.dev/original", "example.dev/new", "example.dev/later"]));
        }
        Ok(())
    }

    #[tokio::test]
    async fn event_cleanup_uses_core_authority_for_equal_revisions() -> anyhow::Result<()> {
        use http_body_util::BodyExt;

        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let core = ObjectKey::new("", "events", "default", "tied");
        let alternate = event_peer(&core).unwrap();
        for core_holds in [true, false] {
            let row = |group: &str, held: bool| {
                let mut event = events::convert(group, json!({
                    "apiVersion":"v1", "kind":"Event", "message":"tied",
                    "metadata":{"name":"tied", "namespace":"default", "uid":"same",
                        "deletionTimestamp":"2026-01-02T03:04:05Z"}
                }));
                if held {
                    event["metadata"]["finalizers"] = json!(["example.dev/hold"]);
                }
                event
            };
            let rv = api.store.current_rv() + 1;
            api.store.apply_external(vec![
                (core.clone(), Some(row("", core_holds)), rv),
                (alternate.clone(), Some(row(&alternate.group, !core_holds)), rv),
            ]);
            for group in EVENT_GROUPS {
                let rt = api.builtin(group, "events");
                let get = event_request(Method::GET, Value::Null);
                let response = api.get(&rt, Some("default"), "tied", &get).await?;
                let object: Value = serde_json::from_slice(&response.into_body().collect().await?.to_bytes())?;
                assert_eq!(has_finalizers(&object), core_holds);
            }
            api.reconcile_event_delete("default", "tied")?;
            for key in [&core, &alternate] {
                if core_holds {
                    assert!(has_finalizers(&api.store.get(key).unwrap()));
                } else {
                    assert!(api.store.get(key).is_none());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn pending_event_recovery_restores_authoritative_peer_payload() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let core = ObjectKey::new("", "events", "default", "pending");
        let alternate = event_peer(&core).unwrap();
        let event = api.store.create(core.clone(), json!({
            "apiVersion":"v1", "kind":"Event", "message":"stale", "reason":"Previous",
            "metadata":{"name":"pending", "namespace":"default", "uid":"same",
                "labels":{"side":"old"}, "deletionTimestamp":"2026-01-02T03:04:05Z",
                "deletionGracePeriodSeconds":0}
        })).unwrap();
        let peer = api.store.create(alternate.clone(), json!({
            "apiVersion":"events.k8s.io/v1", "kind":"Event", "note":"current", "reason":"Latest",
            "regarding":{"kind":"Pod", "name":"example"},
            "metadata":{"name":"pending", "namespace":"default", "uid":"same",
                "labels":{"side":"authoritative"}, "finalizers":["example.dev/hold"]}
        })).unwrap();
        api.reconcile_event_delete("default", "pending")?;
        assert_eq!(api.get_object("", "events", "default", "pending").unwrap()["message"], "current");
        // The restored physical row queues another pass to sync its peer.
        api.reconcile_event_delete("default", "pending")?;
        for key in [&core, &alternate] {
            let object = api.store.get(key).unwrap();
            let mut expected = events::convert(&key.group, peer.clone());
            copy_event_deletion_meta(&event, expected["metadata"].as_object_mut().unwrap());
            expected["metadata"]["resourceVersion"] = object["metadata"]["resourceVersion"].clone();
            assert_eq!(events::convert(&key.group, object), expected);
        }
        Ok(())
    }

    #[tokio::test]
    async fn event_creation_fences_an_alternate_key_inserted_at_commit() -> anyhow::Result<()> {
        struct Applier {
            store: std::sync::Weak<Store>,
            alternate: ObjectKey,
        }
        impl super::super::store::Replicator for Applier {
            fn replicate(&self, mutation: Mutation) -> Result<Value, StoreError> {
                let store = self.store.upgrade().unwrap();
                assert_eq!(mutation.kind, MutationKind::Create);
                assert_eq!(mutation.absent.as_ref(), Some(&self.alternate));
                let late = Mutation::new(MutationKind::Create, self.alternate.clone(), Some(json!({
                    "apiVersion":"events.k8s.io/v1", "kind":"Event",
                    "metadata":{"name":"held", "namespace":"default", "uid":"older"}
                })), None).unwrap();
                store.apply(&late)?;
                store.apply(&mutation)
            }
        }

        for group in EVENT_GROUPS {
            for http in [true, false] {
                let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
                let core = ObjectKey::new("", "events", "default", "held");
                let alternate = event_peer(&core).unwrap();
                api.store.set_replicator(Arc::new(Applier {
                    store: Arc::downgrade(&api.store), alternate: alternate.clone(),
                }));
                let body = json!({"metadata":{"name":"held"}});
                let error = if http {
                    let rt = api.builtin(group, "events");
                    api.create(&rt, Some("default"), &event_request(Method::POST, body)).await.unwrap_err()
                } else {
                    api.create_object(group, "events", Some("default"), body).unwrap_err()
                };
                assert!(error.is_already_exists());
                assert!(api.store.get(&core).is_none());
                assert_eq!(api.store.get(&alternate).unwrap()["metadata"]["uid"], "older");
            }
        }
        Ok(())
    }

    fn event_request(method: Method, body: Value) -> Req {
        Req {
            method, path: String::new(), query: HashMap::new(), raw_query: String::new(),
            accept: String::new(), content_type: "application/json".into(),
            body: serde_json::to_vec(&body).unwrap().into(),
            headers: Default::default(), upgrade: Default::default(), user: None,
        }
    }

    #[tokio::test]
    async fn event_api_groups_share_resource_versions_and_conditional_writes() -> anyhow::Result<()> {
        use http_body_util::BodyExt;

        async fn body(response: Response<Body>) -> anyhow::Result<Value> {
            Ok(serde_json::from_slice(&response.into_body().collect().await?.to_bytes())?)
        }
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let core = api.builtin("", "events");
        let alternate = api.builtin("events.k8s.io", "events");
        let ns = Some("default");
        let mut watch = event_request(Method::GET, Value::Null);
        watch.query.insert("resourceVersion".into(), api.store.current_rv().to_string());
        let mut core_watch = api.watch(&core, ns, &watch)?;
        let mut alternate_watch = api.watch(&alternate, ns, &watch)?;
        let create = event_request(Method::POST, json!({
            "metadata":{"name":"shared"}, "note":"before",
            "reportingController":"example.dev/controller",
            "deprecatedSource":{"host":"worker-1"}
        }));
        let created = body(api.create(&alternate, ns, &create).await?).await?;
        assert_eq!(created["apiVersion"], "events.k8s.io/v1");
        let get = event_request(Method::GET, Value::Null);
        let core_get = body(api.get(&core, ns, "shared", &get).await?).await?;
        let alternate_get = body(api.get(&alternate, ns, "shared", &get).await?).await?;
        let source = json!({"component":"example.dev/controller", "host":"worker-1"});
        assert_eq!(created["deprecatedSource"], source);
        assert_eq!(alternate_get["deprecatedSource"], source);
        assert_eq!(core_get["source"], source);
        let rv = &created["metadata"]["resourceVersion"];
        assert_eq!(rv, &core_get["metadata"]["resourceVersion"]);
        assert_eq!(rv, &alternate_get["metadata"]["resourceVersion"]);
        for rt in [&core, &alternate] {
            let listed = body(api.list(rt, ns, &get).await?).await?;
            assert_eq!(rv, &listed["items"][0]["metadata"]["resourceVersion"]);
        }

        let mut put = core_get;
        put["message"] = json!("after");
        let updated = body(api.update(&core, ns, "shared", None, &event_request(Method::PUT, put)).await?).await?;
        let after_update = &updated["metadata"]["resourceVersion"];
        assert_ne!(rv, after_update);
        let mut patch = event_request(Method::PATCH, json!({
            "metadata":{"resourceVersion":after_update}, "note":"patched"
        }));
        patch.content_type = "application/merge-patch+json".into();
        let patched = body(api.patch(&alternate, ns, "shared", None, &patch).await?).await?;
        let after_patch = &patched["metadata"]["resourceVersion"];
        assert_ne!(after_update, after_patch);

        let stale = event_request(Method::DELETE, json!({"preconditions":{"resourceVersion":rv}}));
        assert_eq!(api.delete(&core, ns, "shared", &stale).await.unwrap_err().code, StatusCode::CONFLICT);
        let valid = event_request(Method::DELETE, json!({"preconditions":{"resourceVersion":after_patch}}));
        let deleted = body(api.delete(&core, ns, "shared", &valid).await?).await?;
        assert_eq!(api.get(&alternate, ns, "shared", &get).await.unwrap_err().code, StatusCode::NOT_FOUND);

        for watch in [&mut core_watch, &mut alternate_watch] {
            for (kind, rv) in [("ADDED", rv), ("MODIFIED", after_update), ("MODIFIED", after_patch)] {
                let frame = tokio::time::timeout(Duration::from_secs(2), watch.body_mut().frame()).await?.unwrap()?;
                let event: Value = serde_json::from_slice(&frame.into_data().unwrap())?;
                assert_eq!(event["type"], kind);
                assert_eq!(&event["object"]["metadata"]["resourceVersion"], rv);
                assert!(event["object"].get("litek8sEventMirroredFrom").is_none());
            }
            let frame = tokio::time::timeout(Duration::from_secs(2), watch.body_mut().frame()).await?.unwrap()?;
            let event: Value = serde_json::from_slice(&frame.into_data().unwrap())?;
            assert_eq!(event["type"], "DELETED");
            assert_eq!(event["object"]["metadata"]["resourceVersion"], deleted["metadata"]["resourceVersion"]);
        }
        Ok(())
    }

    #[test]
    fn event_writes_report_a_failed_mirror_wal_append() -> anyhow::Result<()> {
        for update in [false, true] {
            let dir = tempfile::tempdir()?;
            let api = ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false)?;
            let input = json!({"metadata":{"name":"event"}, "message":"original"});
            let mirror = ObjectKey::new("events.k8s.io", "events", "default", "event");
            let old_mirror;
            let result = if update {
                let mut stored = api.create_object("", "events", Some("default"), input)?;
                old_mirror = api.store.get(&mirror);
                stored["message"] = json!("updated");
                api.store.make_wal_appender_read_only_at(api.store.current_rv() + 2);
                api.update_object("", "events", stored)
            } else {
                old_mirror = None;
                api.store.make_wal_appender_read_only_at(api.store.current_rv() + 2);
                api.create_object("", "events", Some("default"), input)
            };
            let error = result.unwrap_err();
            assert_eq!(error.code, StatusCode::GATEWAY_TIMEOUT);
            assert!(error.message.contains("failed to append to WAL"));
            assert!(api.get_object("", "events", "default", "event").is_some());
            assert_eq!(api.store.get(&mirror), old_mirror);
        }
        Ok(())
    }

    #[tokio::test]
    async fn event_delete_resumes_after_a_failed_wal_append() -> anyhow::Result<()> {
        for (group, fail_at) in [("", 2), ("events.k8s.io", 3)] {
            let dir = tempfile::tempdir()?;
            let open = || ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false);
            let key = ObjectKey::new(group, "events", "default", "mirrored");
            let mirror = ObjectKey::new(event_mirror_group(&key.group, &key.resource).unwrap(), "events", "default", "mirrored");
            {
                let api = open()?;
                api.create_object(group, "events", Some("default"), json!({"metadata":{"name":"mirrored"}}))?;
                api.store.make_wal_appender_read_only_at(api.store.current_rv() + fail_at);
                let error = api.delete_named(group, "events", "default", "mirrored").unwrap_err();
                assert_eq!(error.code, StatusCode::GATEWAY_TIMEOUT);
                assert!(error.message.contains("failed to append to WAL"));
            }
            let api = Arc::new(open()?);
            assert!(api.store.get(&key).is_some_and(|event| event_delete_pending(&event)));
            assert_eq!(api.store.get(&mirror).is_some(), fail_at == 2);
            let controller = tokio::spawn(super::super::controllers::run(api.clone()));
            let result = tokio::time::timeout(Duration::from_secs(3), async {
                while api.store.get(&key).is_some() || api.store.get(&mirror).is_some() {
                    tokio::task::yield_now().await;
                }
            }).await;
            controller.abort();
            let _ = controller.await;
            result.context("Event deletion did not resume after restart")?;
            let (objects, _) = Store::read_wal(&dir.path().join("objects.wal"))?;
            assert!(objects.iter().all(|(stored, _)| stored != &key && stored != &mirror));
        }
        Ok(())
    }

    #[test]
    fn event_cleanup_preserves_a_replacement_and_fences_stale_mirroring() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let key = ObjectKey::new("", "events", "default", "event");
        let mirror = ObjectKey::new("events.k8s.io", "events", "default", "event");
        let original = api.create_object("", "events", Some("default"), json!({"metadata":{"name":"event"}}))?;
        let mut marked = original.clone();
        marked["metadata"]["deletionTimestamp"] = json!(now_rfc3339());
        let marked = api.store.update(key.clone(), marked, resource_version(&original)).unwrap();
        api.store.delete(&mirror, None).unwrap();
        assert_eq!(
            api.mirror_event("", &original, None),
            Err(StoreError::Conflict)
        );
        assert!(api.store.get(&mirror).is_none());

        let replacement = api.store.create(mirror.clone(), json!({"metadata":{"name":"event","uid":"replacement"}})).unwrap();
        api.finish_event_delete(&key, marked).unwrap();
        assert!(api.store.get(&key).is_none());
        assert_eq!(api.store.get(&mirror), Some(replacement));
        Ok(())
    }

    #[test]
    fn event_cleanup_waits_for_a_user_finalizer() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        for group in EVENT_GROUPS {
            let other = event_mirror_group(group, "events").unwrap();
            api.create_object(group, "events", Some("default"), json!({"metadata":{
                "name":"event", "finalizers":["example.dev/hold"]
            }}))?;
            let held = api.delete_named(group, "events", "default", "event")?;
            api.reconcile_event_delete("default", "event")?;
            assert_eq!(api.get_object(group, "events", "default", "event"), Some(held));

            let mut mirror = api.get_object(other, "events", "default", "event").unwrap();
            mirror["metadata"]["finalizers"] = json!([]);
            api.update_object(other, "events", mirror)?;
            assert!(api.get_object(other, "events", "default", "event").is_none());
            assert!(api.get_object(group, "events", "default", "event").is_none());
        }
        Ok(())
    }

    #[tokio::test]
    async fn event_foreground_deletion_preserves_finalizers_across_api_groups() -> anyhow::Result<()> {
        for fail_mirror in [false, true] {
            let dir = tempfile::tempdir()?;
            let open = || ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false);
            let target = "pending";
            let core = ObjectKey::new("", "events", "default", target);
            let alternate = ObjectKey::new("events.k8s.io", "events", "default", target);
            {
                let api = Arc::new(open()?);
                api.create_object("", "events", Some("default"), json!({"metadata":{"name":target}}))?;
                if fail_mirror {
                    api.store.make_wal_appender_read_only_at(api.store.current_rv() + 2);
                }
                let req = Req {
                    method: Method::DELETE, path: format!("/api/v1/namespaces/default/events/{target}"),
                    query: HashMap::from([("propagationPolicy".into(), "Foreground".into())]),
                    raw_query: String::new(), accept: String::new(), content_type: "application/json".into(),
                    body: Bytes::new(), headers: Default::default(), upgrade: Default::default(), user: None,
                };
                let rt = api.resource("", "events").unwrap();
                let response = api.delete(&rt, Some("default"), target, &req).await;
                if fail_mirror {
                    assert_eq!(response.unwrap_err().code, StatusCode::GATEWAY_TIMEOUT);
                    assert!(!has_finalizers(&api.store.get(&alternate).unwrap()));
                    assert!(!super::super::controllers::util::is_deleting(&api.store.get(&alternate).unwrap()));
                } else {
                    assert_eq!(response?.status(), StatusCode::OK);
                    assert!(has_finalizers(&api.store.get(&alternate).unwrap()));
                }
            }
            let api = open()?;
            let mut alternate_update = api.store.get(&alternate).unwrap();
            alternate_update["metadata"]["labels"] = json!({"verify":"label-only"});
            api.update_object("events.k8s.io", "events", alternate_update)?;
            for key in [&core, &alternate] {
                let current = api.store.get(key).unwrap();
                assert_eq!(current.pointer("/metadata/finalizers/0"), Some(&json!("foregroundDeletion")));
                assert!(super::super::controllers::util::is_deleting(&current));
            }
            let mut remove = api.store.get(&alternate).unwrap();
            remove["metadata"]["finalizers"] = json!([]);
            api.update_object("events.k8s.io", "events", remove)?;
            assert!(api.store.get(&core).is_none() && api.store.get(&alternate).is_none());
        }
        Ok(())
    }

    #[tokio::test]
    async fn event_watch_receives_same_revision_external_delete() -> anyhow::Result<()> {
        use http_body_util::BodyExt;

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let core = ObjectKey::new("", "events", "default", "shared-rv");
        let alternate = ObjectKey::new("events.k8s.io", "events", "default", "shared-rv");
        let base = api.store.current_rv();
        api.store.apply_external(vec![
            (core.clone(), Some(json!({"apiVersion":"v1","kind":"Event","metadata":{"name":"shared-rv","namespace":"default","uid":"u1"}})), base + 1),
            (alternate.clone(), Some(json!({"apiVersion":"events.k8s.io/v1","kind":"Event","metadata":{"name":"shared-rv","namespace":"default","uid":"u1"}})), base + 2),
        ]);
        let since = (base + 2).to_string();
        let req = Req {
            method: Method::GET, path: "/apis/events.k8s.io/v1/namespaces/default/events".into(),
            query: HashMap::from([("watch".into(), "true".into()), ("resourceVersion".into(), since)]),
            raw_query: String::new(), accept: String::new(), content_type: String::new(),
            body: Bytes::new(), headers: Default::default(), upgrade: Default::default(), user: None,
        };
        let rt = api.resource("events.k8s.io", "events").unwrap();
        let mut resp = api.watch(&rt, Some("default"), &req)?;
        let delete_rv = base + 3;
        api.store.apply_external(vec![(core, None, delete_rv), (alternate, None, delete_rv)]);
        let frame = tokio::time::timeout(Duration::from_secs(2), resp.body_mut().frame())
            .await
            .context("timed out waiting for same-revision DELETED watch event")?
            .context("watch stream ended")??;
        let data = frame.into_data().unwrap();
        let event: Value = serde_json::from_slice(&data)?;
        assert_eq!(event["type"], "DELETED");
        assert_eq!(event.pointer("/object/metadata/name"), Some(&json!("shared-rv")));
        assert_eq!(event.pointer("/object/metadata/resourceVersion"), Some(&json!(delete_rv.to_string())));
        Ok(())
    }

    #[tokio::test]
    async fn event_collision_watch_requires_relist_and_keeps_survivor_writable() -> anyhow::Result<()> {
        use http_body_util::BodyExt;

        async fn body(response: Response<Body>) -> anyhow::Result<Value> {
            Ok(serde_json::from_slice(&response.into_body().collect().await?.to_bytes())?)
        }

        async fn next(response: &mut Response<Body>) -> anyhow::Result<Value> {
            let frame = tokio::time::timeout(Duration::from_secs(2), response.body_mut().frame())
                .await?.context("watch ended")??;
            Ok(serde_json::from_slice(&frame.into_data().unwrap())?)
        }

        async fn assert_expired(mut response: Response<Body>) -> anyhow::Result<()> {
            assert_eq!(response.status(), StatusCode::OK);
            let expired = next(&mut response).await?;
            assert_eq!(expired["type"], "ERROR");
            assert_eq!(expired["object"]["reason"], "Expired");
            assert_eq!(expired["object"]["code"], 410);
            assert!(expired.pointer("/object/metadata/resourceVersion").is_none());
            assert!(tokio::time::timeout(Duration::from_secs(2), response.body_mut().frame()).await?.is_none());
            Ok(())
        }

        for restart in [false, true] {
            let dir = tempfile::tempdir()?;
            let open = || ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false);
            let api = Arc::new(open()?);
            let core_key = ObjectKey::new("", "events", "default", "collision");
            let alternate_key = event_peer(&core_key).unwrap();
            for (key, uid) in [(&core_key, "survivor"), (&alternate_key, "removed")] {
                let object = events::convert(&key.group, json!({
                    "apiVersion":"v1", "kind":"Event", "message":uid,
                    "metadata":{"name":"collision", "namespace":"default", "uid":uid}
                }));
                api.store.create(key.clone(), object).unwrap();
            }
            let ns = Some("default");
            let alternate = api.builtin(&alternate_key.group, "events");
            let get = event_request(Method::GET, Value::Null);
            let listed = body(api.list(&alternate, ns, &get).await?).await?;
            let since = listed["metadata"]["resourceVersion"].as_str().unwrap();
            assert_eq!(listed["items"][0]["metadata"]["uid"], "removed");
            let mut watch = event_request(Method::GET, Value::Null);
            watch.query.insert("resourceVersion".into(), since.into());
            watch.query.insert("fieldSelector".into(), "metadata.name=collision".into());
            watch.query.insert("timeoutSeconds".into(), "2".into());
            let live = api.watch(&alternate, ns, &watch)?;

            let delete = event_request(Method::DELETE, json!({"preconditions":{"uid":"removed"}}));
            let deleted = body(api.delete(&alternate, ns, "collision", &delete).await?).await?;
            assert_eq!(deleted["metadata"]["uid"], "removed");
            assert_expired(live).await?;
            // Reconnecting at the last pre-collision list cursor also gets
            // the relist signal. The error itself advertises no cursor.
            assert_expired(api.watch(&alternate, ns, &watch)?).await?;
            let relist = body(api.list(&alternate, ns, &get).await?).await?;
            let survivor = &relist["items"][0];
            assert_eq!(survivor["metadata"]["uid"], "survivor");
            assert_eq!(survivor["note"], "survivor");
            assert_eq!(relist["metadata"]["resourceVersion"], deleted["metadata"]["resourceVersion"]);
            assert!(resource_version(survivor).unwrap() < resource_version(&relist).unwrap());

            let api = if restart {
                let previous = Arc::downgrade(&api);
                drop(api);
                tokio::time::timeout(Duration::from_secs(3), async {
                    while previous.upgrade().is_some() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }).await?;
                Arc::new(open()?)
            } else {
                api
            };
            assert_expired(api.watch(&alternate, ns, &watch)?).await?;
            watch.query.insert("resourceVersion".into(), survivor["metadata"]["resourceVersion"].as_str().unwrap().into());
            assert_expired(api.watch(&alternate, ns, &watch)?).await?;
            assert_eq!(body(api.get(&alternate, ns, "collision", &get).await?).await?, *survivor);
            let listed = body(api.list(&alternate, ns, &get).await?).await?;
            assert_eq!(listed["items"], json!([survivor]));
            watch.query.insert("resourceVersion".into(), listed["metadata"]["resourceVersion"].as_str().unwrap().into());
            let mut resumed = api.watch(&alternate, ns, &watch)?;

            let mut patch = event_request(Method::PATCH, json!({
                "metadata":{"resourceVersion":survivor["metadata"]["resourceVersion"]},
                "note":"updated"
            }));
            patch.content_type = "application/merge-patch+json".into();
            let updated = body(api.patch(&alternate, ns, "collision", None, &patch).await?).await?;
            assert_eq!(updated["metadata"]["uid"], "survivor");
            assert_eq!(updated["note"], "updated");
            assert_eq!(next(&mut resumed).await?, json!({"type":"MODIFIED", "object":updated}));
        }
        Ok(())
    }

    #[tokio::test]
    async fn event_collision_watch_applies_selectors_to_both_identities() -> anyhow::Result<()> {
        use http_body_util::BodyExt;

        async fn next(response: &mut Response<Body>) -> anyhow::Result<Value> {
            let data = tokio::time::timeout(Duration::from_secs(2), response.body_mut().frame())
                .await?.context("watch ended")??.into_data().unwrap();
            Ok(serde_json::from_slice(&data)?)
        }

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let core = ObjectKey::new("", "events", "default", "collision");
        let alternate = event_peer(&core).unwrap();
        let sibling = ObjectKey::new("", "events", "default", "sibling");
        let row = |name, uid, label, reason| json!({
            "apiVersion":"v1", "kind":"Event", "reason":reason,
            "metadata":{"name":name, "namespace":"default", "uid":uid, "labels":{"track":label}}
        });
        let since = api.store.current_rv() + 2;
        api.store.apply_external(vec![
            (core.clone(), Some(row("collision", "survivor", "new", "New")), since - 1),
            (alternate.clone(), Some(events::convert(&alternate.group, row("collision", "removed", "old", "Old"))), since),
        ]);
        let rt = api.builtin(&alternate.group, "events");
        let open = |ns, labels: &str, fields: &str| {
            let mut req = event_request(Method::GET, Value::Null);
            req.query.extend([
                ("resourceVersion".into(), since.to_string()),
                ("labelSelector".into(), labels.into()),
                ("fieldSelector".into(), fields.into()),
                ("timeoutSeconds".into(), "2".into()),
            ]);
            api.watch(&rt, ns, &req)
        };
        for replay in [false, true] {
            let mut old = open(Some("default"), "track=old", "reason=Old")?;
            let mut new = open(Some("default"), "track=new", "reason=New")?;
            let mut unaffected = open(Some("default"), "track=old", "reason=New")?;
            let mut by_name = open(Some("default"), "", "metadata.name=sibling")?;
            let mut by_namespace = open(Some("other"), "", "metadata.name=collision")?;
            if !replay {
                // The sibling also matches the old watch. Check that the
                // collision is delivered first at this external revision.
                api.store.apply_external(vec![
                    (sibling.clone(), Some(row("sibling", "sibling", "old", "Old")), since + 1),
                    (alternate.clone(), None, since + 1),
                ]);
                api.store.apply_external(vec![
                    (core.clone(), Some(row("collision", "survivor", "old", "New")), since + 2),
                    (ObjectKey::new("", "events", "other", "collision"), Some(json!({
                        "apiVersion":"v1", "kind":"Event",
                        "metadata":{"name":"collision", "namespace":"other", "uid":"other"}
                    })), since + 2),
                ]);
            }
            for watch in [&mut old, &mut new] {
                let event = next(watch).await?;
                assert_eq!(event["type"], "ERROR");
                assert_eq!(event["object"]["code"], 410);
                assert_eq!(event["object"]["reason"], "Expired");
            }
            for (watch, uid) in [
                (&mut unaffected, "survivor"), (&mut by_name, "sibling"), (&mut by_namespace, "other"),
            ] {
                let event = next(watch).await?;
                assert_eq!(event["type"], "ADDED");
                assert_eq!(event["object"]["metadata"]["uid"], uid);
            }
        }
        Ok(())
    }

    #[test]
    fn event_external_collision_invalidates_before_a_sibling_at_the_same_revision() -> anyhow::Result<()> {
        let store = Store::open(None)?;
        let core = ObjectKey::new("", "events", "default", "collision");
        let alternate = event_peer(&core).unwrap();
        let sibling = ObjectKey::new("", "events", "default", "alphabetically-first");
        let row = |name, uid| json!({
            "apiVersion":"v1", "kind":"Event",
            "metadata":{"name":name, "namespace":"default", "uid":uid}
        });
        store.apply_external(vec![
            (core.clone(), Some(row("collision", "survivor")), 1),
            (alternate.clone(), Some(events::convert(&alternate.group, row("collision", "removed"))), 2),
        ]);
        store.apply_external(vec![
            (sibling, Some(row("alphabetically-first", "sibling")), 3),
            (alternate.clone(), None, 3),
        ]);
        let sub = store.subscribe_for(Some(2), |key| key.group == alternate.group && key.resource == events::WATCH_RESOURCE).unwrap();
        assert_eq!(sub.backlog.len(), 2);
        assert_eq!(sub.backlog[0].event, super::super::store::EventType::Invalidated);
        assert_eq!(sub.backlog[1].event, super::super::store::EventType::Added);
        Ok(())
    }

    #[test]
    fn event_external_collision_delete_does_not_expose_a_removed_peer() -> anyhow::Result<()> {
        let store = Store::open(None)?;
        let core = ObjectKey::new("", "events", "default", "collision");
        let alternate = event_peer(&core).unwrap();
        let row = |group, uid| events::convert(group, json!({
            "apiVersion":"v1", "kind":"Event",
            "metadata":{"name":"collision", "namespace":"default", "uid":uid}
        }));
        store.apply_external(vec![
            (core.clone(), Some(row("", "core")), 1),
            (alternate.clone(), Some(row(&alternate.group, "alternate")), 2),
        ]);
        store.apply_external(vec![(core, None, 3), (alternate, None, 3)]);
        for (group, uid) in [("", "core"), ("events.k8s.io", "alternate")] {
            let key = events::watch_key(group, "default", "collision");
            let sub = store.subscribe_for(Some(2), |candidate| candidate == &key).unwrap();
            assert_eq!(sub.backlog.len(), 1);
            assert_eq!(sub.backlog[0].event.as_str(), "DELETED");
            assert_eq!(sub.backlog[0].object["metadata"]["uid"], uid);
        }
        Ok(())
    }

    #[test]
    fn watch_resume_stays_behind_an_open_same_revision() {
        let mut seen = 4;
        let mut closed = 4;
        note_watch_revision(&mut seen, &mut closed, 5);
        note_watch_revision(&mut seen, &mut closed, 5);
        assert_eq!((seen, closed), (5, 4));
        assert!(5 > closed, "catch-up from the closed revision still includes both events");
        note_watch_revision(&mut seen, &mut closed, 6);
        assert_eq!((seen, closed), (6, 5));
        close_watch_revision(&mut seen, &mut closed, 6);
        assert_eq!((seen, closed), (6, 6));
    }

    #[test]
    fn watch_replay_skips_events_already_sent_at_the_open_revision() {
        let first = ObjectKey::new("", "configmaps", "default", "first");
        let second = ObjectKey::new("", "configmaps", "default", "second");
        let mut open = 4u64;
        let mut delivered = HashSet::new();
        assert!(!watch_already_delivered(open, &delivered, 5, &first, super::super::store::EventType::Deleted));
        note_watch_delivery(&mut open, &mut delivered, 5, &first, super::super::store::EventType::Deleted);
        assert!(watch_already_delivered(open, &delivered, 5, &first, super::super::store::EventType::Deleted));
        assert!(
            !watch_already_delivered(open, &delivered, 5, &second, super::super::store::EventType::Deleted),
            "a sibling at the open revision is still delivered"
        );
        note_watch_delivery(&mut open, &mut delivered, 6, &second, super::super::store::EventType::Deleted);
        assert!(
            !watch_already_delivered(open, &delivered, 6, &first, super::super::store::EventType::Deleted),
            "the next revision starts a new delivery set"
        );
        assert_eq!(
            monotonic_bookmark(4, 5, 0),
            None,
            "a bookmark stays behind an event already sent"
        );
        assert_eq!(monotonic_bookmark(5, 5, 0), Some(5));
        assert_eq!(monotonic_bookmark(5, 5, 5), Some(5));
        assert_eq!(monotonic_bookmark(4, 5, 5), None);
    }

    #[tokio::test]
    async fn watch_delivers_every_same_revision_delete() -> anyhow::Result<()> {
        use http_body_util::BodyExt;

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let first = ObjectKey::new("", "configmaps", "default", "first");
        let second = ObjectKey::new("", "configmaps", "default", "second");
        let base = api.store.current_rv();
        let cm = |name: &str| json!({
            "apiVersion": "v1", "kind": "ConfigMap",
            "metadata": {"name": name, "namespace": "default", "uid": name}
        });
        api.store.apply_external(vec![
            (first.clone(), Some(cm("first")), base + 1),
            (second.clone(), Some(cm("second")), base + 2),
        ]);
        let since = (base + 2).to_string();
        let req = Req {
            method: Method::GET, path: "/api/v1/namespaces/default/configmaps".into(),
            query: HashMap::from([("watch".into(), "true".into()), ("resourceVersion".into(), since)]),
            raw_query: String::new(), accept: String::new(), content_type: String::new(),
            body: Bytes::new(), headers: Default::default(), upgrade: Default::default(), user: None,
        };
        let rt = api.resource("", "configmaps").unwrap();
        let mut resp = api.watch(&rt, Some("default"), &req)?;
        let delete_rv = base + 3;
        api.store.apply_external(vec![(first, None, delete_rv), (second, None, delete_rv)]);
        for name in ["first", "second"] {
            let frame = tokio::time::timeout(Duration::from_secs(2), resp.body_mut().frame())
                .await
                .context("timed out waiting for a same-revision DELETED watch event")?
                .context("watch stream ended")??;
            let event: Value = serde_json::from_slice(&frame.into_data().unwrap())?;
            assert_eq!(event["type"], "DELETED");
            assert_eq!(event.pointer("/object/metadata/name"), Some(&json!(name)));
            assert_eq!(event.pointer("/object/metadata/resourceVersion"), Some(&json!(delete_rv.to_string())));
        }
        Ok(())
    }

    #[tokio::test]
    async fn stale_event_label_update_does_not_restore_removed_finalizers() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let open = || ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false);
        let core = ObjectKey::new("", "events", "default", "held");
        let alternate = ObjectKey::new("events.k8s.io", "events", "default", "held");
        {
            let api = open()?;
            api.create_object("", "events", Some("default"), json!({"metadata":{
                "name": "held", "finalizers": ["example.dev/hold", "example.dev/keep"]
            }}))?;
            let mut drop_hold = api.store.get(&core).unwrap();
            drop_hold["metadata"]["finalizers"] = json!(["example.dev/keep"]);
            api.store.make_wal_appender_read_only_at(api.store.current_rv() + 2);
            assert_eq!(api.update_object("", "events", drop_hold).unwrap_err().code, StatusCode::GATEWAY_TIMEOUT);
        }
        let api = Arc::new(open()?);
        assert_eq!(api.store.get(&core).unwrap()["metadata"]["finalizers"], json!(["example.dev/keep"]));
        assert_eq!(
            api.store.get(&alternate).unwrap()["metadata"]["finalizers"],
            json!(["example.dev/hold", "example.dev/keep"])
        );
        let rt = api.resource("events.k8s.io", "events").unwrap();
        let req = Req {
            method: Method::PATCH,
            path: "/apis/events.k8s.io/v1/namespaces/default/events/held".into(),
            query: HashMap::new(), raw_query: String::new(), accept: String::new(),
            content_type: "application/json-patch+json".into(),
            body: Bytes::from_static(br#"[{"op":"add","path":"/metadata/labels","value":{"side":"stale"}}]"#),
            headers: Default::default(), upgrade: Default::default(), user: None,
        };
        assert_eq!(api.patch(&rt, Some("default"), "held", None, &req).await?.status(), StatusCode::OK);
        for key in [&core, &alternate] {
            let current = api.store.get(key).unwrap();
            assert_eq!(current["metadata"]["finalizers"], json!(["example.dev/keep"]), "{current}");
            assert_eq!(current["metadata"]["labels"]["side"], "stale");
        }

        let mut newer = api.store.get(&core).unwrap();
        newer["metadata"]["finalizers"] = json!(["example.dev/keep", "example.dev/added"]);
        let core_rv = resource_version(&newer);
        api.store.update(core.clone(), newer, core_rv).unwrap();
        let mut request = api.store.get(&alternate).unwrap();
        request["metadata"]["finalizers"] = json!(["example.dev/extra"]);
        api.update_object("events.k8s.io", "events", request)?;
        for key in [&core, &alternate] {
            let fins = api.store.get(key).unwrap()["metadata"]["finalizers"].as_array().unwrap().clone();
            assert!(fins.contains(&json!("example.dev/extra")), "{fins:?}");
            assert!(fins.contains(&json!("example.dev/added")), "{fins:?}");
            assert!(!fins.iter().any(|item| item == "example.dev/keep" || item == "example.dev/hold"), "{fins:?}");
        }
        Ok(())
    }

    #[test]
    fn stale_event_delete_does_not_drop_a_newer_peer_finalizer() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let core = ObjectKey::new("", "events", "default", "held");
        let mirror = ObjectKey::new("events.k8s.io", "events", "default", "held");
        api.create_object("", "events", Some("default"), json!({"metadata":{"name":"held"}}))?;
        let event = api.store.get(&core).unwrap();
        let fence = api.event_delete_fence(&core, &event).unwrap().unwrap();
        let EventDeleteAction::DeleteAt(observed) = fence.action else {
            panic!("mirror should be deleted at its observed revision");
        };
        assert_eq!(observed, resource_version(&api.store.get(&mirror).unwrap()).unwrap());
        let mut held = api.store.get(&mirror).unwrap();
        held["metadata"]["finalizers"] = json!(["example.dev/hold"]);
        api.store.update(mirror.clone(), held, Some(observed)).unwrap();
        assert_eq!(api.finish_event_delete_fenced(&core, event, &fence).unwrap_err(), StoreError::Conflict);
        assert_eq!(api.store.get(&mirror).unwrap()["metadata"]["finalizers"], json!(["example.dev/hold"]));
        assert!(api.store.get(&core).is_some());

        api.delete_named("", "events", "default", "held")?;
        for key in [&core, &mirror] {
            let current = api.store.get(key).unwrap();
            assert!(super::super::controllers::util::is_deleting(&current), "{current}");
            assert_eq!(current["metadata"]["finalizers"], json!(["example.dev/hold"]));
        }
        Ok(())
    }

    #[test]
    fn prepared_event_observation_rejects_a_finalizer_added_before_commit() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let core = ObjectKey::new("", "events", "default", "held");
        let mirror = ObjectKey::new("events.k8s.io", "events", "default", "held");
        let rt = api.resource("", "events").unwrap();
        api.create_object(
            "",
            "events",
            Some("default"),
            json!({"metadata":{"name":"held","finalizers":["example.dev/hold"]}}),
        )?;
        let old = api.store.get(&core).unwrap();
        let prepared = api.prepare_update(&rt, &old, old.clone(), None, "held")?;
        let observed = prepared.peer.as_ref().unwrap().revision.unwrap();
        let mut added = api.store.get(&mirror).unwrap();
        added["metadata"]["finalizers"] = json!(["example.dev/hold", "example.dev/late"]);
        api.store
            .update(mirror.clone(), added, Some(observed))
            .unwrap();
        let mut stale = api.store.get(&core).unwrap();
        stale["metadata"]["labels"] = json!({"side": "stale"});
        let stale_view = EventPeerView {
            key: mirror.clone(),
            revision: Some(observed),
            same: None,
            peer_authoritative: false,
        };
        let error = api.commit_update(
            &rt,
            core.clone(),
            stale,
            resource_version(&api.store.get(&core).unwrap()),
            Some(&stale_view),
        );
        assert_eq!(error.unwrap_err(), StoreError::Conflict);
        assert_eq!(
            api.store.get(&mirror).unwrap()["metadata"]["finalizers"],
            json!(["example.dev/hold", "example.dev/late"])
        );
        assert!(
            api.store
                .get(&core)
                .unwrap()
                .pointer("/metadata/labels")
                .is_none()
        );

        let event = api.store.get(&core).unwrap();
        let fence = api
            .fence_from_view(
                &EventPeerView {
                    key: mirror.clone(),
                    revision: Some(observed),
                    same: None,
                    peer_authoritative: false,
                },
            )
            .unwrap();
        assert_eq!(
            api.delete_event_fenced(
                &core,
                event,
                resource_version(&api.store.get(&core).unwrap()),
                &fence
            )
            .unwrap_err(),
            StoreError::Conflict
        );
        assert!(
            api.store
                .get(&core)
                .unwrap()
                .pointer("/metadata/deletionTimestamp")
                .is_none()
        );
        assert_eq!(
            api.store.get(&mirror).unwrap()["metadata"]["finalizers"],
            json!(["example.dev/hold", "example.dev/late"])
        );
        Ok(())
    }

    #[test]
    fn revisionless_same_uid_peer_does_not_delete_one_copy() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let key_json = |group: &str| {
            serde_json::to_string(&ObjectKey::new(group, "events", "default", "legacy")).unwrap()
        };
        let obj = r#"{"apiVersion":"v1","kind":"Event","metadata":{"name":"legacy","namespace":"default","uid":"same"}}"#;
        let mut wal = String::new();
        for group in ["", "events.k8s.io"] {
            wal.push_str(&format!(
                "{{\"rv\":1,\"key\":{},\"obj\":{obj}}}\n",
                key_json(group)
            ));
        }
        std::fs::write(dir.path().join("objects.wal"), wal)?;
        let api = ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false)?;
        let core = ObjectKey::new("", "events", "default", "legacy");
        let mirror = ObjectKey::new("events.k8s.io", "events", "default", "legacy");
        assert!(resource_version(&api.store.get(&mirror).unwrap()).is_none());
        assert_eq!(
            api.delete_named("", "events", "default", "legacy")
                .unwrap_err()
                .code,
            StatusCode::CONFLICT
        );
        assert!(api.store.get(&core).is_some());
        assert!(api.store.get(&mirror).is_some());
        Ok(())
    }

    #[test]
    fn event_finalizer_removal_does_not_resurrect_from_lagging_mirror() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let open = || ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false);
        let core = ObjectKey::new("", "events", "default", "multi-fin");
        let alternate = ObjectKey::new("events.k8s.io", "events", "default", "multi-fin");
        {
            let api = open()?;
            api.create_object("", "events", Some("default"), json!({
                "metadata": {"name": "multi-fin", "finalizers": ["example.dev/first", "example.dev/second"]}
            }))?;
            api.delete_named("", "events", "default", "multi-fin")?;
            let mut drop_first = api.store.get(&core).unwrap();
            drop_first["metadata"]["finalizers"] = json!(["example.dev/second"]);
            api.store.make_wal_appender_read_only_at(api.store.current_rv() + 2);
            let error = api.update_object("", "events", drop_first).unwrap_err();
            assert_eq!(error.code, StatusCode::GATEWAY_TIMEOUT);
        }
        let api = open()?;
        assert_eq!(api.store.get(&core).unwrap()["metadata"]["finalizers"], json!(["example.dev/second"]));
        assert_eq!(
            api.store.get(&alternate).unwrap()["metadata"]["finalizers"],
            json!(["example.dev/first", "example.dev/second"])
        );
        let mut drop_second = api.store.get(&core).unwrap();
        drop_second["metadata"]["finalizers"] = json!([]);
        api.update_object("", "events", drop_second)?;
        assert!(api.store.get(&core).is_none() && api.store.get(&alternate).is_none());
        Ok(())
    }

    #[tokio::test]
    async fn event_delete_on_lagging_copy_honors_peer_finalizers_and_pending_delete() -> anyhow::Result<()> {
        // 1. A plain DELETE on a lagging copy must honor an un-mirrored peer finalizer.
        let dir = tempfile::tempdir()?;
        let open = || ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false);
        let core = ObjectKey::new("", "events", "default", "held");
        let alternate = ObjectKey::new("events.k8s.io", "events", "default", "held");
        {
            let api = open()?;
            api.create_object("", "events", Some("default"), json!({"metadata":{"name":"held"}}))?;
            let mut add_fin = api.store.get(&core).unwrap();
            add_fin["metadata"]["finalizers"] = json!(["example.dev/hold"]);
            api.store.make_wal_appender_read_only_at(api.store.current_rv() + 2);
            assert_eq!(api.update_object("", "events", add_fin).unwrap_err().code, StatusCode::GATEWAY_TIMEOUT);
        }
        let api = open()?;
        assert!(!has_finalizers(&api.store.get(&alternate).unwrap()));
        api.delete_named("events.k8s.io", "events", "default", "held")?;
        for key in [&core, &alternate] {
            let current = api.store.get(key).unwrap();
            assert!(super::super::controllers::util::is_deleting(&current));
            assert_eq!(current["metadata"]["finalizers"], json!(["example.dev/hold"]));
        }

        // 2. A Foreground DELETE cannot revive a pending-delete Event on either group.
        let dir2 = tempfile::tempdir()?;
        let open2 = || ApiState::open(Some(dir2.path()), "127.0.0.1:0".into(), false);
        let core2 = ObjectKey::new("", "events", "default", "dying");
        let alt2 = ObjectKey::new("events.k8s.io", "events", "default", "dying");
        {
            let api = open2()?;
            api.create_object("", "events", Some("default"), json!({"metadata":{"name":"dying"}}))?;
            api.store.make_wal_appender_read_only_at(api.store.current_rv() + 2);
            assert_eq!(api.delete_named("", "events", "default", "dying").unwrap_err().code, StatusCode::GATEWAY_TIMEOUT);
        }
        let api = Arc::new(open2()?);
        assert!(event_delete_pending(&api.store.get(&core2).unwrap()));
        let fg_req = |path: &str| Req {
            method: Method::DELETE, path: path.into(),
            query: HashMap::from([("propagationPolicy".into(), "Foreground".into())]),
            raw_query: String::new(), accept: String::new(), content_type: "application/json".into(),
            body: Bytes::new(), headers: Default::default(), upgrade: Default::default(), user: None,
        };
        let alt_rt = api.resource("events.k8s.io", "events").unwrap();
        assert_eq!(
            api.delete(&alt_rt, Some("default"), "dying", &fg_req("/apis/events.k8s.io/v1/namespaces/default/events/dying")).await?.status(),
            StatusCode::OK
        );
        assert!(api.store.get(&core2).is_none() && api.store.get(&alt2).is_none());
        Ok(())
    }

    #[test]
    fn event_creates_reserve_the_name_across_api_groups() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let core = ObjectKey::new("", "events", "default", "event");
        let alternate = ObjectKey::new("events.k8s.io", "events", "default", "event");
        let legacy = api.store.create(alternate.clone(), json!({"metadata":{"name":"event","uid":"old"}})).unwrap();
        let event = json!({"metadata":{"name":"event"}});
        assert!(api.create_object("", "events", Some("default"), event.clone()).unwrap_err().is_already_exists());
        assert!(api.store.get(&core).is_none());
        assert_eq!(api.store.get(&alternate), Some(legacy));
        api.store.delete(&alternate, None).unwrap();

        let start = std::sync::Barrier::new(2);
        let results = std::thread::scope(|scope| {
            EVENT_GROUPS.map(|group| {
                let event = &event;
                let api = &api;
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    api.create_object(group, "events", Some("default"), event.clone())
                })
            }).map(|attempt| attempt.join().unwrap())
        });
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert!(results.iter().filter_map(|result| result.as_ref().err()).all(ApiError::is_already_exists));
        assert!(same_event_identity(&api.store.get(&core).unwrap(), &api.store.get(&alternate).unwrap()));
        Ok(())
    }

    #[test]
    fn events_v1_create_returns_v1_representation_and_mirrors_core() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let created = api.create_object(
            "events.k8s.io",
            "events",
            Some("default"),
            json!({"metadata":{"name":"v1-event"}}),
        )?;
        assert_eq!(created["apiVersion"], "events.k8s.io/v1");
        let core = api.store.get(&ObjectKey::new("", "events", "default", "v1-event")).unwrap();
        let mirror = api.store.get(&ObjectKey::new("events.k8s.io", "events", "default", "v1-event")).unwrap();
        assert_eq!(core["apiVersion"], "v1");
        assert_eq!(mirror["apiVersion"], "events.k8s.io/v1");
        assert!(same_event_identity(&core, &mirror));
        Ok(())
    }

    #[tokio::test]
    async fn event_patch_does_not_retry_after_a_mirror_conflict() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let rt = api.resource("", "events").unwrap();
        api.create_object("", "events", Some("default"), json!({"metadata":{
            "name":"event", "finalizers":["example.dev/first", "example.dev/second"]
        }}))?;
        let mirror = ObjectKey::new("events.k8s.io", "events", "default", "event");
        let mut divergent = api.store.get(&mirror).unwrap();
        divergent["metadata"]["uid"] = json!("older-event");
        api.store.update(mirror, divergent, None).unwrap();
        let req = Req {
            method: Method::PATCH, path: "/api/v1/namespaces/default/events/event".into(),
            query: HashMap::new(), raw_query: String::new(), accept: String::new(),
            content_type: "application/json-patch+json".into(),
            body: Bytes::from_static(br#"[{"op":"remove","path":"/metadata/finalizers/0"}]"#),
            headers: Default::default(), upgrade: Default::default(), user: None,
        };
        let error = api.patch(&rt, Some("default"), "event", None, &req).await.unwrap_err();
        assert_eq!(error.code, StatusCode::GATEWAY_TIMEOUT);
        assert!(error.message.contains("the Event write committed"));
        let stored = api.get_object("", "events", "default", "event").unwrap();
        assert_eq!(stored["metadata"]["finalizers"], json!(["example.dev/second"]));
        Ok(())
    }

    #[tokio::test]
    async fn wal_append_failure_rejects_collection_deletes_and_readiness() -> anyhow::Result<()> {
        use hyper::client::conn::http1::{SendRequest, handshake};
        use tokio::net::TcpStream;

        async fn request(
            client: &mut SendRequest<Full<Bytes>>,
            method: Method,
            path: &str,
        ) -> anyhow::Result<(StatusCode, Value)> {
            let response = client
                .send_request(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .header(hyper::header::HOST, "localhost")
                        .body(Full::default())?,
                )
                .await?;
            let status = response.status();
            let body = response.into_body().collect().await?.to_bytes();
            Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
        }

        let dir = tempfile::tempdir()?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let api = Arc::new(ApiState::open(Some(dir.path()), addr.to_string(), false)?);
        let secret = api.create_object("", "secrets", Some("default"), json!({
            "metadata": { "name": "retained", "labels": { "test": "wal-failure" } },
            "type": "Opaque"
        }))?;
        let rv = api.store.current_rv();
        let server = tokio::spawn(serve_listener(api.clone(), listener));
        let (mut client, connection) = handshake(TokioIo::new(TcpStream::connect(addr).await?)).await?;
        let connection = tokio::spawn(connection);
        assert_eq!(request(&mut client, Method::GET, "/readyz").await?.0, StatusCode::OK);

        api.store.make_wal_appender_read_only();
        let (status, body) = request(
            &mut client,
            Method::DELETE,
            "/api/v1/namespaces/default/secrets?labelSelector=test%3Dwal-failure",
        ).await?;
        assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(body["kind"], "Status");
        assert_eq!(body["status"], "Failure");
        assert_eq!(body["details"]["name"], "retained");
        assert_eq!(api.store.current_rv(), rv);

        assert_eq!(request(&mut client, Method::GET, "/readyz").await?.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(request(&mut client, Method::GET, "/livez").await?.0, StatusCode::OK);
        let (status, integrations) = request(&mut client, Method::GET, "/litek8s/v1/integrations").await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(integrations["storageReady"], false);
        let (status, stored) = request(&mut client, Method::GET, "/api/v1/namespaces/default/secrets/retained").await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(stored["metadata"]["uid"], secret["metadata"]["uid"]);
        assert_eq!(stored["metadata"]["resourceVersion"], secret["metadata"]["resourceVersion"]);
        connection.abort();
        server.abort();
        Ok(())
    }

    #[test]
    fn stale_namespace_delete_leaves_its_contents_intact() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let old = api.create_object("", "namespaces", None, json!({"metadata":{"name":"work"}}))?;
        api.create_object("", "configmaps", Some("work"), json!({"metadata":{"name":"inside"}}))?;
        let mut edited = old.clone();
        edited["metadata"]["labels"] = json!({"edited":"during-admission"});
        api.update_object("", "namespaces", edited)?;
        let key = ObjectKey::new("", "namespaces", "", "work");
        let expected = resource_version(&old);
        assert_eq!(api.delete_namespace(&key, old, expected), Err(StoreError::Conflict));
        assert!(api.get_object("", "configmaps", "work", "inside").is_some());
        let mut namespace = api.get_object("", "namespaces", "", "work").unwrap();
        let expected = resource_version(&namespace);
        namespace["metadata"]["deletionTimestamp"] = json!(now_rfc3339());
        namespace["status"]["phase"] = json!("Terminating");
        let mut marked = api.store.update(key.clone(), namespace, expected).expect("mark namespace");
        marked["metadata"]["labels"]["edited"] = json!("during-cleanup");
        let marked = api.update_object("", "namespaces", marked)?;
        assert!(api.get_object("", "configmaps", "work", "inside").is_some());
        let gone = api.delete_namespace(&key, marked, None).expect("delete the current namespace");
        assert_eq!(gone["status"]["phase"], "Terminating");
        assert!(api.get_object("", "configmaps", "work", "inside").is_none());
        Ok(())
    }

    #[test]
    fn decodes_query_strings() {
        let q = parse_query(Some("labelSelector=app%3Dweb%2Ctier+in+%28a%29&watch=true&x"));
        assert_eq!(q["labelSelector"], "app=web,tier in (a)");
        assert_eq!(q["watch"], "true");
        assert_eq!(q["x"], "");
    }

    #[tokio::test]
    async fn agents_are_welcomed_with_the_settled_dns_and_endpoint() {
        // An agent that dials in while `serve` is still starting its local
        // node and DNS waits, then learns the overlay endpoint and that
        // cluster DNS is served (CI: a worker joined before the server's
        // DNS was up, its pods got the node's resolvers for good).
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        api.agents_welcome.send_replace(false);
        let waiting = {
            let api = api.clone();
            tokio::spawn(async move {
                wait_agents_welcome(&api).await;
                (agent_api_endpoint(&api, "10.231.0.2:45771"), api.cluster_dns.get().copied())
            })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished(), "welcomed before the server settled");
        let dns_ip = "192.168.1.10".parse().unwrap();
        api.cluster_dns.set(dns_ip).unwrap();
        let _ = api.overlay_endpoint.set(("10.42.0.1".into(), 6443));
        api.agents_welcome.send_replace(true);
        let ((host, port), dns) = tokio::time::timeout(Duration::from_secs(5), waiting).await.unwrap().unwrap();
        assert_eq!((host.as_str(), port, dns), ("10.42.0.1", 6443, Some(dns_ip)));
        // Without an overlay: the address the agent dialed; loopback means
        // this host, reached at the runtime's gateway.
        let plain = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        assert_eq!(agent_api_endpoint(&plain, "192.168.1.10:6443"), ("192.168.1.10".to_string(), 6443));
        plain.pod_port.store(6444, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(agent_api_endpoint(&plain, "127.0.0.1:6443"), ("host-gateway".to_string(), 6444));
    }

    #[tokio::test]
    async fn client_certificates_authenticate_over_tls() {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut state = ApiState::open(None, addr.to_string(), false).unwrap();
        state.set_authorization_mode(super::super::rbac::Mode::Rbac);
        let state = Arc::new(state);
        tokio::spawn(serve_listener(state.clone(), listener));
        let path = dir.path().join("kubeconfig");
        write_admin_kubeconfig(&path, state.tls().unwrap(), addr).unwrap();
        let doc: serde_yaml::Value = serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let admin = crate::ui::kube_endpoint_for(&doc, "litek8s", dir.path()).unwrap();
        let secrets = admin.json(Method::GET, "/api/v1/namespaces/kube-system/secrets", None).await.unwrap();
        assert_eq!(secrets["kind"], "SecretList");
        let me = admin.json(Method::POST, "/apis/authentication.k8s.io/v1/selfsubjectreviews", Some(&json!({}))).await.unwrap();
        assert_eq!(me["status"]["userInfo"]["username"], "system:admin");
        assert!(me["status"]["userInfo"]["groups"].as_array().unwrap().contains(&json!("system:masters")));
        // The same server over TLS without the certificate: 401.
        let mut anonymous = doc.clone();
        anonymous["users"][0]["user"] = serde_yaml::Value::Mapping(Default::default());
        let anonymous = crate::ui::kube_endpoint_for(&anonymous, "litek8s", dir.path()).unwrap();
        let err = anonymous.json(Method::GET, "/api/v1/namespaces/kube-system/secrets", None).await.unwrap_err();
        assert!(format!("{err:#}").contains("401") || format!("{err:#}").contains("Unauthorized"), "{err:#}");
        assert_eq!(anonymous.json(Method::GET, "/version", None).await.unwrap()["major"], "1");
        // A certificate from another CA fails the handshake.
        let other = tls::ClientCa::derive([3; 32]).unwrap().issue("eve", Some("system:masters")).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD;
        let mut forged = doc.clone();
        forged["users"][0]["user"]["client-certificate-data"] = b64.encode(other.0).into();
        forged["users"][0]["user"]["client-key-data"] = b64.encode(other.1).into();
        let forged = crate::ui::kube_endpoint_for(&forged, "litek8s", dir.path()).unwrap();
        assert!(forged.json(Method::GET, "/api/v1/namespaces/kube-system/secrets", None).await.is_err());
    }

    #[test]
    fn objects_stored_before_a_check_existed_can_still_be_updated() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        // A Job with restartPolicy Always, as one stored before Jobs were checked.
        let job = json!({"apiVersion": "batch/v1", "kind": "Job", "metadata": {"name": "old", "namespace": "default", "uid": "u1", "resourceVersion": "1"},
                         "spec": {"template": {"spec": {"restartPolicy": "Always", "containers": [{"name": "c", "image": "busybox"}]}}}});
        let stored = api.store().create(ObjectKey::new("batch", "jobs", "default", "old"), job).unwrap();
        let mut status = stored.clone();
        status["status"] = json!({"active": 1});
        let stored = api.update_status("batch", "jobs", status).unwrap();
        let mut labeled = stored.clone();
        labeled["metadata"]["labels"] = json!({"team": "a"});
        let stored = api.update_object("batch", "jobs", labeled).unwrap();
        // A new problem is still refused.
        let mut broken = stored;
        broken["spec"]["template"]["spec"]["containers"][0]["image"] = json!("");
        let e = api.update_object("batch", "jobs", broken).unwrap_err();
        assert!(e.message.contains("image: Required value"), "{}", e.message);
    }

    #[test]
    fn events_expire_after_their_last_timestamp() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let now = chrono::Utc::now();
        let event = |name: &str, last: chrono::DateTime<chrono::Utc>| {
            json!({"metadata": {"name": name, "namespace": "default"}, "involvedObject": {"kind": "Pod", "name": "p"},
                   "reason": "Started", "lastTimestamp": last.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)})
        };
        api.create_object("", "events", Some("default"), event("old", now - chrono::Duration::hours(2))).unwrap();
        api.create_object("", "events", Some("default"), event("new", now)).unwrap();
        assert!(api.get_object("events.k8s.io", "events", "default", "old").is_some(), "mirrored");
        // Recorded two hours ago: the server stamped creation just now.
        let mut old = api.get_object("", "events", "default", "old").unwrap();
        old["metadata"]["creationTimestamp"] = old["lastTimestamp"].clone();
        let key = ObjectKey::new("", "events", "default", "old");
        api.store().update(key, old, None).unwrap();
        api.expire_events_before(now - chrono::Duration::hours(1));
        assert!(api.get_object("", "events", "default", "old").is_none());
        assert!(api.get_object("events.k8s.io", "events", "default", "old").is_none());
        assert!(api.get_object("", "events", "default", "new").is_some());
    }
}
