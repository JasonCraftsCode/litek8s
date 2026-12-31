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
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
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
use super::apf;
use super::audit::{self, RequestAudit};
use super::controllers::dra::api as dra_api;
use super::defaults;
use super::discovery;
use super::join;
use super::metrics::{self, Metrics};
use super::openapi;
use super::patch;
use super::protobuf;
use super::quantity_json::{self, JsonPatch};
use super::registry::{Registry, ResourceType};
use super::sa_token::BoundObjectRef;
use super::selector::{FieldSelector, LabelSelector};
use super::store::{ApiListItem, Mutation, MutationKind, ObjectKey, Store, StoreError, WatchEvent, resource_version};
use super::table;
use super::tls;

mod scale;
pub(crate) use scale::ScaleSnapshot;

pub(crate) type Body = UnsyncBoxBody<Bytes, std::io::Error>;

pub(super) const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const LIST_WORK_CHUNK: usize = 256 * 1024;
const LIST_WORK_SLICE: Duration = Duration::from_millis(1);
/// How long a list continue token stays valid (etcd's default compaction
/// interval in the API server).
const CONTINUE_TTL_SECS: i64 = 300;
const DEFAULT_WATCH_TIMEOUT: Duration = Duration::from_secs(30 * 60);
pub(crate) const KUBERNETES_SERVICE_IP: &str = "10.43.0.1";
/// 30000-32767.
const NODE_PORTS: i64 = 2768;

fn pod_security_default_key() -> ObjectKey {
    ObjectKey::new(super::registry::INTERNAL_GROUP, "security-settings", "", "pod-security-default")
}

pub struct ApiServerConfig {
    pub listen: SocketAddr,
    /// Accept plaintext requests alongside TLS on the primary listener.
    pub allow_http: bool,
    /// Use Baseline enforcement for namespaces without an explicit policy.
    pub pod_security_baseline: bool,
    /// Seed Baseline as the cluster's default on an installed cluster's first bootstrap.
    pub pod_security_baseline_on_install: bool,
    /// Where the object WAL lives; `None` keeps everything in memory.
    pub data_dir: Option<PathBuf>,
    /// Optional Kubernetes EncryptionConfiguration for persistent object storage.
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
    /// UDP and TCP listeners for cluster DNS (pods use port 53).
    pub cluster_dns: super::dns::Listen,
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
    pub node_ip_v6: Option<std::net::Ipv6Addr>,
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
    /// Cluster-wide limit for terminated Pod history. Zero disables collection.
    pub terminated_pod_gc_threshold: usize,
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
    #[cfg(feature = "docker")]
    pub docker: Option<crate::docker::Settings>,
    /// Start a new HA cluster with this server as its first member (moving
    /// a single server's objects into it).
    pub cluster_init: bool,
    /// Join the HA cluster of this server (`https://host:port`); needs the
    /// cluster's token.
    pub join_server: Option<String>,
    /// HA: the port of the Raft listener (default: the API port + 1).
    pub raft_port: Option<u16>,
    pub peer_tls_config: Option<PathBuf>,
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
    /// Additional client certificate issuers for the Kubernetes API listener.
    pub additional_client_ca_file: Option<PathBuf>,
    /// Request audit policy and local log, disabled by default.
    pub audit: audit::Options,
    /// `--tls-san`: more names and addresses for the serving certificate.
    pub tls_sans: Vec<String>,
}

/// Loads an image archive into the local node (`litek8s dev load`).
pub(crate) struct ImageLoader {
    /// Where uploads are staged (on the image store's filesystem).
    pub staging: PathBuf,
    pub load: Box<dyn Fn(PathBuf) -> futures_util::future::BoxFuture<'static, Result<Vec<String>>> + Send + Sync>,
}

pub(super) fn verify_disabled_integrations(integrations: &crate::integrations::ServerIntegrations, store: &Store) -> Result<()> {
    if !integrations.enable_csi {
        super::controllers::csi::verify_disabled(store)?;
    }
    if !integrations.enable_dra {
        super::controllers::dra::verify_disabled(store)?;
    }
    Ok(())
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
    pub(super) egress: std::sync::OnceLock<super::egress::Gateway>,
    /// What node agents are told when they connect (cluster DNS, where pods
    /// reach this server) is settled. `serve` starts listening before its
    /// local node and DNS are up, and agents that dial in meanwhile wait.
    pub(crate) agents_welcome: tokio::sync::watch::Sender<bool>,
    /// Serves `https://` on the same port when set (in-cluster clients).
    tls: Option<tls::ServerTls>,
    /// ClusterIPs and nodePorts handed out but maybe not stored yet. Helm
    /// creates a chart's Services concurrently; each allocation looks at the
    /// stored Services, so without this two could get the same address.
    /// Entries live only for the request that reserved them.
    allocated: std::sync::Mutex<HashSet<String>>,
    /// The secret of join tokens; node agents authenticate with it.
    join_secret: String,
    /// Serializes pod CIDR allocation.
    join_lock: std::sync::Mutex<()>,
    /// Serialize Service address checks and HTTP commits after admission.
    service_write: tokio::sync::Mutex<()>,
    /// Serialize Pod creation against namespace isolation changes on the API writer.
    isolation_write: tokio::sync::Mutex<()>,
    /// Prevent competing cleanup for the same namespace, including controller retries.
    namespace_cleanup: std::sync::Mutex<HashSet<String>>,
    pub(crate) network: join::ClusterNetwork,
    /// Where NodePort allocation starts in 30000-32767 (several local dev
    /// clusters share the host's ports: each starts somewhere else).
    pub(crate) node_port_offset: u16,
    /// What `GET /litek8s/v1/disk` walks.
    pub(crate) disk_root: Option<PathBuf>,
    /// The local node agent's directory when it is not inside `disk_root`
    /// (a server installed with `install server`): walked too.
    pub(crate) node_disk_root: Option<PathBuf>,
    pub(crate) terminated_pod_gc_threshold: usize,
    pub(crate) lifecycle: super::controllers::NodeLifecycle,
    pub(crate) metrics: Metrics,
    pub(crate) selinux_warnings: super::controllers::csi::selinux::Warnings,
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
    apf: apf::Apf,
    /// Parsed CRDs by name. Every custom resource read, write and watch
    /// event needs its CRD and schema, and some are megabytes when parsed
    /// (Argo CD's Application): share one copy per CRD resourceVersion.
    crd_cache: std::sync::Mutex<HashMap<String, CachedCrd>>,
    /// Latest external CRD change reflected in the resource registry.
    external_crds_rv: std::sync::Mutex<u64>,
    /// Metrics, log search and alerts, when on (crate::obs).
    pub(crate) obs: std::sync::OnceLock<Arc<crate::obs::server::Obs>>,
    /// `--authorization-mode` and RBAC decision diagnostics.
    pub(crate) authz: super::authn::Authz,
    audit: Option<Arc<audit::Audit>>,
    security: super::security::Status,
    pod_security_baseline: bool,
    pod_security_baseline_on_install: bool,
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
        Self::open_with_sans(store, data_dir, server_address, log_requests, &[], false)
    }

    fn open_with_sans(store: Arc<Store>, data_dir: Option<&Path>, server_address: String, log_requests: bool, tls_sans: &[String], shared_identity: bool) -> Result<Self> {
        if let Some(dir) = data_dir {
            std::fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
            restrict_private_dir(dir);
        }
        let signer = super::sa_token::TokenSigner::load_or_create(data_dir)?;
        let tls = Some(tls::ServerTls::load_with_sans(data_dir, &signer, tls_sans, shared_identity)
            .context("initialize required API TLS")?);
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
            egress: std::sync::OnceLock::new(),
            agents_welcome: tokio::sync::watch::Sender::new(true),
            tls,
            allocated: std::sync::Mutex::default(),
            join_secret: join::server_secret(data_dir, None)?,
            join_lock: std::sync::Mutex::default(),
            service_write: tokio::sync::Mutex::default(),
            isolation_write: tokio::sync::Mutex::default(),
            namespace_cleanup: std::sync::Mutex::default(),
            network: join::ClusterNetwork::default(),
            node_port_offset: 0,
            disk_root: None,
            node_disk_root: None,
            terminated_pod_gc_threshold: 0,
            lifecycle: super::controllers::NodeLifecycle::default(),
            metrics: Metrics::default(),
            selinux_warnings: Default::default(),
            overlay_endpoint: std::sync::OnceLock::new(),
            signer,
            pod_port: std::sync::atomic::AtomicU16::new(0),
            image_loader: std::sync::OnceLock::new(),
            request_metrics: Default::default(),
            apf: Default::default(),
            crd_cache: Default::default(),
            external_crds_rv: Default::default(),
            obs: std::sync::OnceLock::new(),
            authz: Default::default(),
            audit: None,
            security: super::security::Status::default(),
            pod_security_baseline: false,
            pod_security_baseline_on_install: false,
            me: Default::default(),
            rbac: Default::default(),
        };
        Ok(state)
    }

    pub(crate) fn integrations(&self) -> &crate::integrations::ServerIntegrations {
        &self.integrations
    }

    #[cfg(test)]
    pub(crate) fn test_enable_csi(&mut self) {
        self.integrations.enable_csi = true;
    }

    #[cfg(test)]
    pub(crate) fn set_hpa_controller(&mut self, controller: crate::integrations::HpaController) {
        self.integrations.hpa_controller = controller;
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

    /// Open the request audit sink before serving.
    pub fn configure_audit(&mut self, options: &audit::Options) -> Result<()> {
        self.audit = audit::Audit::open(options)?;
        Ok(())
    }

    /// Register the stored CRDs' resource types.
    pub(crate) fn register_stored_crds(&self) {
        let mut cache = self.crd_cache.lock().unwrap();
        let (crds, _) = self
            .store
            .list(CRD_GROUP, CRD_RESOURCE, None);
        if !cache.is_empty() {
            let versions: HashMap<_, _> = crds.iter().filter_map(|crd| {
                Some((crd.pointer("/metadata/name")?.as_str()?, resource_version(crd)?))
            }).collect();
            cache.retain(|name, parsed| versions.get(name.as_str()) == Some(&parsed.rv));
        }
        let types = crds.iter().filter_map(|crd| match super::registry::crd_types(crd) {
            Ok(types) => Some(types),
            Err(error) => {
                eprintln!("apiserver: skipping stored CRD: {error:#}");
                None
            }
        }).flatten().collect();
        self.registry.replace_custom(types);
    }

    fn sync_external_crds(&self) {
        let mut registered = self.external_crds_rv.lock().unwrap();
        let revision = self.store.external_crds_rv();
        if *registered != revision {
            self.register_stored_crds();
            *registered = revision;
        }
    }

    fn sync_crd_registration(&self, crd: &Value) {
        if self.etcd_multi().is_some() {
            self.sync_external_crds();
            return;
        }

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
        if self.etcd_multi().is_some() {
            self.sync_external_crds();
        } else {
            self.register_stored_crds();
        }
        let seed_baseline = self.etcd_multi().map_or_else(
            || self.pod_security_baseline_on_install && self.pod_security_bootstrap_is_fresh(),
            |multi| multi.pod_security_baseline_on_install,
        );
        if seed_baseline {
            self.record_installed_pod_security()?;
        }
        self.verify_service_network()?;
        if self.integrations().enable_rollout_policy {
            self.ensure(
                &self.builtin("apiextensions.k8s.io", "customresourcedefinitions"),
                None,
                super::controllers::rollout::policy_crd(),
            )?;
            super::controllers::rollout::upgrade_schema(self)?;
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
        let ca = self.kubelet_ca()?;
        self.ensure(&self.builtin("", "configmaps"), Some("kube-system"),
            json!({"metadata": {"name": "litek8s-kubelet-ca"}, "data": {"ca.crt": ca.cert_pem()}}))?;
        for (plural, obj) in super::rbac::bootstrap_objects() {
            self.ensure(&self.builtin(super::rbac::GROUP, plural), None, obj)?;
        }
        super::rbac::migrate_admin_group(self)?;
        super::rbac::remove_legacy_node_grant(self)?;
        for (plural, ns, obj) in super::rbac::bootstrap_namespaced() {
            self.ensure(&self.builtin(super::rbac::GROUP, plural), Some(ns), obj)?;
        }
        for (plural, obj) in apf::bootstrap_objects() {
            self.ensure(&self.builtin(apf::GROUP, plural), None, obj)?;
        }
        super::rbac::reconcile_aggregation(self);
        Ok(())
    }

    fn verify_service_network(&self) -> Result<()> {
        let cidrs = self.network.service_cidrs();
        let key = ObjectKey::new("networking.k8s.io", "servicecidrs", "", "kubernetes");
        // This record is part of the WAL (or external store) and has no API
        // resource. The public ServiceCIDR is a projection of the configuration.
        let profile_key = join::service_network_profile_key();
        let profile = json!({
            "serviceCIDRs": cidrs,
            "podCIDR": self.network.cluster_cidr,
            "podCIDRv6": self.network.cluster_cidr_v6,
            "nodeMask": self.network.node_mask,
            "nodeMaskV6": self.network.node_mask_v6,
        });
        let mismatch = "the Pod or Service network differs from the stored dual-stack profile; use a fresh cluster";
        let dual = self.network.service_cidr_v6.is_some();
        if let Some(mut stored) = self.store.get(&profile_key) {
            anyhow::ensure!(stored["profile"] == profile, "{mismatch}");
            if !stored["metadata"]["uid"].as_str().is_some_and(|uid| !uid.is_empty()) {
                let rv = resource_version(&stored).context("stored dual-stack profile has no resourceVersion")?;
                stored["metadata"]["uid"] = json!(random_uid());
                self.store.update(profile_key, stored, Some(rv))
                    .map_err(|error| anyhow::anyhow!("failed to repair the dual-stack profile UID: {error:?}"))?;
            }
        } else {
            // Adopt the previous release's bootstrap marker once.
            if let Some(legacy) = self.store.get(&key) {
                anyhow::ensure!(legacy["spec"]["cidrs"] == json!(cidrs), "{mismatch}");
                if dual {
                    let signature = format!("{},{},{},{}",
                        self.network.cluster_cidr_v6.as_deref().unwrap_or_default(),
                        self.network.node_mask_v6, self.network.cluster_cidr, self.network.node_mask);
                    anyhow::ensure!(legacy["metadata"]["annotations"]["litek8s.dev/ipv6-pod-network"] == signature, "{mismatch}");
                }
            } else if dual {
                anyhow::ensure!(self.get_object("", "services", "default", "kubernetes").is_none(),
                    "the dual-stack profile needs a fresh cluster or an existing network profile matching external CNI IPAM");
            }
            if dual {
                self.store.create(profile_key, json!({
                    "metadata": {"name": "service-network", "uid": random_uid()}, "profile": profile,
                }))
                    .map_err(|error| anyhow::anyhow!("failed to persist the dual-stack profile: {error:?}"))?;
            }
        }
        if dual {
            self.ensure(&self.builtin("networking.k8s.io", "servicecidrs"), None, json!({
                "metadata": {"name": "kubernetes"},
                "spec": {"cidrs": cidrs},
            }))?;
        }
        Ok(())
    }

    fn pod_security_bootstrap_is_fresh(&self) -> bool {
        self.store.get(&pod_security_default_key()).is_none()
            && self.store.get(&join::service_network_profile_key()).is_none()
            && self.store.get(&ObjectKey::new("networking.k8s.io", "servicecidrs", "", "kubernetes")).is_none()
            && self.store.get(&ObjectKey::new("", "namespaces", "", "default")).is_none()
            && self.store.get(&ObjectKey::new("", "namespaces", "", "kube-system")).is_none()
    }

    fn record_installed_pod_security(&self) -> Result<()> {
        let key = pod_security_default_key();
        if self.store.get(&key).is_some() {
            return Ok(());
        }
        let record = json!({"metadata": {"name": "pod-security-default", "uid": random_uid()}, "policy": "baseline"});
        match self.store.create(key, record) {
            Ok(_) | Err(StoreError::AlreadyExists) => Ok(()),
            Err(error) => anyhow::bail!("could not set the installed Pod Security default: {error:?}"),
        }
    }

    /// The `default/kubernetes` Endpoints and EndpointSlice: where pods reach
    /// this API server. Also the default ServiceCIDR.
    fn publish_api_endpoint(&self, endpoint: Option<std::net::SocketAddrV4>) -> Result<()> {
        match endpoint {
            Some(endpoint) => self.publish_api_endpoints_of(&[*endpoint.ip()], endpoint.port()),
            None => self.publish_api_endpoints_of(&[], 443),
        }
    }

    /// `publish_api_endpoint` for the currently reachable HA members.
    fn publish_api_endpoints_of(&self, ips: &[std::net::Ipv4Addr], port: u16) -> Result<()> {
        let addresses: Vec<Value> = ips.iter().map(|ip| json!({"ip": ip})).collect();
        let subsets = if addresses.is_empty() {
            json!([])
        } else {
            json!([{"addresses": addresses, "ports": [{"name": "https", "port": port, "protocol": "TCP"}]}])
        };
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
            json!({"metadata": {"name": "kubernetes"}, "spec": {"cidrs": self.network.service_cidrs()}}),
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
        let mut allocation = self.service_allocation(false);
        self.prepare_create(rt, ns, &mut obj, false)
            .map_err(|e| anyhow::anyhow!(e.message))?;
        let attrs = admission::Attributes {
            rt, operation: "CREATE", namespace: ns.unwrap_or_default(), name: &name,
            sub: None, old: None, dry_run: false, user: None,
        };
        self.settle_admitted_write(&attrs, &mut obj, &mut allocation, false)
            .map_err(|e| anyhow::anyhow!(e.message))?;
        prepare_volume_create(rt, &mut obj).map_err(|e| anyhow::anyhow!(e.message))?;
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

pub async fn serve(config: ApiServerConfig) -> Result<()> {
    serve_until(config, std::future::pending()).await
}

/// Stop a server embedded in a dedicated runtime. A controller may be
/// synchronously waiting for a Raft proposal when the stop signal arrives.
/// Stop Raft to release the waiter, then join the controllers and accept
/// loops on both runtimes. Dropping a JoinHandle would leave its socket
/// bound even after the caller received a successful stop.
pub async fn serve_until(config: ApiServerConfig, stop: impl std::future::Future<Output = ()>) -> Result<()> {
    let mut ha_tasks = tokio::task::JoinSet::new();
    let mut listeners = tokio::task::JoinSet::new();
    let mut member = None;
    let result = tokio::select! {
        result = serve_inner(config, &mut ha_tasks, &mut listeners, &mut member) => result,
        () = stop => Ok(()),
    };
    listeners.abort_all();
    ha_tasks.abort_all();
    if let Some(cluster) = member {
        cluster.shutdown().await;
    }
    while let Some(task) = listeners.join_next().await {
        if let Err(error) = task && error.is_panic() {
            std::panic::resume_unwind(error.into_panic());
        }
    }
    while let Some(task) = ha_tasks.join_next().await {
        if let Err(error) = task && error.is_panic() {
            std::panic::resume_unwind(error.into_panic());
        }
    }
    result
}

async fn serve_inner(
    mut config: ApiServerConfig,
    ha_tasks: &mut tokio::task::JoinSet<()>,
    listeners: &mut tokio::task::JoinSet<Result<()>>,
    member: &mut Option<Arc<super::ha::Cluster>>,
) -> Result<()> {
    use crate::compatibility::{self, Storage};
    if let Some(dir) = &config.data_dir {
        compatibility::check_data_dir(dir)?;
    }
    use crate::integrations::StorageBackend;
    config.node_integrations.check_modes(!config.run_node)?;
    let new_policy = super::agent::policy::server_defaults(config.data_dir.as_deref())?;
    let inherit_csi = !config.node_integrations.enable_csi && !config.node_integrations.disable_csi;
    let inherit_dra = !config.node_integrations.enable_dra && !config.node_integrations.disable_dra;
    let mut defaults = (new_policy, new_policy);
    if let Some(dir) = config.data_dir.as_deref()
        && super::ha::is_member(dir) && dir.join("joined-plugin-defaults").try_exists()?
    {
        defaults = serde_json::from_slice(&read_private(&dir.join("joined-plugin-defaults"))?)
            .context("read inherited CSI and DRA settings")?;
    }
    (config.integrations.enable_csi, config.integrations.enable_dra) =
        config.node_integrations.server_modes(defaults);
    let extra_client_trust = config.additional_client_ca_file.as_deref().map(tls::ServerTls::read_client_trust).transpose()?;
    let ha_mode = config.cluster_init || config.join_server.is_some() || config.data_dir.as_deref().is_some_and(super::ha::is_member);
    let node_name = config.node_name.clone().unwrap_or_else(super::agent::default_node_name);
    anyhow::ensure!(ha_mode || config.peer_tls_config.is_none(), "--peer-tls-config requires embedded Raft");
    let peer_tls = config.peer_tls_config.as_ref().map(|file| super::ha::peer_tls::PeerTls::load(file, &node_name))
        .transpose()?.map(Arc::new);
    if peer_tls.as_ref().is_some_and(|tls| tls.mode == super::ha::peer_tls::Mode::Required) {
        config.token_auth.disable_join_token_auth = true;
    }
    super::encryption::validate_backend(
        config.encryption_provider_config.as_deref(),
        config.data_dir.as_deref(),
    )?;
    config.integrations.validate(config.data_dir.as_deref(), ha_mode)?;
    config.network.validate(&config.node_integrations)?;
    let dual_stack = config.network.cluster_cidr_v6.is_some();
    let multi_server = ha_mode || config.integrations.etcd_api_endpoint.is_some();
    anyhow::ensure!(!dual_stack || !multi_server, "the external dual-stack profile requires a single API server");
    if config.run_node {
        anyhow::ensure!(dual_stack == config.node_ip_v6.is_some(), "set --node-ip-v6 exactly when the cluster uses dual stack");
    }
    anyhow::ensure!(config.prometheus_listen.is_none_or(|addr| addr.ip().is_loopback()),
        "--prometheus-listen is an unauthenticated loopback-only listener; use the authenticated API /prometheus for remote access");
    let audit = audit::Audit::open_at(&config.audit, config.data_dir.as_deref())?;
    if config.run_node {
        config.node_integrations.validate(config.runtime)?;
        config.node_integrations.check_node_host(config.runtime)?;
    } else {
        config.node_integrations.validate_network_profile()?;
    }
    super::etcd::validate_data_dir(config.data_dir.as_deref(), &config.integrations)?;
    let encryption = config
        .encryption_provider_config
        .as_deref()
        .map(super::encryption::Encryption::load)
        .transpose()?
        .map(Arc::new);
    let external = config.integrations.storage_backend == StorageBackend::Etcd;
    if config.integrations.etcd_api_endpoint.is_some() {
        anyhow::ensure!(!config.run_node, "multi-server etcd requires --no-node; run node agents separately");
    }
    let listener = match config.listener.take() {
        Some(l) => {
            l.set_nonblocking(true)?;
            TcpListener::from_std(l)?
        }
        None => TcpListener::bind(config.listen)
            .await
            .with_context(|| format!("failed to bind apiserver on {}", config.listen))?,
    };
    let primary_listener = ApiListener::inspect(&listener)?;
    let addr = primary_listener.addr;
    let client_addr = if addr.ip().is_unspecified() {
        SocketAddr::new([127, 0, 0, 1].into(), addr.port())
    } else {
        addr
    };
    let multi = config.integrations.etcd_api_endpoint.map(|endpoint| {
        let address = match &config.advertise_address {
            Some(host) if host.parse::<hyper::http::uri::Authority>().is_ok_and(|a| a.port().is_some()) => host.clone(),
            Some(host) if host.parse::<std::net::Ipv6Addr>().is_ok() => format!("[{host}]:{}", addr.port()),
            Some(host) => format!("{host}:{}", addr.port()),
            None => {
                let ip = config.node_ip.unwrap_or_else(|| {
                    if addr.ip().is_unspecified() {
                        super::agent::local_ip().parse().unwrap_or(client_addr.ip())
                    } else {
                        addr.ip()
                    }
                });
                SocketAddr::new(ip, addr.port()).to_string()
            }
        };
        let mut settings = json!({
            "clusterCIDR": config.network.cluster_cidr,
            "nodeCIDRMask": config.network.node_mask,
            "nodePortOffset": config.node_port_offset,
            "networkProfile": config.node_integrations.network_profile(),
            "nodeMonitorGrace": config.lifecycle.grace,
            "notReadyToleration": config.lifecycle.not_ready_toleration_secs,
            "unreachableToleration": config.lifecycle.unreachable_toleration_secs,
            "csi": config.integrations.enable_csi,
            "hpa": config.integrations.hpa_controller,
            "localProvisioner": config.integrations.local_provisioner,
            "rolloutPolicy": config.integrations.enable_rollout_policy,
            "authorizationMode": config.authorization_mode.as_str(),
            "kubernetesAuthentication": config.token_auth.kubernetes_authentication,
        });
        if config.integrations.selinux_mount_rwop_only {
            settings["selinuxMountRWOPOnly"] = json!(true);
        }
        // Keep the identity of clusters created before opt-in Pod GC.
        if config.terminated_pod_gc_threshold > 0 {
            settings["terminatedPodGCThreshold"] = json!(config.terminated_pod_gc_threshold);
        }
        // Existing clusters recorded their identity before the DRA flag existed.
        if config.integrations.enable_dra {
            settings["dra"] = json!(true);
        }
        super::etcd::multi::Options {
            address,
            endpoint,
            token: config.token.clone(),
            inherit_hpa_controller: config.integrations.inherit_hpa_controller,
            inherit_plugins: (inherit_csi, inherit_dra),
            loadbalancer_owner: config.integrations.loadbalancer_owner,
            cloud_provider: config.integrations.cloud_provider,
            pod_routes_owner: config.integrations.pod_routes_owner,
            pod_security_baseline_on_install: config.pod_security_baseline_on_install,
            settings,
        }
    });
    let etcd_multi = multi.is_some();
    if ha_mode && config.data_dir.is_none() {
        anyhow::bail!("--cluster-init and --server need --data-dir (the Raft log and snapshots live there)");
    }
    if let (Some(server), Some(dir)) = (&config.join_server, &config.data_dir) {
        if !super::ha::is_member(dir) {
            let token = config.token.as_deref().context("--server needs the cluster's --token")?;
            let inherited = super::ha::fetch_bootstrap(dir, server, token, peer_tls.clone(), &config.node_integrations).await?;
            write_private(&dir.join("joined-plugin-defaults"), &serde_json::to_vec(&inherited)?)?;
            (config.integrations.enable_csi, config.integrations.enable_dra) = inherited;
            eprintln!("apiserver: got the cluster's certificates and keys from {server}");
        }
    }
    if (ha_mode || external) && let Some(dir) = &config.data_dir {
        std::fs::create_dir_all(dir)?;
        restrict_private_dir(dir);
    }
    let store = Arc::new(if ha_mode || external {
        Store::open(None)?
    } else {
        Store::open_with_encryption(config.data_dir.as_deref(), encryption.clone())?
    });
    let etcd = if external {
        Some(
            super::etcd::Backend::open(
                &config.integrations,
                &store,
                config.data_dir.as_deref().unwrap(),
                multi,
                encryption.clone(),
            )
            .await?,
        )
    } else {
        None
    };
    if external && let Some(dir) = &config.data_dir {
        compatibility::record(dir, Storage::Etcd, true)?;
    }
    if let Some(multi) = etcd.as_ref().and_then(|backend| backend.multi()) {
        (config.integrations.enable_csi, config.integrations.enable_dra) = multi.plugins;
    }
    if !ha_mode && let Err(error) = verify_disabled_integrations(&config.integrations, &store) {
        if let Some(backend) = &etcd {
            backend.revoke().await;
        }
        return Err(error);
    }
    let mut state = match ApiState::open_with_sans(store, config.data_dir.as_deref(), client_addr.to_string(), config.log_requests, &config.tls_sans, etcd_multi) {
        Ok(state) => state,
        Err(error) => {
            if let Some(backend) = &etcd {
                backend.revoke().await;
            }
            return Err(error);
        }
    };
    super::agent::policy::record_server(config.data_dir.as_deref(), new_policy)?;
    if !config.integrations.enable_csi { config.node_integrations.disable_csi = true; }
    if !config.integrations.enable_dra { config.node_integrations.disable_dra = true; }
    state.network = config.network.clone();
    state.node_integrations = config.node_integrations.clone();
    if let Some(multi) = etcd.as_ref().and_then(|backend| backend.multi()) {
        config.integrations.hpa_controller = multi.hpa_controller;
    }
    state.integrations = config.integrations;
    if state.integrations.enable_dra {
        state.registry.enable_dra();
    }
    state.etcd = etcd;
    state.pod_security_baseline = config.pod_security_baseline;
    state.pod_security_baseline_on_install = !ha_mode && config.pod_security_baseline_on_install;
    if let Some(roots) = extra_client_trust {
        state.tls.as_mut().context("required API TLS is missing")?.add_client_trust(roots)?;
    }
    if !ha_mode && !etcd_multi && let Err(error) = state.bootstrap() {
        if let Some(backend) = &state.etcd {
            backend.revoke().await;
        }
        return Err(error);
    }
    if config.token.is_some() && !(etcd_multi || ha_mode && config.join_server.is_some()) {
        state.join_secret = join::server_secret(config.data_dir.as_deref(), config.token.as_deref())?;
    }
    state.node_port_offset = config.node_port_offset;
    state.disk_root = config.disk_root.clone().or_else(|| config.data_dir.clone());
    // The node agent's directory, when it lies outside the one walked above.
    state.node_disk_root = config
        .run_node
        .then(|| config.node_dir.clone().or_else(|| config.data_dir.as_ref().map(|d| d.join("node-agent"))))
        .flatten()
        .filter(|n| state.disk_root.as_ref().is_none_or(|root| !n.starts_with(root)));
    state.terminated_pod_gc_threshold = config.terminated_pod_gc_threshold;
    state.lifecycle = config.lifecycle.clone();
    state.set_authorization_mode(config.authorization_mode);
    if !ha_mode && let Err(error) = super::isolation::verify_restore(&state) {
        if let Some(backend) = &state.etcd {
            backend.revoke().await;
        }
        return Err(error);
    }
    state.configure_token_auth(&config.token_auth)?;
    state.authz.tokens.start_reload(&config.token_auth);
    state.audit = audit;
    state.agents_welcome.send_replace(false);
    state.security = super::security::Status::effective(
        config.allow_http, config.authorization_mode, encryption.as_deref(), state.audit.is_some(),
    );
    let state = Arc::new(state);
    state.adopt();
    state.security.log();
    if !ha_mode && !etcd_multi {
        state.security.events(&state);
        let api = state.clone();
        tokio::spawn(async move { api.security.follow(&api).await });
    }
    let token = state.join_token();
    if let Some(dir) = &config.data_dir {
        if !etcd_multi {
            // The whole token (with the CA hash); reading it back yields the secret.
            let path = dir.join("join-token");
            write_private(&path, token.as_bytes())?;
        } else {
            anyhow::ensure!(state.tls().is_some(), "multi-server etcd needs TLS between frontends");
        }
        write_private(&dir.join("agent-token"), state.agent_token().as_bytes())?;
    }
    let node_ip = config.node_ip.map(|ip| ip.to_string()).unwrap_or_else(super::agent::local_ip);
    if let Some(path) = &config.kubeconfig_out {
        write_admin_kubeconfig(path, state.tls().context("required API TLS is missing")?, client_addr)?;
        eprintln!("apiserver: wrote kubeconfig to {}", path.display());
    }
    match config.authorization_mode {
        super::rbac::Mode::AlwaysAllow => eprintln!("apiserver: listening on {addr} (authorization mode AlwaysAllow)"),
        mode => {
            let mut authn = vec!["service account tokens".to_string(), "client certificates".to_string()];
            authn.extend(state.authz.tokens.describe());
            eprintln!("apiserver: listening on https://{addr} (authorization mode {}: {})", mode.as_str(), authn.join(", "));
        }
    }
    if state.authz.tokens.kubernetes_authentication {
        eprintln!("apiserver: Kubernetes v1.33 token authentication enabled");
    }
    let mut main_listener = Some(listener);
    let mut _stop_guard = None;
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
            peer_tls,
        };
        let ca = state.tls().map(|t| t.ca_pem().to_string()).context("HA needs TLS between servers, and TLS is disabled")?;
        let cluster = super::ha::Cluster::start(&opts, state.store_arc(), &ca, state.join_secret(), encryption).await?;
        _stop_guard = Some(cluster.stop_guard());
        *member = Some(cluster.clone());
        compatibility::record(&opts.data_dir, Storage::Raft, true)?;
        state.attach_ha(cluster.clone());
        raft_listener.set_nonblocking(true)?;
        listeners.spawn_on(serve_raft_listener(state.clone(), raft_listener), cluster.runtime());
        if opts.cluster_init && config.pod_security_baseline_on_install && state.pod_security_bootstrap_is_fresh() {
            // On the initializing member, publish the policy on the Raft lane
            // before accepting any Kubernetes writes on the API listener.
            loop {
                let result = match cluster.read_barrier().await {
                    Ok(()) if state.pod_security_bootstrap_is_fresh() => state.record_installed_pod_security(),
                    Ok(()) => Ok(()),
                    Err(error) => Err(anyhow::anyhow!(error)),
                };
                match result {
                    Ok(()) => break,
                    Err(error) => eprintln!("apiserver: waiting to initialize Pod Security: {error:#}"),
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
        // Serve before asking to join: the leader adds us through the API.
        listeners.spawn(serve_listener_filtered(state.clone(), main_listener.take().unwrap(), false, config.allow_http));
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
        verify_disabled_integrations(&state.integrations, state.store())?;
        super::isolation::verify_restore(&state)?;
        state.register_stored_crds();
        ha_tasks.spawn(follow_crds(state.clone()));
        let leader_state = state.clone();
        ha_tasks.spawn(cluster.run_while_leader(move || leader_tasks(leader_state.clone())));
    } else if etcd_multi {
        state.sync_external_crds();
        tokio::spawn(follow_crds(state.clone()));
        let status = state.clone();
        tokio::spawn(async move {
            let backend = status.etcd.as_ref().expect("external etcd");
            let multi = backend.multi().expect("multi-server etcd");
            multi.publish_security(&status, backend).await;
        });
    } else {
        if external {
            tokio::spawn(follow_crds(state.clone()));
        }
        tokio::spawn(super::controllers::run(state.clone()));
        tokio::spawn(super::rbac::run_aggregation(state.clone()));
    }
    let extra_listener = if let Some(extra) = config.extra_listen {
        let listener = TcpListener::bind(extra).await.with_context(|| format!("failed to bind apiserver on {extra}"))?;
        let coverage = ApiListener::inspect(&listener)?;
        listeners.spawn(serve_listener_filtered(state.clone(), listener, false, false));
        Some(coverage)
    } else {
        None
    };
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
        let previous = node_dir.as_deref().and_then(super::agent::saved_network);
        let mut pod_cidrs = state.allocate_local_pod_cidrs(&node_name, previous.as_ref(), config.node_ip, config.node_ip_v6).await?;
        join::mark_control_plane(&state, &node_name);
        let network = super::agent::NodeNetwork {
            pod_cidr: pod_cidrs.remove(0),
            pod_cidr_v6: pod_cidrs.pop(),
            cluster_cidr: state.network.cluster_cidr.clone(),
            cluster_cidr_v6: state.network.cluster_cidr_v6.clone(),
            service_cidr_v6: state.network.service_cidr_v6.clone(),
            node_ip: node_ip.clone(),
            node_ip_v6: config.node_ip_v6,
            pod_routes_owner: state.integrations.pod_routes_owner,
            provided_node_ip: config.node_ip,
            wireguard_port: config.wireguard_port.filter(|_| config.node_integrations.pod_network == super::agent::PodNetworkMode::Builtin),
            external_ip: config.node_external_ip.map(|ip| ip.to_string()),
            loadbalancer_ports: config.loadbalancer_ports,
        };
        let device_plugins = config.node_integrations.enable_device_plugins;
        let started = super::agent::node_agent_with_integrations(config.runtime, Some(node_name), node_dir, network, None, config.node_integrations).await;
        match started {
            Err(error) if device_plugins => return Err(error).context("start local node with device plugins"),
            started => accept_local_node(started)?,
        }
    } else {
        None
    };
    let gateway: Option<std::net::IpAddr> = match &agent {
        Some(agent) => agent.resolve_host("host-gateway").await.and_then(|ip| ip.parse().ok()),
        None => None,
    };

    if let Err(error) = super::egress::start(&state, gateway, &node_name).await {
        // Keep the API and normal DNS available. No selected Pod can
        // be admitted or dispatched without both restricted listeners.
        eprintln!("apiserver: restricted egress disabled: {error:#}");
    }
    let dns_fallback = || {
        if config.run_node {
            return gateway;
        }
        dedicated_dns_ip(config.node_ip, primary_listener.ipv4)
    };
    match super::dns::bind(config.cluster_dns, config.run_node, dns_fallback).await {
        Ok(Some((udp, tcp))) => {
            if let Ok(addr) = udp.local_addr() {
                let _ = state.cluster_dns.set(addr.ip());
            }
            if let Some(tcp) = tcp {
                tokio::spawn(super::dns::serve_tcp(state.clone(), tcp));
            }
            tokio::spawn(super::dns::serve(state.clone(), udp));
        }
        Ok(None) => {}
        Err(error) => eprintln!("apiserver: cluster DNS disabled: {error:#}"),
    }

    // Use the actual listener, including a gateway socket only when it
    // was bound or when the primary wildcard already listens there.
    let mut pod_listener = primary_listener;
    if let Some(port) = config.in_cluster_port.filter(|p| *p != addr.port()) {
        pod_listener = bind_in_cluster(&state, addr, gateway, port, listeners).await.unwrap_or(primary_listener);
    }
    if pod_listener.addr == addr && let Some(ip) = gateway.filter(|_| addr.ip().is_loopback())
        && let Ok(extra) = TcpListener::bind(SocketAddr::new(ip, addr.port())).await
    {
        pod_listener = ApiListener::inspect(&extra)?;
        listeners.spawn(serve_listener_filtered(state.clone(), extra, false, false));
    }
    let pod_port = pod_listener.addr.port();
    let gateway = match gateway {
        Some(IpAddr::V4(ip)) => Some(ip),
        _ => None,
    };
    let routed_gateway = gateway.filter(|gateway| pod_listener.ipv4.is_some_and(|listener| {
        listener.ip().is_unspecified() || listener.ip() == gateway
    }));
    let overlay_gateway = routed_gateway.filter(|_| agent.as_ref().is_some_and(|agent| agent.has_overlay()));
    if let Some(gateway) = overlay_gateway {
        let _ = state.overlay_endpoint.set((gateway.to_string(), pod_port));
    }
    let join_address = if let Some(multi) = state.etcd_multi() {
        multi.endpoint.to_string()
    } else {
        let advertise = config.advertise_address.clone().unwrap_or_else(|| node_ip.clone());
        format!("{advertise}:{}", addr.port())
    };
    if let Some(data_dir) = &config.data_dir {
        eprintln!("apiserver: node enrollment endpoint https://{join_address}; credential file {}", data_dir.join("agent-token").display());
    }
    #[cfg(feature = "docker")]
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
    let ha = state.ha().is_some();
    let api_endpoint = select_api_endpoint(
        &node_ip, pod_listener, extra_listener, gateway, overlay_gateway, ha,
    );
    if ha {
        // Renewal can be inside a synchronous Raft write when shutdown
        // begins. Join it before its next tick can race runtime teardown.
        ha_tasks.spawn(renew_server_lease(state.clone(), api_endpoint));
    } else if !etcd_multi && let Err(e) = state.publish_api_endpoint(api_endpoint) {
        eprintln!("apiserver: failed to publish the kubernetes endpoints: {e:#}");
    }
    // Cluster DNS, the overlay endpoint and the pod port are known.
    state.agents_welcome.send_replace(true);
    if let Some(backend) = state.etcd.clone().filter(|backend| backend.multi().is_some()) {
        backend.start_election();
        let owner = state.clone();
        tokio::spawn(backend.run_while_writer(move || etcd_writer_tasks(owner.clone())));
    }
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
    match main_listener {
        None => loop {
            tokio::select! {
                result = listeners.join_next() => return result.context("missing HA listener")??,
                finished = ha_tasks.join_next(), if !ha_tasks.is_empty() => {
                    finished.context("missing HA task")??;
                }
            }
        },
        Some(listener) if external => {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            let result = tokio::select! {
                result = serve_listener_filtered(state.clone(), listener, false, config.allow_http) => result,
                _ = tokio::signal::ctrl_c() => Ok(()),
                _ = term.recv() => Ok(()),
            };
            state.etcd.as_ref().unwrap().revoke().await;
            result
        }
        Some(listener) => serve_listener_filtered(state, listener, false, config.allow_http).await,
    }
}

#[derive(Clone, Copy)]
struct ApiListener {
    addr: SocketAddr,
    ipv4: Option<SocketAddrV4>,
}

impl ApiListener {
    fn inspect(listener: &TcpListener) -> std::io::Result<Self> {
        let addr = listener.local_addr()?;
        let ipv4 = match addr {
            SocketAddr::V4(addr) => Some(addr),
            SocketAddr::V6(addr) if addr.ip().is_unspecified()
                && !socket2::SockRef::from(listener).only_v6()? =>
            {
                Some(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, addr.port()))
            }
            SocketAddr::V6(addr) => addr.ip().to_ipv4_mapped().map(|ip| SocketAddrV4::new(ip, addr.port())),
        };
        Ok(Self { addr, ipv4 })
    }
}

fn dedicated_dns_ip(
    configured_node_ip: Option<IpAddr>,
    api_listener: Option<SocketAddrV4>,
) -> Option<IpAddr> {
    // A configured node address or a concrete API listener can pinpoint
    // the worker LAN on hosts with a separate default route. The API's
    // advertised address can belong to a load balancer.
    let configured = match configured_node_ip {
        Some(IpAddr::V4(ip)) => Some(ip),
        _ => None,
    };
    let local = super::agent::local_ipv4_addresses();
    let is_local = |ip: &Ipv4Addr| !ip.is_unspecified() && local.contains(ip);
    [configured, api_listener.map(|addr| *addr.ip())]
        .into_iter()
        .flatten()
        .find(is_local)
        .or_else(|| super::agent::local_ip().parse().ok().filter(is_local))
        .map(IpAddr::V4)
}

/// The Kubernetes Service has one IPv4 ClusterIP. Use only listeners
/// that cover IPv4. In HA a bridge address is useful to other nodes only
/// when WireGuard advertises the route.
fn select_api_endpoint(
    node_ip: &str,
    primary: ApiListener,
    extra: Option<ApiListener>,
    gateway: Option<Ipv4Addr>,
    overlay_gateway: Option<Ipv4Addr>,
    ha: bool,
) -> Option<SocketAddrV4> {
    let preferred = if ha { overlay_gateway } else { gateway };
    [Some(primary), extra].into_iter().flatten().find_map(|listener| {
        let bound = listener.ipv4?;
        let ip = if bound.ip().is_unspecified() {
            preferred.or_else(|| node_ip.parse().ok())?
        } else {
            *bound.ip()
        };
        if ip.is_unspecified() || ip.is_loopback() || (ha && gateway == Some(ip) && overlay_gateway.is_none()) {
            return None;
        }
        Some(SocketAddrV4::new(ip, bound.port()))
    })
}

/// A requested local node that cannot take over external Service forwarding
/// fails startup. Other node failures still leave the API server running.
fn accept_local_node<T>(started: Result<T, anyhow::Error>) -> Result<Option<T>> {
    match started {
        Ok(node) => Ok(Some(node)),
        Err(error) if super::agent::is_external_takeover(&error) => Err(error),
        Err(error) => {
            eprintln!("apiserver: not running a local node: {error:#}");
            Ok(None)
        }
    }
}

/// What only the leader runs (HA): the objects every cluster has, the
/// controllers, Event expiry and the `kubernetes` Service's endpoints.
async fn leader_tasks(state: Arc<ApiState>) {
    if let Err(e) = state.bootstrap() {
        eprintln!("apiserver: bootstrap objects: {e:#}");
    }
    state.security.events(&state);
    tokio::join!(
        super::controllers::run(state.clone()),
        state.security.follow(&state),
        publish_server_endpoints(state.clone()),
        super::rbac::run_aggregation(state.clone()),
    );
}

async fn etcd_writer_tasks(state: Arc<ApiState>) {
    let multi = state.etcd_multi().expect("multi-server etcd");
    let term = super::etcd::multi::current_term().expect("etcd writer term");
    let SocketAddr::V4(endpoint) = multi.endpoint else { return };
    loop {
        let bootstrapped = state.bootstrap().and_then(|()| state.publish_api_endpoint(Some(endpoint)));
        match bootstrapped {
            Ok(()) => break,
            Err(error) => eprintln!("apiserver: bootstrap etcd cluster objects: {error:#}"),
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    if state.obs.get().is_some() {
        crate::obs::server::install_crds(&state);
    }
    state.security.events(&state);
    multi.mark_bootstrapped(term);
    tokio::join!(
        super::controllers::run(state.clone()),
        state.security.follow(&state),
        super::rbac::run_aggregation(state.clone()),
    );
}

/// Each server's Lease in kube-system: where pods reach it (HA).
pub(super) const SERVER_LEASE_PREFIX: &str = "litek8s-apiserver-";
const SERVER_ENDPOINT_ANNOTATION: &str = "litek8s.dev/pod-endpoint";
const SERVER_LEASE_SECS: i64 = 30;

/// Keep this server's Lease fresh (HA), as kube-apiserver's identity leases.
async fn renew_server_lease(state: Arc<ApiState>, endpoint: Option<std::net::SocketAddrV4>) {
    let Some(cluster) = state.ha() else { return };
    let name = format!("{SERVER_LEASE_PREFIX}{}", cluster.name);
    let mut tick = tokio::time::interval(Duration::from_secs(10));
    loop {
        tick.tick().await;
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
        let annotations = endpoint.map_or_else(|| json!({}), |endpoint| json!({SERVER_ENDPOINT_ANNOTATION: endpoint.to_string()}));
        let result = match state.get_object("coordination.k8s.io", "leases", "kube-system", &name) {
            Some(mut lease) => {
                lease["spec"]["renewTime"] = json!(now);
                if let Some(endpoint) = endpoint {
                    lease["metadata"]["annotations"][SERVER_ENDPOINT_ANNOTATION] = json!(endpoint.to_string());
                } else if let Some(annotations) = lease.pointer_mut("/metadata/annotations").and_then(Value::as_object_mut) {
                    annotations.remove(SERVER_ENDPOINT_ANNOTATION);
                }
                state.update_object("coordination.k8s.io", "leases", lease).map(|_| ())
            }
            None => {
                let lease = json!({
                    "apiVersion": "coordination.k8s.io/v1",
                    "kind": "Lease",
                    "metadata": {"name": name, "namespace": "kube-system", "labels": {"apiserver.kubernetes.io/identity": "kube-apiserver"}, "annotations": annotations},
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
    let mut changes = state.store.server_endpoints.subscribe();
    loop {
        let (leases, _) = state.store.list("coordination.k8s.io", "leases", Some("kube-system"));
        let now = chrono::Utc::now();
        // Bound clock-step recovery even if a peer writes a future timestamp.
        let mut next = Duration::from_secs(SERVER_LEASE_SECS as u64);
        let mut endpoints: Vec<std::net::SocketAddrV4> = leases
            .iter()
            .filter(|l| name_of(l).starts_with(SERVER_LEASE_PREFIX))
            .filter(|l| {
                l.pointer("/spec/renewTime")
                    .and_then(Value::as_str)
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                    .is_some_and(|t| {
                        let expiry = t.with_timezone(&chrono::Utc) + chrono::Duration::seconds(SERVER_LEASE_SECS);
                        if expiry <= now { return false; }
                        next = next.min((expiry - now).to_std().unwrap_or_default());
                        true
                    })
            })
            .filter_map(|l| l.pointer(&format!("/metadata/annotations/{}", SERVER_ENDPOINT_ANNOTATION.replace('/', "~1"))).and_then(Value::as_str).map(str::to_string))
            .filter_map(|endpoint| endpoint.parse().ok())
            .filter(|endpoint: &std::net::SocketAddrV4| !endpoint.ip().is_unspecified() && !endpoint.ip().is_loopback())
            .collect();
        endpoints.sort();
        let port = endpoints.first().map_or(443, std::net::SocketAddrV4::port);
        let ips: Vec<_> = endpoints.into_iter().filter(|endpoint| endpoint.port() == port).map(|endpoint| *endpoint.ip()).collect();
        if let Err(e) = state.publish_api_endpoints_of(&ips, port) {
            eprintln!("apiserver: failed to publish the kubernetes endpoints: {e:#}");
            next = next.min(Duration::from_secs(5));
        }
        tokio::select! {
            _ = changes.changed() => {}
            _ = tokio::time::sleep(next) => {}
        }
    }
}

/// Keep the resource types of CRDs in step with the store (HA: CRDs
/// created through another server reach this one through the log).
async fn follow_crds(state: Arc<ApiState>) {
    loop {
        let Ok(sub) = state.store.subscribe(None) else { return };
        let mut live = sub.live;
        if state.etcd_multi().is_some() {
            state.sync_external_crds();
        } else {
            state.register_stored_crds();
        }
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
async fn bind_in_cluster(state: &Arc<ApiState>, addr: SocketAddr, gateway: Option<std::net::IpAddr>, port: u16,
    listeners: &mut tokio::task::JoinSet<Result<()>>,
) -> Option<ApiListener> {
    let mut serve_also_on = |listener: TcpListener, loopback_only: bool| {
        listeners.spawn(serve_listener_filtered(state.clone(), listener, loopback_only, false));
    };
    let mut gateway_listener = None;
    if let Some(ip) = gateway.filter(|_| addr.ip().is_loopback()) {
        if let Ok(l) = TcpListener::bind(SocketAddr::new(ip, port)).await {
            gateway_listener = ApiListener::inspect(&l).ok();
            serve_also_on(l, false);
        }
    }
    match TcpListener::bind(SocketAddr::new(addr.ip(), port)).await {
        Ok(l) => {
            let bound = ApiListener::inspect(&l).ok();
            serve_also_on(l, false);
            return gateway_listener.or(bound);
        }
        // macOS lets unprivileged processes bind low ports only on the
        // wildcard address. Keep the API as private as the main listener:
        // when that is loopback, accept loopback peers only.
        Err(_) if addr.ip().is_loopback() && gateway_listener.is_none() => {
            match TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], port))).await {
                Ok(l) => {
                    serve_also_on(l, true);
                    return Some(ApiListener { addr: SocketAddr::new(addr.ip(), port), ipv4: None });
                }
                Err(e) => eprintln!("apiserver: in-cluster port {port} unavailable ({e}); pods use {}", addr.port()),
            }
        }
        Err(e) if gateway_listener.is_none() => eprintln!("apiserver: in-cluster port {port} unavailable ({e}); pods use {}", addr.port()),
        Err(_) => {}
    }
    gateway_listener
}

/// Accept connections on an already-bound listener (used by tests).
pub async fn serve_listener(state: Arc<ApiState>, listener: TcpListener) -> Result<()> {
    serve_listener_filtered(state, listener, false, true).await
}

async fn serve_listener_filtered(state: Arc<ApiState>, listener: TcpListener, loopback_only: bool, allow_http: bool) -> Result<()> {
    state.apf.follow(&state.store);
    loop {
        let (stream, peer) = listener.accept().await?;
        if loopback_only && !peer.ip().is_loopback() {
            continue;
        }
        let _ = stream.set_nodelay(true);
        let state = state.clone();
        tokio::spawn(async move {
            // With opt-in HTTP only, distinguish a TLS ClientHello from plaintext.
            let is_tls = if allow_http {
                let mut first = [0u8; 1];
                match tokio::time::timeout(Duration::from_secs(10), stream.peek(&mut first)).await {
                    Ok(Ok(1)) => first[0] == 0x16,
                    _ => return,
                }
            } else {
                true
            };
            let serve_with = |conn: super::authn::Conn| {
                let conn = Arc::new(conn);
                let service_state = state.clone();
                service_fn(move |req| {
                    let state = service_state.clone();
                    let conn = conn.clone();
                    async move {
                        let mut response = handle(state, req, &conn, peer.ip()).await;
                        if !conn.encrypted {
                            response.headers_mut().append(hyper::header::WARNING, HeaderValue::from_static(
                                "299 litek8s \"This API request used plaintext HTTP. Switch the client to verified HTTPS.\"",
                            ));
                        }
                        Ok::<_, Infallible>(response)
                    }
                })
            };
            match state.tls().filter(|_| is_tls) {
                Some(tls) => {
                    let cluster = state.ha();
                    let peer_tls = cluster.as_ref().and_then(|cluster| cluster.peers.peer_tls.as_deref());
                    let tls_stream = match tokio::time::timeout(
                        Duration::from_secs(10), tls.accept_api(crate::kube::tls::OneMessagePerRecord::new(stream), peer_tls),
                    ).await {
                        Ok(Ok(s)) => s,
                        Ok(Err(e)) => {
                            if state.log_requests {
                                eprintln!("apiserver: TLS handshake failed: {e}");
                            }
                            return;
                        }
                        Err(_) => return,
                    };
                    let Ok(conn) = super::authn::Conn::from_tls(tls_stream.get_ref().1) else { return };
                    let service = serve_with(conn);
                    let connection = http1::Builder::new()
                        .serve_connection(TokioIo::new(tls_stream), service)
                        .with_upgrades();
                    tokio::pin!(connection);
                    if let Some(cluster) = cluster {
                        let mut drain = cluster.drain_signal();
                        tokio::select! {
                            _ = &mut connection => return,
                            _ = drain.wait_for(|draining| *draining) => connection.as_mut().graceful_shutdown(),
                        }
                    }
                    let _ = connection.await;
                }
                None if !is_tls && allow_http => {
                    let service = serve_with(super::authn::Conn::default());
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .with_upgrades()
                        .await;
                }
                None => {}
            }
        });
    }
}

/// Accept other servers' Raft connections (on the Raft runtime).
pub(super) async fn serve_raft_listener(state: Arc<ApiState>, listener: std::net::TcpListener) -> Result<()> {
    let listener = TcpListener::from_std(listener).context("register Raft listener")?;
    // Peers pool HTTP connections. Cancel accepted sessions with the
    // listener so a peer cannot keep voting against a stopped Raft core
    // after its replacement has bound the same port.
    let mut sessions = tokio::task::JoinSet::new();
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            _ = sessions.join_next(), if !sessions.is_empty() => continue,
        };
        let Ok((stream, _)) = accepted else { continue };
        let _ = stream.set_nodelay(true);
        let state = state.clone();
        sessions.spawn(async move {
            let Some(tls) = state.tls() else { return };
            let cluster = state.ha();
            let peer_tls = cluster.as_ref().and_then(|cluster| cluster.peers.peer_tls.as_deref());
            let Ok(Ok(tls_stream)) = tokio::time::timeout(Duration::from_secs(10), tls.accept_peer_raft(stream, peer_tls)).await else { return };
            let Ok(conn) = super::authn::Conn::from_tls(tls_stream.get_ref().1) else { return };
            let conn = Arc::new(conn);
            let service = service_fn(move |req| {
                let state = state.clone();
                let conn = conn.clone();
                async move { Ok::<_, Infallible>(super::ha::serve_peer(&state, req, &conn, true).await) }
            });
            let _ = http1::Builder::new().serve_connection(TokioIo::new(tls_stream), service).await;
        });
    }
}

/// An owner-only kubeconfig for the routine administrator at `https://<addr>`.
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
    write_private(path, config.as_bytes())
}

/// Restrict existing key files before accepting them after an upgrade.
pub(super) fn read_private(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "expected a regular key file"));
    }
    if file.metadata()?.permissions().mode() & 0o777 != 0o600 {
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;
    Ok(data)
}

/// Replace a private file atomically with a fresh owner-only inode.
pub(crate) fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("create a private file for {}", path.display()))?;
    temp.write_all(data).with_context(|| format!("write {}", path.display()))?;
    temp.as_file().sync_all()?;
    temp.persist(path).with_context(|| format!("replace {}", path.display()))?;
    Ok(())
}

/// Take group and other permissions off the server's data directory, as
/// etcd does: it holds the object store (Secrets included), keys and logs.
pub(crate) fn restrict_private_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(mode) = std::fs::metadata(dir).map(|m| m.permissions().mode())
            && mode & 0o077 != 0
        {
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode & 0o700));
        }
    }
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
    watching: bool,
    deadline: Option<tokio::time::Instant>,
    accept: String,
    content_type: String,
    body: Bytes,
    headers: hyper::HeaderMap,
    upgrade: std::sync::Mutex<Option<PendingUpgrade>>,
    audit: Option<audit::CaptureRequest>,
    /// Who sent it (`None`: no credentials, authorization mode AlwaysAllow).
    pub(crate) user: Option<super::rbac::UserInfo>,
    impersonator: Option<super::rbac::UserInfo>,
    etcd_forwarded: bool,
    peer: Option<IpAddr>,
}

pub(crate) struct PendingUpgrade {
    upgrade: hyper::upgrade::OnUpgrade,
    audit: Option<audit::UpgradeAudit>,
}

impl PendingUpgrade {
    pub(crate) async fn wait(self) -> Result<(hyper::upgrade::Upgraded, Option<audit::UpgradeAudit>), hyper::Error> {
        Ok((self.upgrade.await?, self.audit))
    }
}

impl Req {
    #[cfg(test)]
    pub(crate) fn for_test(method: Method, query: &str, content_type: &str, body: &[u8]) -> Self {
        Self {
            method,
            path: String::new(),
            query: parse_query(Some(query)),
            raw_query: query.to_string(),
            watching: false,
            deadline: None,
            accept: String::new(),
            content_type: content_type.to_string(),
            body: Bytes::from(body.to_vec()),
            headers: hyper::HeaderMap::new(),
            upgrade: std::sync::Mutex::new(None),
            audit: None,
            user: None,
            impersonator: None,
            etcd_forwarded: false,
            peer: None,
        }
    }

    pub(crate) fn q(&self, key: &str) -> Option<&str> {
        self.query.get(key).map(String::as_str).filter(|v| !v.is_empty())
    }

    /// Every value of a repeated query parameter (`command=a&command=b`).
    pub(crate) fn query_all(&self, key: &str) -> Vec<String> {
        self.raw_query
            .split('&')
            .filter_map(decode_query_pair)
            .filter_map(|(k, v)| (k == key).then_some(v))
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

    pub(crate) fn deadline(&self) -> Option<tokio::time::Instant> {
        self.deadline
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

    /// Preserve a proxied body as a stream at every audit level.
    fn proxied(&self, mut response: Response<Body>) -> Response<Body> {
        if let Some(audit) = &self.audit {
            audit.skip_response();
        }
        response.headers_mut().remove(ETCD_PROXY_RESPONSE);
        if self.etcd_forwarded {
            response.headers_mut().insert(ETCD_PROXY_RESPONSE, HeaderValue::from_static("1"));
        }
        response
    }

    pub(crate) fn take_upgrade(&self) -> Option<PendingUpgrade> {
        self.upgrade.lock().unwrap().take()
    }

    fn clone_with_query(&self, query: HashMap<String, String>) -> Self {
        Self {
            method: self.method.clone(),
            path: self.path.clone(),
            query,
            raw_query: self.raw_query.clone(),
            watching: self.watching,
            deadline: self.deadline,
            accept: self.accept.clone(),
            content_type: self.content_type.clone(),
            body: self.body.clone(),
            headers: self.headers.clone(),
            upgrade: std::sync::Mutex::new(None),
            audit: None,
            user: self.user.clone(),
            impersonator: self.impersonator.clone(),
            etcd_forwarded: self.etcd_forwarded,
            peer: self.peer,
        }
    }

    fn dry_run(&self) -> bool {
        self.q("dryRun").is_some()
    }

    /// Metadata-only clients (client-go's metadata informers).
    fn wants_partial(&self) -> bool {
        self.accept.contains("as=PartialObjectMetadata")
    }

    /// The JSON fallback for a typed protobuf list must have the same
    /// item shape. A typed client clears the envelope's TypeMeta, but
    /// preserves any type fields it finds inside individual list items.
    fn prefers_protobuf(&self) -> bool {
        let mut first = self.accept.split(',').next().unwrap_or_default().split(';');
        first.next().is_some_and(|media| media.trim().eq_ignore_ascii_case("application/vnd.kubernetes.protobuf"))
            && !first.any(|p| p.trim().starts_with("q="))
    }

    fn list_items_inherit_type(&self, rt: &ResourceType) -> bool {
        if self.wants_partial() {
            // A JSON PartialObjectMetadataList explicitly types each row.
            return self.prefers_protobuf();
        }
        // Core v1 lists carry the type on the collection even for JSON.
        // Keep the existing JSON representation of grouped APIs, including
        // the served version of converted DRA resources, and custom items.
        !rt.custom && (rt.group.is_empty() || self.prefers_protobuf())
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

    pub(super) fn invalid(rt: &ResourceType, name: &str, message: impl Into<String>) -> Self {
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
    pub(super) fn invalid_fields(rt: &ResourceType, name: &str, errs: &[String]) -> Self {
        let mut e = Self::invalid(rt, name, super::validation::join(errs));
        let causes: Vec<Value> = errs
            .iter()
            .map(|err| {
                let (field, message) = err.split_once(": ").unwrap_or(("", err.as_str()));
                let reason = if message.starts_with("Required value") {
                    "FieldValueRequired"
                } else if message.starts_with("Not found:") {
                    "FieldValueNotFound"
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
            StoreError::Fenced => etcd_unavailable("this API server no longer owns that etcd writer term"),
            StoreError::ServicePortInUse(port, index) => {
                return Self::invalid_fields(rt, name, &[format!("{}: Invalid value: {port}: provided port is already allocated", service_port_field(index))]);
            }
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
async fn openapi_blocking<T: Send + 'static>(seat: Option<apf::Seat>, render: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(move || {
        let _seat = seat;
        render()
    }).await.expect("OpenAPI document")
}

/// A per-group-version OpenAPI v3 document. Asked for with the current hash
/// (the URL `/openapi/v3` lists), it never changes, so clients may cache it
/// (kubectl's disk cache does), as the API server allows.
async fn openapi_v3_response(state: &Arc<ApiState>, req: &Req, group: &str, version: &str, seat: Option<apf::Seat>) -> Result<Response<Body>, ApiError> {
    use super::aggregator::{self, SchemaSource};
    match aggregator::schema_source(state, group, version) {
        SchemaSource::Local => {}
        SchemaSource::Missing => return Err(ApiError::not_found_path()),
        SchemaSource::Extension(api) => {
            let doc = aggregator::extension_schema(state, &api, req, group, version).await?;
            let mut resp = Response::new(full(doc));
            resp.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            resp.headers_mut().insert(hyper::header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return Ok(resp);
        }
    }
    let crds = state.crds();
    let hash = openapi::registry_hash(&state.registry, &crds);
    let (st, group, version) = (state.clone(), group.to_string(), version.to_string());
    let doc = openapi_blocking(seat, move || openapi::openapi_group_version(&st.registry, &crds, &group, &version))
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

pub(super) fn parse_query(raw: Option<&str>) -> HashMap<String, String> {
    let mut query = HashMap::new();
    for (key, mut value) in raw.unwrap_or_default().split('&').filter_map(decode_query_pair) {
        if key == "watch" {
            value = if query_bool(&value) { "true" } else { "false" }.into();
        }
        query.entry(key).or_insert(value);
    }
    query
}

pub(super) fn first_query_bool(raw: &str, key: &str) -> bool {
    raw.split('&').filter_map(decode_query_pair).find(|(name, _)| name == key)
        .is_some_and(|(_, value)| query_bool(&value))
}

fn query_bool(value: &str) -> bool {
    value != "0" && !value.eq_ignore_ascii_case("false")
}

fn decode_query_pair(pair: &str) -> Option<(String, String)> {
    // Go's URL.Query discards malformed pairs independently, including
    // unescaped semicolons. The proxy forwards this same query verbatim.
    if pair.is_empty() || pair.contains(';') {
        return None;
    }
    let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
    Some((percent_decode(key)?, percent_decode(value)?))
}

fn percent_decode(s: &str) -> Option<String> {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hi = hex(*bytes.get(i + 1)?)?;
                let lo = hex(*bytes.get(i + 2)?)?;
                out.push(hi << 4 | lo);
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

tokio::task_local! {
    static REQUEST_WARNINGS: std::cell::RefCell<Vec<String>>;
    static REQUEST_AUDIT_CAPTURE: Option<audit::CaptureRequest>;
}

pub(super) fn add_warning(warning: String) {
    let _ = REQUEST_WARNINGS.try_with(|warnings| {
        let mut warnings = warnings.borrow_mut();
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    });
}

pub(super) fn add_audit_annotation(key: &'static str, value: String) {
    let _ = REQUEST_AUDIT_CAPTURE.try_with(|capture| {
        if let Some(capture) = capture {
            capture.annotation(key, value);
        }
    });
}

async fn handle(state: Arc<ApiState>, mut req: Request<Incoming>, conn: &super::authn::Conn, peer: IpAddr) -> Response<Body> {
    let path = req.uri().path();
    let peer_rpc = path.starts_with(super::ha::net::PREFIX)
        && !(req.method() == Method::GET && path == "/apis/server.litek8s.dev/v1/servers");
    if !conn.encrypted && (peer_rpc || super::authn::is_agent_rpc(req.method(), path))
    {
        return ApiError::bad_request("verified TLS is required for agent and peer requests").into_response();
    }
    let started = Instant::now();
    req.extensions_mut().insert(peer);
    if state.etcd_multi().is_some() && req.method() == Method::POST && req.uri().path() == "/apis/server.litek8s.dev/v1/tunnel" {
        let presented = req.headers().get(hyper::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
        if !state.trusts_etcd_peer(presented, conn) {
            return ApiError::new(StatusCode::UNAUTHORIZED, "Unauthorized", "invalid frontend credentials").into_response();
        }
        match state.etcd_agent_peer().await {
            Ok(None) => {}
            Ok(Some(_)) => return etcd_unavailable("this frontend does not own agent connections").into_response(),
            Err(error) => return etcd_unavailable(error.to_string()).into_response(),
        }
        let upgrade = hyper::upgrade::on(&mut req);
        return super::ha::serve_tunnel(&state, req.uri().query(), Some(upgrade)).await;
    }
    if req.uri().path().starts_with(super::ha::net::PREFIX) {
        return super::ha::serve_peer(&state, req, conn, false).await;
    }
    if conn.peer.is_some() && !state.trusts_raft_forward(req.headers(), conn) {
        return ApiError::new(StatusCode::UNAUTHORIZED, "Unauthorized", "forwarding requires a current peer").into_response();
    }
    if !state.trusts_raft_forward(req.headers(), conn) {
        req.headers_mut().remove(super::ha::net::FORWARDED_HEADER);
    }
    let path = req.uri().path();
    // Internal readiness credentials never enter the bearer authenticator.
    if is_writer_probe(path, req.headers()) {
        let Some(backend) = &state.etcd else { return writer_probe_rejected() };
        let Some(multi) = backend.multi() else { return writer_probe_rejected() };
        if updated_writer_term(path, req.headers(), &state, conn).is_none() {
            return writer_probe_rejected();
        }
        let writer = match backend.barrier(None).await {
            Ok(writer) => writer,
            Err(error) => return etcd_unavailable(error.to_string()).into_response(),
        };
        return writer_probe_response(&state, path, req.headers(), conn, multi, writer.as_ref());
    }
    if let Some(audit) = &state.audit
        && !super::authn::is_agent_rpc(req.method(), req.uri().path())
    {
        return Box::pin(handle_audited(audit.clone(), state, req, conn, peer, started)).await;
    }
    Box::pin(handle_http(state, req, conn, started, None)).await
}

async fn handle_audited(
    audit: Arc<audit::Audit>,
    state: Arc<ApiState>,
    mut req: Request<Incoming>,
    conn: &super::authn::Conn,
    peer: IpAddr,
    started: Instant,
) -> Response<Body> {
    use futures_util::FutureExt;
    let mut audit = RequestAudit::new(audit, &req, peer);
    let id = audit.id().clone();
    req.headers_mut().insert(audit::ID_HEADER, id.clone());
    let result = std::panic::AssertUnwindSafe(handle_http(state, req, conn, started, Some(&mut audit)))
        .catch_unwind().await;
    match result {
        Ok(response) => {
            let mut response = audit.finish(response).await;
            response.headers_mut().insert(audit::ID_HEADER, id);
            response
        }
        Err(panic) => {
            audit.panic().await;
            std::panic::resume_unwind(panic);
        }
    }
}

async fn handle_http(
    state: Arc<ApiState>,
    mut req: Request<Incoming>,
    conn: &super::authn::Conn,
    started: Instant,
    mut audit: Option<&mut RequestAudit>,
) -> Response<Body> {
    let query = parse_query(req.uri().query());
    let (method, path, headers) = (req.method(), req.uri().path(), req.headers());
    let attrs = super::rbac::attributes_of(method.as_str(), path, &query);
    let watching = attrs.verb == "watch";
    let streaming = matches!(attrs.subresource.as_str(), "log" | "exec" | "attach" | "portforward" | "proxy");
    let deadline = if watching || streaming {
        None
    } else {
        match ordinary_request_deadline(started, query.get("timeout").map(String::as_str)) {
            Ok(deadline) => Some(deadline),
            Err(error) => {
                if let Some(audit) = audit
                    && !Box::pin(audit.begin(method.as_str(), path, &query, None, None)).await
                {
                    return audit::unavailable().into_response();
                }
                return error.into_response();
            }
        }
    };
    let mut etcd_writer = None;
    let access = async {
        let has_bearer = headers.get(hyper::header::AUTHORIZATION).and_then(|value| value.to_str().ok())
            .and_then(super::authn::bearer_token).is_some();
        // Storage-independent probes can be answered anonymously even when
        // a probe's TLS connection happens to carry a client certificate.
        let probe = ["/healthz", "/livez"].iter().any(|prefix| {
            path == *prefix || path.strip_prefix(*prefix).is_some_and(|subpath| subpath.starts_with('/'))
        });
        let public_path = path.trim_end_matches('/');
        let anonymous_probe = matches!(*method, Method::GET | Method::HEAD)
            && conn.peer.is_none()
            && (probe || matches!(public_path, "/version" | "/cacerts"))
            && (public_path == "/cacerts" || state.authz.tokens.anonymous_allowed(path))
            && !headers.contains_key(hyper::header::AUTHORIZATION) && !headers.contains_key("impersonate-user");
        let anonymous = super::authn::Conn { encrypted: conn.encrypted, ..Default::default() };
        let conn = if anonymous_probe { &anonymous } else { conn };
        // Authentication and authorization look up persisted RBAC objects,
        // so they need the same current view as the ensuing handler.
        if let Some(backend) = &state.etcd
            && !anonymous_probe
            && (has_bearer || conn.cert_user.is_some()
                || !matches!(path, "/healthz" | "/livez" | "/version" | "/cacerts" | "/litek8s/v1/integrations"))
        {
            let minimum = query.get("resourceVersion").and_then(|rv| rv.parse().ok());
            let current = async {
                etcd_writer = backend.barrier(minimum).await.map_err(|error| etcd_unavailable(error.to_string()))?;
                if let Some(multi) = backend.multi() {
                    if (path == "/readyz" || path.starts_with("/readyz/"))
                        && !etcd_frontend_ready(multi, etcd_writer.as_ref(), false).await
                    {
                        return Err(etcd_unavailable("there is no ready etcd writer"));
                    }
                    state.sync_external_crds();
                }
                Ok(())
            }.await;
            if let Err(error) = current {
                if let Some(audit) = audit.as_deref_mut()
                    && !Box::pin(audit.begin(method.as_str(), path, &query, None, None)).await
                {
                    return Err(audit::unavailable());
                }
                return Err(error);
            }
        }
        let uses_rbac = path == super::security::PATH || (state.authz.mode != super::rbac::Mode::AlwaysAllow
            && !super::authn::is_agent_rpc(method, path)
            && (!super::authn::is_public(method, path) || headers.contains_key("impersonate-user")));
        if let Some(cluster) = state.ha() && (uses_rbac || has_bearer || conn.cert_user.is_some() || conn.peer.is_some() || super::authn::is_agent_rpc(method, path)) {
            cluster.read_barrier().await.map_err(|error| ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", format!("cannot confirm authorization state: {error}"),
            ))?;
        }
        if conn.peer.is_some() && !state.trusts_raft_forward(headers, conn) {
            return Err(ApiError::new(StatusCode::UNAUTHORIZED, "Unauthorized", "forwarding requires a current peer"));
        }
        super::authn::check(&state, method, path, &query, headers, conn, audit.as_deref_mut()).await
    };
    let identity = match before_deadline(deadline, access).await {
        Ok(identity) => identity,
        Err(e) => {
            if e.code == StatusCode::GATEWAY_TIMEOUT
                && let Some(audit) = audit
                && !audit.classified()
                && !Box::pin(audit.begin(method.as_str(), path, &query, None, None)).await
            {
                return audit::unavailable().into_response();
            }
            if state.log_requests {
                eprintln!("apiserver: {} {} -> {}", req.method(), req.uri().path(), e.code.as_u16());
            }
            return e.into_response();
        }
    };
    let upgrade = req
        .headers()
        .contains_key(hyper::header::UPGRADE)
        .then(|| PendingUpgrade {
            upgrade: hyper::upgrade::on(&mut req),
            audit: audit.as_deref_mut().and_then(RequestAudit::upgrade),
        });
    let (mut parts, body) = req.into_parts();
    let forwarded_term = if state.etcd_multi().is_some() {
        use super::{authn::{FORWARDED_AUTH_HEADER, FORWARDED_USER_HEADER}, etcd::multi::TERM_HEADER};
        let peer = parts.headers.remove(FORWARDED_AUTH_HEADER);
        parts.headers.remove(FORWARDED_USER_HEADER);
        let term = parts.headers.remove(TERM_HEADER);
        if peer.as_ref().and_then(|v| v.to_str().ok()).is_some_and(|secret| state.trusts_etcd_peer(secret, conn)) {
            let Some(term) = term.and_then(|v| v.to_str().ok()?.parse::<i64>().ok()).filter(|term| *term > 0) else {
                return ApiError::bad_request("invalid forwarded etcd writer term").into_response();
            };
            Some(term)
        } else {
            None
        }
    } else {
        None
    };
    let path = parts.uri.path().to_string();
    if path == IMAGES_PATH && parts.method == Method::POST {
        return load_images(&state, body).await;
    }
    let header = |name| {
        parts
            .headers
            .get(name)
            .and_then(|v: &HeaderValue| v.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    // Queue before collecting the body. A queued write retains its request
    // head, not up to MAX_BODY_BYTES of decoded application data.
    let apf = if super::authn::is_agent_rpc(&parts.method, &path) || path == "/cacerts" || (streaming && !watching) {
        None
    } else {
        let received = tokio::time::Instant::from_std(started);
        let wait_until = received + deadline.map_or(apf::WAIT_LIMIT, |deadline| (deadline - received) / 4);
        let admission = state.apf.admit(&state.store, identity.user.as_ref(), &attrs, Some(wait_until));
        Some(admission.await)
    };
    let (classification, seat) = match apf {
        Some((classification, Ok(seat))) => (Some(classification), seat),
        Some((classification, Err(_))) => {
            let mut resp = ApiError::new(StatusCode::TOO_MANY_REQUESTS, "TooManyRequests", "Too many requests, please try again later.").into_response();
            classification.set_headers(resp.headers_mut());
            resp.headers_mut().insert(hyper::header::RETRY_AFTER, HeaderValue::from_static("1"));
            let info = super::metrics::request_info(&parts.method, &path, &query, &header(CONTENT_TYPE), upgrade.is_some());
            let (parts, body) = resp.into_parts();
            return Response::from_parts(parts, state.request_metrics.observe(&state.registry, info, 429, body));
        }
        None => (None, None),
    };
    let body_deadline = deadline.unwrap_or_else(|| tokio::time::Instant::now() + DEFAULT_REQUEST_TIMEOUT);
    let body = match read_request_body(body, body_deadline).await {
        Ok(body) => body,
        Err(error) => {
            let mut resp = error.into_response();
            if let Some(classification) = classification {
                classification.set_headers(resp.headers_mut());
            }
            return resp;
        }
    };
    let content_type = header(CONTENT_TYPE);
    // The log handler's follow bit, including a form body. Query values still
    // win. The body stays out of the audit event.
    if path == "/litek8s/v1/logs"
        && let Some(audit) = &mut audit
    {
        let follow = crate::obs::api::Params::parse(parts.uri.query().unwrap_or(""), &body, &content_type).is_follow();
        audit.observe_parsed_log_follow(follow);
    }
    let capture = audit.and_then(RequestAudit::capture);
    let req = Req {
        method: parts.method.clone(),
        path: path.clone(),
        query,
        raw_query: parts.uri.query().unwrap_or_default().to_string(),
        watching,
        deadline,
        accept: header(ACCEPT),
        content_type,
        body,
        headers: parts.headers.clone(),
        upgrade: std::sync::Mutex::new(upgrade),
        audit: capture,
        user: identity.user,
        impersonator: identity.impersonator,
        etcd_forwarded: forwarded_term.is_some(),
        peer: parts.extensions.get::<IpAddr>().copied(),
    };
    let mut seat = seat;
    let routed = async {
        // Authorization precedes APF queueing and reading the request body.
        // A worker may have been replaced or had its password rotated since.
        if req.user.iter().chain(req.impersonator.iter()).any(|user| !super::node_authz::credential_current(&state, user)) {
            return Err(ApiError::new(StatusCode::UNAUTHORIZED, "Unauthorized", "the worker credential is no longer active"));
        }
        let machine = is_machine_report(&req.method, &req.path);
        let live_logs = follows_live_log_writer(&req);
        let forward_machine = machine && machine_report_follows_writer(req.q("node"), &machine_name(&state));
        if (forward_machine || live_logs || (machine && forwarded_term.is_some()))
            && let Some(multi) = state.etcd_multi()
            && let Some(resp) = forward_live_logs(&state, multi, etcd_writer.as_ref(), forwarded_term, &req).await?
        {
            return Ok(resp);
        }
        if machine {
            return Ok(serve_machine_report(&state, &req).await);
        }
        // Only the leader evaluates alerts: the others ask it.
        if crate::obs::api::leader_only(&path)
            && req.header(super::ha::net::FORWARDED_HEADER).is_empty()
            && let Some(addr) = state.ha().and_then(|c| c.leader_addr())
        {
            match state.forward_to(&addr, &req, None, false).await {
                Ok(resp) => return Ok(resp),
                Err((e, _)) => eprintln!("apiserver: cannot ask the leader for alerts, answering with this server's: {}", e.message),
            }
        }
        if let Some(resp) = crate::obs::api::route_with_seat(&state, &req.method, &path, &req.raw_query, &req.body, &req.content_type, &mut seat).await {
            return Ok(resp);
        }
        match state.etcd_multi() {
            Some(multi) if uses_etcd_writer(&req) => Box::pin(route_to_etcd_writer(&state, multi, etcd_writer, forwarded_term, &req, seat)).await,
            _ => route(&state, &path, &req, seat).await,
        }
    };
    let mut resp = REQUEST_WARNINGS.scope(Default::default(), async {
        let mut resp = match REQUEST_AUDIT_CAPTURE.scope(req.audit.clone(), Box::pin(before_deadline(deadline, routed))).await {
            Ok(resp) => resp,
            Err(error) => error.into_response(),
        };
        for warning in REQUEST_WARNINGS.with(|warnings| warnings.take()) {
            let escaped = warning.replace('\\', "\\\\").replace('"', "\\\"").replace(['\n', '\r'], " ");
            if let Ok(value) = HeaderValue::from_str(&format!("299 - \"{escaped}\"")) {
                resp.headers_mut().append(hyper::header::WARNING, value);
            }
        }
        resp
    }).await;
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
    if let Some(classification) = classification {
        classification.set_headers(resp.headers_mut());
    }
    let code = resp.status().as_u16();
    if !watching && !path.starts_with("/apis/agent.litek8s.dev/") && path != "/metrics" {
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
    Response::from_parts(resp_parts, state.request_metrics.observe(&state.registry, info, code, body))
}

async fn before_deadline<T>(deadline: Option<tokio::time::Instant>, task: impl std::future::Future<Output = Result<T, ApiError>>) -> Result<T, ApiError> {
    if let Some(deadline) = deadline {
        if deadline <= tokio::time::Instant::now() {
            return Err(ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Timeout", "request deadline expired"));
        }
        tokio::time::timeout_at(deadline, task).await.map_err(|_| {
            ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Timeout", "request deadline expired")
        })?
    } else {
        task.await
    }
}

fn ordinary_request_deadline(started: Instant, timeout: Option<&str>) -> Result<tokio::time::Instant, ApiError> {
    let limit = match timeout.filter(|timeout| !timeout.is_empty()) {
        Some(timeout) => {
            let nanos = super::cel::eval::parse_go_duration(timeout)
                .map_err(|error| ApiError::bad_request(format!("invalid timeout specified in the request URL - {error}")))?;
            if nanos > 0 {
                DEFAULT_REQUEST_TIMEOUT.min(Duration::from_nanos(nanos as u64))
            } else {
                DEFAULT_REQUEST_TIMEOUT
            }
        }
        None => DEFAULT_REQUEST_TIMEOUT,
    };
    Ok(tokio::time::Instant::from_std(started) + limit)
}

async fn read_request_body<B>(body: B, deadline: tokio::time::Instant) -> Result<Bytes, ApiError>
where
    B: hyper::body::Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    if body.is_end_stream() {
        return Ok(Bytes::new());
    }
    match tokio::time::timeout_at(deadline, Limited::new(body, MAX_BODY_BYTES).collect()).await {
        Ok(Ok(body)) => Ok(body.to_bytes()),
        Ok(Err(_)) => Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "RequestEntityTooLarge", "request body too large")),
        Err(_) => Err(ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Timeout", "timed out reading the request body")),
    }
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

fn is_machine_report(method: &Method, path: &str) -> bool {
    method == Method::GET && matches!(path, DISK_PATH | CPU_PATH | MEMORY_PATH)
}

/// `None` and this frontend's own node stay on the contacted process.
/// Every other name, including `*`, is answered by the frontend that owns
/// the agent sessions.
fn machine_report_follows_writer(node: Option<&str>, local_node: &str) -> bool {
    match node {
        None => false,
        Some(name) if name == local_node => false,
        Some(_) => true,
    }
}

/// CPU, memory and disk reads use the agent sessions owned by the writer.
async fn serve_machine_report(state: &Arc<ApiState>, req: &Req) -> Response<Body> {
    let what = req.path.rsplit('/').next().unwrap_or_default();
    // Decoded like every other query parameter: kubectl sends `node=%2A` for `*`.
    match req.q("node") {
        Some("*") => json_response(StatusCode::OK, &Value::Array(machine_reports(state, what).await)),
        Some(n) if n != machine_name(state) => match machine_report(state, n, what).await {
            Ok(v) => json_response(StatusCode::OK, &v),
            Err(e) => ApiError::new(StatusCode::NOT_FOUND, "NotFound", &format!("{e:#}")).into_response(),
        },
        _ => match local_machine_report(state, what).await {
            Some(v) => json_response(StatusCode::OK, &v),
            None => ApiError::new(StatusCode::NOT_FOUND, "NotFound", "this API server keeps no data on disk").into_response(),
        },
    }
}

/// The node name this server's machine reports under: in HA the member's
/// name, which is its node's.
fn machine_name(state: &ApiState) -> String {
    state.ha().map(|c| c.name.clone()).unwrap_or_else(super::agent::default_node_name)
}

/// This server's machine (`what`: cpu, memory or disk).
async fn local_machine_report(state: &Arc<ApiState>, what: &str) -> Option<Value> {
    let name = machine_name(state);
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

/// The internal path (under the HA prefix) where a server answers for the
/// machines it measures, for the other servers of the cluster.
pub const PEER_MACHINE_PATH: &str = "/machine";

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct MachineRequest {
    /// cpu, memory or disk
    pub what: String,
    /// One node only.
    pub node: Option<String>,
}

/// The machines this server measures: its own, then each agent connected
/// to it, in parallel (only `node`, when given). A node that fails is
/// `{"node": name, "error": ...}`.
pub(crate) async fn own_machine_reports(state: &Arc<ApiState>, what: &str, node: Option<&str>) -> Vec<Value> {
    let local = machine_name(state);
    let wanted = |n: &str| node.is_none_or(|w| w == n);
    let others: Vec<String> = state.hub.nodes_with_feature(super::agent::protocol::MACHINE_FEATURE).into_iter().filter(|n| *n != local && wanted(n)).collect();
    let (mine, theirs) = tokio::join!(
        async {
            if wanted(&local) { local_machine_report(state, what).await } else { None }
        },
        futures_util::future::join_all(others.iter().map(|n| remote_machine_report(state, n, what))),
    );
    let mut out: Vec<Value> = mine.into_iter().collect();
    for (n, r) in others.iter().zip(theirs) {
        out.push(r.unwrap_or_else(|e| serde_json::json!({"node": n, "error": format!("{e:#}")})));
    }
    out
}

/// What the other servers of a replicated control plane measure: each
/// keeps its own machine and the agents connected to it. A server that
/// does not answer is an error for its node, unless one `node` is asked for.
async fn peer_machine_reports(state: &Arc<ApiState>, what: &str, node: Option<&str>) -> Vec<Value> {
    let Some(cluster) = state.ha() else { return Vec::new() };
    let req = MachineRequest { what: what.to_string(), node: node.map(str::to_string) };
    let Ok(payload) = serde_json::to_vec(&req) else { return Vec::new() };
    let payload = Bytes::from(payload);
    // A little longer than the server gives its own agents.
    let timeout = Duration::from_secs(if what == "disk" { 32 } else { 4 });
    let path = format!("{}{PEER_MACHINE_PATH}", super::ha::net::PREFIX);
    let servers = cluster.peer_servers();
    let answers = futures_util::future::join_all(servers.iter().map(|(_, addr)| cluster.peers.call(addr, Method::POST, &path, payload.clone(), timeout))).await;
    let mut out = Vec::new();
    for ((name, _), r) in servers.iter().zip(answers) {
        let failed = match r {
            Ok((StatusCode::OK, bytes)) => match serde_json::from_slice::<Vec<Value>>(&bytes) {
                Ok(reports) => {
                    out.extend(reports);
                    continue;
                }
                Err(e) => format!("server {name} gave a bad answer: {e}"),
            },
            Ok((code, bytes)) => format!("server {name} answered {code}: {}", String::from_utf8_lossy(&bytes).chars().take(200).collect::<String>()),
            Err(e) => format!("server {name} did not answer: {e:#}"),
        };
        if node.is_none() {
            out.push(json!({"node": name, "error": failed}));
        }
    }
    out
}

/// Every node's machine, by name: what this server measures and what the
/// other servers do (HA). A node that fails is `{"node": name, "error": ...}`.
async fn machine_reports(state: &Arc<ApiState>, what: &str) -> Vec<Value> {
    let (mut out, theirs) = tokio::join!(own_machine_reports(state, what, None), peer_machine_reports(state, what, None));
    for r in theirs {
        // An agent that moved to another server: keep the report that worked.
        match out.iter().position(|o| o["node"] == r["node"]) {
            Some(i) if out[i].get("error").is_some() && r.get("error").is_none() => out[i] = r,
            Some(_) => {}
            None => out.push(r),
        }
    }
    // The same order whichever server answers.
    out.sort_by(|a, b| a["node"].as_str().cmp(&b["node"].as_str()));
    out
}

/// One node's machine: from its agent when it is connected here, else from
/// the server that measures it (HA).
async fn machine_report(state: &Arc<ApiState>, node: &str, what: &str) -> Result<Value> {
    let here = remote_machine_report(state, node, what).await;
    if here.is_ok() || state.ha().is_none() {
        return here;
    }
    let theirs = peer_machine_reports(state, what, Some(node)).await;
    let mut found = theirs.into_iter().filter(|r| r["node"] == node);
    match found.next() {
        Some(r) => match r.get("error").and_then(|e| e.as_str()) {
            Some(e) => anyhow::bail!("{e}"),
            None => Ok(r),
        },
        None => here,
    }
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
const ETCD_PROXY_RESPONSE: &str = "x-litek8s-etcd-proxy-response";

fn forwarded_request(req: &Req, addr: &str, path: &str, peer_secret: &str, term: Option<i64>) -> Result<Request<super::ha::net::ClientBody>> {
    use super::authn::{FORWARDED_AUTH_HEADER, FORWARDED_USER_HEADER};
    let uri = if req.raw_query.is_empty() { path.to_string() } else { format!("{path}?{}", req.raw_query) };
    let upgrading = req.headers.contains_key(hyper::header::UPGRADE);
    let impersonator = term.and(req.impersonator.as_ref());
    let peer_user = impersonator.or(req.user.as_ref());
    let mut builder = Request::builder().method(req.method.clone()).uri(&uri);
    for (k, v) in req.headers.iter() {
        let hop = matches!(k.as_str(), "host" | "content-length" | "transfer-encoding" | "keep-alive" | "te" | "trailer" | "proxy-connection")
            || (k.as_str() == "connection" && !upgrading)
            || matches!(k.as_str(), FORWARDED_USER_HEADER | FORWARDED_AUTH_HEADER)
            || term.is_some() && k.as_str() == super::etcd::multi::TERM_HEADER
            || term.is_some() && impersonator.is_none() && k.as_str().starts_with("impersonate-");
        if !hop {
            builder = builder.header(k, v);
        }
    }
    if let Some(user) = peer_user {
        let encoded = base64::engine::general_purpose::STANDARD.encode(serde_json::to_vec(user)?);
        builder = builder.header(FORWARDED_USER_HEADER, encoded);
    }
    if let Some(term) = term {
        builder = builder.header(super::etcd::multi::TERM_HEADER, term);
    }
    if !peer_secret.is_empty() && (term.is_some() || peer_user.is_some()) {
        builder = builder.header(FORWARDED_AUTH_HEADER, peer_secret);
    }
    Ok(builder.header(hyper::header::HOST, addr).body(super::ha::net::body(req.body.clone()))?)
}

fn capture_forwarded_write(req: &Req, status: StatusCode) {
    if status.is_success() && !req.body.is_empty() && let Some(audit) = &req.audit {
        // The handler on the serving peer decoded the payload. Keep
        // the same request metadata on the ingress audit event.
        if req.method == Method::PATCH {
            if patch_uses_yaml(patch_media_type(&req.content_type)) {
                let _ = parse_patch(req, true);
            } else {
                audit.json_patch(&req.body);
            }
        } else {
            let _ = parse_body(req);
        }
    }
}

fn forward_error(addr: &str, error: anyhow::Error) -> (ApiError, bool) {
    let not_sent = super::ha::net::not_sent(&error);
    let error = if not_sent {
        etcd_unavailable(format!("cannot reach the API server at {addr}: {error:#}"))
    } else {
        ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Timeout", format!("no answer from the API server at {addr}: {error:#}"))
    };
    (error, not_sent)
}

fn relay_response(req: &Req, mut resp: Response<Incoming>, skip_audit_response: bool) -> Response<Body> {
    let proxied = resp.headers_mut().remove(ETCD_PROXY_RESPONSE).is_some();
    let upgrade = req.take_upgrade();
    if resp.status() == StatusCode::SWITCHING_PROTOCOLS {
        let peer = hyper::upgrade::on(&mut resp);
        if let Some(client) = upgrade {
            tokio::spawn(async move {
                if let (Ok(p), Ok((c, _audit))) = (peer.await, client.wait().await) {
                    let (mut p, mut c) = (TokioIo::new(p), TokioIo::new(c));
                    let _ = tokio::io::copy_bidirectional(&mut p, &mut c).await;
                }
            });
        }
        let (parts, _) = resp.into_parts();
        return Response::from_parts(parts, full(Bytes::new()));
    }
    let (parts, body) = resp.into_parts();
    let response = Response::from_parts(parts, body.map_err(std::io::Error::other).boxed_unsync());
    if proxied || skip_audit_response { req.proxied(response) } else { response }
}

fn relay_etcd_response(req: &Req, resp: Response<Incoming>) -> Response<Body> {
    let log_stream = follows_live_log_writer(req);
    if !log_stream
        && !matches!(req.method, Method::GET | Method::HEAD)
        && !resp.headers().contains_key(ETCD_PROXY_RESPONSE)
    {
        capture_forwarded_write(req, resp.status());
    }
    relay_response(req, resp, log_stream)
}

fn etcd_unavailable(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", message)
}

fn uses_etcd_writer(req: &Req) -> bool {
    let segs: Vec<&str> = req.path.split('/').filter(|s| !s.is_empty()).collect();
    if !matches!(segs.first(), Some(&("api" | "apis"))) {
        return false;
    }
    if matches!(req.method, Method::POST | Method::PUT | Method::PATCH | Method::DELETE) {
        return true;
    }
    // Built-in resource metrics come from the agents connected to the writer.
    // Ordinary object reads stay here; their view follows the etcd watch.
    if matches!(segs.as_slice(), ["apis", "metrics.k8s.io", _, ..]) {
        return matches!(req.method, Method::GET | Method::HEAD);
    }
    // The writer owns agent sessions and the pod streams that use them.
    matches!(segs.as_slice(),
        ["apis", "agent.litek8s.dev", _, "connect"]
        | ["api", _, "namespaces", _, "pods", _, "log" | "exec" | "attach" | "portforward" | "proxy", ..]
        | ["api", _, "namespaces", _, "services", _, "proxy", ..])
        || matches!(segs.as_slice(), ["api", "v1", rest @ ..] if kubelet_route(&req.method, rest).is_some())
}

/// Whether `/readyz` may advertise this frontend.
/// A standby probes the writer observed on this request and does not treat a
/// recorded address as ready. A peer probe answers from this process only.
fn observe_writer(our_address: &str, writer_address: Option<&str>, serves_term: bool, peer_probe: bool) -> ObservedWriter {
    let Some(writer_address) = writer_address else {
        return ObservedWriter::NotReady;
    };
    if writer_address == our_address {
        return if serves_term { ObservedWriter::Ready } else { ObservedWriter::NotReady };
    }
    if peer_probe { ObservedWriter::NotReady } else { ObservedWriter::Probe }
}

enum ObservedWriter {
    Ready,
    NotReady,
    Probe,
}

async fn etcd_frontend_ready(multi: &super::etcd::multi::Multi, writer: Option<&super::etcd::multi::Writer>, peer_probe: bool) -> bool {
    let serves = writer.is_some_and(|writer| multi.serves_term(writer.term));
    match observe_writer(&multi.address, writer.map(|writer| writer.address.as_str()), serves, peer_probe) {
        ObservedWriter::Ready => true,
        ObservedWriter::NotReady => false,
        ObservedWriter::Probe => match writer {
            Some(writer) => remote_writer_ready(&multi.peers, &writer.address, writer.term).await,
            None => false,
        },
    }
}

fn local_writer_serves(
    our_address: &str,
    serves_term: bool,
    writer: Option<(&str, i64)>,
    probed: i64,
) -> bool {
    serves_term && writer.is_some_and(|(address, term)| address == our_address && term == probed)
}

fn writer_ready_body(term: i64) -> String {
    format!("writer-ready {term}\n")
}

fn is_writer_probe(path: &str, headers: &hyper::HeaderMap) -> bool {
    use super::etcd::multi::{WRITER_PROBE, WRITER_READY_PATH};
    path == WRITER_READY_PATH || headers.get(WRITER_PROBE).is_some()
}

/// The updated probe only: the dedicated path, the internal credential, the
/// exact term, and no bearer token. A predecessor probe or a mix of the two
/// is not this shape, so it cannot fall through to public readiness.
fn updated_writer_term(
    path: &str,
    headers: &hyper::HeaderMap,
    state: &ApiState,
    conn: &super::authn::Conn,
) -> Option<i64> {
    use super::{
        authn::FORWARDED_AUTH_HEADER,
        etcd::multi::{TERM_HEADER, WRITER_PROBE, WRITER_READY_PATH},
    };
    if path != WRITER_READY_PATH
        || headers.get(WRITER_PROBE).is_none()
        || headers.contains_key(hyper::header::AUTHORIZATION)
    {
        return None;
    }
    let presented = headers
        .get(FORWARDED_AUTH_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if !state.trusts_etcd_peer(presented, conn) {
        return None;
    }
    headers.get(TERM_HEADER).and_then(|value| value.to_str().ok()).and_then(|value| value.parse().ok()).filter(|term| *term > 0)
}

fn writer_probe_rejected() -> Response<Body> {
    etcd_unavailable("writer probe rejected").into_response()
}

fn writer_probe_response(
    state: &ApiState,
    path: &str,
    headers: &hyper::HeaderMap,
    conn: &super::authn::Conn,
    multi: &super::etcd::multi::Multi,
    writer: Option<&super::etcd::multi::Writer>,
) -> Response<Body> {
    let Some(term) = updated_writer_term(path, headers, state, conn) else {
        return writer_probe_rejected();
    };
    let observed = writer.map(|writer| (writer.address.as_str(), writer.term));
    if !local_writer_serves(&multi.address, multi.serves_term(term), observed, term) {
        return writer_probe_rejected();
    }
    let mut resp = Response::new(full(Bytes::from(writer_ready_body(term))));
    resp.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    resp
}

fn writer_probe_succeeded(status: StatusCode, body: &[u8], term: i64) -> bool {
    status == StatusCode::OK && body == writer_ready_body(term).as_bytes()
}

fn writer_probe_request(
    host: &str,
    secret: &str,
    term: i64,
) -> Result<Request<super::ha::net::ClientBody>> {
    use super::{
        authn::FORWARDED_AUTH_HEADER,
        etcd::multi::{TERM_HEADER, WRITER_PROBE, WRITER_READY_PATH},
    };
    Ok(Request::builder()
        .method(Method::GET)
        .uri(WRITER_READY_PATH)
        .header(hyper::header::HOST, host)
        .header(FORWARDED_AUTH_HEADER, secret)
        .header(TERM_HEADER, term.to_string())
        .header(WRITER_PROBE, "1")
        .body(super::ha::net::body(Bytes::new()))?)
}

async fn remote_writer_ready(peers: &super::ha::net::Peers, address: &str, term: i64) -> bool {
    let secret = peers.secret().to_string();
    let host = address.to_string();
    let dial = host.clone();
    let probed = tokio::time::timeout(
        Duration::from_secs(2),
        peers.send(&dial, Duration::from_secs(2), move || {
            writer_probe_request(&host, &secret, term)
        }),
    )
    .await;
    matches!(probed, Ok(Ok((parts, body))) if writer_probe_succeeded(parts.status, &body, term))
}

fn follows_live_log_writer(req: &Req) -> bool {
    req.path == "/litek8s/v1/logs" && matches!(req.method, Method::GET | Method::HEAD | Method::POST)
}

/// Live log search reads the agent sessions owned by the writer. `Ok(None)`
/// means this frontend holds those sessions and should answer locally.
async fn forward_live_logs(
    state: &Arc<ApiState>,
    multi: &super::etcd::multi::Multi,
    writer: Option<&super::etcd::multi::Writer>,
    forwarded_term: Option<i64>,
    req: &Req,
) -> Result<Option<Response<Body>>, ApiError> {
    let writer = writer.ok_or_else(|| etcd_unavailable("there is no active etcd writer"))?;
    if forwarded_term.is_some_and(|term| term != writer.term) {
        return Err(etcd_unavailable("the etcd writer changed before serving the request"));
    }
    if writer.address == multi.address {
        if !multi.serves_term(writer.term) {
            return Err(etcd_unavailable("the etcd writer is catching up or stepping down"));
        }
        return Ok(None);
    }
    if forwarded_term.is_some() {
        return Err(etcd_unavailable("this frontend no longer owns the etcd writer lease"));
    }
    state.forward_etcd(&multi.peers, writer, req).await.map(Some)
}

/// Tentative Service allocations belong to one request. Dry-run inspects the
/// pool without inserting, and dropping the guard releases every reservation
/// whether the write commits or the request fails.
pub(super) struct ServiceAllocation<'a> {
    pub(super) pool: &'a std::sync::Mutex<HashSet<String>>,
    pub(super) reserved: Vec<String>,
    pub(super) dry_run: bool,
}

impl Drop for ServiceAllocation<'_> {
    fn drop(&mut self) {
        if self.reserved.is_empty() {
            return;
        }
        let mut pool = self.pool.lock().unwrap();
        for entry in &self.reserved {
            pool.remove(entry);
        }
    }
}

fn explicit_node_port(port: &Value) -> Option<i64> {
    port.get("nodePort")
        .and_then(Value::as_i64)
        .filter(|port| *port != 0)
}

fn service_port_name(port: &Value) -> &str {
    port.get("name").and_then(Value::as_str).unwrap_or("")
}

fn service_port_number(port: &Value) -> Option<i64> {
    port.get("port").and_then(Value::as_i64)
}

fn reserve_service_port(
    dry_run: bool,
    old_numbers: &HashSet<i64>,
    pool: &mut HashSet<String>,
    reserved: &mut Vec<String>,
    used: &mut HashSet<i64>,
    port: i64,
) {
    used.insert(port);
    if dry_run || old_numbers.contains(&port) {
        return;
    }
    let entry = super::store::service_port_claim(port);
    if pool.insert(entry.clone()) {
        reserved.push(entry);
    }
}

fn allocate_service_port(
    offset: i64,
    dry_run: bool,
    old_numbers: &HashSet<i64>,
    pool: &mut HashSet<String>,
    reserved: &mut Vec<String>,
    used: &mut HashSet<i64>,
) -> Result<i64, ApiError> {
    let start = offset % NODE_PORTS;
    let port = (0..NODE_PORTS)
        .map(|i| 30000 + (start + i) % NODE_PORTS)
        .find(|port| !used.contains(port))
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "InternalError",
                "no Service NodePorts available",
            )
        })?;
    reserve_service_port(dry_run, old_numbers, pool, reserved, used, port);
    Ok(port)
}

/// `None` selects `spec.healthCheckNodePort`, matching Piece 11's field.
pub(crate) fn service_port_field(index: Option<usize>) -> String {
    match index {
        Some(index) => format!("spec.ports[{index}].nodePort"),
        None => "spec.healthCheckNodePort".into(),
    }
}

fn service_needs_health_port(spec: &Value) -> bool {
    spec["type"] == "LoadBalancer" && spec["externalTrafficPolicy"] == "Local"
}

fn service_health_port(spec: &Value) -> Option<i64> {
    spec.get("healthCheckNodePort").and_then(Value::as_i64).filter(|port| *port != 0)
}

fn service_health_port_unset(spec: &Value) -> bool {
    spec.get("healthCheckNodePort").is_none_or(|v| v.is_null() || v.as_i64() == Some(0))
}

fn settle_service_health_port(spec: &mut Value, old: Option<&Value>) {
    let Some(old) = old.map(|old| &old["spec"]).filter(|old| service_needs_health_port(old)) else {
        return;
    };
    let prior = service_health_port(old);
    if service_needs_health_port(spec) {
        if service_health_port_unset(spec) && let Some(prior) = prior {
            spec["healthCheckNodePort"] = json!(prior);
        }
    } else if spec.get("healthCheckNodePort") == old.get("healthCheckNodePort")
        && let Some(spec) = spec.as_object_mut()
    {
        spec.remove("healthCheckNodePort");
    }
}

const CLIENT_IP_AFFINITY_SECONDS: i64 = 10800;

/// Fill a missing ClientIP timeout. An explicit timeout, including one a
/// webhook just wrote, stays as it is.
fn default_client_ip_timeout(spec: &mut serde_json::Map<String, Value>) {
    match spec.get("sessionAffinity").and_then(Value::as_str) {
        Some("ClientIP") => {}
        Some("None") => {
            spec.remove("sessionAffinityConfig");
            return;
        }
        _ => return,
    }
    let config = spec.entry("sessionAffinityConfig").or_insert_with(|| json!({}));
    if config.is_null() {
        *config = json!({});
    }
    let Some(config) = config.as_object_mut() else { return };
    let client = config.entry("clientIP").or_insert_with(|| json!({}));
    if client.is_null() {
        *client = json!({});
    }
    let Some(client) = client.as_object_mut() else { return };
    if client.get("timeoutSeconds").is_none_or(|value| value.is_null()) {
        client.insert("timeoutSeconds".into(), json!(CLIENT_IP_AFFINITY_SECONDS));
    }
}

fn occupied_service_port(rt: &ResourceType, name: &str, index: Option<usize>, port: i64) -> ApiError {
    ApiError::invalid_fields(rt, name, &[format!("{}: Invalid value: {port}: provided port is already allocated", service_port_field(index))])
}

async fn route_to_etcd_writer(
    state: &Arc<ApiState>,
    multi: &super::etcd::multi::Multi,
    writer: Option<super::etcd::multi::Writer>,
    forwarded_term: Option<i64>,
    req: &Req,
    seat: Option<apf::Seat>,
) -> Result<Response<Body>, ApiError> {
    let writer = writer.ok_or_else(|| etcd_unavailable("there is no active etcd writer"))?;
    if forwarded_term.is_some_and(|term| term != writer.term) {
        return Err(etcd_unavailable("the etcd writer changed before serving the request"));
    }
    if writer.address == multi.address {
        if !multi.serves_term(writer.term) {
            return Err(etcd_unavailable("the etcd writer is catching up or stepping down"));
        }
        return super::etcd::multi::in_term(writer.term, route(state, &req.path, req, seat)).await;
    }
    if forwarded_term.is_some() {
        return Err(etcd_unavailable("this frontend no longer owns the etcd writer lease"));
    }
    state.forward_etcd(&multi.peers, &writer, req).await
}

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
    if core && segs[1] == "v1" && let Some((node, _)) = kubelet_route(&req.method, rest) {
        if !forwarded && !state.hub.is_connected(node) && let Some(addr) = state.node_server_addr(node) {
            return state.forward_to(&addr, req, None, false).await.map(Some).map_err(|(e, _)| e);
        }
        return Ok(None);
    }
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
            cluster.raft_changed(Duration::from_millis(300)).await;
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

pub(crate) async fn route(state: &Arc<ApiState>, path: &str, req: &Req, seat: Option<apf::Seat>) -> Result<Response<Body>, ApiError> {
    if path == super::security::PATH && matches!(req.method, Method::GET | Method::HEAD) {
        if req.user.as_ref().is_none_or(super::rbac::UserInfo::is_anonymous) {
            return Err(ApiError::new(StatusCode::UNAUTHORIZED, "Unauthorized", "security status requires authentication"));
        }
        let attrs = super::rbac::attributes_of(req.method.as_str(), path, &HashMap::new());
        if !state.rbac.policy(state).authorize(req.user.as_ref().unwrap(), &attrs).allowed {
            return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden", "security status is forbidden"));
        }
        return Ok(json_response(StatusCode::OK, &Box::pin(super::security::report(state)).await));
    }
    if let Some(cluster) = state.ha() {
        if let Some(resp) = ha_route(state, &cluster, path, req).await? {
            return Ok(resp);
        }
    }
    if path == super::fleet::PATH && req.method == Method::POST {
        let Some(user) = req.user.as_ref().filter(|u| !u.is_anonymous()) else {
            return Err(ApiError::new(StatusCode::UNAUTHORIZED, "Unauthorized", "fleet assessments require authentication"));
        };
        let attrs = super::rbac::attributes_of("POST", path, &HashMap::new());
        if !state.rbac.policy(state).authorize(user, &attrs).allowed {
            return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden", "fleet assessment is forbidden"));
        }
        if req.body.len() > 4096 {
            return Err(ApiError::bad_request("fleet assessment exceeds 4096 bytes"));
        }
        let body = super::fleet::assess(state, parse_body(req)?)?;
        return Ok(json_response(StatusCode::OK, &body));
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
            "serviceDataplane": state.node_integrations.service_dataplane,
            "localProvisioner": state.integrations.local_provisioner,
            "enableCsi": state.integrations.enable_csi,
            "enableDra": state.integrations.enable_dra,
            "hpaController": state.integrations.hpa_controller,
            "scheduler": state.integrations.scheduler,
            "loadBalancerOwner": state.integrations.loadbalancer_owner,
            "cloudProvider": state.integrations.cloud_provider,
            "podRoutesOwner": state.integrations.pod_routes_owner,
            "enableRolloutPolicy": state.integrations.enable_rollout_policy,
            "selinuxMountRWOPOnly": state.integrations.selinux_mount_rwop_only,
        }))),
        ["version"] if get => Ok(json_response(StatusCode::OK, &discovery::version())),
        ["readyz", ..] if get => {
            if let Some(cluster) = state.ha() {
                let ready = cluster.ready();
                state.metrics.observe_health("leader", "readyz", ready);
                if !ready {
                    return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", "this server has no cluster leader"));
                }
            }
            let ready = state.storage_ready();
            state.metrics.observe_health("storage", "readyz", ready);
            if !ready {
                return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", "API storage is not ready"));
            }
            Ok(text_response("ok"))
        }
        [probe, ..] if get && matches!(*probe, "healthz" | "livez") => {
            state.metrics.observe_health("ping", probe, true);
            Ok(text_response("ok"))
        }
        ["api"] if get && aggregated => Ok(json_response_typed(
            StatusCode::OK,
            &discovery::aggregated(state, true),
            AGGREGATED_TYPE,
        )),
        ["api"] if get => Ok(json_response(StatusCode::OK, &discovery::api_versions(&state.server_address))),
        ["apis"] if get && aggregated => Ok(json_response_typed(
            StatusCode::OK,
            &discovery::aggregated(state, false),
            AGGREGATED_TYPE,
        )),
        ["apis"] if get => Ok(json_response(StatusCode::OK, &discovery::group_list(state))),
        ["api", "v1"] if get => Ok(json_response(
            StatusCode::OK,
            &discovery::resource_list(&state.registry, "", "v1"),
        )),
        ["apis", group] if get => discovery::group(state, group)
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
        ["openapi", "v3"] if get => {
            let root = openapi::root_with_sources(&state.registry, &state.crds(), |group, version| {
                super::aggregator::schema_source(state, group, version)
            });
            Ok(json_response(StatusCode::OK, &root))
        }
        ["openapi", "v3", "api", version] if get => openapi_v3_response(state, req, "", version, seat).await,
        ["openapi", "v3", "apis", group, version] if get => openapi_v3_response(state, req, group, version, seat).await,
        // client-go's OpenAPISchema() (kubectl, Argo CD) asks for the gnostic
        // protobuf form.
        ["openapi", "v2"] if get && req.accept.contains("protobuf") => {
            let crds = state.crds();
            Ok(bytes_response(openapi_blocking(seat, move || openapi::openapi_v2_protobuf(&crds)).await, openapi::PROTOBUF_TYPE))
        }
        ["openapi", "v2"] if get => {
            let crds = state.crds();
            Ok(bytes_response(openapi_blocking(seat, move || openapi::openapi_v2(&crds)).await, "application/json"))
        }
        ["apis", "agent.litek8s.dev", "v1", "connect"] if get => agent_connect(state, req),
        ["apis", "agent.litek8s.dev", "v1", "join"] if req.method == Method::POST => {
            join::handle_join(state, req.header("authorization"), req.header(join::PASSWORD_HEADER), &req.body)
                .map(|v| json_response(StatusCode::OK, &v))
        }
        ["apis", "agent.litek8s.dev", "v1", "renew"] if req.method == Method::POST => {
            join::renew_worker_password(
                state, req.header("authorization"), req.header(join::NODE_HEADER),
                req.header(join::PASSWORD_HEADER), req.header(join::NEXT_PASSWORD_HEADER),
            )?;
            let mut response = Response::new(full(Vec::new()));
            *response.status_mut() = StatusCode::NO_CONTENT;
            Ok(response)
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
        ["metrics"] | ["metrics", "slis"] if get => {
            let body = if segs.len() == 2 { state.metrics.render_slis() } else { state.render_metrics() };
            let mut resp = Response::new(full(body));
            resp.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("text/plain; version=0.0.4"));
            Ok(resp)
        }
        [".well-known", "openid-configuration"] if get => Ok(json_response(StatusCode::OK, &super::sa_token::openid_configuration())),
        ["openid", "v1", "jwks"] if get => Ok(json_response_typed(StatusCode::OK, &state.openid_jwks(), "application/jwk-set+json")),
        ["api", "v1", rest @ ..] => resource_request(state, req, "", "v1", rest, seat).await,
        ["apis", group, version, rest @ ..] => resource_request(state, req, group, version, rest, seat).await,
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
    parse_body_bytes(req, &req.body)
}

fn parse_resource_body(req: &Req, rt: &ResourceType, sub: Option<&str>) -> Result<Value, ApiError> {
    if req.content_type.contains("yaml") {
        let mut object = parse_body(req)?;
        quantity_json::normalize_resource(rt, sub, &mut object);
        return Ok(object);
    }
    let body = quantity_json::resource_body(&req.body, rt, sub)
        .map_err(|error| ApiError::bad_request(format!("invalid JSON body: {error}")))?;
    parse_body_bytes(req, &body)
}

fn parse_body_bytes(req: &Req, body: &[u8]) -> Result<Value, ApiError> {
    if body.is_empty() {
        return Err(ApiError::bad_request("the request body is empty"));
    }
    let object = if protobuf::is_protobuf(body) {
        protobuf::decode(body).map_err(|e| ApiError::bad_request(format!("{e:#}")))
    } else if req.content_type.contains("yaml") {
        serde_yaml::from_slice(body).map_err(|e| ApiError::bad_request(format!("invalid YAML body: {e}")))
    } else {
        serde_json::from_slice(body).map_err(|e| ApiError::bad_request(format!("invalid JSON body: {e}")))
    }?;
    if let Some(audit) = &req.audit {
        audit.object(&object);
    }
    Ok(object)
}

fn parse_patch(req: &Req, yaml: bool) -> Result<Value, ApiError> {
    let body = if yaml {
        serde_yaml::from_slice(&req.body).map_err(|e| ApiError::bad_request(format!("invalid patch: {e}")))
    } else {
        serde_json::from_slice(&req.body).map_err(|e| ApiError::bad_request(format!("invalid patch: {e}")))
    }?;
    if let Some(audit) = &req.audit {
        if yaml {
            audit.patch(&body);
        } else {
            audit.json_patch(&req.body);
        }
    }
    Ok(body)
}

fn patch_media_type(content_type: &str) -> &str {
    content_type.split(';').next().unwrap_or_default().trim()
}

fn patch_uses_yaml(media_type: &str) -> bool {
    media_type.contains("yaml") || media_type == "application/apply-patch+cbor"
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

use super::agent::protocol::NodeRead;

#[derive(Clone, Copy)]
enum KubeletRead {
    Extended(NodeRead),
    Pods,
    Metrics { resource: bool },
}

/// Dispatch only fixed reads after authorization of the literal node name
/// and port. Never interpret user input as a URL, alternate port or scheme.
fn kubelet_route<'a>(method: &Method, rest: &[&'a str]) -> Option<(&'a str, KubeletRead)> {
    let ["nodes", id, "proxy", suffix @ ..] = rest else { return None };
    let read = match suffix {
        ["runningpods"] => KubeletRead::Extended(NodeRead::RunningPods),
        ["stats", "summary"] => KubeletRead::Extended(NodeRead::Summary),
        ["metrics", "cadvisor"] => KubeletRead::Extended(NodeRead::Cadvisor),
        ["metrics", "probes"] => KubeletRead::Extended(NodeRead::Probes),
        ["logs"] => KubeletRead::Extended(NodeRead::Logs),
        ["pods"] => KubeletRead::Pods,
        ["metrics"] => KubeletRead::Metrics { resource: false },
        ["metrics", "resource"] => KubeletRead::Metrics { resource: true },
        _ => return None,
    };
    let node = id.strip_suffix(":10250").unwrap_or(id);
    (method == Method::GET && super::cel::lib::is_dns1123_subdomain(node).is_empty()).then_some((node, read))
}

async fn kubelet_proxy(state: &ApiState, node: &str, endpoint: KubeletRead, query: &str) -> Result<Response<Body>, ApiError> {
    use super::agent::{hub::StreamEvent, protocol::{self, Message, KubeletPod}};

    if state.get_object("", "nodes", "", node).is_none() {
        return Err(ApiError::not_found_path());
    }
    let query = if matches!(endpoint, KubeletRead::Extended(NodeRead::Logs)) {
        protocol::log_query(query).ok_or_else(|| ApiError::bad_request("invalid log query"))?;
        query
    } else { "" };
    let (feature, max_bytes, unavailable) = match endpoint {
        KubeletRead::Extended(_) => (protocol::KUBELET_READ_FEATURE, protocol::MAX_KUBELET_METRICS_BYTES, "node read unavailable"),
        KubeletRead::Pods => (protocol::KUBELET_PODS_FEATURE, protocol::MAX_KUBELET_PODS_BYTES, "node agent Pod inventory unavailable"),
        KubeletRead::Metrics { .. } => (protocol::KUBELET_METRICS_FEATURE, protocol::MAX_KUBELET_METRICS_BYTES, "node agent metrics unavailable"),
    };
    let read = async {
        let mut stream = state.hub.open_optional_stream(node, Some(feature), |stream| match endpoint {
            KubeletRead::Extended(endpoint) => Message::KubeletRead { stream, endpoint, query: query.into() },
            KubeletRead::Pods => Message::KubeletPods { stream },
            KubeletRead::Metrics { resource } => Message::KubeletMetrics { stream, resource },
        }).await.ok()?;
        let StreamEvent::Data { channel: 1, bytes } = stream.events.recv().await? else { return None };
        if bytes.len() > max_bytes || (bytes.is_empty() && !matches!(endpoint, KubeletRead::Extended(NodeRead::Logs))) {
            return None;
        }
        let StreamEvent::Done { error: None, exit_code: None } = stream.events.recv().await? else { return None };
        match endpoint {
            KubeletRead::Pods => {
                let pods = serde_json::from_slice::<Vec<KubeletPod>>(&bytes).ok()?;
                (pods.len() <= protocol::MAX_KUBELET_PODS).then(|| json_response(StatusCode::OK, &protocol::kubelet_pod_list(pods)))
            }
            KubeletRead::Extended(read) => {
                std::str::from_utf8(&bytes).ok()?;
                match read {
                    NodeRead::RunningPods => {
                        let pods = serde_json::from_slice::<Vec<KubeletPod>>(&bytes).ok()?;
                        return (pods.len() <= protocol::MAX_KUBELET_PODS).then(|| json_response(StatusCode::OK, &protocol::kubelet_pod_list(pods)));
                    }
                    NodeRead::Summary => {
                        let v: Value = serde_json::from_slice(&bytes).ok()?;
                        if v["node"]["nodeName"] != node || !v["pods"].is_array() { return None; }
                        return Some(json_response(StatusCode::OK, &v));
                    }
                    _ => {}
                }
                let mut response = Response::new(full(bytes));
                response.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static(read.content_type()));
                Some(response)
            }
            KubeletRead::Metrics { .. } => {
                std::str::from_utf8(&bytes).ok()?;
                let mut response = Response::new(full(bytes));
                response.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("text/plain; version=0.0.4"));
                Some(response)
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), read).await.ok().flatten()
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", unavailable))
}

async fn resource_request(
    state: &Arc<ApiState>,
    req: &Req,
    group: &str,
    version: &str,
    rest: &[&str],
    seat: Option<apf::Seat>,
) -> Result<Response<Body>, ApiError> {
    // A group version an APIService delegates to an extension API server.
    if let Some(api) = super::aggregator::service_for(state, group, version) {
        let seat = if req.watching {
            drop(seat);
            None
        } else {
            seat
        };
        return super::aggregator::proxy(state, &api, &req.path, req, seat).await
            .map(|response| req.proxied(response));
    }
    if group == crate::obs::resource_metrics::GROUP && version == crate::obs::resource_metrics::VERSION {
        return state.resource_metrics(req, rest);
    }
    // Legacy `/api/v1/watch/...` form.
    if let ["watch", tail @ ..] = rest {
        if req.method != Method::GET {
            return Err(ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "MethodNotAllowed", "legacy watch URLs require GET"));
        }
        let target = resolve_target(state, group, version, tail)?;
        if target.sub.is_some() || !target.rt.verbs().contains(&"watch") {
            return Err(ApiError::not_found_path());
        }
        let ns = target.namespace.as_deref();
        if let Some(name) = target.name {
            let mut query = req.query.clone();
            query.insert("fieldSelector".into(), format!("metadata.name={name}"));
            return Box::pin(state.watch(&target.rt, ns, &req.clone_with_query(query), seat)).await;
        }
        return Box::pin(state.watch(&target.rt, ns, req, seat)).await;
    }
    if group.is_empty() {
        if version == "v1" && let Some((node, endpoint)) = kubelet_route(&req.method, rest) {
            return kubelet_proxy(state, node, endpoint, &req.raw_query).await.map(|response| req.proxied(response));
        }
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
                return super::proxy::pod(state, ns, name, &proxied(tail), req).await.map(|response| req.proxied(response));
            }
            ["namespaces", ns, "services", name, "proxy", tail @ ..] => {
                return super::proxy::service(state, ns, name, &proxied(tail), req).await.map(|response| req.proxied(response));
            }
            _ => {}
        }
    }
    let target = resolve_target(state, group, version, rest)?;
    let ns = target.namespace.as_deref();
    let rt = &target.rt;
    match (&req.method, target.name.as_deref(), target.sub.as_deref()) {
        (&Method::GET, None, None) => {
            if req.watching {
                Box::pin(state.watch(rt, ns, req, seat)).await
            } else {
                Box::pin(state.list(rt, ns, req)).await
            }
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
            let submitted = admission::mutate(state, &attrs, &mut opts).await?.submitted;
            admission::validate(state, &attrs, &mut opts).await?;
            let effective = submitted.as_ref().map(|_| &opts);
            super::pod_streams::exec(state, ns.unwrap_or_default(), name, req, sub == "attach", effective).await
        }
        (&Method::GET | &Method::POST, Some(name), Some("portforward")) if is_pods(rt) => {
            super::pod_streams::port_forward(state, ns.unwrap_or_default(), name, req).await
        }
        (&Method::POST, Some(name), Some("binding")) if is_pods(rt) => state.bind(rt, ns.unwrap_or_default(), name, req).await,
        (&Method::POST, Some(name), Some("token")) if rt.group.is_empty() && rt.plural == "serviceaccounts" => {
            state.token_request(ns.unwrap_or_default(), name, req)
        }
        (&Method::POST, Some(name), Some("eviction")) if is_pods(rt) => {
            let eviction = if req.body.is_empty() { Value::Null } else { parse_body(req)? };
            let key = key_for(rt, ns, name);
            let old = self_get(state, &key, rt, name)?;
            // A retry after a lost response may encounter a replacement Pod
            // with the same name. Check identity before charging its budget.
            if let Some(pre) = eviction.pointer("/deleteOptions/preconditions") {
                for field in ["uid", "resourceVersion"] {
                    if pre.get(field).is_some_and(|requested| !requested.is_null() && requested != &old["metadata"][field]) {
                        return Err(ApiError::from_store(StoreError::Conflict, rt, name));
                    }
                }
            }
            let dry_run = req.dry_run() || eviction.pointer("/deleteOptions/dryRun").and_then(Value::as_array).is_some_and(|v| !v.is_empty());
            state.check_disruption_budgets(ns.unwrap_or_default(), &old, dry_run)?;
            if !dry_run {
                state.delete_object(rt, &key, old, None).map_err(|e| ApiError::from_store(e, rt, name))?;
            }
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
        (&Method::GET, Some(name), Some("ephemeralcontainers" | "resize")) if is_pods(rt) => state.get(rt, ns, name, req).await,
        (&Method::PUT, Some(name), None | Some("status")) => {
            state.update(rt, ns, name, target.sub.as_deref(), req).await
        }
        (&Method::PUT, Some(name), Some("finalize")) if rt.group.is_empty() && rt.plural == "namespaces" => {
            state.update(rt, ns, name, target.sub.as_deref(), req).await
        }
        (&Method::GET, Some(name), Some("approval")) if super::certificates::is_csr(rt) => state.get(rt, ns, name, req).await,
        (&Method::PUT, Some(name), Some("approval")) if super::certificates::is_csr(rt) => {
            state.update(rt, ns, name, Some("approval"), req).await
        }
        (&Method::PATCH, Some(name), Some("approval")) if super::certificates::is_csr(rt) => {
            state.patch(rt, ns, name, Some("approval"), req).await
        }
        (&Method::PUT, Some(name), Some("ephemeralcontainers" | "resize")) if is_pods(rt) => {
            state.update(rt, ns, name, target.sub.as_deref(), req).await
        }
        (&Method::PATCH, Some(name), None | Some("status")) => {
            state.patch(rt, ns, name, target.sub.as_deref(), req).await
        }
        (&Method::PATCH, Some(name), Some("ephemeralcontainers" | "resize")) if is_pods(rt) => {
            state.patch(rt, ns, name, target.sub.as_deref(), req).await
        }
        (&Method::DELETE, Some(name), None) => state.delete(rt, ns, name, req).await,
        (m, Some(name), Some("scale")) if rt.has_scale => state.scale(rt, ns, name, m, req).await,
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

pub(crate) fn normalize_binding(binding: &mut Value) -> Result<(), ApiError> {
    if !binding.is_object() {
        return Err(ApiError::bad_request("binding must be an object"));
    }
    for (part, fields) in [
        ("metadata", ["name", "namespace", "uid", "resourceVersion"].as_slice()),
        ("target", ["name", "namespace", "uid", "resourceVersion", "apiVersion", "kind", "fieldPath"].as_slice()),
    ] {
        let data = &binding[part];
        if !data.is_null() && !data.is_object() {
            return Err(ApiError::bad_request(format!("binding {part} must be an object")));
        }
        for &field in fields {
            if data.get(field).is_some_and(|value| !value.is_null() && !value.is_string()) {
                return Err(ApiError::bad_request(format!("binding {part}.{field} must be a string")));
            }
        }
    }
    for field in ["labels", "annotations"] {
        let Some(value) = binding.get_mut("metadata").and_then(|metadata| metadata.get_mut(field))
            .filter(|value| !value.is_null()) else { continue };
        let invalid = || ApiError::bad_request(format!("binding {field} must be a map of strings"));
        let map = value.as_object_mut().ok_or_else(invalid)?;
        for entry in map.values_mut() {
            // Decoding a null map entry into a Kubernetes string leaves its zero value.
            if entry.is_null() {
                *entry = Value::String(String::new());
            } else if !entry.is_string() {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

fn finish_claim_update(rt: &ResourceType, old: &Value, claim: &mut Value, reserved: &str) -> Result<(), ApiError> {
    if meta(claim).get("uid") != meta(old).get("uid") {
        return Err(ApiError::from_store(StoreError::Conflict, rt, &name_of(old)));
    }
    super::controllers::csi::restore_claim_reservations(reserved, claim);
    Ok(())
}

fn validate_csi_publication_identity(rt: &ResourceType, old: &Value, new: &Value) -> Result<(), ApiError> {
    use super::controllers::csi;
    let paths: &[&str] = match (rt.group.as_str(), rt.plural.as_str()) {
        ("", "persistentvolumes") if [old, new].into_iter().any(csi::has_csi_source) => {
            &["/metadata/uid", "/spec/csi/driver", "/spec/csi/volumeHandle"]
        }
        (csi::GROUP, "volumeattachments") => &["/metadata/uid", "/spec"],
        _ => return Ok(()),
    };
    if paths.iter().any(|path| old.pointer(path) != new.pointer(path)) {
        return Err(ApiError::invalid_fields(rt, &name_of(old), &["spec: CSI publication identity is immutable".into()]));
    }
    Ok(())
}

fn is_persistent_volume_claim(rt: &ResourceType) -> bool {
    rt.group.is_empty() && rt.plural == "persistentvolumeclaims"
}

fn validate_builtin(rt: &ResourceType, obj: &Value, old: Option<&Value>, name: &str) -> Result<(), ApiError> {
    let mut errs = super::validation::validate(&rt.group, &rt.kind, obj, old);
    if !errs.is_empty() && let Some(old) = old {
        // Ratchet errors already present on objects written by older servers.
        let before = super::validation::validate(&rt.group, &rt.kind, old, None);
        errs.retain(|e| {
            // DRA selector validation already chooses the fresh or stored
            // environment. Errors from either environment remain actionable.
            (rt.group == super::controllers::dra::GROUP && e.contains(".cel.expression")) || !before.contains(e)
        });
    }
    if !errs.is_empty() {
        return Err(ApiError::invalid_fields(rt, name, &errs));
    }
    Ok(())
}

fn is_service(rt: &ResourceType) -> bool {
    rt.group.is_empty() && rt.plural == "services"
}

fn is_default_service_cidr(rt: &ResourceType, name: &str) -> bool {
    rt.group == "networking.k8s.io" && rt.plural == "servicecidrs" && name == "kubernetes"
}

fn is_pods(rt: &ResourceType) -> bool {
    rt.group.is_empty() && rt.plural == "pods"
}

fn is_storage_version_migration(rt: &ResourceType) -> bool {
    rt.group == "storagemigration.k8s.io" && rt.kind == "StorageVersionMigration"
}

pub(super) fn is_dra_claim_status(rt: &ResourceType, sub: Option<&str>) -> bool {
    sub == Some("status") && is_dra_claim(rt)
}

pub(super) fn is_dra_claim(rt: &ResourceType) -> bool {
    rt.group == super::controllers::dra::GROUP && rt.plural == super::controllers::dra::CLAIMS
}

pub(super) fn claim_resource_version_has_wrong_type(obj: &Value) -> bool {
    obj.pointer("/metadata/resourceVersion").is_some_and(|rv| !rv.is_null() && !rv.is_string())
}

const DRA_STATUS_RESET_METADATA: &[&str] = &[
    "deletionTimestamp", "generation", "selfLink", "labels", "annotations", "finalizers", "ownerReferences",
];

fn copy_metadata_fields(source: &Value, target: &mut serde_json::Map<String, Value>, fields: &[&str]) {
    for &field in fields {
        match meta(source).get(field) {
            Some(value) => { target.insert(field.into(), value.clone()); }
            None => { target.remove(field); }
        }
    }
}

fn is_device_taint_rule(rt: &ResourceType) -> bool {
    dra_api::versioned(rt) && rt.kind == "DeviceTaintRule"
}

fn versioned_builtin(rt: &ResourceType) -> bool {
    super::certificates::versioned(rt) || super::controllers::hpa::api::versioned(rt) || dra_api::versioned(rt)
}

fn serve_builtin(rt: &ResourceType, mut object: Value) -> Value {
    if is_pods(rt) {
        default_pod_fields(&mut object);
        object
    } else if super::controllers::hpa::api::versioned(rt) {
        super::controllers::hpa::api::serve_as(rt, object)
    } else if dra_api::versioned(rt) {
        dra_api::serve_as(rt, object)
    } else {
        super::certificates::serve_as(rt, object)
    }
}

fn default_pod_fields(pod: &mut Value) {
    if let Some(spec) = pod.get_mut("spec").and_then(Value::as_object_mut) {
        defaults::pod_object_fields(spec);
    }
}

/// Read view of a legacy snapshot claim. Call this only for a response.
fn project_claim(rt: &ResourceType, mut object: Value) -> Value {
    if is_persistent_volume_claim(rt) {
        defaults::normalize_snapshot_source(&mut object);
    }
    object
}

/// Use the committed response's projection for versioned built-ins and claim status.
fn dry_run_object(rt: &ResourceType, sub: Option<&str>, object: Value) -> Value {
    if versioned_builtin(rt) {
        serve_builtin(rt, object)
    } else if sub == Some("status") {
        project_claim(rt, object)
    } else {
        object
    }
}

fn serve_client_object(rt: &ResourceType, object: Value) -> Value {
    project_claim(rt, serve_builtin(rt, object))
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
    if let Some(multi) = state.etcd_multi() {
        return (multi.endpoint.ip().to_string(), multi.endpoint.port());
    }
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
    let release = req.header(join::RELEASE_HEADER);
    if !release.is_empty() {
        crate::compatibility::check_upgrade(release, env!("CARGO_PKG_VERSION"), crate::compatibility::FORMAT_VERSION)
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
    }
    let (node_uid, credential_revision) = join::authorize_connection(state, req.header("authorization"), &node, req.header(join::PASSWORD_HEADER))?;
    let on_upgrade = req.take_upgrade().ok_or_else(|| ApiError::bad_request("connection cannot be upgraded"))?;
    let host_header = req.header("host").to_string();
    let servers = join::server_list(state);
    let state = state.clone();
    let term = super::etcd::multi::current_term();
    let peer = req.peer;
    tokio::spawn(async move {
        let Ok((upgraded, _audit)) = on_upgrade.wait().await else { return };
        // What the agent is told (and, from it, every pod it starts: their
        // resolver, where they reach the API) must not be what this server
        // looked like before its DNS was up.
        wait_agents_welcome(&state).await;
        let (api_host, api_port) = agent_api_endpoint(&state, &host_header);
        let serve = AgentHub::serve_agent(state, TokioIo::new(upgraded), api_host, api_port, Some((node, node_uid, peer, credential_revision)));
        let result = match term {
            Some(term) => super::etcd::multi::in_term(term, serve).await,
            None => serve.await,
        };
        if let Err(e) = result {
            eprintln!("apiserver: agent connection failed: {e:#}");
        }
    });
    let mut resp = Response::new(full(Bytes::new()));
    *resp.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    resp.headers_mut().insert(hyper::header::UPGRADE, HeaderValue::from_static(super::agent::protocol::PROTOCOL_VERSION));
    resp.headers_mut().insert(hyper::header::CONNECTION, HeaderValue::from_static("Upgrade"));
    resp.headers_mut().insert(join::RELEASE_HEADER, HeaderValue::from_static(env!("CARGO_PKG_VERSION")));
    resp.headers_mut().insert(join::WORKER_RENEWAL_HEADER, HeaderValue::from_static("true"));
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
fn disruption_error(message: String, retry_after: Option<u32>) -> ApiError {
    let mut details = json!({"causes": [{"reason": "DisruptionBudget", "message": message}]});
    if let Some(seconds) = retry_after {
        details["retryAfterSeconds"] = json!(seconds);
    }
    ApiError::new(StatusCode::TOO_MANY_REQUESTS, "TooManyRequests", message).with_details(details)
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

fn pod_grace_pending(obj: &Value) -> bool {
    meta(obj).get("deletionGracePeriodSeconds").and_then(Value::as_i64).is_some_and(|grace| grace > 0)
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

struct ManagedWrite {
    submitted: Option<Value>,
    incoming: Option<Value>,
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
    commit: super::store::CommitFence,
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

fn default_pod_resources(pod: &mut Value, ranges: &[Value], untrusted: bool) {
    super::validation::default_limit_range_resources(pod, ranges);
    if untrusted {
        super::podsecurity::default_resources(pod);
    }
    if let Some(spec) = pod.get("spec").and_then(Value::as_object) {
        let qos = defaults::qos_class(spec);
        pod["status"] = json!({"phase": "Pending", "qosClass": qos});
    }
}

fn finish_pod_create(rt: &ResourceType, name: &str, pod: &mut Value) -> Result<(), ApiError> {
    if !is_pods(rt) {
        return Ok(());
    }
    default_pod_fields(pod);
    super::podsecurity::apply_apparmor_annotations(pod).map_err(|err| ApiError::invalid_fields(rt, name, &[err]))?;
    if !pod_scheduling_gates(pod).is_empty() {
        if pod_node_assignment(pod).is_some() {
            return Err(ApiError::invalid_fields(rt, name, &[
                "spec.nodeName: Forbidden: cannot be set until all schedulingGates have been cleared".into(),
            ]));
        }
        // Gated Pods never enter the scheduler queue. Set the initial
        // condition here, after admission has decided the final gate list.
        let mut conditions = super::controllers::util::conditions_of(pod);
        if !conditions.iter().any(|c| c["type"] == "PodScheduled") {
            conditions.push(json!({
                "type": "PodScheduled", "status": "False", "reason": "SchedulingGated",
                "message": "Scheduling is blocked due to non-empty scheduling gates",
                "lastProbeTime": null, "lastTransitionTime": now_rfc3339(),
            }));
            pod["status"]["conditions"] = Value::Array(conditions);
        }
    }
    // Mutating webhooks may add containers: default them too.
    if let Some(spec) = pod.get_mut("spec") {
        for field in ["initContainers", "containers"] {
            if let Some(list) = spec.get_mut(field) {
                defaults::containers(list);
            }
        }
    }
    Ok(())
}

fn pod_node_assignment(pod: &Value) -> Option<&Value> {
    pod.pointer("/spec/nodeName").filter(|value| !value.is_null() && *value != "")
}

fn pod_scheduling_gates(pod: &Value) -> &[Value] {
    pod.pointer("/spec/schedulingGates").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn mark_pod_scheduled(pod: &mut Value) {
    let mut conditions = super::controllers::util::conditions_of(pod);
    let existing = conditions.iter_mut().find(|c| c["type"] == "PodScheduled");
    let transition = existing
        .as_deref()
        .filter(|c| c["status"] == "True")
        .map(|c| c["lastTransitionTime"].clone())
        .unwrap_or_else(|| json!(now_rfc3339()));
    let condition = json!({"type": "PodScheduled", "status": "True", "lastProbeTime": null, "lastTransitionTime": transition});
    match existing {
        Some(existing) => *existing = condition,
        None => conditions.push(condition),
    }
    patch::merge_patch(pod, &json!({"status": {"conditions": conditions}}));
}

/// Node reports and controller patches both pass through the status strategy.
/// Recompute Ready here so gate-only changes take effect without waiting for
/// a container change, and a fresh node report cannot bypass a closed gate.
fn apply_pod_readiness_gates(old: &Value, status: &mut Value) {
    use super::controllers::util;
    let Some(gates) = old.pointer("/spec/readinessGates").and_then(Value::as_array).filter(|g| !g.is_empty()) else { return };
    let Some(conditions) = status.get_mut("conditions").and_then(Value::as_array_mut) else { return };
    let Some(index) = conditions.iter().position(|c| c["type"] == "Ready") else { return };
    // Never undo a failed probe, a terminal phase, or a node controller's
    // NodeNotReady condition just because a gate opened.
    if conditions[index]["status"] == "True" || conditions[index]["reason"] == "ReadinessGatesNotReady" {
        let mut messages = Vec::new();
        for gate in gates {
            let kind = util::s(gate, "/conditionType");
            match conditions.iter().find(|c| c["type"] == kind) {
                None => messages.push(format!("corresponding condition of pod readiness gate {kind:?} does not exist.")),
                Some(c) if c["status"] != "True" => messages.push(format!(
                    "the status of pod readiness gate {kind:?} is not \"True\", but {}", util::s(c, "/status")
                )),
                _ => {}
            }
        }
        let containers_ready = conditions.iter().any(|c| c["type"] == "ContainersReady" && c["status"] == "True");
        let ready = &mut conditions[index];
        if !containers_ready {
            ready["status"] = json!("False");
            ready["reason"] = json!("ContainersNotReady");
            ready.as_object_mut().unwrap().remove("message");
        } else if messages.is_empty() {
            ready["status"] = json!("True");
            let fields = ready.as_object_mut().unwrap();
            fields.remove("reason");
            fields.remove("message");
        } else {
            ready["status"] = json!("False");
            ready["reason"] = json!("ReadinessGatesNotReady");
            ready["message"] = json!(messages.join(", "));
        }
    }
    // The node timestamps container readiness. Pod readiness may transition
    // earlier or later, depending on the controller's gate updates.
    let ready = &mut conditions[index];
    ready["lastTransitionTime"] = util::condition(old, "Ready")
        .filter(|c| c["status"] == ready["status"])
        .and_then(|c| c.get("lastTransitionTime"))
        .cloned()
        .unwrap_or_else(|| json!(now_rfc3339()));
}

fn preserve_pod_observed_generation(old: &Value, status: &mut Value) {
    if status.is_null() && old.pointer("/status/observedGeneration").is_some() {
        *status = json!({});
    }
    let Some(fields) = status.as_object_mut() else { return };
    if fields.get("observedGeneration").and_then(Value::as_i64).unwrap_or(0) == 0
        && let Some(generation) = old.pointer("/status/observedGeneration")
    {
        fields.insert("observedGeneration".into(), generation.clone());
    }
    let Some(conditions) = fields.get_mut("conditions").and_then(Value::as_array_mut) else { return };
    if conditions.iter().all(|condition| condition.get("observedGeneration").and_then(Value::as_i64).unwrap_or(0) != 0) {
        return;
    }
    let mut generations = HashMap::<_, std::collections::VecDeque<_>>::new();
    for condition in old.pointer("/status/conditions").and_then(Value::as_array).into_iter().flatten() {
        if let Some(kind) = condition.get("type").and_then(Value::as_str) {
            generations.entry(kind).or_default().push_back(condition.get("observedGeneration"));
        }
    }
    for condition in conditions {
        let generation = condition.get("type").and_then(Value::as_str)
            .and_then(|kind| generations.get_mut(kind))
            .and_then(|values| values.pop_front().flatten());
        if condition.get("observedGeneration").and_then(Value::as_i64).unwrap_or(0) == 0
            && let Some(generation) = generation
        {
            condition["observedGeneration"] = generation.clone();
        }
    }
}

fn finish_pod_update(rt: &ResourceType, name: &str, old: &Value, new: &mut Value, scheduled_node: Option<&str>) -> Result<(), ApiError> {
    if !is_pods(rt) {
        return Ok(());
    }
    // Compare the admitted object with the version used to prepare the write.
    // Only the bundled scheduler may supply its selected node here. The
    // Binding endpoint checks its own preconditions and commits separately.
    default_pod_fields(new);
    let mut errs = Vec::new();
    let node_matches = match scheduled_node {
        Some(node) => pod_node_assignment(new).and_then(Value::as_str) == Some(node),
        None => pod_node_assignment(new) == pod_node_assignment(old),
    };
    if !node_matches {
        errs.push("spec.nodeName: Forbidden: field is immutable".into());
    }
    if new.pointer("/spec/schedulerName") != old.pointer("/spec/schedulerName") {
        errs.push("spec.schedulerName: Forbidden: field is immutable".into());
    }
    if new.pointer("/spec/runtimeClassName").and_then(Value::as_str) != old.pointer("/spec/runtimeClassName").and_then(Value::as_str) {
        errs.push("spec.runtimeClassName: Forbidden: field is immutable".into());
    }
    // Compare against the admitted quantities even if the class has since
    // disappeared. A VM's minimum reservation can mask a change in quota.
    let before = &old["spec"]["overhead"];
    let after = &new["spec"]["overhead"];
    if before != after && !(before.is_object() && after.is_object() && super::resize::lists_equal(before, after)) {
        errs.push("spec.overhead: Forbidden: field is immutable".into());
    }
    for stamp in super::microvm_shared::POD_STAMPS.into_iter().chain(super::microvm_shared::RUN_KEYS) {
        if new["metadata"]["annotations"][stamp] != old["metadata"]["annotations"][stamp] {
            errs.push(format!("metadata.annotations[{stamp}]: Forbidden: field is immutable"));
        }
    }
    let old_gates = pod_scheduling_gates(old);
    for (i, gate) in pod_scheduling_gates(new).iter().enumerate() {
        if !old_gates.iter().any(|old_gate| old_gate.get("name") == gate.get("name")) {
            errs.push(format!("spec.schedulingGates[{i}].name: Forbidden: only deletion is allowed"));
        }
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(ApiError::invalid_fields(rt, name, &errs))
    }
}

impl ApiState {
    fn node_collection_guard(
        &self, rt: &ResourceType, fields: &FieldSelector, req: &Req,
    ) -> Result<Option<super::node_authz::WatchGuard>, ApiError> {
        if let Some(user) = req.user.as_ref().filter(|user| !user.is_master())
            && let Some(node) = super::node_authz::node_name(user)
            && rt.group.is_empty()
            && (rt.plural == "nodes" && fields.exact_name() == Some(node)
                || rt.plural == "pods" && fields.exact_pod_node() == Some(node))
        {
            return super::node_authz::WatchGuard::open(self, node, user.node_password.as_ref()).map(Some);
        }
        Ok(None)
    }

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
        let guard = self.node_collection_guard(rt, &fields, req)?;
        let scope = super::isolation::Collection::open(self, req.user.as_ref(),
            super::rbac::attributes_of(req.method.as_str(), &req.path, &req.query))?;
        if let Some(rv) = exact && (guard.as_ref().is_some_and(|guard| !guard.includes_revision(rv))
            || scope.as_ref().is_some_and(|scope| !scope.includes_revision(rv))) {
            return Err(ApiError::from_store(StoreError::Gone, rt, ""));
        }
        let historical = self.etcd.as_ref().zip(exact);
        let event_group = event_mirror_group(&rt.group, &rt.plural);
        // PersistentVolumeClaims project a legacy snapshot source on read, so
        // they cannot be copied out of the store as raw bytes.
        if event_group.is_none() && historical.is_none() && !rt.custom && !versioned_builtin(rt) && !is_persistent_volume_claim(rt) && !req.wants_table() && !req.wants_partial() {
            let response = self.list_stored(rt, ns, req, &labels, &fields, continuation).await?;
            if guard.as_ref().is_some_and(|guard| !guard.valid(self)) || scope.as_ref().is_some_and(|scope| !scope.valid(self)) {
                return Err(ApiError::from_store(StoreError::Gone, rt, ""));
            }
            return Ok(response);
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
            let (found, rv) = self.store.list_one(&key_for(rt, ns, name), false);
            (found.into_iter().map(|bytes| serde_json::from_slice(&bytes).unwrap_or(Value::Null)).collect(), rv)
        } else {
            self.store.list(&rt.group, &rt.plural, if rt.namespaced { ns } else { None })
        };
        if guard.as_ref().is_some_and(|guard| !guard.valid(self)) || scope.as_ref().is_some_and(|scope| !scope.valid(self)) {
            return Err(ApiError::from_store(StoreError::Gone, rt, ""));
        }
        // Custom resources are selected as the requested version.
        let mut items = if rt.custom { self.served_as(rt, items).await? } else { items };
        items.retain(|o| labels.matches(o) && fields.matches_with_pod_defaults(o, is_pods(rt)));
        let mut list_rv = rv;
        let (cont, remaining) = paginate(&mut items, item_order, list_limit(req), continuation, &mut list_rv);
        let items = if rt.custom { items } else { self.served_as(rt, items).await? };
        let mut items: Vec<Value> = items.into_iter().map(|object| project_claim(rt, object)).collect();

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
        let partial = req.wants_partial();
        let (kind, version) = if partial {
            items = items.iter().map(partial_metadata).collect();
            ("PartialObjectMetadataList".into(), "meta.k8s.io/v1".into())
        } else {
            (rt.list_kind(), rt.api_version())
        };
        if req.list_items_inherit_type(rt) {
            for item in items.iter_mut().filter_map(Value::as_object_mut) {
                item.remove("apiVersion");
                item.remove("kind");
            }
        }
        Ok(json_response(StatusCode::OK, &list_value(kind, version, list_meta, items)))
    }

    /// A list of a built-in resource served as stored: the store keeps each
    /// object as compact JSON, so the items are copied into the response
    /// without decoding their payloads. A typed list may also need to
    /// project out the item's top-level type fields.
    async fn list_stored(&self, rt: &ResourceType, ns: Option<&str>, req: &Req, labels: &LabelSelector, fields: &FieldSelector, continuation: Option<ListContinuation>) -> Result<Response<Body>, ApiError> {
        let mut slice_started = tokio::time::Instant::now();
        let limit = list_limit(req);
        let with_cursors = limit.is_some() || continuation.is_some();
        let (mut items, rv) = match fields.exact_name() {
            Some(name) if ns.is_some() || !rt.namespaced => {
                let key = key_for(rt, ns, name);
                let (found, rv) = self.store.list_one(&key, true);
                let found = found.map(|json| ApiListItem {
                    cursor: with_cursors.then_some((key.namespace, key.name)),
                    json,
                });
                (found.into_iter().collect(), rv)
            }
            _ => self.store.list_raw_for_api(&rt.group, &rt.plural, if rt.namespaced { ns } else { None }, with_cursors),
        };
        if !labels.is_empty() || !fields.is_empty() {
            let mut selected = Vec::new();
            let mut work = 0;
            for item in items {
                work += item.json.len();
                if stored_selected(&item.json, labels, fields) {
                    selected.push(item);
                }
                if work >= LIST_WORK_CHUNK {
                    list_work_checkpoint(req.deadline, &mut slice_started).await?;
                    work = 0;
                }
            }
            items = selected;
        }
        let mut list_rv = rv;
        let (cont, remaining) = paginate(&mut items, |item| {
            let (namespace, name) = item.cursor.as_ref().expect("pagination requires list cursors");
            (namespace.as_str(), name.as_str())
        }, limit, continuation, &mut list_rv);
        let mut list_meta = json!({"resourceVersion": list_rv.to_string()});
        if let Some(c) = cont {
            list_meta["continue"] = json!(c);
            list_meta["remainingItemCount"] = json!(remaining.unwrap_or(0));
        }
        // Keys in the order serde_json writes a json!() object (sorted), so
        // the bytes are the same as the general path's.
        let mut out = Vec::with_capacity(items.iter().map(|item| item.json.len() + 1).sum::<usize>() + 256);
        out.extend_from_slice(br#"{"apiVersion":"#);
        serde_json::to_writer(&mut out, &rt.api_version()).unwrap_or_default();
        out.extend_from_slice(br#","items":["#);
        // The common Pod/Service shape needs only a prefix check. Other
        // objects can have fields between apiVersion and kind (e.g. data).
        let prefix = req.list_items_inherit_type(rt).then(|| format!(
            r#"{{"apiVersion":"{}","kind":"{}","#, rt.api_version(), rt.kind
        ));
        let mut work = 0;
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            if let Some(prefix) = &prefix {
                if let Some(rest) = item.json.strip_prefix(prefix.as_bytes()) {
                    out.push(b'{');
                    out.extend_from_slice(rest);
                } else {
                    append_typed_list_item(&mut out, &item.json)?;
                }
            } else {
                out.extend_from_slice(&item.json);
            }
            work += item.json.len();
            if work >= LIST_WORK_CHUNK {
                list_work_checkpoint(req.deadline, &mut slice_started).await?;
                work = 0;
            }
        }
        out.extend_from_slice(br#"],"kind":"#);
        serde_json::to_writer(&mut out, &rt.list_kind()).unwrap_or_default();
        out.extend_from_slice(br#","metadata":"#);
        serde_json::to_writer(&mut out, &list_meta).unwrap_or_default();
        out.push(b'}');
        if req.deadline.is_some_and(|deadline| deadline <= tokio::time::Instant::now()) {
            return Err(ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Timeout", "request deadline expired"));
        }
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
        if req.method != Method::GET || req.watching {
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
            let usage = rm::nodes(&obs.source(), now, interval);
            let items = objects("nodes", None)
                .iter()
                .filter(|n| labels.matches(n))
                .filter_map(|n| usage.get(n.pointer("/metadata/name")?.as_str()?).map(|u| rm::node_metrics(n, u, now)))
                .filter(|m| fields.matches(m))
                .collect();
            ("NodeMetrics", items)
        } else {
            let usage = rm::containers(&obs.source(), now, interval, ns);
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

    /// Reject assigning a Pod to a node while any referenced PVC is deleting.
    /// Existing holders that already have the same nodeName are unaffected.
    fn finish_volume_assignment(
        &self,
        rt: &ResourceType,
        ns: &str,
        old: Option<&Value>,
        pod: &mut Value,
        sub: Option<&str>,
        dry_run: bool,
    ) -> Result<(), ApiError> {
        if !is_pods(rt) {
            return Ok(());
        }
        if let Some(old) = old {
            super::podsecurity::keep_annotations(pod, old);
        }
        if old.is_none() || sub == Some("ephemeralcontainers") {
            let namespace = self.store.get(&ObjectKey::new("", "namespaces", "", ns));
            if super::podsecurity::untrusted(namespace.as_ref()) {
                super::podsecurity::harden(pod, namespace.as_ref());
            }
            self.check_pod_security(ns, namespace.as_ref(), pod)?;
        }
        let metadata = meta(pod);
        if metadata.get("annotations").is_some_and(|annotations| !annotations.is_object() && !annotations.is_null()) {
            return Err(ApiError::bad_request("metadata.annotations must be an object"));
        }
        use super::controllers::{csi, util};
        if let Some(old) = old {
            if util::uid(old) != util::uid(pod) {
                return Err(ApiError::from_store(StoreError::Conflict, rt, &name_of(old)));
            }
            csi::retain_pod_cleanup(old, pod);
            if sub == Some("status") {
                pod["spec"] = old["spec"].clone();
            }
            let earlier = util::s(old, "/spec/nodeName");
            let current = util::s(pod, "/spec/nodeName");
            if (sub.is_some() || !earlier.is_empty()) && current != earlier {
                return Err(ApiError::invalid_fields(rt, &name_of(old), &["spec.nodeName: field is immutable".into()]));
            }
            if earlier == current {
                csi::preserve_assignment(old, pod);
                return Ok(());
            }
        }
        let node = pod.pointer("/spec/nodeName").and_then(Value::as_str).unwrap_or_default();
        if !node.is_empty() && super::podsecurity::requires_guard(pod)
            && !self.get_object("", "nodes", "", node).is_some_and(|node| super::podsecurity::node_has_guard(&node))
        {
            return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden", "the target node lacks the required workload guard"));
        }
        if !node.is_empty() && !super::egress::can_dispatch(self, pod, node) {
            return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden", "the target node lacks the required egress gateway"));
        }
        super::isolation::assignment(self, ns, pod)?;
        super::controllers::scheduler::check_assignment_capacity(self, pod, sub == Some("binding"))
            .map_err(|reason| ApiError::new(StatusCode::FORBIDDEN, "Forbidden", reason))?;
        csi::prepare_volume_assignment(self, ns, pod, !dry_run)
    }

    /// `pods/binding`: what an external scheduler posts.
    async fn bind(self: &Arc<Self>, rt: &ResourceType, ns: &str, name: &str, req: &Req) -> Result<Response<Body>, ApiError> {
        use super::controllers::util::{is_deleting, s};

        let binding_type = ResourceType { kind: "Binding".into(), ..rt.clone() };
        let attrs = admission::Attributes {
            rt: &binding_type, operation: "CREATE", namespace: ns, name, sub: Some("binding"),
            old: None, dry_run: req.dry_run(), user: req.user.as_ref(),
        };
        let mut binding = parse_body(req)?;
        normalize_binding(&mut binding)?;
        let binding = admission::admit(self, &attrs, binding).await?;
        if [super::egress::ROUTE, super::egress::ENDPOINT, super::egress::BINDING].iter().any(|key| binding["metadata"]["annotations"].get(*key).is_some()) {
            return Err(ApiError::bad_request("a binding cannot change restricted egress"));
        }
        let binding_name = s(&binding, "/metadata/name");
        let binding_namespace = s(&binding, "/metadata/namespace");
        if binding_name != name {
            return Err(ApiError::bad_request("name in URL does not match name in Binding object"));
        }
        if !binding_namespace.is_empty() && binding_namespace != ns {
            return Err(ApiError::bad_request("binding namespace does not match the requested pod"));
        }
        let node = s(&binding, "/target/name");
        if node.is_empty() {
            return Err(ApiError::bad_request("binding target name is required"));
        }
        if !binding["target"].get("kind").is_none_or(|kind| kind.is_null() || kind == "" || kind == "Node") {
            return Err(ApiError::bad_request("binding target kind must be Node"));
        }
        let annotations = binding.pointer("/metadata/annotations").and_then(Value::as_object);
        if let Some(stamp) = super::microvm_shared::POD_STAMPS.into_iter().chain(super::microvm_shared::RUN_KEYS)
            .find(|key| annotations.is_some_and(|map| map.contains_key(*key))) {
            return Err(ApiError::invalid_fields(&binding_type, name, &[
                format!("metadata.annotations[{stamp}]: Forbidden: field is immutable"),
            ]));
        }
        let uid = s(&binding, "/metadata/uid");
        let requested_rv = s(&binding, "/metadata/resourceVersion");
        let key = key_for(rt, Some(ns), name);
        let conflict = |message: &str| ApiError::new(StatusCode::CONFLICT, "Conflict", format!("pod {name}: {message}"));
        for _ in 0..8 {
            let mut pod = self_get(self, &key, rt, name)?;
            if (!uid.is_empty() && uid != s(&pod, "/metadata/uid"))
                || (!requested_rv.is_empty() && requested_rv != s(&pod, "/metadata/resourceVersion"))
            {
                return Err(conflict("binding precondition failed"));
            }
            if is_deleting(&pod) {
                return Err(conflict("pod is being deleted"));
            }
            if !s(&pod, "/spec/nodeName").is_empty() {
                return Err(conflict("pod is already assigned to a node"));
            }
            if !pod_scheduling_gates(&pod).is_empty() {
                return Err(conflict("pod has scheduling gates"));
            }
            super::controllers::dra::validate_external_binding(&pod)
                .map_err(|error| ApiError::invalid(rt, name, error))?;
            let expected = resource_version(&pod);
            pod["spec"]["nodeName"] = json!(node);
            if let Some(annotations) = annotations.filter(|map| !map.is_empty()) {
                patch::merge_patch(&mut pod["metadata"]["annotations"], &Value::Object(annotations.clone()));
            }
            // Serialize external bindings with pinned creates and scheduler commits.
            let _placement = self.isolation_write.lock().await;
            self.finish_volume_assignment(rt, ns, None, &mut pod, Some("binding"), req.dry_run())?;
            mark_pod_scheduled(&mut pod);
            if !req.dry_run() {
                match self.commit_http_update(rt, key.clone(), pod, expected, None).await {
                    Ok(_) => {}
                    // Recheck the pod and its UID if another writer changed it.
                    Err(StoreError::Conflict) if requested_rv.is_empty() => continue,
                    Err(e) => return Err(ApiError::from_store(e, rt, name)),
                }
            }
            return Ok(json_response(StatusCode::CREATED, &json!({"kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Success", "code": 201})));
        }
        Err(ApiError::from_store(StoreError::Conflict, rt, name))
    }

    /// Custom resources as the requested version (CRD conversion).
    pub(super) async fn served_as(&self, rt: &ResourceType, objects: Vec<Value>) -> Result<Vec<Value>, ApiError> {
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

    pub(super) async fn convert_for_admission(&self, rt: &ResourceType, mut object: Value) -> Result<Value, ApiError> {
        if !rt.custom {
            object = serve_builtin(rt, self.event_api_version(rt, object));
            object["apiVersion"] = json!(rt.api_version());
            return Ok(object);
        }
        Ok(self.served_as(rt, vec![object]).await?.remove(0))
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
        if dra_api::versioned(rt) {
            return Ok(dra_api::canonical(rt, obj));
        }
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
        let get = || self.get_logical_object(&key).ok_or_else(|| ApiError::from_store(StoreError::NotFound, rt, name));
        let obj = if let Some(actor) = req.user.as_ref().filter(|user| super::node_authz::node_name(user).is_some()
            || !user.is_master() && ns.is_some_and(|ns| self.store.isolated(Some(ns))))
            && self.authz.mode == super::rbac::Mode::Rbac
        {
            let attrs = super::rbac::attributes_of(req.method.as_str(), &req.path, &req.query);
            let mut selected = None;
            for _ in 0..5 {
                let revision = self.store.current_rv();
                let allow = super::authn::authorization_decision(self, actor, &attrs);
                let result = get();
                if revision == self.store.current_rv() {
                    if !allow.allowed {
                        return Err(super::authn::forbidden(actor, &attrs));
                    }
                    selected = Some(result);
                    break;
                }
            }
            selected.ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", "authorized read could not obtain a stable store view"))??
        } else {
            get()?
        };
        let obj = project_claim(rt, self.served_as(rt, vec![obj]).await?.remove(0));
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
        let mut obj = parse_resource_body(req, rt, None)?;
        self.strict_fields(rt, req, &obj, false)?;
        let generated = meta(&obj).get("name").and_then(Value::as_str).unwrap_or_default().is_empty();
        let incoming = obj.pointer("/metadata/managedFields").cloned();
        let mut allocation = self.service_allocation(req.dry_run());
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
        let (mut obj, submitted) = self.admit_write_tracked(&attrs, obj, &mut allocation).await?;
        obj = self.finalize_admitted_pvc(rt, None, None, obj)?;
        prepare_volume_create(rt, &mut obj)?;
        super::isolation::protect_node(rt, None, &obj)?;
        self.check_rbac_escalation(rt, ns, &obj, req)?;
        finish_pod_create(rt, &name, &mut obj)?;
        self.track_fields(rt, None, &mut obj, ManagedWrite { submitted, incoming }, req, None);
        if is_persistent_volume_claim(rt) {
            super::controllers::csi::restore_claim_reservations("", &mut obj);
        }
        let keys = super::controllers::csi::publication_keys(&rt.group, &rt.plural);
        super::controllers::csi::restore_publication_annotations(keys, None, &mut obj);
        self.finish_volume_assignment(rt, ns.unwrap_or_default(), None, &mut obj, None, req.dry_run())?;
        if req.dry_run() {
            return Ok(json_response(StatusCode::CREATED, &dry_run_object(rt, None, obj)));
        }
        let mut obj = self.to_storage(rt, obj).await?;
        let _service_ips = self.lock_service_ips(rt, &obj, None).await?;
        let mut attempt = 0;
        loop {
            let name = name_of(&obj);
            super::node_authz::restrict_lease(req.user.as_ref(), rt, "create", ns.unwrap_or_default(), &name)?;
            let key = key_for(rt, ns, &name);
            let committed = self.commit_http_create(key, obj.clone(), precondition.clone(), None).await;
            match committed {
                Ok(stored) => {
                    self.after_create(rt, &stored).map_err(|e| ApiError::from_store(e, rt, &name))?;
                    let stored = project_claim(rt, self.served_as(rt, vec![stored]).await?.remove(0));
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
        let obj = parse_resource_body(req, rt, sub)?;
        self.strict_fields(rt, req, &obj, false)?;
        let key = key_for(rt, ns, name);
        let claim = is_dra_claim(rt);
        let requested = meta(&obj)
            .get("resourceVersion")
            .and_then(Value::as_str)
            .filter(|s| !claim && !s.is_empty())
            .map(|s| s.parse::<u64>().map_err(|_| ApiError::bad_request("invalid resourceVersion")))
            .transpose()?;
        let uid = meta(&obj).get("uid").and_then(Value::as_str).filter(|uid| !uid.is_empty());
        let publication_keys = super::controllers::csi::publication_keys(&rt.group, &rt.plural);
        let fenced_storage = is_persistent_volume_claim(rt) || !publication_keys.is_empty();
        let protected = is_pod_spec_preserving_subresource(rt, sub);
        // The upstream Node status strategy accepts version zero. Still fence
        // the stored spec and identity used to prepare each update attempt.
        let node_status = rt.group.is_empty() && rt.plural == "nodes" && sub == Some("status");
        let allow_zero_rv = protected || fenced_storage || is_service(rt) || node_status;
        let fenced = allow_zero_rv || dra_api::versioned(rt) || is_pods(rt) || super::certificates::is_csr(rt);
        if is_device_taint_rule(rt) && requested.is_none_or(|rv| rv == 0) {
            return Err(ApiError::invalid(rt, name, "metadata.resourceVersion: must be specified for an update"));
        }
        let requested = requested.filter(|rv| *rv != 0 || !allow_zero_rv);
        let incoming = obj.pointer("/metadata/managedFields").cloned();
        for _ in 0..8 {
            let (key, old, peer) = self.observe_api_object(key.clone())
                .map_err(|e| ApiError::from_store(e, rt, name))?
                .ok_or_else(|| ApiError::from_store(StoreError::NotFound, rt, name))?;
            if allow_zero_rv && uid.is_some_and(|uid| meta(&old).get("uid").and_then(Value::as_str) != Some(uid)) {
                return Err(ApiError::from_store(StoreError::Conflict, rt, name));
            }
            let expected = if fenced {
                // Fence the old state used to prepare the write, including
                // Service allocations preserved by a status PUT.
                let observed = resource_version(&old);
                if requested.is_some() && requested != observed {
                    return Err(ApiError::from_store(StoreError::Conflict, rt, name));
                }
                observed
            } else {
                requested.or_else(|| {
                    (is_crd(rt) || peer.is_some()).then(|| resource_version(&old)).flatten()
                })
            };
            if peer.is_some() && expected != resource_version(&old) {
                return Err(ApiError::from_store(StoreError::Conflict, rt, name));
            }
            let old = self.served_as(rt, vec![old]).await?.remove(0);
            let mut allocation = self.service_allocation(req.dry_run());
            let prepared = self.prepare_update_with_peer(rt, &old, obj.clone(), sub, name, peer)?;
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
            let (new, submitted) = self.admit_write_tracked(&attrs, new, &mut allocation).await?;
            self.authorize_dra_status(&attrs, req, &new)?;
            self.authorize_csr_update(&attrs, &new)?;
            let mut new = self.finalize_admitted_pvc(rt, Some(&old), sub, new)?;
            super::node_authz::restrict_update(req.user.as_ref(), rt, &old, &mut new, sub)?;
            let expected = req.user.as_ref().and_then(super::node_authz::node_name).and_then(|_| resource_version(&old)).or(expected);
            keep_claim_volume_uid(rt, &mut new, claim_volume_uid(rt, &old))?;
            let expected = validate_volume_update(rt, &old, &new, name, expected)?;
            super::isolation::protect_node(rt, Some(&old), &new)?;
            self.check_rbac_escalation(rt, ns, &new, req)?;
            finish_pod_update(rt, name, &old, &mut new, None)?;
            if is_persistent_volume_claim(rt) {
                finish_claim_update(rt, &old, &mut new, super::controllers::csi::reservation_annotation(&old))?;
            }
            validate_csi_publication_identity(rt, &old, &new)?;
            super::controllers::csi::restore_publication_annotations(publication_keys, old.pointer("/metadata/annotations"), &mut new);
            self.finish_volume_assignment(rt, ns.unwrap_or_default(), Some(&old), &mut new, sub, req.dry_run())?;
            self.track_fields(rt, Some(&old), &mut new, ManagedWrite { submitted, incoming: incoming.clone() }, req, sub);
            if req.dry_run() {
                self.validate_cleanup_update(&key, &old, &new).map_err(|e| ApiError::from_store(e, rt, name))?;
                return Ok(json_response(StatusCode::OK, &dry_run_object(rt, sub, new)));
            }
            if sub == Some("approval") && requested.is_some() && super::controllers::util::condition_true(&obj, "Approved") {
                self.issue_approved_client(&attrs, &mut new).await?;
            }
            let new = self.to_storage(rt, new).await?;
            let _service_ips = self.lock_service_ips(rt, &new, Some(&old)).await?;
            let _resize = self.lock_resize_quota(rt, sub, &old, &new).await?;
            let storage_rt = self.event_storage_type(rt, &key);
            let new = self.event_api_version(&storage_rt, new);
            match self.commit_http_update(&storage_rt, key, new, expected, prepared.peer.as_ref()).await {
                Ok(stored) => {
                    let stored = self.event_api_version(rt, stored);
                    let stored = project_claim(rt, self.served_as(rt, vec![stored]).await?.remove(0));
                    return Ok(json_response(StatusCode::OK, &stored));
                }
                Err(StoreError::Conflict) if fenced && requested.is_none() => continue,
                Err(e) => return Err(ApiError::from_store(e, rt, name)),
            }
        }
        Err(ApiError::from_store(StoreError::Conflict, rt, name))
    }

    async fn patch(
        self: &Arc<Self>,
        rt: &ResourceType,
        ns: Option<&str>,
        name: &str,
        sub: Option<&str>,
        req: &Req,
    ) -> Result<Response<Body>, ApiError> {
        let ct = patch_media_type(&req.content_type);
        let is_apply = ct == "application/apply-patch+yaml" || ct == "application/apply-patch+cbor";
        let yaml = patch_uses_yaml(ct);
        let invalid_patch = |e| ApiError::bad_request(format!("invalid patch: {e}"));
        let (json_patch, mut body): (_, Value) = if ct == "application/json-patch+json" {
            (Some(JsonPatch::decode(&req.body, rt, sub).map_err(invalid_patch)?), Value::Null)
        } else if yaml {
            (None, serde_yaml::from_slice(&req.body).map_err(|e| ApiError::bad_request(format!("invalid patch: {e}")))?)
        } else if ct == "application/strategic-merge-patch+json" {
            (None, quantity_json::strategic_body(&req.body, rt, sub).map_err(invalid_patch)?)
        } else {
            let bytes = if ct == "application/merge-patch+json" {
                quantity_json::resource_body(&req.body, rt, sub).map_err(invalid_patch)?
            } else {
                std::borrow::Cow::Borrowed(req.body.as_ref())
            };
            (None, serde_json::from_slice(&bytes).map_err(invalid_patch)?)
        };
        // Capture the submitted patch before applying quantity normalization.
        if let Some(audit) = &req.audit {
            if yaml {
                audit.patch(&body);
            } else {
                audit.json_patch(&req.body);
            }
        }
        if is_apply {
            quantity_json::apply_resource_numbers(rt, sub, &mut body);
            if is_pods(rt) && sub.is_none() {
                defaults::normalize_pod_affinity_values(&mut body);
            }
            self.strict_fields(rt, req, &body, true)?;
        }
        let key = key_for(rt, ns, name);
        let claim = is_dra_claim(rt);
        let explicit_rv = if claim { None } else { resource_version(&body) };

        for _ in 0..8 {
            let Some((storage_key, old, peer)) = self.observe_api_object(key.clone())
                .map_err(|e| ApiError::from_store(e, rt, name))? else {
                if is_apply && sub.is_none() {
                    // Server-side apply creates missing objects.
                    let precondition = self.crd_create_precondition(rt)?;
                    let (mut obj, entries) = self.apply_config(rt, None, &body, req, sub)?;
                    quantity_json::normalize_resource(rt, sub, &mut obj);
                    if name_of(&obj).is_empty() {
                        obj["metadata"]["name"] = json!(name);
                    } else if name_of(&obj) != name {
                        return Err(ApiError::bad_request("the object name must match the URL"));
                    }
                    let mut allocation = self.service_allocation(req.dry_run());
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
                    let entries = if rt.group == super::controllers::dra::GROUP {
                        set_managed_fields(&mut obj, entries);
                        None
                    } else {
                        Some(entries)
                    };
                    let mut obj = self.admit_write(&attrs, obj, &mut allocation).await?;
                    obj = self.finalize_admitted_pvc(rt, None, None, obj)?;
                    prepare_volume_create(rt, &mut obj)?;
                    super::isolation::protect_node(rt, None, &obj)?;
                    self.check_rbac_escalation(rt, ns, &obj, req)?;
                    finish_pod_create(rt, name, &mut obj)?;
                    if let Some(entries) = entries {
                        set_managed_fields(&mut obj, entries);
                    }
                    if is_persistent_volume_claim(rt) {
                        super::controllers::csi::restore_claim_reservations("", &mut obj);
                    }
                    let keys = super::controllers::csi::publication_keys(&rt.group, &rt.plural);
                    super::controllers::csi::restore_publication_annotations(keys, None, &mut obj);
                    self.finish_volume_assignment(rt, ns.unwrap_or_default(), None, &mut obj, None, req.dry_run())?;
                    if req.dry_run() {
                        return Ok(json_response(StatusCode::CREATED, &dry_run_object(rt, None, obj)));
                    }
                    let obj = self.to_storage(rt, obj).await?;
                    let _service_ips = self.lock_service_ips(rt, &obj, None).await?;
                    let stored = self
                        .commit_http_create(key.clone(), obj, precondition, None)
                        .await
                        .map_err(|e| ApiError::from_store(e, rt, name))?;
                    self.after_create(rt, &stored).map_err(|e| ApiError::from_store(e, rt, name))?;
                    let stored = project_claim(rt, self.served_as(rt, vec![stored]).await?.remove(0));
                    return Ok(json_response(StatusCode::CREATED, &stored));
                }
                return Err(ApiError::from_store(StoreError::NotFound, rt, name));
            };
            let stored_rv = resource_version(&old);
            let explicit_rv = explicit_rv.filter(|rv| *rv != 0 || !is_pod_spec_preserving_subresource(rt, sub));
            if (is_pods(rt) || is_service(rt) || super::certificates::is_csr(rt) || peer.is_some())
                && explicit_rv.is_some() && explicit_rv != stored_rv
            {
                return Err(ApiError::from_store(StoreError::Conflict, rt, name));
            }
            let old = self.served_as(rt, vec![old]).await?.remove(0);
            // JSON Patch tests see the read projection. Status writes still
            // use the exact stored PVC spec as their commit base.
            let mut claimed = project_claim(rt, old.clone());
            if is_apply {
                quantity_json::normalize_resource(rt, sub, &mut claimed);
            }
            let mut target = claimed.clone();
            let mut applied: Option<Vec<super::managed::Entry>> = None;
            match ct {
                "application/json-patch+json" => json_patch.as_ref().unwrap().apply(&mut target)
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
                    let (merged, entries) = self.apply_config(rt, Some(&claimed), &body, req, sub)?;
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
            if json_patch.is_none() {
                quantity_json::normalize_resource(rt, sub, &mut target);
            }
            if is_pods(rt) && sub == Some("resize") {
                let uid = meta(&target).get("uid").and_then(Value::as_str).filter(|uid| !uid.is_empty());
                if uid.is_some_and(|uid| meta(&old).get("uid").and_then(Value::as_str) != Some(uid)) {
                    return Err(ApiError::from_store(StoreError::Conflict, rt, name));
                }
                pod_subresource_version(rt, sub, name, &old, resource_version(&target))?;
            }
            let prior = if sub == Some("status") && is_persistent_volume_claim(rt) { &old } else { &claimed };
            let approving = sub == Some("approval") && explicit_rv.is_some() && super::controllers::util::condition_true(&target, "Approved");
            let incoming = target.pointer("/metadata/managedFields").cloned().filter(|m| Some(m) != prior.pointer("/metadata/managedFields"));
            let mut allocation = self.service_allocation(req.dry_run());
            let prepared = self.prepare_update_with_peer(rt, prior, target, sub, name, peer)?;
            let mut new = prepared.object;
            // DRA apply sends the managed fields calculated by apply
            // through admission with the candidate object.
            let dra_apply = is_apply && rt.group == super::controllers::dra::GROUP;
            if dra_apply && let Some(entries) = applied.take() {
                set_managed_fields(&mut new, entries);
            }
            let attrs = admission::Attributes {
                rt,
                operation: "UPDATE",
                namespace: ns.unwrap_or_default(),
                name,
                sub,
                old: Some(prior),
                dry_run: req.dry_run(),
                user: req.user.as_ref(),
            };
            let (new, submitted) = self.admit_write_tracked(&attrs, new, &mut allocation).await?;
            self.authorize_dra_status(&attrs, req, &new)?;
            self.authorize_csr_update(&attrs, &new)?;
            let mut new = self.finalize_admitted_pvc(rt, Some(prior), sub, new)?;
            super::node_authz::restrict_update(req.user.as_ref(), rt, &old, &mut new, sub)?;
            keep_claim_volume_uid(rt, &mut new, claim_volume_uid(rt, &old))?;
            let expected = validate_volume_update(rt, &old, &new, name, explicit_rv.or(stored_rv))?;
            super::isolation::protect_node(rt, Some(&old), &new)?;
            self.check_rbac_escalation(rt, ns, &new, req)?;
            finish_pod_update(rt, name, &old, &mut new, None)?;
            if is_persistent_volume_claim(rt) {
                finish_claim_update(rt, &old, &mut new, super::controllers::csi::reservation_annotation(&old))?;
            }
            validate_csi_publication_identity(rt, &old, &new)?;
            let keys = super::controllers::csi::publication_keys(&rt.group, &rt.plural);
            super::controllers::csi::restore_publication_annotations(keys, old.pointer("/metadata/annotations"), &mut new);
            self.finish_volume_assignment(rt, ns.unwrap_or_default(), Some(&old), &mut new, sub, req.dry_run())?;
            match applied {
                Some(entries) => set_managed_fields(&mut new, entries),
                None if !dra_apply => self.track_fields(rt, Some(prior), &mut new, ManagedWrite { submitted, incoming }, req, sub),
                None => {}
            }
            if req.dry_run() {
                self.validate_cleanup_update(&storage_key, &old, &new).map_err(|e| ApiError::from_store(e, rt, name))?;
                return Ok(json_response(StatusCode::OK, &dry_run_object(rt, sub, new)));
            }
            if approving {
                self.issue_approved_client(&attrs, &mut new).await?;
            }
            let new = self.to_storage(rt, new).await?;
            let _service_ips = self.lock_service_ips(rt, &new, Some(&old)).await?;
            let _resize = self.lock_resize_quota(rt, sub, &old, &new).await?;
            let storage_rt = self.event_storage_type(rt, &storage_key);
            let new = self.event_api_version(&storage_rt, new);
            match self
                .commit_http_update(&storage_rt, storage_key, new, expected, prepared.peer.as_ref())
                .await
            {
                Ok(stored) => {
                    let stored = self.event_api_version(rt, stored);
                    let stored = project_claim(rt, self.served_as(rt, vec![stored]).await?.remove(0));
                    return Ok(json_response(StatusCode::OK, &stored));
                }
                // Lost a race with another writer: re-read and re-apply.
                Err(StoreError::Conflict) if explicit_rv.is_none() => continue,
                Err(e) => return Err(ApiError::from_store(e, rt, name)),
            }
        }
        Err(ApiError::from_store(StoreError::Conflict, rt, name))
    }

    /// Synchronous node callbacks retry when a bind or admission is in flight.
    pub(super) fn try_lock_pod_placement(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        self.isolation_write.try_lock().ok()
    }

    /// Webhook validation can race another Pod consuming the same quota.
    /// Serialize only the final check and commit with creation and binding.
    async fn lock_resize_quota(
        &self, rt: &ResourceType, sub: Option<&str>, old: &Value, pod: &Value,
    ) -> Result<Option<tokio::sync::MutexGuard<'_, ()>>, ApiError> {
        if !is_pods(rt) || sub != Some("resize") {
            return Ok(None);
        }
        let lock = self.isolation_write.lock().await;
        let ns = super::controllers::util::s(old, "/metadata/namespace");
        let key = key_for(rt, Some(ns), &name_of(old));
        // The fenced update must retry on a new version before checking its delta.
        if self.store.resource_version_of(&key) == resource_version(old)
            && let Some(message) = super::quota::resize_exceeded(&self.store, ns, old, pod)
        {
            return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden", message));
        }
        Ok(Some(lock))
    }

    fn pod_namespace_revision(&self, key: &ObjectKey, pod: &Value) -> Result<Option<(ObjectKey, u64)>, StoreError> {
        // Admission ran before acquiring isolation_write. Another create or
        // binding may since have consumed this quota or node's last slot.
        if super::quota::exceeded(&self.store, "", "pods", &key.namespace, pod).is_some()
            || super::controllers::scheduler::check_assignment(self, pod).is_err()
        {
            return Err(StoreError::Conflict);
        }
        let namespace_key = ObjectKey::new("", "namespaces", "", &key.namespace);
        let namespace = self.store.get(&namespace_key).ok_or(StoreError::Conflict)?;
        let runtime_class = self.pod_runtime_class(pod).map_err(|_| StoreError::Conflict)?;
        super::microvm_shared::for_pod(pod, runtime_class.as_ref(), Some(&namespace)).map_err(|_| StoreError::Conflict)?;
        let baseline = self.baseline_for(&key.namespace);
        if (super::isolation::isolated(&namespace) != super::isolation::owned(pod))
            || (super::isolation::isolated(&namespace) && !super::isolation::same_owner(&namespace, pod))
            || (super::podsecurity::untrusted(Some(&namespace)) && !super::podsecurity::requires_guard(pod))
            || super::podsecurity::enforcement(Some(&namespace), baseline).check(pod).is_some()
        {
            return Err(StoreError::Conflict);
        }
        Ok(Some((namespace_key, resource_version(&namespace).ok_or(StoreError::Conflict)?)))
    }

    /// A slow webhook or controller must not publish an old RoleBinding,
    /// Secret or network grant into a newly created namespace of the same name.
    fn isolated_create_revision(&self, key: &ObjectKey, obj: &Value) -> Result<(ObjectKey, u64), StoreError> {
        let ns_key = ObjectKey::new("", "namespaces", "", &key.namespace);
        let ns = self.store.get(&ns_key).ok_or(StoreError::Conflict)?;
        if !super::isolation::isolated(&ns) || !super::isolation::same_owner(&ns, obj) || super::controllers::util::is_deleting(&ns) {
            return Err(StoreError::Conflict);
        }
        Ok((ns_key, resource_version(&ns).ok_or(StoreError::Conflict)?))
    }

    fn changes_namespace_isolation(&self, key: &ObjectKey, new: &Value) -> bool {
        key.group.is_empty() && key.resource == "namespaces" && super::podsecurity::untrusted(Some(new))
    }

    fn verify_namespace_isolation(&self, key: &ObjectKey) -> Result<(), StoreError> {
        if !self.store.get(key).is_some_and(|old| super::podsecurity::untrusted(Some(&old)))
            && self.namespace_has_unguarded_workloads(&key.name)
        {
            return Err(StoreError::Conflict);
        }
        Ok(())
    }

    fn namespace_has_unguarded_workloads(&self, name: &str) -> bool {
        self.store.list("", "pods", Some(name)).0.iter().any(|pod|
            !super::controllers::util::is_terminal(pod) && !super::podsecurity::requires_guard(pod))
    }

    async fn commit_http_create(
        &self,
        mut key: ObjectKey,
        mut obj: Value,
        precondition: Option<(ObjectKey, u64)>,
        term: Option<u64>,
    ) -> Result<Value, StoreError> {
        let _isolation;
        let precondition = if key.group.is_empty() && key.resource == "pods" {
            _isolation = self.isolation_write.lock().await;
            self.pod_namespace_revision(&key, &obj)?
        } else if !key.namespace.is_empty() && super::isolation::owned(&obj) && precondition.is_none() {
            Some(self.isolated_create_revision(&key, &obj)?)
        } else {
            precondition
        };
        let group = Self::event_create_storage(&mut key, &mut obj);
        let absent = event_peer(&key);
        let mut mutation = Mutation::new(MutationKind::Create, key.clone(), Some(obj), None)?;
        mutation.precondition = precondition;
        mutation.absent = absent.clone();
        mutation.term = term;
        let result = if let Some(backend) = &self.etcd {
            backend.write(mutation).await
        } else {
            self.store.commit_mutation(mutation)
        };
        let stored = result.map_err(|error| self.map_event_create_conflict(error, absent.as_ref()))?;
        self.finish_create(stored, group.as_deref(), absent, term)
    }

    fn finish_create(&self, stored: Value, group: Option<&str>, absent: Option<ObjectKey>, term: Option<u64>) -> Result<Value, StoreError> {
        if let Some(group) = group {
            let view = absent.map(EventPeerView::absent);
            self.mirror_event_in_term("", &stored, view.as_ref(), term).map_err(event_followup_error)?;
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
        super::node_authz::restrict_lease(req.user.as_ref(), rt, "delete", ns.unwrap_or_default(), name)?;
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
        let requested_revision = opts
            .pointer("/preconditions/resourceVersion")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok());
        let observed = resource_version(&old);
        if requested_revision.is_some() && requested_revision != observed {
            return Err(ApiError::from_store(StoreError::Conflict, rt, name));
        }
        // Admission can run while another request replaces the object.
        // Commit only against the object whose UID and contents were checked.
        let expected = requested_revision.or(observed);
        let dry_run = req.dry_run() || opts.get("dryRun").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
        let presented = dra_api::versioned(rt).then(|| dra_api::serve_as(rt, old.clone()));
        let admitted = presented.as_ref().unwrap_or(&old);
        let attrs = admission::Attributes {
            rt,
            operation: "DELETE",
            namespace: ns.unwrap_or_default(),
            name,
            sub: None,
            old: Some(admitted),
            dry_run,
            user: req.user.as_ref(),
        };
        admission::admit(self, &attrs, admitted.clone()).await?;
        let _service_ips = if is_default_service_cidr(rt, name) { Some(self.service_write.lock().await) } else { None };
        self.check_default_service_cidr_delete(rt, name)?;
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
            return Ok(json_response(StatusCode::OK, admitted));
        }
        let policy = opts.get("propagationPolicy").and_then(Value::as_str).or(req.q("propagationPolicy"));
        let legacy_orphan = opts.get("orphanDependents").and_then(Value::as_bool)
            .or_else(|| req.q("orphanDependents").and_then(|v| v.parse().ok()));
        // Core v1 retains the historical ReplicationController default.
        // Explicit delete options and an existing foreground hold take precedence.
        let orphan = policy == Some("Orphan") || legacy_orphan == Some(true)
            || (policy.is_none() && legacy_orphan.is_none()
                && rt.group.is_empty() && rt.version == "v1" && rt.plural == "replicationcontrollers"
                && !super::controllers::local_volume::has_finalizer(&old, "foregroundDeletion"));
        // Foreground: the object stays, marked, until the garbage collector
        // has deleted its blocking dependents. Orphan: until it has dropped
        // the dependents' references (also of ones created meanwhile).
        let finalizer = if policy == Some("Foreground") { Some("foregroundDeletion") } else if orphan { Some("orphan") } else { None };
        let storage_rt = self.event_storage_type(rt, &key);
        let mut old = self.event_api_version(&storage_rt, old);
        use super::controllers::util::is_deleting;
        let deleting = is_deleting(&old);
        let deleting_peer = view.as_ref().and_then(|view| view.same.as_ref()).filter(|peer| is_deleting(peer));
        let deleting_event = view.is_some() && (deleting || deleting_peer.is_some());
        if deleting_event {
            old = self.confirm_unchanged_event(&key, old, view.as_ref())
                .map_err(|e| ApiError::from_store(e, rt, name))?;
            if let Some(peer) = deleting_peer.filter(|peer| !deleting && has_finalizers(peer)) {
                // Only the peer has recorded deletion. Leave its finalizers
                // for GC and Event reconciliation.
                copy_event_deletion_meta(peer, old["metadata"].as_object_mut().unwrap());
                events::carry_deletion_propagation(peer, resource_version(&old), &mut old);
                return Ok(json_response(StatusCode::OK, &self.event_api_version(rt, old)));
            }
        }
        // A retry can finish a pending delete or synchronize its mirror, but
        // the first deletion's propagation cannot be changed by either API.
        if let (Some(finalizer), false) = (finalizer, is_pods(rt) || deleting_event) {
            if deleting {
                return Ok(json_response(StatusCode::OK, &self.delete_response_object(rt, old)));
            }
            let mut marked = old.clone();
            self.adopt_storage_protection(&key, &mut marked);
            if !meta(&marked).contains_key("deletionTimestamp") {
                marked["metadata"]["deletionTimestamp"] = json!(now_rfc3339());
                marked["metadata"]["deletionGracePeriodSeconds"] = json!(0);
            }
            let mut finalizers = meta(&marked).get("finalizers").and_then(Value::as_array).cloned().unwrap_or_default();
            if !finalizers.iter().any(|f| f == finalizer) {
                finalizers.push(json!(finalizer));
            }
            marked["metadata"]["finalizers"] = json!(finalizers);
            let fence = view
                .as_ref()
                .map(|view| self.fence_from_view(view))
                .transpose()
                .map_err(|e| ApiError::from_store(e, rt, name))?;
            let stored = self
                .mark_for_deletion(&key, marked, expected, None, fence.as_ref())
                .map_err(|e| ApiError::from_store(e, rt, name))?;
            return Ok(json_response(StatusCode::OK, &self.delete_response_object(rt, stored)));
        }
        let grace = opts
            .get("gracePeriodSeconds")
            .and_then(Value::as_i64)
            .or_else(|| req.q("gracePeriodSeconds").and_then(|g| g.parse().ok()));
        if orphan && !deleting_event {
            self.orphan_dependents(&old);
        }
        let result = if is_pods(rt) && requested_revision.is_none() {
            self.delete_pod_with_retry(rt, &key, old, grace, req).await?
        } else {
            self.delete_object_observed(&storage_rt, &key, old, expected, grace, None, view.as_ref())
                .map_err(|e| ApiError::from_store(e, rt, name))?
        };
        Ok(json_response(StatusCode::OK, &self.delete_response_object(rt, result)))
    }

    /// Pod status and scheduling can change between admission and the delete.
    /// Recheck admission on the new revision while keeping the original UID.
    async fn delete_pod_with_retry(
        self: &Arc<Self>, rt: &ResourceType, key: &ObjectKey, mut old: Value, grace: Option<i64>, req: &Req,
    ) -> Result<Value, ApiError> {
        let uid = meta(&old).get("uid").cloned();
        for attempt in 1..=8 {
            let observed = resource_version(&old);
            match self.delete_object_grace(rt, key, old, observed, grace, None) {
                Err(StoreError::Conflict) if attempt < 8 => {}
                result => return result.map_err(|e| ApiError::from_store(e, rt, &key.name)),
            }
            old = self.store.get(key).ok_or_else(|| ApiError::from_store(StoreError::NotFound, rt, &key.name))?;
            if meta(&old).get("uid") != uid.as_ref() {
                break;
            }
            let attrs = admission::Attributes {
                rt, operation: "DELETE", namespace: &key.namespace, name: &key.name, sub: None,
                old: Some(&old), dry_run: false, user: req.user.as_ref(),
            };
            admission::admit(self, &attrs, old.clone()).await?;
        }
        Err(ApiError::from_store(StoreError::Conflict, rt, &key.name))
    }

    fn delete_response_object(&self, rt: &ResourceType, object: Value) -> Value {
        if dra_api::versioned(rt) { dra_api::serve_as(rt, object) } else { self.event_api_version(rt, object) }
    }

    async fn delete_collection(self: &Arc<Self>, rt: &ResourceType, ns: Option<&str>, req: &Req) -> Result<Response<Body>, ApiError> {
        super::node_authz::restrict_lease(req.user.as_ref(), rt, "deletecollection", ns.unwrap_or_default(), "")?;
        let opts = if req.body.is_empty() { Value::Null } else { parse_body(req)? };
        let dry_run = req.dry_run() || opts.get("dryRun").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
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
        let items: Vec<_> = items.into_iter().filter(|o| labels.matches(o) && fields.matches(o)).collect();
        // Collection authorization covers the request, but admission rules can
        // depend on an individual object's name, namespace and old value.
        // Check the selected snapshots before taking the Service lock. Writes
        // below still compare the observed revision in case a webhook raced us.
        for obj in &items {
            let old = self.delete_response_object(rt, obj.clone());
            let attrs = admission::Attributes {
                rt,
                operation: "DELETE",
                namespace: meta(&old).get("namespace").and_then(Value::as_str).unwrap_or_default(),
                name: &name_of(&old),
                sub: None,
                old: Some(&old),
                dry_run,
                user: req.user.as_ref(),
            };
            admission::admit(self, &attrs, old.clone()).await?;
        }
        let _service_ips = if items.iter().any(|obj| is_default_service_cidr(rt, &name_of(obj))) {
            let lock = self.service_write.lock().await;
            self.check_default_service_cidr_delete(rt, "kubernetes")?;
            Some(lock)
        } else {
            None
        };
        let mut deleted = Vec::new();
        for obj in items {
            if dry_run {
                deleted.push(self.delete_response_object(rt, obj));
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
                Ok(item) => deleted.push(self.delete_response_object(rt, item)),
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

    fn check_default_service_cidr_delete(&self, rt: &ResourceType, name: &str) -> Result<(), ApiError> {
        if is_default_service_cidr(rt, name) {
            let ranges: Vec<super::ip::Cidr> = self.network.service_cidrs().iter()
                .map(|cidr| cidr.parse().expect("validated Service CIDR")).collect();
            let (services, _) = self.store.list("", "services", None);
            if services.iter().flat_map(super::ip::service_ips).any(|ip| ranges.iter().any(|range| range.contains(ip))) {
                return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden",
                    "the default ServiceCIDR cannot be deleted while it has allocated Service IPs"));
            }
        }
        Ok(())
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
        mut old: Value,
        mut expected: Option<u64>,
        grace: Option<i64>,
        mut precondition: Option<(ObjectKey, u64)>,
        peer: Option<&EventPeerView>,
    ) -> Result<Value, StoreError> {
        let mut marked_force = false;
        if is_pods(rt) {
            let node = super::controllers::util::s(&old, "/spec/nodeName");
            let grace = if node.is_empty() || super::controllers::util::is_terminal(&old) {
                0
            } else {
                match grace.or_else(|| old.pointer("/spec/terminationGracePeriodSeconds").and_then(Value::as_i64)) {
                    Some(seconds) if seconds < 0 => 1,
                    Some(seconds) => seconds,
                    None => 30,
                }
            };
            if let Some(marked) = self.graceful_pod_delete(key, &old, expected, node, grace, precondition.clone())? {
                return Ok(marked);
            }
            if grace == 0 && !node.is_empty()
                && meta(&old).get("deletionGracePeriodSeconds").and_then(Value::as_i64) != Some(0)
            {
                // Persist effective zero grace before removing the Pod. Agents
                // see the same intent whether they process the update or the deletion.
                old["metadata"]["deletionTimestamp"] = json!(now_rfc3339());
                old["metadata"]["deletionGracePeriodSeconds"] = json!(0);
                // The first write commits the deletion decision. After it
                // succeeds, finishing deletion no longer depends on the owner.
                old = self.store.mutate(MutationKind::Update, key.clone(), Some(old), expected, precondition.take())?;
                expected = resource_version(&old);
                marked_force = true;
            }
        }
        if rt.group.is_empty() && rt.plural == "namespaces" {
            return self.delete_namespace(key, old, expected);
        }
        self.adopt_storage_protection(key, &mut old);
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
            use super::controllers::util::is_deleting;
            let mut marked = old.clone();
            if let Some(peer) = &fence.same {
                if fence.peer_authoritative {
                    marked = events::convert(&key.group, peer.clone());
                }
                if is_deleting(&old) {
                    copy_event_deletion_meta(&old, marked["metadata"].as_object_mut().unwrap());
                    if fence.peer_authoritative && !is_deleting(peer) {
                        events::carry_deletion_propagation(&old, resource_version(peer), &mut marked);
                    }
                } else if is_deleting(peer) {
                    copy_event_deletion_meta(peer, marked["metadata"].as_object_mut().unwrap());
                    if !fence.peer_authoritative {
                        events::carry_deletion_propagation(peer, resource_version(&old), &mut marked);
                    }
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
            if super::controllers::util::is_deleting(&old) {
                return Ok(old);
            }
            let mut marked = old;
            marked["metadata"]["deletionTimestamp"] = json!(now_rfc3339());
            marked["metadata"]["deletionGracePeriodSeconds"] = json!(0);
            let stored = self.mark_for_deletion(key, marked, expected, precondition, None)?;
            use super::controllers::csi;
            // Unused attributes classes can complete deletion even when
            // the API listener is running without a controller worker.
            // The deletion is committed. Referenced or concurrently changed
            // classes retain protection for the normal controller retry.
            if key.group == csi::GROUP && key.resource == csi::ATTRIBUTES_CLASSES {
                let _ = csi::reconcile_class_version(self, &key.name, stored.clone());
            }
            return Ok(stored);
        }
        let gone = match self.store.mutate(MutationKind::Delete, key.clone(), None, expected, precondition) {
            Err(StoreError::NotFound) if marked_force => return Ok(old),
            result => result?,
        };
        self.after_delete(rt, &gone);
        Ok(gone)
    }

    fn adopt_storage_protection(&self, key: &ObjectKey, object: &mut Value) {
        use super::controllers::{csi, dra, local_volume, util};
        if key.group == csi::GROUP && key.resource == csi::ATTRIBUTES_CLASSES && !util::is_deleting(object) {
            csi::protect_attributes_class(object);
        }
        if self.integrations.enable_dra && key.group == dra::GROUP && key.resource == dra::CLAIMS && !util::is_deleting(object) {
            dra::protect_reserved_claim(object);
        }
        if key.group.is_empty() && !util::is_deleting(object) {
            // Persist protection in the same write that first marks an
            // older object deleting, even before the controller adopts it.
            match key.resource.as_str() {
                "persistentvolumes" => local_volume::default_finalizers(object),
                "persistentvolumeclaims" => local_volume::default_claim_protection(self, object),
                _ => {}
            }
        }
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
        use super::controllers::{csi, dra, local_volume, util};
        struct Cascade<'a> {
            active: &'a std::sync::Mutex<HashSet<String>>,
            name: &'a str,
        }
        impl Drop for Cascade<'_> {
            fn drop(&mut self) {
                self.active.lock().unwrap().remove(self.name);
            }
        }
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
        // Record the deletion before competing for the content cleanup lock.
        // The namespace controller resumes any cleanup deferred here.
        if !self.namespace_cleanup.lock().unwrap().insert(key.name.clone()) {
            return Ok(marked);
        }
        let _cascade = Cascade { active: &self.namespace_cleanup, name: &key.name };
        if self.store.resource_version_of(key) != resource_version(&marked) {
            return Ok(marked);
        }
        // The regular Pod delete path preserves grace periods and finalizers.
        // Keep the resources those Pods can still use until every Pod is gone.
        let pod_type = self.builtin("", "pods");
        let (pods, _) = self.store.list("", "pods", Some(&key.name));
        for pod in pods {
            let pod_key = ObjectKey::new("", "pods", &key.name, &name_of(&pod));
            let observed = resource_version(&pod);
            match self.delete_object(&pod_type, &pod_key, pod, observed) {
                Ok(_) | Err(StoreError::Conflict | StoreError::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        if self.store.has_resource_in_namespace("", "pods", &key.name) {
            const CONTENT_FAILURE: &str = "NamespaceDeletionContentFailure";
            let mut conditions = util::conditions_of(&marked);
            util::set_condition(&mut conditions, CONTENT_FAILURE, "False", "ContentDeleted",
                "All content successfully deleted, may be waiting on finalization");
            if let Some(fields) = conditions.iter_mut().find(|condition| condition["type"] == CONTENT_FAILURE)
                .and_then(Value::as_object_mut)
            {
                fields.remove("lastUpdateTime");
            }
            let conditions = json!(conditions);
            if marked.pointer("/status/conditions") != Some(&conditions) {
                let observed = resource_version(&marked);
                marked["status"]["conditions"] = conditions;
                marked = self.store.update(key.clone(), marked, observed)?;
            }
            return Ok(marked);
        }
        let services = self.builtin("", "services");
        let claims = self.builtin("", "persistentvolumeclaims");
        let mut protected = false;
        let mut dra_protected = false;
        let mut children = Vec::new();
        for (child, object) in self.store.objects_in_namespace(&key.name) {
            if child.group.is_empty() && child.resource == "persistentvolumeclaims" {
                // Use the ordinary DELETE path to adopt legacy claims.
                match self.delete_object(&claims, &child, object, None) {
                    Ok(claim) => protected |= has_finalizers(&claim),
                    Err(StoreError::NotFound) => {}
                    Err(error) => return Err(error),
                }
            } else if child.group.is_empty() && child.resource == "services" {
                // A load balancer can outlive its namespace's other contents.
                // Use the Service DELETE path so CCM observes the timestamp
                // and the allocation is kept until the last finalizer clears.
                let observed = resource_version(&object);
                match self.delete_object(&services, &child, object, observed) {
                    Ok(_) | Err(StoreError::NotFound) => {}
                    Err(error) => return Err(error),
                }
            } else {
                protected |= csi::protected_child(&child, &object, self.integrations.enable_csi);
                dra_protected |= self.integrations.enable_dra && dra::protected_child(&child, &object);
                children.push((child, object));
            }
        }
        let protection = if protected {
            Some(if self.integrations.enable_csi { csi::NAMESPACE_PROTECTION } else { local_volume::NAMESPACE_PROTECTION })
        } else if dra_protected {
            Some(dra::NAMESPACE_PROTECTION)
        } else {
            None
        };
        if let Some(finalizer) = protection {
            let mut finalizers = meta(&marked).get("finalizers").and_then(Value::as_array).cloned().unwrap_or_default();
            if !finalizers.iter().any(|entry| entry == finalizer) {
                finalizers.push(json!(finalizer));
                let expected = resource_version(&marked);
                marked["metadata"]["finalizers"] = json!(finalizers);
                marked = self.store.update(key.clone(), marked, expected)?;
            }
            return Ok(marked);
        }
        for (child, object) in children {
            if let Some(peer_key) = event_peer(&child) {
                let Some((storage, event, peer)) = self.observe_event_storage(child.clone(), peer_key)? else { continue };
                // Only visit the authoritative row of a mirrored Event. A
                // distinct UID at the same name has its own authoritative row.
                let observed = resource_version(&object);
                if storage != child || resource_version(&event) != observed {
                    continue;
                }
                let rt = self.builtin(&storage.group, "events");
                let event = events::convert(&storage.group, event);
                // As with other children, remaining rows keep the namespace
                // around for another sweep. A distinct peer can interrupt a
                // mirror update after the deletion mark has already committed.
                let _ = self.delete_object_observed(&rt, &storage, event, observed, None, None, Some(&peer));
            } else {
                let _ = self.store.delete(&child, resource_version(&object));
            }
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
        node: &str,
        grace: i64,
        precondition: Option<(ObjectKey, u64)>,
    ) -> Result<Option<Value>, StoreError> {
        if grace == 0 {
            return Ok(None);
        }
        let node_ready = self.store.get(&ObjectKey::new("", "nodes", "", node)).is_some_and(|n| {
            n.pointer("/status/conditions")
                .and_then(Value::as_array)
                .is_some_and(|cs| cs.iter().any(|c| c["type"] == "Ready" && c["status"] == "True"))
        });
        if !node_ready {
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
        if !meta(old).contains_key("deletionTimestamp")
            && let Some(generation) = meta(old).get("generation").and_then(Value::as_i64).filter(|&generation| generation > 0)
        {
            marked["metadata"]["generation"] = json!(generation.saturating_add(1));
        }
        self.store.mutate(MutationKind::Update, key.clone(), Some(marked), expected, precondition).map(Some)
    }

    #[cfg(test)]
    pub(crate) fn finish_pod_deletion(&self, node: &str, ns: &str, name: &str, uid: &str, csi_released: bool, dra_released: bool) {
        self.finish_pod_deletion_fenced(node, ns, name, uid, csi_released, dra_released, &Default::default());
    }

    /// A stopped Pod can relinquish storage and devices before its object is deleted.
    pub(crate) fn finish_pod_deletion_fenced(
        &self, node: &str, ns: &str, name: &str, uid: &str, csi_released: bool, dra_released: bool, fence: &super::store::CommitFence,
    ) {
        use super::controllers::{csi, dra, util};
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
            if !deleting && !util::is_terminal(&pod) {
                return;
            }
            let release_csi = csi_released && csi::pod_protected(&pod);
            let release_dra = dra_released && dra::pod_protected(&pod);
            // Once the assigned agent confirms shutdown, a user or driver
            // finalizer can outlive the grace period. Persist that the agent
            // is done so removing the last finalizer can finish deletion.
            let stopped = deleting && has_finalizers(&pod) && pod_grace_pending(&pod);
            if stopped {
                pod["metadata"]["deletionGracePeriodSeconds"] = json!(0);
                let now = util::now();
                if util::parse_time(util::s(&pod, "/metadata/deletionTimestamp")).is_some_and(|at| at > now) {
                    pod["metadata"]["deletionTimestamp"] = json!(util::rfc3339(now));
                }
            }
            let result = if release_csi || release_dra || stopped {
                pod["metadata"]["finalizers"].as_array_mut().unwrap().retain(|f| {
                    !(release_csi && f == csi::POD_PROTECTION || release_dra && f == dra::POD_PROTECTION)
                });
                self.commit_update_guarded(&rt, key.clone(), pod, expected, None, fence.clone())
            } else if deleting && !has_finalizers(&pod) {
                self.store.delete_fenced(&key, expected, fence.clone())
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
        self.commit_update_guarded(rt, key, new, expected, peer, Default::default())
    }

    fn commit_update_guarded(
        &self,
        rt: &ResourceType,
        key: ObjectKey,
        new: Value,
        expected: Option<u64>,
        peer: Option<&EventPeerView>,
        fence: super::store::CommitFence,
    ) -> Result<Value, StoreError> {
        let _isolation;
        if self.changes_namespace_isolation(&key, &new) {
            _isolation = self.isolation_write.try_lock().map_err(|_| StoreError::Conflict)?;
            self.verify_namespace_isolation(&key)?;
        }
        if !fence_visible(&self.store, &fence) {
            return Err(StoreError::Conflict);
        }
        match self.update_action(&key, &new, expected)? {
            UpdateAction::Delete => {
                // Finalizers were reconciled with the peer observed while the
                // request was prepared. A newer object conflicts instead of
                // becoming the delete target.
                if event_peer(&key).is_some() {
                    let peer = peer.ok_or(StoreError::Conflict)?;
                    let mut deletion = self.fence_from_view(peer)?;
                    deletion.commit = fence;
                    return self.delete_event_fenced(&key, new, expected, &deletion);
                }
                let gone = self.store.delete_fenced(&key, expected, fence)?;
                self.after_delete(rt, &gone);
                Ok(if is_service(rt) { new } else { gone })
            }
            UpdateAction::Write => {
                let stored = if peer.is_some() {
                    let mutation = self.prepare_update_mutation(MutationKind::Update, key, Some(new), expected, peer)?;
                    self.store.commit_mutation(mutation.with_fence(fence))?
                } else {
                    self.store.update_fenced(key, new, expected, fence)?
                };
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
        self.commit_http_update_guarded(rt, key, new, expected, peer, Default::default()).await
    }

    async fn commit_http_update_guarded(
        &self,
        rt: &ResourceType,
        key: ObjectKey,
        new: Value,
        expected: Option<u64>,
        peer: Option<&EventPeerView>,
        fence: super::store::CommitFence,
    ) -> Result<Value, StoreError> {
        let Some(backend) = &self.etcd else {
            return self.commit_update_guarded(rt, key, new, expected, peer, fence);
        };
        let _isolation;
        if self.changes_namespace_isolation(&key, &new) {
            _isolation = self.isolation_write.lock().await;
            self.verify_namespace_isolation(&key)?;
        }
        if !fence_visible(&self.store, &fence) {
            return Err(StoreError::Conflict);
        }
        let action = self.update_action(&key, &new, expected)?;
        let deletion = if matches!(action, UpdateAction::Delete) && event_peer(&key).is_some() {
            Some(self.fence_from_view(peer.ok_or(StoreError::Conflict)?)?)
        } else {
            None
        };
        let (kind, object, service_response) = match action {
            UpdateAction::Delete => (MutationKind::Delete, None, is_service(rt).then_some(new)),
            UpdateAction::Write => (MutationKind::Update, Some(new), None),
            UpdateAction::Unchanged(current) => return self.confirm_unchanged_event(&key, current, peer),
        };
        if let Some(deletion) = deletion {
            let mutation = Mutation::new(kind, key, object, expected)?.with_fence(fence);
            return backend.delete_event(mutation, deletion).await;
        }
        let mutation = self.prepare_update_mutation(kind, key, object, expected, peer)?.with_fence(fence);
        let stored = backend.write(mutation).await?;
        if kind == MutationKind::Delete {
            self.after_delete(rt, &stored);
        } else {
            self.after_write(rt, &stored, peer)?;
        }
        Ok(service_response.unwrap_or(stored))
    }

    fn prepare_update_mutation(
        &self, kind: MutationKind, key: ObjectKey, mut object: Option<Value>, expected: Option<u64>,
        peer: Option<&EventPeerView>,
    ) -> Result<Mutation, StoreError> {
        if event_peer(&key).is_some() && let Some(object) = &mut object {
            events::strip_provenance(object);
        }
        let (precondition, absent) = self.peer_mutation_guard(None, peer)?;
        let mut mutation = Mutation::new(kind, key, object, expected)?;
        mutation.precondition = precondition;
        mutation.absent = absent;
        Ok(mutation)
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
        // A status update or the last finalizer disappearing is not a
        // shutdown acknowledgement. Keep the Pod visible during grace until
        // the assigned agent confirms termination or a force delete wins.
        let waiting_for_agent = key.group.is_empty() && key.resource == "pods" && pod_grace_pending(new);
        // Only the namespace deleter can finalize a namespace.
        if !(key.group.is_empty() && key.resource == "namespaces")
            && !waiting_for_agent && meta(new).contains_key("deletionTimestamp") && !has_finalizers(new)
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
}

fn fence_visible(store: &Store, fence: &super::store::CommitFence) -> bool {
    fence.revisions().all(|guard| store.resource_version_of(&guard.key) == Some(guard.rv))
}

impl ApiState {
    // -----------------------------------------------------------------------
    // Admission-like defaulting and invariants

    /// Normalize and validate a PVC after mutating admission.
    ///
    /// Defaulting and the snapshot immutability check run before webhooks.
    /// A webhook can then change `dataSource` or `dataSourceRef`, so the
    /// external provisioner and the snapshot controller would store different
    /// sources. Status admission can change the spec too. The object that is
    /// stored keeps the spec from before that status write, byte for byte.
    fn finalize_admitted_pvc(&self, rt: &ResourceType, old: Option<&Value>, sub: Option<&str>, mut obj: Value) -> Result<Value, ApiError> {
        if !is_persistent_volume_claim(rt) {
            return Ok(obj);
        }
        let check_quota = |obj: Value| {
            if let Some(old) = old
                && let Some(message) = super::quota::pvc_update_exceeded(&self.store, old, &obj)
            {
                return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden", message));
            }
            Ok(obj)
        };
        if sub.is_some() {
            if let Some(old) = old {
                defaults::restore_stored_spec(old, &mut obj);
            }
            return check_quota(obj);
        }
        defaults::pvc(&mut obj, old);
        let mut errs = super::validation::validate(&rt.group, &rt.kind, &obj, old);
        if !errs.is_empty() {
            if let Some(old) = old {
                // Compare with the normalized stored claim. A legacy claim
                // whose only fault is a missing sibling field is already
                // fixed above; a webhook that introduces a new mismatch is not.
                let mut normalized = old.clone();
                defaults::pvc(&mut normalized, Some(old));
                let before = super::validation::validate(&rt.group, &rt.kind, &normalized, None);
                errs.retain(|error| !before.contains(error));
            }
        }
        if !errs.is_empty() {
            return Err(ApiError::invalid_fields(rt, &name_of(&obj), &errs));
        }
        check_quota(obj)
    }

    fn prepare_create(
        &self,
        rt: &ResourceType,
        ns: Option<&str>,
        obj: &mut Value,
        check_namespace: bool,
    ) -> Result<(), ApiError> {
        if is_pods(rt) {
            defaults::normalize_pod_affinity_values(obj);
        }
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
        if rt.has_status || admission::mutating::policy_kind(&rt.group, &rt.kind) {
            meta.insert("generation".into(), json!(1));
            map.remove("status");
        }
        if is_storage_version_migration(rt) {
            map.insert("status".into(), json!({}));
        }
        self.validate_dra_shape(rt, obj, None, None)?;
        self.default_by_kind(rt, obj, None)?;
        if is_pods(rt) {
            super::controllers::dra::validate_pod(obj, None, self.integrations.enable_dra)
                .map_err(|error| ApiError::invalid(rt, &name, error))?;
        }
        self.enforce_crd_schema(rt, obj, None)?;
        if !is_service(rt) {
            validate_builtin(rt, obj, None, &name_of(obj))?;
            if let (true, Some(ns)) = (rt.namespaced && !is_pods(rt) && !is_dra_claim(rt), ns) {
                self.check_create_quota(rt, ns, obj)?;
            }
        }
        Ok(())
    }

    fn check_create_quota(&self, rt: &ResourceType, ns: &str, obj: &Value) -> Result<(), ApiError> {
        if let Some(msg) = super::quota::exceeded(&self.store, &rt.group, &rt.plural, ns, obj) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "Forbidden",
                format!("{} \"{}\" is forbidden: {msg}", qualified(rt), name_of(obj)),
            ));
        }
        Ok(())
    }

    fn validate_dra_shape(&self, rt: &ResourceType, obj: &Value, old: Option<&Value>, sub: Option<&str>) -> Result<(), ApiError> {
        if rt.group == super::controllers::dra::GROUP {
            let field = if sub == Some("status") { "status" } else { "spec" };
            let errors = super::protobuf::collection_errors(&rt.api_version(), &rt.kind, obj, old, field);
            if !errors.is_empty() {
                return Err(ApiError::invalid_fields(rt, &name_of(obj), &errors));
            }
        }
        Ok(())
    }

    pub(super) fn prepare_dra_after_mutation(&self, a: &admission::Attributes<'_>, obj: &mut Value, mutated: bool) -> Result<(), ApiError> {
        use super::controllers::dra;
        if !dra_api::versioned(a.rt) || !matches!(a.operation, "CREATE" | "UPDATE") {
            return Ok(());
        }
        let status = a.sub == Some("status");
        let claim = is_dra_claim(a.rt);
        let rule = is_device_taint_rule(a.rt);
        if let Some(old) = a.old.filter(|_| claim || rule) {
            // Admission can supply a resourceVersion even on an unconditional
            // request. Check it against the same object used to prepare the write.
            let requested = effective_claim_resource_version(obj)?;
            if requested.is_some() && requested != resource_version(old) {
                return Err(ApiError::from_store(StoreError::Conflict, a.rt, a.name));
            }
            let metadata = obj.get_mut("metadata").and_then(Value::as_object_mut)
                .ok_or_else(|| ApiError::invalid(a.rt, a.name, "metadata must be an object"))?;
            if requested.is_none() {
                copy_metadata_fields(old, metadata, &["resourceVersion"]);
            }
            if status {
                copy_metadata_fields(old, metadata, DRA_STATUS_RESET_METADATA);
            }
        }
        let map = obj.as_object_mut().ok_or_else(|| ApiError::invalid(a.rt, a.name, "object must be an object"))?;
        map.insert("apiVersion".into(), json!(a.rt.api_version()));
        map.insert("kind".into(), json!(a.rt.kind));
        if claim || rule {
            let field = if status { "spec" } else { "status" };
            match a.old.and_then(|old| old.get(field)) {
                Some(value) => { map.insert(field.into(), value.clone()); }
                None => { map.remove(field); }
            }
            let mut errors = Vec::new();
            super::validation::object_meta(&a.rt.group, &a.rt.kind, obj, &mut errors);
            if !errors.is_empty() {
                return Err(ApiError::invalid_fields(a.rt, a.name, &errors));
            }
        }
        self.validate_dra_shape(a.rt, obj, a.old, a.sub)?;
        if let Some(field) = dra_api::new_admin_field(a.rt, obj, a.old, status)
            && !self.get_object("", "namespaces", "", a.namespace).is_some_and(|ns| {
                ns.pointer("/metadata/labels/resource.kubernetes.io~1admin-access").and_then(Value::as_str) == Some("true")
            })
        {
            return Err(ApiError::invalid_fields(a.rt, a.name, &[format!(
                "{field}: Forbidden: admin access to devices requires the `resource.kubernetes.io/admin-access: true` label on the containing namespace"
            )]));
        }
        if status && let Some(old) = a.old {
            if claim {
                dra_api::prepare_claim_status(obj, old);
                dra::validate_claim_status(obj, old).map_err(|error| ApiError::invalid(a.rt, a.name, error))?;
                if a.rt.version == "v1" {
                    let errors = dra_api::validate_claim_status(obj, old);
                    if !errors.is_empty() {
                        return Err(ApiError::invalid_fields(a.rt, a.name, &errors));
                    }
                }
            } else if rule {
                let errors = dra_api::validate_taint_status(obj);
                if !errors.is_empty() {
                    return Err(ApiError::invalid_fields(a.rt, a.name, &errors));
                }
            }
            return Ok(());
        }
        dra_api::defaults(a.rt, obj, a.old);
        dra_api::set_generation(a.rt, obj, a.old);
        if matches!(a.rt.kind.as_str(), "ResourceClaim" | "ResourceClaimTemplate")
            && a.old.is_some_and(|old| obj.get("spec") != old.get("spec"))
        {
            return Err(ApiError::invalid(a.rt, a.name, "spec is immutable"));
        }
        if claim && (self.integrations.enable_dra || a.old.is_some_and(dra::claim_protected)) {
            // Keep existing protection while consumers remain, including on legacy claims.
            dra::protect_reserved_claim(obj);
        }
        let mut errors = dra_api::validate_spec(a.rt, obj, a.old);
        if mutated || claim && a.old.is_some() {
            errors.extend(dra::validate_expressions(&a.rt.kind, obj, a.old));
        }
        if !errors.is_empty() {
            return Err(ApiError::invalid_fields(a.rt, a.name, &errors));
        }
        Ok(())
    }

    /// Only combine review and issuance for a versioned, explicit approval
    /// by a principal already allowed to sign and publish the certificate.
    /// Commit both together so a conflict cannot release a stale credential.
    async fn issue_approved_client(&self, a: &admission::Attributes<'_>, obj: &mut Value) -> Result<(), ApiError> {
        use super::{authn, certificates, controllers::util, rbac};
        let (Some(old), Some(user), Some(tls)) = (a.old, a.user, self.tls()) else { return Ok(()) };
        if !certificates::is_csr(a.rt) || self.authz.mode != rbac::Mode::Rbac || user.is_anonymous()
            || util::condition(old, "Approved").is_some() || util::is_deleting(old)
            || util::s(old, "/spec/signerName") != certificates::CLIENT_SIGNER
        {
            return Ok(());
        }
        let allowed = |verb, resource, name| {
            let scope = rbac::Attributes::resource(verb, certificates::GROUP, resource, "", name);
            authn::authorization_decision(self, user, &scope).allowed
        };
        if allowed("update", "certificatesigningrequests/status", a.name)
            && (allowed("sign", "signers", certificates::CLIENT_SIGNER) || allowed("sign", "signers", "kubernetes.io/*"))
        {
            let mut candidate = obj.clone();
            certificates::issue_client(tls.client_ca(), &mut candidate)
                .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", "unable to issue client certificate"))?;
            if candidate == *obj {
                return Ok(());
            }
            // Publication is a status operation even when it shares the
            // approval's commit. Run its policies under the same caller.
            let status = admission::Attributes { sub: Some("status"), old: Some(obj), ..*a };
            let mut allocation = self.service_allocation(false);
            let admitted = self.admit_write(&status, candidate.clone(), &mut allocation).await?;
            if admitted != candidate {
                return Err(ApiError::invalid(a.rt, a.name, "admission changed the signed certificate publication"));
            }
            *obj = admitted;
        }
        Ok(())
    }

    /// Permission to update the subresource does not grant access to every signer.
    fn authorize_csr_update(self: &Arc<Self>, a: &admission::Attributes<'_>, obj: &Value) -> Result<(), ApiError> {
        if !super::certificates::is_csr(a.rt) {
            return Ok(());
        }
        let (Some(old), Some(user)) = (a.old, a.user) else { return Ok(()) };
        let verb = match a.sub {
            Some("approval") => "approve",
            Some("status") if old["status"] != obj["status"] => "sign",
            _ => return Ok(()),
        };
        let signer = super::controllers::util::s(old, "/spec/signerName");
        let scope = |name: &str| super::rbac::Attributes::resource(verb, &a.rt.group, "signers", "", name);
        let exact = scope(signer);
        if let Some((domain, _)) = signer.split_once('/')
            && !super::authn::authorization_decision(self, user, &exact).allowed
        {
            return super::authn::authorize(self, user, &scope(&format!("{domain}/*")));
        }
        super::authn::authorize(self, user, &exact)
    }

    fn authorize_dra_status(self: &Arc<Self>, a: &admission::Attributes<'_>, req: &Req, obj: &Value) -> Result<(), ApiError> {
        if !is_dra_claim_status(a.rt, a.sub) {
            return Ok(());
        }
        let (Some(old), Some(user)) = (a.old, a.user) else { return Ok(()) };
        let verb = if req.method == Method::PATCH { "patch" } else { "update" };
        let authorize = |verb: &str, resource: &str, namespace: &str, name: &str| {
            let attrs = super::rbac::Attributes::resource(verb, &a.rt.group, resource, namespace, name);
            super::authn::authorize(self, user, &attrs)
        };
        let invalid = |field: &str, error: ApiError| ApiError::invalid(a.rt, a.name, format!("{field}: {}", error.message));
        if ["allocation", "reservedFor"].iter().any(|key| obj["status"][key] != old["status"][key]) {
            authorize(verb, "resourceclaims/binding", "", "").map_err(|error| invalid("status.allocation", error))?;
        }
        if !obj["status"]["allocation"].is_null() {
            let associated_node = user.username.strip_prefix("system:serviceaccount:")
                .and_then(|account| account.split_once(':')).is_some_and(|(ns, name)| !ns.is_empty() && !name.is_empty())
                && user.extra.get("authentication.kubernetes.io/node-name").is_some_and(|nodes| {
                    matches!(nodes.as_slice(), [node] if dra_api::allocated_node(obj) == Some(node.as_str()))
                });
            for driver in dra_api::changed_status_drivers(obj, old) {
                if associated_node && authorize(&format!("associated-node:{verb}"), "resourceclaims/driver", a.namespace, driver).is_ok() {
                    continue;
                }
                authorize(&format!("arbitrary-node:{verb}"), "resourceclaims/driver", a.namespace, driver)
                    .map_err(|error| invalid("status.devices", error))?;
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

    fn bound_microvm(&self, pod: &Value) -> bool {
        let Some(name) = pod_node_assignment(pod).and_then(Value::as_str) else { return false };
        !super::microvm_shared::class_uid(pod).is_null()
            || (super::microvm_shared::dedicated(pod)
                && self.get_object("", "nodes", "", name).as_ref().is_none_or(super::controllers::scheduler::bundled_node))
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
        if is_pods(rt) && sub.is_none() {
            defaults::normalize_pod_affinity_values(&mut new);
        }
        if is_dra_claim(rt) && claim_resource_version_has_wrong_type(&new) {
            return Err(ApiError::bad_request("invalid resourceVersion"));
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
        if is_pods(rt) && sub == Some("resize") {
            if let Some(namespace) = meta(&new).get("namespace").and_then(Value::as_str).filter(|ns| !ns.is_empty())
                && meta(old).get("namespace").and_then(Value::as_str) != Some(namespace)
            {
                return Err(ApiError::bad_request("the namespace of the object does not match the namespace on the URL"));
            }
            if self.bound_microvm(old) {
                return Err(ApiError::invalid_fields(rt, url_name, &[
                    "spec: Forbidden: bundled microVMs have a fixed host budget and cannot be resized in place".into(),
                ]));
            }
            let object = super::resize::prepare(old, &new)
                .map_err(|errors| ApiError::invalid_fields(rt, url_name, &errors))?;
            return Ok(PreparedUpdate { object, peer: None });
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
                let generation = meta(old).get("generation").and_then(Value::as_i64).unwrap_or(1);
                result["metadata"]["generation"] = json!(generation + 1);
            }
            return Ok(PreparedUpdate {
                object: result,
                peer: None,
            });
        }
        if sub == Some("status") || (sub == Some("approval") && super::certificates::is_csr(rt)) {
            let mut result = old.clone();
            let result_fields = result.as_object_mut().unwrap();
            if let Some(status) = new.as_object_mut().unwrap().remove("status") {
                result_fields.insert("status".into(), status);
            } else {
                result_fields.remove("status");
            }
            if is_pods(rt) {
                if let Some(status) = result_fields.get_mut("status") {
                    preserve_pod_observed_generation(old, status);
                    apply_pod_readiness_gates(old, status);
                } else if let Some(generation) = old.pointer("/status/observedGeneration") {
                    result_fields.insert("status".into(), json!({"observedGeneration": generation}));
                }
            }
            if rt.group.is_empty() && rt.plural == "persistentvolumes"
                && let Some(status) = result_fields.get_mut("status").filter(|v| v.is_object())
            {
                let previous = &old["status"]["lastPhaseTransitionTime"];
                let supplied = &status["lastPhaseTransitionTime"];
                if status["phase"] != old["status"]["phase"] {
                    // A read-modify-write client may echo the previous timestamp.
                    if supplied.is_null() || supplied == previous {
                        status["lastPhaseTransitionTime"] = json!(now_rfc3339());
                    }
                } else if supplied.is_null() && !previous.is_null() {
                    status["lastPhaseTransitionTime"] = previous.clone();
                }
            }
            if is_dra_claim(rt) || is_device_taint_rule(rt) {
                // Mutating admission sees the submitted spec and metadata.
                // The status strategy restores the stored values afterwards.
                if let Some(spec) = new.as_object_mut().unwrap().remove("spec") {
                    result_fields.insert("spec".into(), spec);
                } else {
                    result_fields.remove("spec");
                }
                let metadata = result["metadata"].as_object_mut().expect("stored object metadata");
                copy_metadata_fields(&new, metadata, DRA_STATUS_RESET_METADATA);
                copy_metadata_fields(&new, metadata, &["resourceVersion"]);
                dra_api::defaults(rt, &mut result, None);
                return Ok(PreparedUpdate {
                    object: result,
                    peer: None,
                });
            }
            if is_storage_version_migration(rt) {
                return Ok(PreparedUpdate { object: result, peer: None });
            }
            // The stock cloud Service controller owns its cleanup finalizer
            // through /status along with LoadBalancer ingress.
            let fields: &[&str] = if is_service(rt) { &["labels", "annotations", "finalizers"] } else { &["labels", "annotations"] };
            let metadata = result["metadata"].as_object_mut().expect("stored object metadata");
            for &field in fields {
                match meta(&new).get(field).filter(|v| !v.is_null()) {
                    Some(v) => { metadata.insert(field.into(), v.clone()); }
                    None => { metadata.remove(field); }
                }
            }
            if super::controllers::hpa::api::versioned(rt) && rt.version == "v1" {
                super::controllers::hpa::api::preserve_subresource_annotations(old, &mut result, true);
            }
            self.validate_dra_shape(rt, &result, Some(old), sub)?;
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
        if is_pods(rt) {
            default_pod_fields(&mut new);
        }
        if !new.get("metadata").is_some_and(Value::is_object) {
            new["metadata"] = json!({});
        }
        let mut old_meta = meta(old).clone();
        if let Some(view) = &peer && let Some(mirror) = &view.same {
            // A lagging write keeps the finalizer changes it actually made.
            // Newer peer removals and additions survive a label-only update.
            if view.peer_authoritative {
                carry_event_peer_finalizers(old, mirror, &mut new);
            }
            if !super::controllers::util::is_deleting(old)
                && super::controllers::util::is_deleting(mirror)
            {
                copy_event_deletion_meta(mirror, &mut old_meta);
                events::carry_deletion_propagation(mirror, resource_version(old), &mut new);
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
        if !is_dra_claim(rt) && !is_device_taint_rule(rt) {
                m.remove("resourceVersion");
            }
            m.remove("managedFields");
        }
        if is_pods(rt) && sub.is_none() {
            defaults::preserve_pod_affinity(&mut new, old);
        }
        if is_dra_claim(rt) {
            // The typed claim carries an empty status when omitted. The
            // strategy restores the stored status after mutating admission.
            new.as_object_mut().unwrap().entry("status").or_insert_with(|| json!({}));
            new["metadata"]["generation"] = json!(old_meta.get("generation").and_then(Value::as_i64).unwrap_or(1));
            return Ok(PreparedUpdate { object: new, peer });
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
            let bumped = if !is_service(rt) && comparable(old) != comparable(&new) { generation + 1 } else { generation };
            new["metadata"]["generation"] = json!(bumped);
        }
        self.default_by_kind(rt, &mut new, Some(old))?;
        if admission::mutating::policy_kind(&rt.group, &rt.kind) {
            let generation = old_meta.get("generation").and_then(Value::as_i64).unwrap_or(1);
            new["metadata"]["generation"] = json!(generation + i64::from(old.get("spec") != new.get("spec")));
        }
        if is_pods(rt) {
            super::controllers::dra::validate_pod(&new, Some(old), self.integrations.enable_dra)
                .map_err(|error| ApiError::invalid(rt, url_name, error))?;
        }
        if rt.group == super::controllers::dra::GROUP
            && rt.plural == "resourceclaimtemplates"
            && new.get("spec") != old.get("spec")
        {
            return Err(ApiError::invalid(rt, url_name, "spec is immutable"));
        }
        self.validate_dra_shape(rt, &new, Some(old), sub)?;
        self.enforce_crd_schema(rt, &mut new, Some(old))?;
        if !is_service(rt) {
            validate_builtin(rt, &new, Some(old), url_name)?;
        }
        Ok(PreparedUpdate { object: new, peer })
    }

    /// Projected credentials use the already authorized Pod snapshot and its
    /// UID. A same-name replacement cannot inherit this token.
    pub(super) fn mint_agent_token(&self, pod: &Value, sa: &str, audience: &str, lifetime: i64) -> Option<String> {
        self.mint_agent_token_with_expiry(pod, sa, audience, lifetime).map(|(token, _)| token)
    }

    pub(super) fn mint_agent_token_with_expiry(&self, pod: &Value, sa: &str, audience: &str, lifetime: i64) -> Option<(String, i64)> {
        use super::controllers::util;
        let ns = util::s(pod, "/metadata/namespace");
        let node = util::s(pod, "/spec/nodeName");
        let account = self.get_object("", "serviceaccounts", ns, sa).filter(|obj| !util::is_deleting(obj))?;
        let node_object = self.get_object("", "nodes", "", node).filter(|obj| !util::is_deleting(obj))?;
        let binding = super::sa_token::Binding {
            pod: Some((util::name(pod), util::uid(pod).to_owned())),
            node: Some((node.to_owned(), util::uid(&node_object).to_owned())),
            ..Default::default()
        };
        let audiences = if audience.is_empty() {
            super::sa_token::DEFAULT_AUDIENCES.iter().map(|audience| (*audience).to_owned()).collect()
        } else {
            vec![audience.to_owned()]
        };
        let lifetime = lifetime.clamp(600, 1_i64 << 32);
        let mut claims = super::sa_token::claims(ns, sa, &util::uid(&account), &audiences, lifetime, &binding);
        super::egress::bind_claims(self, pod, &mut claims);
        Some((self.signer.sign(&claims), claims["exp"].as_i64()?))
    }

    pub(super) fn verified_service_account_claims(&self, token: &str) -> Option<Value> {
        self.signer.verify(token, true)
    }

    pub(super) fn kubelet_ca(&self) -> Result<tls::ClientCa> {
        tls::ClientCa::derive_named(self.signer.seed("kubelet-serving-ca"), "litek8s-kubelet-serving-ca")
    }

    pub(super) async fn confirm_worker_reads(&self) -> Result<()> {
        if let Some(cluster) = self.ha() {
            cluster.read_barrier().await.map_err(anyhow::Error::msg)?;
        }
        if let Some(backend) = &self.etcd {
            backend.barrier(None).await?;
        }
        Ok(())
    }

    pub(super) async fn check_kubelet_access(&self, node: &str, token: &str, endpoint: &str, method: &str) -> u16 {
        // Kubelet's GetRequestAttributes leaves HEAD's verb empty. A grant
        // limited to get does not cover it, but an all-verbs grant can.
        let verb = match method {
            "GET" => "get",
            "HEAD" => "",
            _ => return 403,
        };
        let subresource = match endpoint {
            "/healthz" => "healthz",
            "/metrics" | "/metrics/resource" | "/metrics/cadvisor" | "/metrics/probes" => "metrics",
            "/pods" | "/runningpods/" | "/runningpods" => "pods",
            "/stats/summary" => "stats",
            "/logs/" | "/logs" => "log",
            _ => return 403,
        };
        if token.len() > 32 * 1024 || join::token_kind(self, token).is_some() {
            return 401;
        }
        if self.confirm_worker_reads().await.is_err() {
            return 503;
        }
        let identity = super::authn::authenticate_bearer(self, token, None, None).await;
        let Ok(identity) = identity else { return 401 };
        let mut attrs = super::rbac::Attributes::resource(verb, "", "nodes", "", node);
        attrs.subresource = subresource.into();
        let policy = self.rbac.policy(self);
        let allowed = |attrs: &super::rbac::Attributes| super::isolation::decide(self, &identity.user, attrs)
            .unwrap_or_else(|| policy.authorize(&identity.user, attrs)).allowed;
        if allowed(&attrs) {
            return 200;
        }
        if matches!(endpoint, "/pods" | "/runningpods/" | "/runningpods" | "/healthz") {
            attrs.subresource = "proxy".into();
            if allowed(&attrs) {
                return 200;
            }
        }
        403
    }

    pub(super) fn local_security(&self) -> Value {
        let mut status = self.security.local(
            self.authz.tokens.reload_failed(),
            self.audit.as_ref().is_some_and(|audit| audit.sink_unhealthy()),
        );
        status["podSecurityDefault"] = json!(if self.baseline_for("default") { "baseline" } else { "privileged" });
        status
    }

    pub(super) fn audit_agent_denial(&self, node: &str, reason: &'static str) {
        if let Some(audit) = &self.audit {
            audit.agent_denial(node, reason);
        }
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
        if self.store.isolated(Some(ns)) && (bound.is_some() || expiration > 3600
            || audiences.iter().any(|aud| !super::sa_token::DEFAULT_AUDIENCES.contains(&aud.as_str())))
        {
            return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden",
                "isolated namespaces only issue unbound API credentials for up to one hour"));
        }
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
                    api_version: "", kind, name: reference["name"].as_str().unwrap_or_default(), uid: reference["uid"].as_str(),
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
        let (token, refresh_at) = if let Some(user) = req.user.as_ref().filter(|user| !user.is_master())
            && let Some(node) = super::node_authz::node_name(user)
        {
            let denied = || ApiError::new(StatusCode::FORBIDDEN, "Forbidden", "node token requests require a live assigned Pod and its declared token projection");
            let binding = spec.bound_object_ref.filter(|binding| binding.kind == "Pod").ok_or_else(denied)?;
            let revision = self.store.current_rv();
            let pod = self.get_object("", "pods", ns, binding.name).filter(|pod| {
                use super::controllers::util;
                util::is_active(pod) && util::s(pod, "/spec/nodeName") == node
                    && util::s(pod, "/spec/serviceAccountName") == sa
                    && binding.uid.is_some_and(|uid| uid == util::uid(pod))
            }).ok_or_else(denied)?;
            let audience = if audiences.len() == super::sa_token::DEFAULT_AUDIENCES.len()
                && super::sa_token::DEFAULT_AUDIENCES.iter().all(|default| audiences.iter().any(|audience| audience == default))
            {
                ""
            } else if let [audience] = audiences.as_slice() {
                audience
            } else {
                return Err(denied());
            };
            if !super::agent::hub::allows_token_projection(&pod, audience, expiration) {
                return Err(denied());
            }
            let token = self.mint_agent_token(&pod, sa, audience, expiration)
                .filter(|_| self.store.current_rv() == revision).ok_or_else(denied)?;
            (token, now.timestamp() + expiration.clamp(600, 1_i64 << 32))
        } else {
            self.mint_token(ns, sa, audiences.clone(), expiration, spec.bound_object_ref)?
        };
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
        let wanted = (!wanted.is_empty()).then_some(wanted.as_slice());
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

    /// 32 secret bytes for `purpose`, the same on every HA server.
    pub(crate) fn derived_secret(&self, purpose: &str) -> [u8; 32] {
        self.signer.seed(purpose)
    }

    /// Custom resources lose fields their schema does not declare (also
    /// those mutating webhooks added) before they are stored.
    fn prune_custom(&self, rt: &ResourceType, obj: &mut Value) {
        if let Some(schema) = self.crd_schema(rt) {
            super::fields::prune(obj, &schema);
        }
    }

    /// Only evictions that count against the budget reserve a disruption.
    pub(super) fn check_disruption_budgets(&self, ns: &str, pod: &Value, dry_run: bool) -> Result<(), ApiError> {
        use super::controllers::util;
        if util::is_terminal(pod) {
            return Ok(());
        }
        let ready = util::condition_true(pod, "Ready");
        let (pdbs, _) = self.store.list("policy", "poddisruptionbudgets", Some(ns));
        for pdb in pdbs {
            let Some(sel) = LabelSelector::from_object(pdb.pointer("/spec/selector")) else { continue };
            if !sel.matches(pod) {
                continue;
            }
            let current = util::i(&pdb, "/status/currentHealthy").unwrap_or(0);
            let desired = util::i(&pdb, "/status/desiredHealthy").unwrap_or(0);
            // An unready Pod contributes nothing to currentHealthy. The
            // default IfHealthyBudget exception needs a positive target.
            if !ready && (util::s(&pdb, "/spec/unhealthyPodEvictionPolicy") == "AlwaysAllow"
                || (desired > 0 && current >= desired))
            {
                continue;
            }
            let observed = util::i(&pdb, "/status/observedGeneration");
            let generation = util::i(&pdb, "/metadata/generation").unwrap_or(1);
            if observed.is_none_or(|o| o < generation) {
                return Err(disruption_error(format!(
                    "Cannot evict pod as it would violate the pod's disruption budget. The disruption budget {} is still being processed by the server.",
                    name_of(&pdb)
                ), Some(10)));
            }
            let allowed = util::i(&pdb, "/status/disruptionsAllowed").unwrap_or(0);
            if allowed <= 0 {
                return Err(disruption_error(format!(
                    "Cannot evict pod as it would violate the pod's disruption budget. The disruption budget {} needs {desired} healthy pods and has {current} currently",
                    name_of(&pdb)
                ), None));
            }
            if dry_run { continue; }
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

    pub(super) fn crd_schema(&self, rt: &ResourceType) -> Option<Arc<Value>> {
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
    fn track_fields(&self, rt: &ResourceType, old: Option<&Value>, new: &mut Value, write: ManagedWrite, req: &Req, sub: Option<&str>) {
        self.track_fields_as(rt, old, new, write, &Self::manager_of(req), sub);
    }

    /// [`Self::track_fields`] for a named manager (the in-process
    /// controllers write as `kube-controller-manager`).
    fn track_fields_as(&self, rt: &ResourceType, old: Option<&Value>, new: &mut Value, write: ManagedWrite, manager: &str, sub: Option<&str>) {
        let base = match write.incoming.as_ref().and_then(Value::as_array) {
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
        let mut stripped_new = write.submitted.unwrap_or_else(|| new.clone());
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
        let submitted_spec = config.get("spec");
        let scoped_config = (is_dra_claim(rt) || is_device_taint_rule(rt)).then(|| {
            let mut config = config.clone();
            let field = if sub == Some("status") { "spec" } else { "status" };
            if let Some(map) = config.as_object_mut() {
                map.remove(field);
            }
            config
        });
        let resize_config = (is_pods(rt) && sub == Some("resize")).then(|| super::resize::apply_config(config));
        let config = resize_config.as_ref().or(scoped_config.as_ref()).unwrap_or(config);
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
        let (mut merged, entries) = result.map_err(apply_error)?;
        // Include the merged spec in the /status admission candidate. The
        // apply calculation above excludes spec from ownership and conflicts.
        if is_dra_claim_status(rt, sub) && let Some(submitted) = submitted_spec {
            let spec = super::managed::merge(live.as_ref().and_then(|obj| obj.get("spec")), Some(submitted), ty.field("spec"))
                .map_err(|error| ApiError::invalid(rt, &name_of(&merged), error))?;
            if let Some(spec) = spec {
                merged["spec"] = spec;
            }
        }
        Ok((merged, entries))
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

    pub(super) fn network_dual_stack(&self) -> bool {
        self.network.cluster_cidr_v6.is_some()
    }

    fn baseline_for(&self, ns: &str) -> bool {
        !matches!(ns, "kube-system" | "kube-public" | "kube-node-lease")
            && (self.pod_security_baseline || self.store.get(&pod_security_default_key()).is_some())
    }

    fn check_pod_security(&self, ns: &str, namespace: Option<&Value>, pod: &Value) -> Result<(), ApiError> {
        let baseline = self.baseline_for(ns);
        super::podsecurity::observe(namespace, pod);
        if let Some(message) = super::podsecurity::enforcement(namespace, baseline).check(pod) {
            let name = name_of(pod);
            return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden", format!("pods \"{name}\" is forbidden: {message}")));
        }
        Ok(())
    }

    fn pod_runtime_class(&self, pod: &Value) -> Result<Option<Value>, ApiError> {
        let Some(class) = pod.pointer("/spec/runtimeClassName").and_then(Value::as_str).filter(|name| !name.is_empty()) else {
            return Ok(None);
        };
        self.store.get(&ObjectKey::new("node.k8s.io", "runtimeclasses", "", class)).map(Some).ok_or_else(|| {
            ApiError::new(StatusCode::FORBIDDEN, "Forbidden", format!(
                "pods \"{}\" is forbidden: pod rejected: RuntimeClass \"{class}\" not found", name_of(pod)
            ))
        })
    }

    fn check_pod_overhead(pod: &Value, fixed: Option<&Value>, defaulting: bool) -> Result<(), ApiError> {
        let submitted = pod.pointer("/spec/overhead").filter(|value| !value.is_null());
        let mismatch = match (fixed, submitted) {
            (None, None) => return Ok(()),
            (None, Some(_)) => "Pod Overhead set without corresponding RuntimeClass defined Overhead",
            (Some(_), None) if defaulting => return Ok(()),
            (Some(Value::Object(_)), Some(Value::Object(submitted))) if defaulting && submitted.is_empty() => return Ok(()),
            (Some(Value::Object(fixed)), Some(Value::Object(submitted)))
                if fixed.len() == submitted.len() && fixed.iter().all(|(name, expected)| {
                    submitted.get(name).is_some_and(|actual| super::quantity::cmp_exact(expected, actual) == Some(std::cmp::Ordering::Equal))
                }) => return Ok(()),
            _ => "Pod's Overhead doesn't match RuntimeClass's defined Overhead",
        };
        Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden", format!(
            "pods \"{}\" is forbidden: pod rejected: {mismatch}", name_of(pod)
        )))
    }

    fn merge_runtime_class_tolerations(pod: &mut Vec<Value>, class: &[Value]) {
        let mut all = std::mem::take(pod);
        all.extend_from_slice(class);
        for (i, toleration) in all.iter().enumerate() {
            if pod.iter().any(|other| Self::toleration_covers(other, toleration))
                || all[i + 1..].iter().any(|other| {
                    Self::toleration_covers(other, toleration) && !Self::toleration_covers(toleration, other)
                })
            {
                continue;
            }
            pod.push(toleration.clone());
        }
    }

    fn toleration_covers(broader: &Value, narrower: &Value) -> bool {
        if broader == narrower {
            return true;
        }
        let both_equal = [broader, narrower].iter().all(|value| {
            matches!(value["operator"].as_str().unwrap_or_default(), "" | "Equal")
        });
        if broader["operator"] != "Exists" && !both_equal {
            return false;
        }
        if broader["effect"] == "NoExecute"
            && let Some(seconds) = broader["tolerationSeconds"].as_i64()
            && narrower["tolerationSeconds"].as_i64().is_none_or(|other| other > seconds)
        {
            return false;
        }
        super::controllers::scheduler::toleration_matches(broader, narrower)
    }

    /// Resolve RuntimeClass and PriorityClass and default the submitted Pod's resources.
    fn admit_pod(&self, ns: &str, pod: &mut Value, untrusted: bool) -> Result<(), ApiError> {
        let name = name_of(pod);
        let forbidden = |msg: String| {
            ApiError::new(StatusCode::FORBIDDEN, "Forbidden", format!("pods \"{name}\" is forbidden: {msg}"))
        };
        let runtime_class = self.pod_runtime_class(pod)?;
        if let Some(rc) = runtime_class {
            if let Some(fixed) = rc.pointer("/overhead/podFixed").filter(|value| !value.is_null()) {
                Self::check_pod_overhead(pod, Some(fixed), true)?;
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
                    Self::merge_runtime_class_tolerations(list, tols);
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
        default_pod_resources(pod, &ranges, untrusted);
        Ok(())
    }

    /// Per-kind defaults the real apiserver applies (a small subset).
    pub(super) fn default_by_kind(
        &self,
        rt: &ResourceType,
        obj: &mut Value,
        old: Option<&Value>,
    ) -> Result<(), ApiError> {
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
                if let Some(old) = old {
                    let before = super::podsecurity::enforcement(Some(old), self.baseline_for(&name));
                    let after = super::podsecurity::enforcement(Some(obj), self.baseline_for(&name));
                    let becoming_untrusted = super::podsecurity::untrusted(Some(obj)) && !super::podsecurity::untrusted(Some(old));
                    if becoming_untrusted || after != before {
                        let (pods, _) = self.store.list("", "pods", Some(&name));
                        if becoming_untrusted && self.namespace_has_unguarded_workloads(&name) {
                            return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden",
                                "stop existing workloads before enabling untrusted isolation in this namespace"));
                        }
                        for pod in pods.iter().filter(|pod| super::controllers::util::is_active(pod)).take(3000) {
                            if let Some(message) = after.check(pod) {
                                add_warning(format!("Existing pod {} {message}", name_of(pod)));
                            }
                        }
                    }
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
            ("", "Service") => {
                Self::default_service_spec(obj).map_err(|e| ApiError::invalid(rt, &name, e))?;
            }
            ("autoscaling", "HorizontalPodAutoscaler") => super::controllers::hpa::api::defaults(obj),
            (group, kind) if admission::mutating::policy_kind(group, kind) => admission::mutating::defaults(kind, obj),
            (super::controllers::dra::GROUP, _) if dra_api::versioned(rt) => {
                dra_api::defaults(rt, obj, old);
                dra_api::set_generation(rt, obj, old);
            }
            (apf::GROUP, kind) => apf::default_kind(kind, obj),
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
                    let untrusted = super::podsecurity::untrusted(namespace.as_ref());
                    if untrusted {
                        super::podsecurity::harden(obj, namespace.as_ref());
                    } else if let Some(a) = obj.pointer_mut("/metadata/annotations").and_then(Value::as_object_mut) {
                        a.remove(super::podsecurity::ISOLATION);
                    }
                    defaults::pod_on_create(obj, sa.as_ref(), &random_suffix(), (self.lifecycle.not_ready_toleration_secs, self.lifecycle.unreachable_toleration_secs));
                    self.admit_pod(&ns, obj, untrusted)?;
                } else if let Some(old) = old {
                    super::podsecurity::keep_annotations(obj, old);
                }
            }
            ("networking.k8s.io", "Ingress") if old.is_none()
                && obj["spec"]["ingressClassName"].is_null()
                && obj["metadata"]["annotations"].get("kubernetes.io/ingress.class").is_none()
                && (obj["spec"].is_object() || obj["spec"].is_null()) =>
            {
                // DefaultIngressClass picks the newest default, preferring
                // the lexically first name for equal creation timestamps.
                use super::controllers::util::s;
                let class = self.store.values("networking.k8s.io", "ingressclasses", None).0
                    .filter(|c| c["metadata"]["annotations"]["ingressclass.kubernetes.io/is-default-class"] == "true")
                    .max_by(|a, b| {
                        s(a, "/metadata/creationTimestamp").cmp(s(b, "/metadata/creationTimestamp"))
                            .then_with(|| s(b, "/metadata/name").cmp(s(a, "/metadata/name")))
                    });
                if let Some(class) = class {
                    obj["spec"]["ingressClassName"] = json!(name_of(&class));
                }
            }
            ("storage.k8s.io", "StorageClass") => {
                // The CSI sidecar copies the class policy onto each dynamically
                // provisioned PV. Static PVs have a separate retention policy.
                for (key, default) in [("reclaimPolicy", "Delete"), ("volumeBindingMode", "Immediate")] {
                    if obj[key].is_null() {
                        obj[key] = json!(default);
                    }
                    if let Some(previous) = old {
                        let before = previous.get(key).filter(|v| !v.is_null());
                        let changed = before.map_or_else(|| obj[key] != default, |v| obj[key] != *v);
                        if changed {
                            return Err(ApiError::invalid_fields(rt, &name, &[format!("{key}: field is immutable")]));
                        }
                    }
                }
            }
            ("", "PersistentVolumeClaim") => {
                use super::controllers::local_volume;
                defaults::pvc(obj, old);
                if old.is_none() {
                    if local_volume::class_unspecified(obj)
                        && let Some(class) = local_volume::default_class_name(self)
                    {
                        obj["spec"]["storageClassName"] = json!(class);
                    }
                    local_volume::default_claim_protection(self, obj);
                }
            }
            ("", "PersistentVolume") if old.is_none() => {
                use super::controllers::local_volume;
                if !obj["spec"].is_null() && !obj["spec"].is_object() {
                    return Err(ApiError::invalid_fields(rt, &name, &["spec: expected an object".into()]));
                }
                if obj["spec"]["volumeMode"].is_null() {
                    obj["spec"]["volumeMode"] = json!("Filesystem");
                }
                if obj["spec"]["persistentVolumeReclaimPolicy"].is_null() || obj["spec"]["persistentVolumeReclaimPolicy"] == "" {
                    obj["spec"]["persistentVolumeReclaimPolicy"] = json!("Retain");
                }
                if obj.pointer("/status/phase").is_none() {
                    let bound = if local_volume::is_local(obj) {
                        obj.pointer("/spec/claimRef/uid").and_then(Value::as_str).is_some_and(|uid| !uid.is_empty())
                    } else {
                        obj.pointer("/spec/claimRef").is_some_and(|reference| !reference.is_null())
                    };
                    let bound = if super::controllers::csi::has_csi_source(obj) {
                        let claim_ref = obj.pointer("/spec/claimRef");
                        let uid = claim_ref.and_then(|r| r.get("uid")).and_then(Value::as_str).unwrap_or("");
                        match claim_ref {
                            None => false,
                            Some(_) if uid.is_empty() => true,
                            Some(reference) => {
                                let ns = reference.get("namespace").and_then(Value::as_str).unwrap_or("");
                                let name = reference.get("name").and_then(Value::as_str).unwrap_or("");
                                self.get_object("", "persistentvolumeclaims", ns, name).is_some_and(|claim| {
                                    claim.pointer("/metadata/uid").and_then(Value::as_str) == Some(uid)
                                })
                            }
                        }
                    } else {
                        bound
                    };
                    obj["status"] = json!({
                        "phase": if bound { "Bound" } else { "Available" },
                        "lastPhaseTransitionTime": now_rfc3339(),
                    });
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
                super::registry::validate_scale_declarations(obj, old).map_err(|e| ApiError::invalid(rt, &name, e.to_string()))?;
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

    fn settle_service_write(
        &self,
        attrs: &admission::Attributes<'_>,
        obj: &mut Value,
        allocation: &mut ServiceAllocation<'_>,
    ) -> Result<(), ApiError> {
        let admission::Attributes { rt, name, old, sub, .. } = *attrs;
        if is_default_service_cidr(rt, name) {
            if let Some(old) = old {
                if sub == Some("status") {
                    defaults::restore_stored_spec(old, obj);
                }
                let deletion = "/metadata/deletionTimestamp";
                if obj.pointer(deletion) != old.pointer(deletion) {
                    return Err(ApiError::invalid(rt, name, "metadata.deletionTimestamp is immutable"));
                }
                if obj.pointer(deletion).is_some() && !has_finalizers(obj) {
                    self.check_default_service_cidr_delete(rt, name)?;
                }
            }
            if obj["spec"]["cidrs"] != json!(self.network.service_cidrs()) {
                return Err(ApiError::invalid(rt, name, "spec.cidrs must match the configured Service network"));
            }
        }
        if !is_service(rt) {
            return Ok(());
        }
        let finalizers = match meta(obj).get("finalizers").filter(|value| !value.is_null()) {
            Some(value) => value.as_array().filter(|list| list.iter().all(Value::is_string))
                .ok_or_else(|| ApiError::bad_request("metadata.finalizers must be an array of strings"))?
                .as_slice(),
            None => &[],
        };
        let mut errors = Vec::new();
        for finalizer in finalizers.iter().filter_map(Value::as_str) {
            for error in super::cel::lib::is_qualified_name(finalizer) {
                errors.push(format!("metadata.finalizers: Invalid value: {finalizer}: {error}"));
            }
        }
        if finalizers.iter().any(|f| f == "orphan") && finalizers.iter().any(|f| f == "foregroundDeletion") {
            errors.push("metadata.finalizers: Invalid value: finalizer orphan and foregroundDeletion cannot be both set".into());
        }
        if let Some(old) = old.filter(|old| meta(old).contains_key("deletionTimestamp")) {
            let existing = meta(old).get("finalizers").and_then(Value::as_array);
            if finalizers.iter().any(|finalizer| !existing.is_some_and(|list| list.contains(finalizer))) {
                errors.push("metadata.finalizers: Forbidden: no new finalizers can be added if the object is being deleted".into());
            }
        }
        if !errors.is_empty() {
            return Err(ApiError::invalid_fields(rt, name, &errors));
        }
        if let (Some(old), Some("status")) = (old, sub) {
            defaults::restore_stored_spec(old, obj);
            return Ok(());
        }
        super::fields::drop_typed_nulls(&rt.group, &rt.plural, obj);
        self.default_service(rt, obj, old, allocation)?;
        if let Some(old) = old {
            let generation = meta(old).get("generation").and_then(Value::as_i64).unwrap_or(1);
            obj["metadata"]["generation"] = json!(generation + i64::from(spec_part(old) != spec_part(obj)));
        }
        validate_builtin(rt, obj, old, name)?;
        let key = key_for(rt, Some(attrs.namespace), name);
        self.store.check_service_ports(&key, obj)
            .map(|_| ())
            .map_err(|error| ApiError::from_store(error, rt, name))
    }

    pub(super) fn default_service_fields(rt: &ResourceType, obj: &mut Value) -> Result<(), ApiError> {
        let name = name_of(obj);
        Self::default_service_spec(obj).map(|_| ()).map_err(|e| ApiError::invalid(rt, &name, e))
    }

    fn default_service_spec(obj: &mut Value) -> Result<&mut Value, String> {
        let object = obj.as_object_mut().ok_or("the Service must be an object")?;
        let spec = object.entry("spec").or_insert_with(|| json!({}));
        if !spec.is_object() {
            return Err("spec must be an object".into());
        }
        match &spec["type"] {
            Value::Null => spec["type"] = json!("ClusterIP"),
            Value::String(svc_type) if svc_type.is_empty() => spec["type"] = json!("ClusterIP"),
            Value::String(_) => {}
            _ => return Err("spec.type must be a string".into()),
        }
        if spec.get("sessionAffinity").is_none_or(|v| v.is_null() || v.as_str() == Some("")) {
            spec["sessionAffinity"] = json!("None");
        }
        if let Some(ports) = spec.get_mut("ports") {
            let ports = ports.as_array_mut().ok_or("spec.ports must be a list")?;
            for port in ports {
                if !port.is_object() {
                    return Err("spec.ports must contain objects".into());
                }
                if port.get("protocol").is_none_or(|v| v.is_null() || v.as_str() == Some("")) {
                    port["protocol"] = json!("TCP");
                }
                // Unset, 0 or "" (protobuf clients always send one) means the port.
                if port.get("targetPort").is_none_or(|t| *t == json!(0) || *t == json!("")) {
                    port["targetPort"] = port.get("port").cloned().unwrap_or(Value::Null);
                }
            }
        }
        let spec_fields = spec.as_object_mut().unwrap();
        default_client_ip_timeout(spec_fields);
        if spec["type"] == "LoadBalancer"
            && spec.get("allocateLoadBalancerNodePorts").is_none_or(Value::is_null)
        {
            spec["allocateLoadBalancerNodePorts"] = json!(true);
        }
        if super::service::externally_accessible_spec(spec)
            && spec.get("externalTrafficPolicy").is_none_or(|p| p.is_null() || p.as_str() == Some(""))
        {
            spec["externalTrafficPolicy"] = json!("Cluster");
        }
        Ok(spec)
    }

    fn default_service(
        &self,
        rt: &ResourceType,
        obj: &mut Value,
        old: Option<&Value>,
        allocation: &mut ServiceAllocation<'_>,
    ) -> Result<(), ApiError> {
        let name = name_of(obj);
        Self::default_service_fields(rt, obj)?;
        let load_balancer = super::service::is_load_balancer(obj);
        let externally_accessible = super::service::externally_accessible(obj);
        obj["status"] = old.and_then(|old| old.get("status")).cloned()
            .unwrap_or_else(|| json!({"loadBalancer": {}}));
        if !load_balancer && let Some(status) = obj["status"].as_object_mut() {
            status.insert("loadBalancer".into(), json!({}));
        }
        let spec = &mut obj["spec"];
        if !load_balancer && old.is_some_and(super::service::is_load_balancer) {
            for field in ["loadBalancerClass", "allocateLoadBalancerNodePorts"] {
                if spec.get(field) == old.and_then(|o| o["spec"].get(field)) {
                    spec.as_object_mut().unwrap().remove(field);
                }
            }
        }
        if !externally_accessible && old.is_some_and(super::service::externally_accessible)
            && spec.get("externalTrafficPolicy") == old.and_then(|o| o["spec"].get("externalTrafficPolicy"))
        {
            spec.as_object_mut().unwrap().remove("externalTrafficPolicy");
        }
        let svc_type = spec["type"].as_str().unwrap();
        let uses_node_ports = matches!(svc_type, "NodePort" | "LoadBalancer");
        let auto = !load_balancer || spec.get("allocateLoadBalancerNodePorts").and_then(Value::as_bool) != Some(false);
        settle_service_health_port(spec, old);
        // Drop fields that are unused by the effective Service type.
        if !uses_node_ports {
            if let Some(ports) = spec.get_mut("ports").and_then(Value::as_array_mut) {
                for port in ports {
                    if let Some(m) = port.as_object_mut() {
                        m.remove("nodePort");
                    }
                }
            }
        }
        if spec["type"] == "ExternalName" {
            if let Some(m) = spec.as_object_mut() {
                for f in ["clusterIP", "clusterIPs", "ipFamilies", "ipFamilyPolicy"] {
                    m.remove(f);
                }
            }
            return Ok(());
        }
        super::service_ips::default(self, spec, old, allocation)
            .map_err(|error| ApiError::invalid(rt, &name, error))?;
        if uses_node_ports {
            let old_ports: Vec<Value> = old
                .filter(|old| super::service::has_node_ports(old)
                    && (!super::service::is_load_balancer(old)
                        || old.pointer("/spec/allocateLoadBalancerNodePorts").and_then(Value::as_bool) != Some(false)))
                .and_then(|o| o.pointer("/spec/ports"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let old_numbers = old
                .map(super::store::service_port_numbers)
                .unwrap_or_default();
            let ServiceAllocation {
                pool,
                reserved,
                dry_run,
            } = allocation;
            let mut pool = pool.lock().unwrap();
            let mut used = self.used_node_ports();
            for claim in pool.iter() {
                if let Some(port) = claim
                    .strip_prefix("port:")
                    .and_then(|port| port.parse().ok())
                {
                    used.insert(port);
                }
            }
            let offset = i64::from(self.node_port_offset);
            let explicit: Vec<(usize, i64)> = spec
                .get("ports")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .enumerate()
                .filter_map(|(index, port)| explicit_node_port(port).map(|number| (index, number)))
                .collect();
            let mut claimed = HashSet::new();
            for (index, port) in &explicit {
                // A second entry in this Service may share the number. Another
                // Service, or an in-flight reservation, may not.
                if !old_numbers.contains(port) && used.contains(port) && !claimed.contains(port) {
                    return Err(occupied_service_port(rt, &name, Some(*index), *port));
                }
                claimed.insert(*port);
                reserve_service_port(
                    *dry_run,
                    &old_numbers,
                    &mut pool,
                    reserved,
                    &mut used,
                    *port,
                );
            }
            let old_health = old.and_then(|old| service_health_port(&old["spec"]));
            let requested_health = service_health_port(spec);
            if let Some(port) = requested_health {
                if old_health != Some(port) && used.contains(&port) {
                    return Err(occupied_service_port(rt, &name, None, port));
                }
                reserve_service_port(*dry_run, &old_numbers, &mut pool, reserved, &mut used, port);
            }
            if auto && old.is_none() {
                let mut hinted: HashMap<i64, i64> = HashMap::new();
                if let Some(ports) = spec.get("ports").and_then(Value::as_array) {
                    for port in ports {
                        if let (Some(number), Some(np)) =
                            (service_port_number(port), explicit_node_port(port))
                        {
                            hinted.entry(number).or_insert(np);
                        }
                    }
                }
                let mut chosen: HashMap<i64, i64> = HashMap::new();
                if let Some(ports) = spec.get_mut("ports").and_then(Value::as_array_mut) {
                    for port in ports {
                        let Some(number) = service_port_number(port) else {
                            continue;
                        };
                        if let Some(np) = explicit_node_port(port) {
                            chosen.entry(number).or_insert(np);
                            continue;
                        }
                        if let Some(np) = chosen
                            .get(&number)
                            .copied()
                            .or_else(|| hinted.get(&number).copied())
                        {
                            port["nodePort"] = json!(np);
                            chosen.insert(number, np);
                            continue;
                        }
                        let np = allocate_service_port(
                            offset,
                            *dry_run,
                            &old_numbers,
                            &mut pool,
                            reserved,
                            &mut used,
                        )?;
                        port["nodePort"] = json!(np);
                        chosen.insert(number, np);
                    }
                }
            } else if auto && let Some(ports) = spec.get_mut("ports").and_then(Value::as_array_mut) {
                // The last stored port of a name keeps that NodePort, including "".
                let mut by_name: HashMap<String, i64> = HashMap::new();
                for old_port in &old_ports {
                    if let Some(np) = explicit_node_port(old_port) {
                        by_name.insert(service_port_name(old_port).to_string(), np);
                    }
                }
                let old_named: HashSet<i64> = by_name.values().copied().collect();
                let mut requested: HashSet<i64> = explicit.iter().map(|(_, port)| *port).collect();
                if let Some(health) = requested_health {
                    requested.insert(health);
                }
                let mut blocked: HashSet<i64> =
                    requested.intersection(&old_named).copied().collect();
                if let Some(health) = old_health {
                    blocked.insert(health);
                }
                for port in ports.iter_mut() {
                    if explicit_node_port(port).is_some() {
                        continue;
                    }
                    let restored = by_name
                        .get(service_port_name(port))
                        .copied()
                        .filter(|np| !blocked.contains(np));
                    let np = if let Some(np) = restored {
                        np
                    } else {
                        allocate_service_port(
                            offset,
                            *dry_run,
                            &old_numbers,
                            &mut pool,
                            reserved,
                            &mut used,
                        )?
                    };
                    used.insert(np);
                    port["nodePort"] = json!(np);
                }
            }
            if service_needs_health_port(spec) && service_health_port_unset(spec) {
                spec["healthCheckNodePort"] = json!(allocate_service_port(
                    offset,
                    *dry_run,
                    &old_numbers,
                    &mut pool,
                    reserved,
                    &mut used,
                )?);
            }
        }
        Ok(())
    }

    pub(super) fn service_allocation(&self, dry_run: bool) -> ServiceAllocation<'_> {
        ServiceAllocation {
            pool: &self.allocated,
            reserved: Vec::new(),
            dry_run,
        }
    }

    /// Recheck new addresses under a lock at commit. Allocation and
    /// validating admission may have raced another Service write.
    async fn lock_service_ips(
        &self, rt: &ResourceType, obj: &Value, old: Option<&Value>,
    ) -> Result<Option<tokio::sync::MutexGuard<'_, ()>>, ApiError> {
        if !is_service(rt) {
            return Ok(None);
        }
        let ips: Vec<_> = super::ip::service_ips(obj)
            .filter(|ip| old.is_none_or(|old| !super::ip::service_ips(old).any(|existing| existing == *ip)))
            .collect();
        if ips.is_empty() {
            return Ok(None);
        }
        let lock = self.service_write.lock().await;
        if let Some(old) = old {
            let key = key_for(rt, meta(old).get("namespace").and_then(Value::as_str), &name_of(old));
            if self.store.resource_version_of(&key) != resource_version(old) {
                // The fenced commit will report the conflict so an
                // unconditional write can try again with current ownership.
                return Ok(Some(lock));
            }
        }
        let used = self.store.service_ip_usage();
        if let Some(ip) = ips.iter().find(|ip| used.contains_key(*ip)) {
            return Err(ApiError::invalid(rt, &name_of(obj), format!("spec.clusterIPs: {ip} is already allocated")));
        }
        Ok(Some(lock))
    }

    fn used_node_ports(&self) -> HashSet<i64> {
        let (services, _) = self.store.list("", "services", None);
        services
            .iter()
            .flat_map(super::store::service_port_numbers)
            .collect()
    }

    fn after_write(
        &self,
        rt: &ResourceType,
        stored: &Value,
        peer: Option<&EventPeerView>,
    ) -> Result<(), StoreError> {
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
        self.mirror_event_in_term(group, stored, observed, None)
    }

    fn mirror_event_in_term(
        &self,
        group: &str,
        stored: &Value,
        observed: Option<&EventPeerView>,
        term: Option<u64>,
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
            let mut mutation = Mutation::new(MutationKind::Create, key, Some(mirrored), None)?;
            mutation.precondition = precondition;
            mutation.term = term;
            return self.store.commit_mutation(mutation).map(|_| ());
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
        let mut mutation = Mutation::new(MutationKind::Update, key.clone(), Some(mirrored), Some(peer_revision))?;
        mutation.precondition = precondition;
        mutation.term = term;
        let result = self.store.commit_mutation(mutation);
        if matches!(result, Err(StoreError::Conflict)) {
            // The deletion reconciler and the request can both try to mirror
            // this exact committed write. A different primary or peer still
            // needs to surface as a conflict without replaying the mutation.
            let (source, peer) = self.store.event_pair(&source_key, &key);
            if source.is_some_and(|(current, _)| current == revision)
                && let Some((peer_revision, current)) = peer
                && peer_revision > revision
            {
                let mut exact = events::convert(other_group, stored.clone());
                events::mark_mirror(&mut exact, revision);
                if same_content(&current, &exact) {
                    return Ok(());
                }
            }
        }
        result.map(|_| ())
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
            commit: Default::default(),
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
        object: Option<Value>,
        expected: Option<u64>,
        precondition: Option<(ObjectKey, u64)>,
        absent: Option<ObjectKey>,
    ) -> Result<Value, StoreError> {
        self.commit_guarded_with_fence(kind, key, object, expected, (precondition, absent), Default::default())
    }

    fn commit_guarded_with_fence(
        &self,
        kind: MutationKind,
        key: ObjectKey,
        mut object: Option<Value>,
        expected: Option<u64>,
        (precondition, absent): PeerMutationGuard,
        fence: super::store::CommitFence,
    ) -> Result<Value, StoreError> {
        if event_peer(&key).is_some() && let Some(object) = &mut object {
            events::strip_provenance(object);
        }
        let mut mutation = Mutation::new(kind, key, object, expected)?.with_fence(fence);
        mutation.precondition = precondition;
        mutation.absent = absent;
        self.store.commit_mutation(mutation)
    }

    fn delete_event_fenced(
        &self, key: &ObjectKey, mut event: Value, expected: Option<u64>, fence: &EventDeleteFence,
    ) -> Result<Value, StoreError> {
        if let Some(backend) = &self.etcd {
            let mutation = Mutation::new(MutationKind::Delete, key.clone(), None, expected)?.with_fence(fence.commit.clone());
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
            self.commit_guarded_with_fence(
                MutationKind::Update,
                key.clone(),
                Some(event),
                Some(revision),
                (precondition, absent),
                fence.commit.clone(),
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
                    match self.commit_guarded_with_fence(
                        MutationKind::Delete, fence.key.clone(), None, Some(peer_rv), (Some((key.clone(), revision)), None), fence.commit.clone(),
                    ) {
                        Ok(_) | Err(StoreError::NotFound) => {}
                        Err(error) => return Err(error),
                    }
                    // The peer delete committed only at the observed revision.
                    // The primary delete fails if that key was recreated.
                    self.commit_guarded_with_fence(
                        MutationKind::Delete,
                        key.clone(),
                        None,
                        Some(revision),
                        (None, Some(fence.key.clone())),
                        fence.commit.clone(),
                    )
                }
                // A different event, or no peer, stays. The check is the same
                // mutation as the primary delete.
                EventDeleteAction::Leave(Some(peer_rv)) => self.commit_guarded_with_fence(
                    MutationKind::Delete,
                    key.clone(),
                    None,
                    Some(revision),
                    (Some((fence.key.clone(), peer_rv)), None),
                    fence.commit.clone(),
                ),
                EventDeleteAction::Leave(None) => self.commit_guarded_with_fence(
                    MutationKind::Delete,
                    key.clone(),
                    None,
                    Some(revision),
                    (None, Some(fence.key.clone())),
                    fence.commit.clone(),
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
                // Keep the authoritative payload and user finalizers.
                let mut reconciled = events::convert(&key.group, peer.clone());
                copy_event_deletion_meta(&event, reconciled["metadata"].as_object_mut().unwrap());
                if !peer_deleting {
                    events::carry_deletion_propagation(&event, resource_version(peer), &mut reconciled);
                }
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
        if is_crd(rt) {
            self.sync_crd_registration(gone);
        }
    }

    // -----------------------------------------------------------------------
    // Watch

    async fn watch(self: &Arc<Self>, rt: &ResourceType, ns: Option<&str>, req: &Req, seat: Option<apf::Seat>) -> Result<Response<Body>, ApiError> {
        const INITIAL_EVENT_BATCH_BYTES: usize = 256 * 1024;

        let timeout = req.q("timeoutSeconds")
            .and_then(|t| t.parse::<u64>().ok())
            .filter(|&seconds| seconds != 0)
            .map(Duration::from_secs)
            .unwrap_or(DEFAULT_WATCH_TIMEOUT);
        let deadline = tokio::time::Instant::now().checked_add(timeout)
            .ok_or_else(|| ApiError::bad_request("timeoutSeconds is out of range"))?;
        let initialization_timeout = || ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Timeout", "timed out initializing the watch");
        let labels = LabelSelector::parse(req.q("labelSelector").unwrap_or_default())
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let fields = FieldSelector::parse(req.q("fieldSelector").unwrap_or_default())
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let guard = self.node_collection_guard(rt, &fields, req)?;
        let scope = super::isolation::Collection::open(self, req.user.as_ref(),
            super::rbac::attributes_of(req.method.as_str(), &req.path, &req.query))?;
        let send_initial = req.q("sendInitialEvents") == Some("true");
        let since = match req.q("resourceVersion") {
            None | Some("0") => None,
            Some(_) if send_initial => None,
            Some(raw) => Some(raw.parse::<u64>().map_err(|_| ApiError::bad_request("invalid resourceVersion"))?),
        };
        let filter_ns = if rt.namespaced { ns.map(str::to_string) } else { None };
        let is_event = event_mirror_group(&rt.group, &rt.plural).is_some();
        let watch_resource = if is_event { events::WATCH_RESOURCE.into() } else { rt.plural.clone() };
        let selective = !labels.is_empty() || req.q("fieldSelector").is_some();
        let pod_defaults = is_pods(rt);
        // With a selector, an object that stops matching is DELETED for the
        // watcher and one that starts matching is ADDED: track which match.
        let resumed = since.is_some();
        let mut seen: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
        let wanted = {
            let (group, plural, filter_ns) = (rt.group.clone(), watch_resource, filter_ns.clone());
            move |k: &ObjectKey| k.group == group && k.resource == plural && filter_ns.as_ref().is_none_or(|ns| &k.namespace == ns)
        };
        let mut initial: VecDeque<Value> = VecDeque::new();
        let (subscription, floor) = match since {
            Some(rv) => match if guard.as_ref().is_some_and(|guard| !guard.includes_revision(rv))
                || scope.as_ref().is_some_and(|scope| !scope.includes_revision(rv)) {
                Err(StoreError::Gone)
            } else {
                self.store.subscribe_for(Some(rv), &wanted)
            } {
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
                let list_rv = if is_event {
                    if tokio::time::Instant::now() >= deadline {
                        return Err(initialization_timeout());
                    }
                    let (pairs, list_rv) = self.store.raw_event_snapshot(&rt.group, filter_ns.as_deref());
                    let mut work = 0;
                    for (i, pair) in pairs.enumerate() {
                        if work >= INITIAL_EVENT_BATCH_BYTES || (i > 0 && i % 128 == 0) {
                            tokio::task::yield_now().await;
                            work = 0;
                        }
                        if tokio::time::Instant::now() >= deadline {
                            return Err(initialization_timeout());
                        }
                        work += pair.iter().flatten().map(|raw| raw.len()).sum::<usize>();
                        let Some(obj) = events::logical_raw(&rt.group, pair) else { continue };
                        if labels.matches(&obj) && fields.matches(&obj) {
                            if selective {
                                seen.insert(item_cursor(&obj), true);
                            }
                            let mut event = json!({"type": "ADDED"});
                            event["object"] = obj;
                            initial.push_back(event);
                        }
                    }
                    list_rv
                } else {
                    let (items, list_rv) = self.store.list_raw(&rt.group, &rt.plural, filter_ns.as_deref());
                    // Parse large snapshots cooperatively so controller writes
                    // and agent heartbeats can run on the same runtime.
                    for (i, (_, raw)) in items.into_iter().enumerate() {
                        if i % 128 == 0 {
                            if tokio::time::Instant::now() >= deadline {
                                return Err(initialization_timeout());
                            }
                            if i > 0 {
                                tokio::task::yield_now().await;
                            }
                        }
                        let Ok(obj) = serde_json::from_slice(&raw) else { continue };
                        if rt.custom || (labels.matches(&obj) && fields.matches_with_pod_defaults(&obj, pod_defaults)) {
                            if selective && !rt.custom {
                                seen.insert(item_cursor(&obj), true);
                            }
                            initial.push_back(json!({"type": "ADDED", "object": obj}));
                        }
                    }
                    list_rv
                };
                if send_initial {
                    initial.push_back(json!({"type": "BOOKMARK", "object": {
                        "kind": rt.kind, "apiVersion": rt.api_version(),
                        "metadata": {"resourceVersion": list_rv.to_string(), "annotations": {"k8s.io/initial-events-end": "true"}},
                    }}));
                }
                (sub, list_rv)
            }
        };

        if tokio::time::Instant::now() >= deadline {
            return Err(initialization_timeout());
        }
        let bookmarks = req.q("allowWatchBookmarks") == Some("true");
        let as_table = req.wants_table();
        let as_partial = req.wants_partial();
        let convert_builtin = versioned_builtin(rt) || is_pods(rt) || is_persistent_volume_claim(rt);
        let rt = rt.clone();
        let (tx, rx) = mpsc::channel::<Bytes>(64);
        let open_watch = self.metrics.watch_started();
        let state = self.clone();
        // A disconnected client must still close the sender immediately.
        let rx = Arc::new(std::sync::Mutex::new(rx));
        let weak_rx = Arc::downgrade(&rx);

        let deliver = async move {
            let send = async |line: Bytes| {
                if tokio::time::Instant::now() >= deadline {
                    return false;
                }
                match tokio::time::timeout_at(deadline, tx.send(line)).await {
                    Ok(result) => result.is_ok(),
                    Err(_) => {
                        // Only a send blocked on a full channel can discard
                        // queued frames. Normal expiry leaves them for Hyper.
                        if let Some(rx) = weak_rx.upgrade() {
                            let mut rx = rx.lock().unwrap();
                            if rx.capacity() == 0 {
                                while rx.try_recv().is_ok() {}
                            }
                        }
                        false
                    }
                }
            };
            // Use the same watched version for current and previous objects.
            let custom_view = async |object: Value| {
                state.served_as(&rt, vec![object.clone()]).await.map(|mut v| v.remove(0)).unwrap_or(object)
            };
            let view = async |e: &WatchEvent| WatchEvent {
                rv: e.rv, key: e.key.clone(), event: e.event, object: custom_view(e.object.clone()).await,
            };
            let matches = |obj: &Value| labels.matches(obj) && fields.matches_with_pod_defaults(obj, pod_defaults);
            // Initial, replayed and live events share one set of headers.
            let table_header_sent = std::sync::atomic::AtomicBool::new(false);
            let encode = |mut event: Value| -> Bytes {
                if convert_builtin && event["type"] != "ERROR" && event["type"] != "BOOKMARK" {
                    event["object"] = serve_client_object(&rt, event["object"].take());
                }
                if event["type"] == "ERROR" {
                    // A Status, sent as is.
                } else if as_table {
                    // A raw bookmark can make a reflector that rejected all
                    // Table rows believe it has synced an empty snapshot.
                    let obj = event["object"].take();
                    let rv = resource_version(&obj).unwrap_or(0);
                    event["object"] = table::build(&rt, vec![obj], rv, true);
                    if table_header_sent.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        event["object"]["columnDefinitions"] = Value::Null;
                    }
                } else if as_partial {
                    event["object"] = partial_metadata(&event["object"]);
                }
                let mut line = serde_json::to_vec(&event).unwrap_or_default();
                line.push(b'\n');
                Bytes::from(line)
            };
            // Live delivery, replay and lag recovery all stop at the same
            // identity transition and require a fresh list.
            let guard_current = || guard.as_ref().is_none_or(|guard| guard.valid(&state))
                && scope.as_ref().is_none_or(|scope| scope.valid(&state));
            let send_change = async |e: &WatchEvent, seen: &mut std::collections::HashMap<String, bool>| {
                if !wanted(&e.key) {
                    return true;
                }
                if !guard_current() {
                    return false;
                }
                if e.event == super::store::EventType::Invalidated {
                    if e.object.as_array().is_some_and(|objects| {
                        objects.iter().any(|object| labels.matches(object) && fields.matches(object))
                    }) {
                        let status = watch_expired(format!("Event identity changed at resource version {}. Relist to resume.", e.rv));
                        let _ = send(encode(status)).await;
                        return false;
                    }
                    // On resume, remember the exit so reentry is ADDED.
                    let key = format!("{}/{}", e.key.namespace, e.key.name);
                    if resumed {
                        seen.insert(key, false);
                    } else {
                        seen.remove(&key);
                    }
                    return true;
                }
                let now = matches(&e.object);
                let pod_guard = guard.as_ref().filter(|_| pod_defaults);
                if selective && resumed && e.event == super::store::EventType::Modified && (!now || pod_guard.is_some()) {
                    let key = format!("{}/{}", e.key.namespace, e.key.name);
                    if let std::collections::hash_map::Entry::Vacant(slot) = seen.entry(key) {
                        // The first update after resume may itself be the
                        // selector exit. Recover membership before that write.
                        if let Some(previous) = state.store.previous_object(e) {
                            let previous = if rt.custom {
                                let previous = custom_view(previous).await;
                                if !guard_current() {
                                    return false;
                                }
                                previous
                            } else {
                                previous
                            };
                            let matched = pod_guard.is_none_or(|guard| guard.owns_pod(&previous)) && matches(&previous);
                            slot.insert(matched);
                        } else if !now && pod_guard.is_some_and(|guard| guard.owns_pod(&e.object)) {
                            let status = watch_expired("Previous Pod selection is unavailable. Relist to resume.".into());
                            let _ = send(encode(status)).await;
                            return false;
                        }
                    }
                }
                let kind = if selective {
                    classify_watch_change(e, seen, resumed, now)
                } else {
                    now.then(|| e.event.as_str())
                };
                if let Some(kind) = kind {
                    // A scoped kubelet watch never returns the new object of
                    // an assignment that has stopped matching its selector.
                    if pod_guard.is_some_and(|guard| !guard.owns_pod(&e.object)) {
                        let status = watch_expired("Pod assignment changed. Relist to resume.".into());
                        let _ = send(encode(status)).await;
                        return false;
                    }
                    let event = json!({"type": kind, "object": e.object});
                    return send(encode(event)).await;
                }
                true
            };
            // APF counts a watch until the initial snapshot or replay is
            // enqueued. The live stream does not occupy a seat.
            let initialized = async {
                let mut initial = initial;
                if rt.custom {
                    let mut kept = VecDeque::new();
                    for (i, mut ev) in initial.into_iter().enumerate() {
                        if i > 0 && i % 128 == 0 {
                            tokio::task::yield_now().await;
                        }
                        if ev["type"] == "ADDED" {
                            let obj = ev["object"].take();
                            let obj = custom_view(obj).await;
                            if !(labels.matches(&obj) && fields.matches(&obj)) {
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
                let mut work = 0;
                for event in initial {
                    if !guard_current() {
                        return None;
                    }
                    if is_event {
                        if work >= INITIAL_EVENT_BATCH_BYTES {
                            tokio::task::yield_now().await;
                            work = 0;
                        }
                        if tx.is_closed() || tokio::time::Instant::now() >= deadline {
                            return None;
                        }
                    }
                    let line = encode(event);
                    if is_event {
                        if tokio::time::Instant::now() >= deadline {
                            return None;
                        }
                        work += line.len();
                    }
                    if !send(line).await {
                        return None;
                    }
                }
                let mut last_rv = floor;
                let super::store::Subscription { backlog, live } = subscription;
                for (i, e) in backlog.iter().enumerate() {
                    if i > 0 && i % 128 == 0 {
                        tokio::task::yield_now().await;
                    }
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
                            return None;
                        }
                    }
                }
                Some((last_rv, live))
            };
            let result = tokio::select! {
                _ = tx.closed() => return,
                result = initialized => result,
            };
            let Some((mut last_rv, mut live)) = result else { return };
            drop(seat);
            let mut seen_rv = last_rv;
            let mut skip_through = last_rv;
            let mut sent_rv = last_rv;
            let mut last_bookmark = 0u64;
            let mut delivery_rv = last_rv;
            let mut delivered = HashSet::new();
            let mut tick = (bookmarks || guard.is_some() || scope.is_some()).then(|| {
                let period = Duration::from_secs(if bookmarks { 30 } else { 5 });
                tokio::time::interval_at(tokio::time::Instant::now() + period, period)
            });
            let mut expiry = std::pin::pin!(tokio::time::sleep_until(deadline));
            loop {
                tokio::select! {
                    _ = tx.closed() => return,
                    _ = &mut expiry => return,
                    _ = async { tick.as_mut().unwrap().tick().await }, if tick.is_some() => {
                        crate::changes::WATCH_TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if tx.is_closed() || !guard_current() {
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
                                    let _ = send(encode(expired_event(sent_rv, state.store.current_rv()))).await;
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
                            if !send(encode(bookmark)).await {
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
                                let _ = send(encode(expired_event(skip_through, state.store.current_rv()))).await;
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
                                    let _ = send(encode(expired_event(skip_through, state.store.current_rv()))).await;
                                    return;
                                }
                            }
                            last_rv = sent_rv.max(skip_through);
                        }
                        Err(broadcast::error::RecvError::Closed) => {
                            if state.etcd.is_some() {
                                let _ = send(encode(expired_event(last_rv, state.store.current_rv()))).await;
                            }
                            return;
                        }
                    },
                }
            }
        };
        // Backstop conversions and lag replay without racing a blocked
        // send's deadline. A slow conversion never discards queued frames.
        tokio::spawn(async move {
            let _open_watch = open_watch;
            let backstop = deadline.checked_add(Duration::from_millis(250)).unwrap_or(deadline);
            let _ = tokio::time::timeout_at(backstop, deliver).await;
        });

        let stream = futures_util::stream::poll_fn(move |cx| {
            rx.lock().unwrap().poll_recv(cx).map(|frame| frame.map(|bytes| Ok::<_, std::io::Error>(Frame::data(bytes))))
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

impl ApiState {
    /// One controller timer per name. Re-read both physical rows at expiry,
    /// preserving the peer revision fence used by ordinary Event deletes.
    pub(crate) fn expire_event(&self, ns: &str, name: &str) -> Result<super::controllers::Requeue, ApiError> {
        let now = chrono::Utc::now();
        let mut next = None;
        for group in EVENT_GROUPS {
            let key = ObjectKey::new(group, "events", ns, name);
            let peer = event_peer(&key).unwrap();
            let rt = self.builtin(group, "events");
            let Some((storage, old, view)) = self
                .observe_event_storage(key.clone(), peer)
                .map_err(|e| ApiError::from_store(e, &rt, name))?
            else {
                continue;
            };
            if storage != key || event_delete_pending(&old) {
                continue;
            }
            let Some(last) = event_last_seen(&old) else { continue };
            let remaining = last.signed_duration_since(now) + chrono::Duration::from_std(EVENT_TTL).unwrap();
            if remaining > chrono::Duration::zero() {
                let delay = remaining.to_std().unwrap_or(EVENT_TTL);
                next = Some(next.map_or(delay, |previous: Duration| previous.min(delay)));
            } else {
                let revision = resource_version(&old);
                self.delete_object_observed(
                    &rt,
                    &storage,
                    events::convert(group, old),
                    revision,
                    None,
                    None,
                    Some(&view),
                )
                .map_err(|e| ApiError::from_store(e, &rt, name))?;
            }
        }
        Ok(next)
    }
}

/// When a core/v1 Event was last recorded: the latest of its timestamps.
fn event_last_seen(event: &Value) -> Option<chrono::DateTime<chrono::Utc>> {
    ["/lastTimestamp", "/deprecatedLastTimestamp", "/eventTime", "/series/lastObservedTime", "/firstTimestamp", "/deprecatedFirstTimestamp", "/metadata/creationTimestamp"]
        .iter()
        .filter_map(|p| event.pointer(p).and_then(Value::as_str))
        .filter_map(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&chrono::Utc))
        .max()
}

fn classify_watch_change(
    e: &WatchEvent,
    seen: &mut HashMap<String, bool>,
    resumed: bool,
    matches: bool,
) -> Option<&'static str> {
    let id = format!("{}/{}", e.key.namespace, e.key.name);
    if e.event == super::store::EventType::Deleted {
        return (seen.remove(&id).unwrap_or(false) || matches).then_some("DELETED");
    }
    // Fresh watches know the complete matching set. Only resumed watches
    // need to distinguish a known non-match from an unknown object.
    if !resumed && !matches {
        return (seen.remove(&id) == Some(true)).then_some("DELETED");
    }
    let before = seen.insert(id, matches).unwrap_or(resumed && matches);
    match (before, matches) {
        (false, true) => Some("ADDED"),
        (true, true) => Some(e.event.as_str()),
        (true, false) => Some("DELETED"),
        (false, false) => None,
    }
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

struct InternalAdmission<'a> {
    rt: &'a ResourceType,
    operation: &'static str,
    namespace: &'a str,
    name: &'a str,
    sub: Option<&'a str>,
    old: Option<&'a Value>,
}

fn is_pod_spec_preserving_subresource(rt: &ResourceType, sub: Option<&str>) -> bool {
    is_pods(rt) && matches!(sub, Some("status" | "ephemeralcontainers" | "resize"))
}

fn pod_subresource_version(
    rt: &ResourceType,
    sub: Option<&str>,
    name: &str,
    old: &Value,
    supplied: Option<u64>,
) -> Result<Option<u64>, ApiError> {
    if !is_pod_spec_preserving_subresource(rt, sub) {
        return Ok(supplied);
    }
    let observed = resource_version(old);
    if supplied.is_some_and(|rv| rv != 0 && Some(rv) != observed) {
        return Err(ApiError::from_store(StoreError::Conflict, rt, name));
    }
    Ok(observed)
}

/// Built-in Pod affinity checks on the object mutating admission returned.
/// Create materializes matchLabelKeys first. An update keeps an error the
/// stored object already had, and keeps a same-manager selector that
/// `prepare_update` restored before the webhook ran.
fn enforce_effective_pod_affinity(attrs: &admission::Attributes<'_>, obj: &mut Value) -> Result<(), ApiError> {
    if !is_pods(attrs.rt) || !matches!(attrs.operation, "CREATE" | "UPDATE") {
        return Ok(());
    }
    if let Some(old) = attrs.old {
        for field in ["name", "namespace", "uid", "creationTimestamp"] {
            if meta(obj).get(field) != meta(old).get(field) {
                let error = format!("metadata.{field}: Invalid value: field is immutable");
                return Err(ApiError::invalid_fields(attrs.rt, attrs.name, &[error]));
            }
        }
    }
    if attrs.sub == Some("resize") && let Some(old) = attrs.old {
        *obj = super::resize::prepare(old, obj)
            .map_err(|errors| ApiError::invalid_fields(attrs.rt, attrs.name, &errors))?;
        return Ok(());
    }
    if let Some(sub) = attrs.sub {
        if matches!(sub, "status" | "ephemeralcontainers") && let Some(old) = attrs.old {
            let ephemeral = (sub == "ephemeralcontainers")
                .then(|| obj.pointer("/spec/ephemeralContainers").cloned())
                .flatten();
            let fields = obj.as_object_mut().ok_or_else(|| ApiError::bad_request("Pod must be an object"))?;
            if let Some(mut spec) = old.get("spec").cloned() {
                if let Some(ephemeral) = ephemeral && let Some(spec) = spec.as_object_mut() {
                    spec.insert("ephemeralContainers".into(), ephemeral);
                }
                fields.insert("spec".into(), spec);
            } else {
                fields.remove("spec");
            }
            if sub == "ephemeralcontainers" {
                validate_builtin(attrs.rt, obj, Some(old), attrs.name)?;
            }
        }
        return Ok(());
    }
    // Clients predating Pod-level resources can omit the whole budget on update.
    if let Some(budget) = attrs.old.and_then(|old| old.pointer("/spec/resources")).filter(|v| v.is_object())
        && obj["spec"].is_object() && obj["spec"]["resources"].is_null()
    {
        obj["spec"]["resources"] = budget.clone();
    }
    // Keep the pre-binding resource edits supported by earlier litek8s
    // releases. A bound Pod needs the resize strategy and node admission.
    if attrs.old.is_some_and(|old| pod_node_assignment(old).is_some()
        && !super::resize::resources_equal(&old["spec"]["resources"], &obj["spec"]["resources"]))
    {
        return Err(ApiError::invalid_fields(attrs.rt, attrs.name, &[
            "spec.resources: Forbidden: a bound Pod's resource reservation cannot be changed".into(),
        ]));
    }
    if attrs.old.is_some_and(|old| pod_node_assignment(old).is_some() && super::resize::resources_changed(old, obj)) {
        return Err(ApiError::invalid_fields(attrs.rt, attrs.name, &["spec: Forbidden: pod container resources can only be changed through pods/resize".into()]));
    }
    defaults::normalize_pod_affinity_values(obj);
    if attrs.operation == "CREATE" {
        defaults::pod_affinity_selectors(obj);
    }
    let mut errs = super::validation::pod_affinity_errors(obj, attrs.old);
    if !errs.is_empty() && let Some(old) = attrs.old {
        let prior = super::validation::pod_affinity_errors(old, None);
        errs.retain(|err| !prior.contains(err));
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(ApiError::invalid_fields(attrs.rt, &name_of(obj), &errs))
    }
}

impl ApiState {
    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn store_arc(&self) -> Arc<Store> {
        self.store.clone()
    }

    pub(super) fn attach_ha(&self, cluster: Arc<super::ha::Cluster>) {
        self.store.set_replicator(cluster.clone());
        let _ = self.ha.set(cluster);
    }

    /// This server's part of an HA control plane, if it is one.
    pub fn ha(&self) -> Option<Arc<super::ha::Cluster>> {
        self.ha.get().cloned()
    }

    pub(super) fn etcd_backend(&self) -> Option<&super::etcd::Backend> {
        self.etcd.as_deref()
    }

    pub(crate) fn etcd_multi(&self) -> Option<&super::etcd::multi::Multi> {
        self.etcd.as_ref()?.multi()
    }

    pub(crate) async fn etcd_agent_peer(&self) -> Result<Option<(&super::ha::net::Peers, String)>> {
        let Some((backend, multi)) = self.etcd.as_ref().and_then(|backend| Some((backend, backend.multi()?))) else {
            return Ok(None);
        };
        let writer = backend.barrier(None).await?.context("there is no active etcd writer")?;
        if writer.address != multi.address {
            return Ok(Some((&multi.peers, writer.address)));
        }
        anyhow::ensure!(multi.term() == Some(writer.term), "the etcd writer is catching up or stepping down");
        Ok(None)
    }

    pub(super) fn trusts_etcd_peer(&self, presented: &str, conn: &super::authn::Conn) -> bool {
        conn.encrypted && self.etcd_multi().is_some_and(|multi| {
            super::authn::constant_time_eq(presented.as_bytes(), multi.peers.secret().as_bytes())
        })
    }

    pub(super) fn trusts_raft_forward(&self, headers: &hyper::HeaderMap, conn: &super::authn::Conn) -> bool {
        if !conn.encrypted {
            return false;
        }
        self.ha.get().is_some_and(|cluster| {
            if let Some(peer) = &conn.peer {
                peer.valid_now()
                    && headers.get(super::ha::net::FORWARDED_HEADER).and_then(|value| value.to_str().ok()) == Some(peer.name.as_str())
                    && cluster.peer_member(&peer.name).is_some()
            } else {
                cluster.accepts_legacy_peer() && headers.get(super::authn::FORWARDED_AUTH_HEADER)
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|secret| super::authn::constant_time_eq(secret.as_bytes(), cluster.peers.secret().as_bytes()))
            }
        })
    }

    /// Whether this server runs the cluster's singletons (and writes their
    /// status): always on a single server, the leader in HA.
    pub(crate) fn leads(&self) -> bool {
        if let Some(multi) = self.etcd_multi() {
            return multi.term().is_some_and(|term| super::etcd::multi::current_term() == Some(term));
        }
        self.ha.get().is_none_or(|c| c.is_leader())
    }

    /// Raft or external etcd writer term. `None` on a single server.
    /// A controller write captured under one term must not commit under the next.
    pub(crate) fn leader_epoch(&self) -> Option<u64> {
        if self.etcd_multi().is_some() {
            return super::etcd::multi::current_term().and_then(|term| u64::try_from(term).ok());
        }
        self.ha.get().map(|cluster| cluster.status().term)
    }

    /// The pod CIDR of a server's own node: allocated by the leader in HA,
    /// so two servers never hand out the same block.
    async fn allocate_local_pod_cidrs(&self, node: &str, previous: Option<&join::JoinResponse>, provided_node_ip: Option<std::net::IpAddr>, provided_node_ip_v6: Option<std::net::Ipv6Addr>) -> Result<Vec<String>> {
        let requested = previous.map(|j| j.pod_cidr.as_str());
        if let Some(cluster) = self.ha() {
            if let Some(addr) = cluster.leader_addr() {
                let v: Value = cluster
                    .peers
                    .call_json(&addr, Method::POST, "/podcidr", &json!({"node": node, "requested": requested, "providedNodeIP": provided_node_ip}), Duration::from_secs(30))
                    .await?;
                // The Node the leader just wrote, here too (it gets labeled next).
                let _ = cluster.read_barrier().await;
                return v["cidr"].as_str().map(|cidr| vec![cidr.to_string()]).context("the leader allocated no Pod CIDR");
            }
        }
        let annotation = join::provided_node_ip_annotation(provided_node_ip, provided_node_ip_v6);
        join::allocate_pod_cidrs(self, node, requested, previous.and_then(|j| j.pod_cidr_v6.as_deref()), annotation.as_deref()).map_err(|e| anyhow::anyhow!("{e}"))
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
        let build = || {
            let legacy_secret = if cluster.peers.uses_mtls() { "" } else { cluster.peers.secret() };
            let mut request = forwarded_request(req, addr, path.as_deref().unwrap_or(&req.path), legacy_secret, None)?;
            request.headers_mut().insert(FORWARDED_HEADER, HeaderValue::from_str(&cluster.name)?);
            Ok(request)
        };
        let unreachable = |e| forward_error(addr, e);
        if write {
            let (mut parts, bytes) = cluster.peers.send(addr, Duration::from_secs(60), build).await.map_err(unreachable)?;
            capture_forwarded_write(req, parts.status);
            if let Some(index) = parts.headers.get(APPLIED_HEADER).and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()) {
                cluster.wait_applied(index, Duration::from_secs(10)).await;
            }
            parts.headers.remove(hyper::header::TRANSFER_ENCODING);
            parts.headers.remove(hyper::header::CONTENT_LENGTH);
            return Ok(Response::from_parts(parts, full(bytes)));
        }
        let resp = cluster.peers.open(addr, build().map_err(unreachable)?).await.map_err(unreachable)?;
        Ok(relay_response(req, resp, true))
    }

    async fn forward_etcd(&self, peers: &super::ha::net::Peers, writer: &super::etcd::multi::Writer, req: &Req) -> Result<Response<Body>, ApiError> {
        let addr = &writer.address;
        let build = || forwarded_request(req, addr, &req.path, peers.secret(), Some(writer.term));
        let timeout = Duration::from_secs(60);
        let request = build().map_err(|error| forward_error(addr, error).0)?;
        let resp = tokio::time::timeout(timeout, peers.open(addr, request)).await
            .context("waiting for the etcd writer")
            .and_then(|result| result)
            .map_err(|error| forward_error(addr, error).0)?;
        Ok(relay_etcd_response(req, resp))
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
    /// Pod affinity is checked on the object the mutating webhooks return,
    /// before validating admission.
    fn admit_internal(
        &self, admission: &InternalAdmission<'_>, obj: Value, allocation: &mut ServiceAllocation<'_>,
    ) -> Result<(Value, Option<Value>), ApiError> {
        let user = super::rbac::UserInfo { username: INTERNAL_USER.into(), ..Default::default() }.authenticated();
        let attrs = admission::Attributes {
            rt: admission.rt,
            operation: admission.operation,
            namespace: admission.namespace,
            name: admission.name,
            sub: admission.sub,
            old: admission.old,
            dry_run: false,
            user: Some(&user),
        };
        let policies = admission::mutating::active(self, &attrs);
        let webhooks = admission::webhooks_configured(self);
        let mut without_webhooks = |mut obj: Value| {
            self.settle_admitted_write(&attrs, &mut obj, allocation, false)?;
            self.prepare_dra_after_mutation(&attrs, &mut obj, false)?;
            admission::settle_pvc_admission(self, &attrs, &mut obj)?;
            admission::validating_policies(self, &attrs, &obj)?;
            Ok((obj, None))
        };
        if !webhooks && !policies {
            return without_webhooks(obj);
        }
        let me = self.me.get().and_then(std::sync::Weak::upgrade);
        let handle = tokio::runtime::Handle::try_current().ok().filter(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
        if let (Some(me), Some(handle)) = (me, handle) {
            return tokio::task::block_in_place(|| handle.block_on(me.admit_write_tracked(&attrs, obj, allocation)));
        }
        if policies {
            return std::thread::scope(|scope| {
                scope.spawn(|| {
                    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()
                        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", e.to_string()))?;
                    runtime.block_on(self.admit_write_tracked(&attrs, obj, allocation))
                }).join().expect("internal admission thread")
            });
        }
        without_webhooks(obj)
    }

    /// Apply built-in write rules to the effective object before validating admission.
    fn settle_admitted_write(
        &self, attrs: &admission::Attributes<'_>, obj: &mut Value, allocation: &mut ServiceAllocation<'_>, mutated: bool,
    ) -> Result<(), ApiError> {
        enforce_effective_pod_affinity(attrs, obj)?;
        if super::certificates::is_csr(attrs.rt) {
            super::certificates::prepare_csr(obj, attrs.old, attrs.user)
                .map_err(|error| ApiError::invalid(attrs.rt, attrs.name, error))?;
            if let Some(old) = attrs.old {
                if matches!(attrs.sub, Some("approval" | "status")) {
                    super::certificates::prepare_csr_status(obj, old, attrs.sub == Some("approval"))
                        .map_err(|error| ApiError::invalid(attrs.rt, attrs.name, error))?;
                } else if let Some(status) = old.get("status") {
                    obj["status"] = status.clone();
                } else if let Some(fields) = obj.as_object_mut() {
                    fields.remove("status");
                }
            }
        }
        super::isolation::admit(self, attrs, obj)?;
        if is_pods(attrs.rt) {
            super::egress::admit(self, obj, attrs.old)?;
        }
        // Bound VMs keep their original cgroup even when a normal Pod update
        // changes a Pod-level resource or an init container's overlap rules.
        if is_pods(attrs.rt) && attrs.sub.is_none() && let Some(old) = attrs.old
            && old["spec"] != obj["spec"] && self.bound_microvm(old)
        {
            let changed = if super::microvm_shared::dedicated(old) {
                let budget = |pod: &Value| super::agent::runtime::VmBudget::dedicated(&pod["spec"])
                    .map(|vm| (vm.host_cpu_milli, vm.host_memory_bytes)).ok();
                budget(old) != budget(obj)
            } else {
                super::microvm_shared::requests(&old["spec"]) != super::microvm_shared::requests(&obj["spec"])
            };
            if changed {
                return Err(ApiError::invalid_fields(attrs.rt, attrs.name, &[
                    "spec: Forbidden: a bound microVM Pod's reservation cannot be changed".into(),
                ]));
            }
        }
        if is_pods(attrs.rt) && attrs.operation == "CREATE" && attrs.sub.is_none() {
            let runtime_class = self.pod_runtime_class(obj)?;
            let namespace = self.store.get(&ObjectKey::new("", "namespaces", "", attrs.namespace));
            if let Some(annotations) = obj.pointer_mut("/metadata/annotations").and_then(Value::as_object_mut) {
                for stamp in super::microvm_shared::POD_STAMPS {
                    annotations.remove(stamp);
                }
            }
            super::microvm_shared::check_dedicated(obj, runtime_class.as_ref())
                .map_err(|reason| ApiError::new(StatusCode::FORBIDDEN, "Forbidden", reason))?;
            if let Some(class) = runtime_class.as_ref().filter(|class| super::microvm_shared::is_shared(class)) {
                let group = super::microvm_shared::authorize(obj, class, namespace.as_ref()).map_err(|reason| {
                    ApiError::new(StatusCode::FORBIDDEN, "Forbidden", format!("pods \"{}\" is forbidden: {reason}", name_of(obj)))
                })?;
                patch::merge_patch(obj, &json!({"metadata": {"annotations": {
                    (super::microvm_shared::CLASS_UID): group.class_uid,
                    (super::microvm_shared::HOST_BUDGET): serde_json::to_string(&group.config.host_budget()).unwrap(),
                }}}));
            } else if runtime_class.as_ref().is_some_and(|class| class["handler"] == "microvm") {
                patch::merge_patch(obj, &json!({"metadata": {"annotations": {
                    (super::microvm_shared::DEDICATED): "true",
                }}}));
            }
            let fixed = runtime_class.as_ref().and_then(|class| class.pointer("/overhead/podFixed")).filter(|value| !value.is_null());
            Self::check_pod_overhead(obj, fixed, false)?;
            let (ranges, _) = self.store.list("", "limitranges", Some(attrs.namespace));
            if mutated {
                default_pod_resources(obj, &ranges, super::podsecurity::untrusted(namespace.as_ref()));
            }
            // Derive the Pod budget only after admission has finalized all containers.
            if obj["spec"]["resources"].is_object() {
                super::resources::default_pod_level_resources(obj);
                let qos = defaults::qos_class(obj["spec"].as_object().unwrap());
                obj["status"] = json!({"phase": "Pending", "qosClass": qos});
            }
            if mutated {
                validate_builtin(attrs.rt, obj, None, &name_of(obj))?;
            }
            let errors = super::validation::limit_range_errors(obj, &ranges);
            if !errors.is_empty() {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "Forbidden",
                    format!(r#"pods "{}" is forbidden: {}"#, name_of(obj), super::validation::join(&errors)),
                ));
            }
            self.check_create_quota(attrs.rt, attrs.namespace, obj)?;
        }
        if attrs.sub == Some("status") && is_storage_version_migration(attrs.rt)
            && let Some(old) = attrs.old
        {
            defaults::restore_stored_spec(old, obj);
            obj["metadata"] = old["metadata"].clone();
            if obj.get("status").is_none_or(Value::is_null) {
                obj["status"] = json!({});
            }
            let errors = super::validation::storage_version_migration_status(obj, old);
            if !errors.is_empty() {
                return Err(ApiError::invalid_fields(attrs.rt, attrs.name, &errors));
            }
        }
        if is_pods(attrs.rt) && attrs.sub == Some("resize") && let Some(old) = attrs.old {
            let (ranges, _) = self.store.list("", "limitranges", Some(attrs.namespace));
            let mut candidate = obj.clone();
            let errors = super::validation::apply_limit_ranges(&mut candidate, &ranges);
            if !errors.is_empty() {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "Forbidden",
                    format!(r#"pods "{}" is forbidden: {}"#, name_of(obj), super::validation::join(&errors)),
                ));
            }
            super::resize::validate_node(self, old, obj)?;
            if let Some(message) = super::quota::resize_exceeded(&self.store, attrs.namespace, old, obj) {
                return Err(ApiError::new(StatusCode::FORBIDDEN, "Forbidden", message));
            }
        }
        if matches!(attrs.operation, "CREATE" | "UPDATE") {
            self.settle_service_write(attrs, obj, allocation)?;
            // Admission can change the requested DeviceClass or count.
            if attrs.operation == "CREATE" && (is_service(attrs.rt) || is_dra_claim(attrs.rt)) {
                self.check_create_quota(attrs.rt, attrs.namespace, obj)?;
            }
        }
        Ok(())
    }

    /// Run built-in write rules between mutating and validating admission.
    pub(super) async fn admit_write(
        &self, attrs: &admission::Attributes<'_>, obj: Value, allocation: &mut ServiceAllocation<'_>,
    ) -> Result<Value, ApiError> {
        Ok(self.admit_write_tracked(attrs, obj, allocation).await?.0)
    }

    async fn admit_write_tracked(
        &self, attrs: &admission::Attributes<'_>, mut obj: Value, allocation: &mut ServiceAllocation<'_>,
    ) -> Result<(Value, Option<Value>), ApiError> {
        let egress = (is_pods(attrs.rt) && super::egress::selected(&obj))
            .then(|| obj["metadata"]["annotations"][super::egress::ROUTE].clone());
        let runtime_class = attrs.rt.group == "node.k8s.io" && attrs.rt.plural == "runtimeclasses";
        let class_uid = runtime_class.then(|| meta(&obj).get("uid").cloned()).flatten();
        let run = (is_pods(attrs.rt) && attrs.operation == "CREATE" && attrs.sub.is_none() && super::microvm_shared::agent_run(&obj))
            .then(|| super::microvm_shared::RUN_KEYS.map(|key| obj["metadata"]["annotations"][key].clone()));
        let admission::Mutation { mutated, submitted } = admission::mutate(self, attrs, &mut obj).await?;
        if let Some(run) = run && super::microvm_shared::RUN_KEYS.into_iter().zip(run)
            .any(|(key, before)| obj["metadata"]["annotations"][key] != before)
        {
            return Err(ApiError::invalid(attrs.rt, attrs.name, "admission cannot change the agent run or attempt identity"));
        }
        if let Some(submitted) = &submitted {
            self.settle_policy_write(attrs, submitted, &mut obj)?;
        }
        if runtime_class && mutated {
            if meta(&obj).get("uid") != class_uid.as_ref() {
                return Err(ApiError::invalid(attrs.rt, attrs.name, "metadata.uid: field is immutable"));
            }
            if submitted.is_none() {
                validate_builtin(attrs.rt, &obj, attrs.old, &name_of(&obj))?;
            }
        }
        if egress.is_some_and(|route| obj["metadata"]["annotations"][super::egress::ROUTE] != route) {
            return Err(ApiError::invalid(attrs.rt, attrs.name, "admission cannot change a requested egress route"));
        }
        self.settle_admitted_write(attrs, &mut obj, allocation, mutated)?;
        if attrs.rt.group == "coordination.k8s.io" && attrs.rt.plural == "leases" {
            let verb = if attrs.operation == "CREATE" { "create" } else { "update" };
            super::node_authz::restrict_lease(attrs.user, attrs.rt, verb, attrs.namespace, attrs.name)?;
            if super::controllers::util::s(&obj, "/metadata/name") != attrs.name {
                return Err(ApiError::bad_request("admission changed the Lease name"));
            }
        }
        admission::validate(self, attrs, &mut obj).await?;
        Ok((obj, submitted))
    }

    /// Recheck the effective object after a policy changes the candidate.
    fn settle_policy_write(&self, a: &admission::Attributes<'_>, submitted: &Value, obj: &mut Value) -> Result<(), ApiError> {
        for field in ["namespace", "uid", "resourceVersion", "creationTimestamp", "deletionTimestamp"] {
            if meta(obj).get(field) != meta(submitted).get(field) {
                return Err(ApiError::invalid(a.rt, a.name, format!("metadata.{field}: field is immutable")));
            }
        }
        if a.operation == "UPDATE" && name_of(obj) != a.name {
            return Err(ApiError::invalid(a.rt, a.name, "metadata.name: field is immutable"));
        }
        if a.sub == Some("status") {
            defaults::restore_stored_spec(submitted, obj);
        } else if a.sub.is_none() && a.rt.has_status {
            let current = obj.as_object_mut().expect("an admitted resource is an object");
            if let Some(status) = submitted.get("status") {
                current.insert("status".into(), status.clone());
            } else {
                current.remove("status");
            }
            if let Some(old) = a.old && !is_pods(a.rt) && !is_service(a.rt) && spec_part(submitted) != spec_part(obj) {
                let generation = meta(old).get("generation").and_then(Value::as_i64).unwrap_or(1);
                obj["metadata"]["generation"] = json!(generation + i64::from(spec_part(old) != spec_part(obj)));
            }
        }
        self.enforce_crd_schema(a.rt, obj, a.old)?;
        if !(is_service(a.rt) || is_pods(a.rt) && a.operation == "CREATE" && a.sub.is_none()) {
            validate_builtin(a.rt, obj, a.old, &name_of(obj))?;
        }
        Ok(())
    }

    fn internal_rt(&self, group: &str, plural: &str) -> Result<ResourceType, ApiError> {
        if group == super::controllers::dra::GROUP
            && let Some(beta) = self.registry.find(group, "v1beta1", plural)
        {
            return Ok(beta);
        }
        self.resource(group, plural).ok_or_else(ApiError::not_found_path)
    }

    #[cfg(test)]
    pub(crate) fn enable_dra_for_test(&mut self) {
        self.integrations.enable_dra = true;
        self.registry.enable_dra();
    }

    pub(crate) fn get_object(&self, group: &str, plural: &str, ns: &str, name: &str) -> Option<Value> {
        let object = self.store.get(&ObjectKey::new(group, plural, ns, name))?;
        if group == super::controllers::dra::GROUP && let Ok(rt) = self.internal_rt(group, plural) {
            return Some(dra_api::serve_as(&rt, object));
        }
        Some(object)
    }

    /// Create an object; `metadata.generateName` is honoured.
    pub(crate) fn create_object(&self, group: &str, plural: &str, ns: Option<&str>, obj: Value) -> Result<Value, ApiError> {
        self.create_object_fenced(group, plural, ns, obj, None, Default::default())
    }

    pub(crate) fn create_object_fenced(
        &self, group: &str, plural: &str, ns: Option<&str>, mut obj: Value,
        protects: Option<(ObjectKey, u64)>, fence: super::store::CommitFence,
    ) -> Result<Value, ApiError> {
        let rt = self.internal_rt(group, plural)?;
        let precondition = self.crd_create_precondition(&rt)?.or(protects);
        let generated = name_of(&obj).is_empty();
        let mut allocation = self.service_allocation(false);
        self.prepare_create(&rt, ns, &mut obj, true)?;
        let name = name_of(&obj);
        let publication_keys = super::controllers::csi::publication_keys(&rt.group, &rt.plural);
        let publication_annotations = if publication_keys.is_empty() { None } else { obj.pointer("/metadata/annotations").cloned() };
        let (mut obj, submitted) = self.admit_internal(
            &InternalAdmission {
                rt: &rt,
                operation: "CREATE",
                namespace: ns.unwrap_or_default(),
                name: &name,
                sub: None,
                old: None,
            },
            obj,
            &mut allocation,
        )?;
        obj = self.finalize_admitted_pvc(&rt, None, None, obj)?;
        prepare_volume_create(&rt, &mut obj)?;
        finish_pod_create(&rt, &name, &mut obj)?;
        super::controllers::csi::restore_publication_annotations(publication_keys, publication_annotations.as_ref(), &mut obj);
        if is_pods(&rt) {
            for field in ["initContainers", "containers"] {
                if let Some(list) = obj.pointer_mut(&format!("/spec/{field}")) {
                    defaults::containers(list);
                }
            }
        }
        self.finish_volume_assignment(&rt, ns.unwrap_or_default(), None, &mut obj, None, false)?;
        self.track_fields_as(&rt, None, &mut obj, ManagedWrite { submitted, incoming: None }, CONTROLLER_MANAGER, None);
        for _ in 0..5 {
            let name = name_of(&obj);
            let mut key = key_for(&rt, ns, &name);
            let _isolation;
            let precondition = if is_pods(&rt) {
                _isolation = self.isolation_write.try_lock()
                    .map_err(|_| ApiError::from_store(StoreError::Conflict, &rt, &name))?;
                self.pod_namespace_revision(&key, &obj).map_err(|err| ApiError::from_store(err, &rt, &name))?
            } else if !key.namespace.is_empty() && super::isolation::owned(&obj) && precondition.is_none() {
                Some(self.isolated_create_revision(&key, &obj).map_err(|err| ApiError::from_store(err, &rt, &name))?)
            } else {
                precondition.clone()
            };
            let mut input = obj.clone();
            let group = Self::event_create_storage(&mut key, &mut input);
            if dra_api::versioned(&rt) {
                input = dra_api::canonical(&rt, input);
            }
            let absent = event_peer(&key);
            let committed = self
                .commit_guarded_with_fence(MutationKind::Create, key, Some(input), None, (precondition, absent.clone()), fence.clone())
                .map_err(|error| self.map_event_create_conflict(error, absent.as_ref()));
            match committed {
                Ok(stored) => {
                    let stored = self.finish_create(stored, group.as_deref(), absent, None)
                        .map_err(|error| ApiError::from_store(error, &rt, &name))?;
                    self.after_create(&rt, &stored).map_err(|e| ApiError::from_store(e, &rt, &name))?;
                    return Ok(if dra_api::versioned(&rt) { dra_api::serve_as(&rt, stored) } else { stored });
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

    /// Create a named controller Event with cancellable webhook admission.
    pub(crate) async fn create_event_as_leader(
        self: &Arc<Self>,
        namespace: &str,
        mut obj: Value,
        epoch: Option<u64>,
    ) -> Result<Value, ApiError> {
        let rt = self.internal_rt("", "events")?;
        self.prepare_create(&rt, Some(namespace), &mut obj, true)?;
        let name = name_of(&obj);
        let user = controller_user();
        let attrs = admission::Attributes {
            rt: &rt, operation: "CREATE", namespace, name: &name, sub: None,
            old: None, dry_run: false, user: Some(&user),
        };
        let submitted = admission::mutate(self, &attrs, &mut obj).await?.submitted;
        admission::validate(self, &attrs, &mut obj).await?;
        if name_of(&obj) != name {
            return Err(ApiError::invalid(&rt, &name, "admission changed the object name"));
        }
        if !self.leads() || self.leader_epoch() != epoch {
            return Err(ApiError::from_store(StoreError::Conflict, &rt, &name));
        }
        self.track_fields_as(&rt, None, &mut obj, ManagedWrite { submitted, incoming: None }, CONTROLLER_MANAGER, None);
        let key = key_for(&rt, Some(namespace), &name);
        self.commit_http_create(key, obj, None, epoch).await
            .map_err(|error| ApiError::from_store(error, &rt, &name))
    }

    /// Replace an object's spec and metadata (status is kept), guarded by
    /// the resourceVersion `obj` carries.
    pub(crate) fn update_object(&self, group: &str, plural: &str, obj: Value) -> Result<Value, ApiError> {
        self.internal_update(group, plural, obj, None, None, Default::default())
    }

    pub(crate) fn update_object_fenced(
        &self, group: &str, plural: &str, obj: Value, fence: super::store::CommitFence,
    ) -> Result<Value, ApiError> {
        self.internal_update(group, plural, obj, None, None, fence)
    }

    /// Commit the bundled scheduler's assignment through Pod admission.
    pub(crate) fn bind_scheduled_pod(&self, mut pod: Value, node: &str) -> Result<Value, ApiError> {
        pod["spec"]["nodeName"] = json!(node);
        self.internal_update("", "pods", pod, None, Some(node), Default::default())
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
        self.internal_update(group, plural, obj, Some("status"), None, super::store::CommitFence::default())
    }

    pub(crate) fn update_status_guarded(
        &self,
        group: &str,
        plural: &str,
        obj: Value,
        fence: super::store::CommitFence,
    ) -> Result<Value, ApiError> {
        self.internal_update(group, plural, obj, Some("status"), None, fence)
    }

    fn internal_update(
        &self,
        group: &str,
        plural: &str,
        obj: Value,
        sub: Option<&str>,
        scheduled_node: Option<&str>,
        fence: super::store::CommitFence,
    ) -> Result<Value, ApiError> {
        let rt = self.internal_rt(group, plural)?;
        let name = name_of(&obj);
        let ns = meta(&obj).get("namespace").and_then(Value::as_str).map(str::to_string);
        let key = key_for(&rt, ns.as_deref(), &name);
        let old = self
            .store
            .get(&key)
            .ok_or_else(|| ApiError::from_store(StoreError::NotFound, &rt, &name))?;
        let dra = dra_api::versioned(&rt);
        let old = if is_pods(&rt) || super::controllers::hpa::api::versioned(&rt) || dra { serve_builtin(&rt, old) } else { old };
        let requested = resource_version(&obj);
        let expected = if is_service(&rt) {
            let observed = resource_version(&old);
            let uid = meta(&obj).get("uid").and_then(Value::as_str).filter(|uid| !uid.is_empty());
            if requested.is_some_and(|rv| rv != 0 && Some(rv) != observed)
                || uid.is_some_and(|uid| meta(&old).get("uid").and_then(Value::as_str) != Some(uid))
            {
                return Err(ApiError::from_store(StoreError::Conflict, &rt, &name));
            }
            observed
        } else if is_dra_claim(&rt) {
            resource_version(&old)
        } else {
            pod_subresource_version(&rt, sub, &name, &old, requested)?
        };
        if scheduled_node.is_some() && (expected.is_none() || expected != resource_version(&old)) {
            return Err(ApiError::from_store(StoreError::Conflict, &rt, &name));
        }
        let expected = expected.or_else(|| {
            (is_crd(&rt) || event_peer(&key).is_some()).then(|| resource_version(&old)).flatten()
        });
        let mut allocation = self.service_allocation(false);
        let prepared = self.prepare_update(&rt, &old, obj, sub, &name)?;
        let new = prepared.object;
        let reservations = is_persistent_volume_claim(&rt)
            .then(|| super::controllers::csi::reservation_annotation(&new).to_owned());
        let publication_keys = super::controllers::csi::publication_keys(&rt.group, &rt.plural);
        let publication_annotations = if publication_keys.is_empty() { None } else { new.pointer("/metadata/annotations").cloned() };
        let bound_volume_uid = claim_volume_uid(&rt, &new).cloned();
        let namespace = ns.as_deref().unwrap_or_default();
        let (mut new, submitted) = self.admit_internal(
            &InternalAdmission { rt: &rt, operation: "UPDATE", namespace, name: &name, sub, old: Some(&old) },
            new,
            &mut allocation,
        )?;
        new = self.finalize_admitted_pvc(&rt, Some(&old), sub, new)?;
        finish_pod_update(&rt, &name, &old, &mut new, scheduled_node)?;
        keep_claim_volume_uid(&rt, &mut new, bound_volume_uid.as_ref())?;
        let expected = validate_volume_update(&rt, &old, &new, &name, expected)?;
        validate_csi_publication_identity(&rt, &old, &new)?;
        super::controllers::csi::restore_publication_annotations(publication_keys, publication_annotations.as_ref(), &mut new);
        if let Some(reservations) = reservations {
            finish_claim_update(&rt, &old, &mut new, &reservations)?;
        }
        let _placement;
        if scheduled_node.is_some() {
            _placement = self.isolation_write.try_lock()
                .map_err(|_| ApiError::from_store(StoreError::Conflict, &rt, &name))?;
        }
        self.finish_volume_assignment(&rt, ns.as_deref().unwrap_or_default(), Some(&old), &mut new, sub, false)?;
        self.track_fields_as(&rt, Some(&old), &mut new, ManagedWrite { submitted, incoming: None }, CONTROLLER_MANAGER, sub);
        if dra {
            new = dra_api::canonical(&rt, new);
        }
        let stored = self.commit_update_guarded(&rt, key, new, expected, prepared.peer.as_ref(), fence)
            .map_err(|e| ApiError::from_store(e, &rt, &name))?;
        Ok(if dra { dra_api::serve_as(&rt, stored) } else { stored })
    }

    fn admit_internal_update(
        &self, rt: &ResourceType, ns: &str, name: &str, old: &Value, obj: Value, sub: Option<&str>,
    ) -> Result<Value, ApiError> {
        let mut allocation = self.service_allocation(false);
        let (mut new, submitted) = self.admit_internal(
            &InternalAdmission { rt, operation: "UPDATE", namespace: ns, name, sub, old: Some(old) },
            obj,
            &mut allocation,
        )?;
        self.track_fields_as(rt, Some(old), &mut new, ManagedWrite { submitted, incoming: None }, CONTROLLER_MANAGER, sub);
        Ok(new)
    }

    /// Delete an object (background propagation: the garbage collector
    /// removes dependents).
    pub(crate) fn delete_named(&self, group: &str, plural: &str, ns: &str, name: &str) -> Result<Value, ApiError> {
        self.delete_named_with_uid(group, plural, ns, name, None)
    }

    /// Delete only the object matching the UID precondition, when supplied.
    pub(crate) fn delete_named_with_uid(&self, group: &str, plural: &str, ns: &str, name: &str, uid: Option<&str>) -> Result<Value, ApiError> {
        let rt = self.internal_rt(group, plural)?;
        let key = key_for(&rt, Some(ns), name);
        let old = self
            .store
            .get(&key)
            .ok_or_else(|| ApiError::from_store(StoreError::NotFound, &rt, name))?;
        if uid.is_some_and(|uid| meta(&old).get("uid").and_then(Value::as_str) != Some(uid)) {
            return Err(ApiError::from_store(StoreError::Conflict, &rt, name));
        }
        self.delete_current(group, plural, &old)
    }

    /// Delete only the resource version on which a controller made its decision.
    pub(crate) fn delete_current(&self, group: &str, plural: &str, obj: &Value) -> Result<Value, ApiError> {
        self.delete_current_guarded(group, plural, obj, None)
    }

    /// A controller can also require the owner's revision to match at the
    /// first deletion write, including a Pod's graceful termination mark.
    pub(crate) fn delete_current_guarded(
        &self, group: &str, plural: &str, obj: &Value, guard: Option<super::store::RevisionGuard>,
    ) -> Result<Value, ApiError> {
        let rt = self.internal_rt(group, plural)?;
        let ns = meta(obj).get("namespace").and_then(Value::as_str).unwrap_or_default();
        let name = name_of(obj);
        let key = key_for(&rt, Some(ns), &name);
        self.admit_internal(
            &InternalAdmission { rt: &rt, operation: "DELETE", namespace: ns, name: &name, sub: None, old: Some(obj) },
            obj.clone(),
            &mut self.service_allocation(false),
        )?;
        self.check_default_service_cidr_delete(&rt, &name)?;
        let precondition = guard.map(|g| (g.key, g.rv));
        self.delete_object_grace(&rt, &key, obj.clone(), resource_version(obj), None, precondition)
            .map_err(|e| ApiError::from_store(e, &rt, &name))
    }

    pub(crate) fn delete_worker_pcr(&self, obj: &Value, fence: super::store::CommitFence) -> Result<(), ApiError> {
        let rt = self.internal_rt(super::certificates::GROUP, "podcertificaterequests")?;
        self.delete_worker_object(rt, obj, fence)
    }

    pub(crate) fn delete_worker_slice(&self, obj: &Value, fence: super::store::CommitFence) -> Result<(), ApiError> {
        let rt = self.internal_rt(super::controllers::dra::GROUP, "resourceslices")?;
        self.delete_worker_object(rt, obj, fence)
    }

    fn delete_worker_object(&self, rt: ResourceType, obj: &Value, fence: super::store::CommitFence) -> Result<(), ApiError> {
        let ns = super::controllers::util::s(obj, "/metadata/namespace");
        let name = name_of(obj);
        let key = key_for(&rt, Some(ns), &name);
        self.admit_internal(
            &InternalAdmission { rt: &rt, operation: "DELETE", namespace: ns, name: &name, sub: None, old: Some(obj) },
            obj.clone(),
            &mut self.service_allocation(false),
        )?;
        let expected = resource_version(obj);
        if has_finalizers(obj) {
            if !super::controllers::util::is_deleting(obj) {
                let mut marked = obj.clone();
                marked["metadata"]["deletionTimestamp"] = json!(now_rfc3339());
                marked["metadata"]["deletionGracePeriodSeconds"] = json!(0);
                self.store.update_fenced(key, marked, expected, fence)
                    .map_err(|error| ApiError::from_store(error, &rt, &name))?;
            }
        } else {
            let gone = self.store.delete_fenced(&key, expected, fence)
                .map_err(|error| ApiError::from_store(error, &rt, &name))?;
            self.after_delete(&rt, &gone);
        }
        Ok(())
    }

    pub(crate) fn delete_named_at_version(&self, group: &str, plural: &str, ns: &str, name: &str, expected: Option<u64>) -> Result<Value, ApiError> {
        let rt = self.internal_rt(group, plural)?;
        let key = key_for(&rt, Some(ns), name);
        let old = self.store.get(&key).ok_or_else(|| ApiError::from_store(StoreError::NotFound, &rt, name))?;
        if expected.is_some() && expected != resource_version(&old) {
            return Err(ApiError::from_store(StoreError::Conflict, &rt, name));
        }
        self.delete_current(group, plural, &old)
    }

    pub(crate) fn tls(&self) -> Option<&tls::ServerTls> {
        self.tls.as_ref()
    }

    pub(crate) fn join_secret(&self) -> &str {
        &self.join_secret
    }

    pub(super) fn token_signer(&self) -> &super::sa_token::TokenSigner {
        &self.signer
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
        self.emit_metrics(&mut out);
        out
    }

    /// The same samples and metadata for the embedded TSDB.
    pub(crate) fn collect_metrics(&self) -> crate::obs::expo::Parsed {
        let mut out = crate::obs::expo::Parsed::default();
        self.emit_metrics(&mut out);
        out
    }

    fn emit_metrics(&self, out: &mut impl metrics::Sink) {
        self.metrics.emit(out);
        self.request_metrics.emit(out);
        for (name,value) in crate::changes::counters() { out.gauge(name,value); }
        // These components currently expose only Prometheus text.
        out.text_only(|text| {
            self.apf.render(text);
            self.selinux_warnings.render(text);
            if let Some(audit) = &self.audit {
                audit.render_metrics(text);
            }
            if self.integrations().enable_rollout_policy {
                super::controllers::rollout::render_metrics(self, text);
            }
        });
        let st = self.store.stats();
        out.gauge("litek8s_store_objects", st.objects);
        out.gauge("litek8s_store_object_bytes", st.object_bytes);
        out.gauge("litek8s_store_resource_version", st.resource_version);
        out.gauge("litek8s_store_wal_records", st.wal_records);
        out.gauge("litek8s_store_wal_bytes", st.wal_bytes);
        out.gauge("litek8s_store_compactions_total", st.compactions);
        out.gauge("litek8s_store_history_entries", st.history_entries);
        out.gauge("litek8s_store_history_bytes", st.history_bytes);
        out.gauge("litek8s_store_feed_receivers", st.feed_receivers);
        out.gauge("litek8s_agent_connections", self.hub.connected_count());
        out.gauge("litek8s_agent_streams", self.hub.stream_count());
        out.gauge("litek8s_process_resident_bytes", metrics::rss_bytes());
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

fn controller_user() -> super::rbac::UserInfo {
    super::rbac::UserInfo { username: INTERNAL_USER.into(), ..Default::default() }.authenticated()
}

fn apply_error(e: super::managed::ApplyError) -> ApiError {
    match e {
        super::managed::ApplyError::Invalid(msg) => ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "Invalid", msg),
        super::managed::ApplyError::Conflicts(c) => {
            let mut err = ApiError::new(StatusCode::CONFLICT, "Conflict", c.message());
            err.details = Some(json!({"causes": c.causes()}));
            err
        }
    }
}

fn effective_claim_resource_version(obj: &Value) -> Result<Option<u64>, ApiError> {
    let invalid = || ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", "Internal error occurred: invalid resourceVersion");
    let version = match obj.pointer("/metadata/resourceVersion") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(version)) => version,
        Some(_) => return Err(invalid()),
    };
    if version.is_empty() {
        return Ok(None);
    }
    if !version.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    let rv: u64 = version.parse().map_err(|_| invalid())?;
    Ok((rv != 0).then_some(rv))
}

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

/// Borrow each top-level value verbatim. In particular, never strip type
/// keys from user data, owner references or nested Pod templates.
fn append_typed_list_item(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), ApiError> {
    let invalid = |_: serde_json::Error| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", "invalid stored list item");
    let mut fields: std::collections::BTreeMap<String, &serde_json::value::RawValue> =
        serde_json::from_slice(bytes).map_err(invalid)?;
    fields.remove("apiVersion");
    fields.remove("kind");
    serde_json::to_writer(out, &fields).map_err(invalid)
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

/// Check the deadline at byte boundaries and yield after a CPU work slice.
async fn list_work_checkpoint(deadline: Option<tokio::time::Instant>, slice_started: &mut tokio::time::Instant) -> Result<(), ApiError> {
    let now = tokio::time::Instant::now();
    if deadline.is_some_and(|deadline| deadline <= now) {
        return Err(ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Timeout", "request deadline expired"));
    }
    if now - *slice_started >= LIST_WORK_SLICE {
        tokio::task::yield_now().await;
        *slice_started = tokio::time::Instant::now();
    }
    Ok(())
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
fn paginate<T>(items: &mut Vec<T>, cursor: impl Fn(&T) -> (&str, &str), limit: Option<usize>, continuation: Option<ListContinuation>, list_rv: &mut u64) -> (Option<String>, Option<usize>) {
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
    if let Some(limit) = limit {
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

fn prepare_volume_create(rt: &ResourceType, obj: &mut Value) -> Result<(), ApiError> {
    use super::controllers::csi;
    if rt.group == csi::GROUP && rt.plural == csi::ATTRIBUTES_CLASSES {
        csi::protect_attributes_class(obj);
    }
    if rt.group.is_empty() && rt.plural == "persistentvolumes" {
        use super::controllers::local_volume;
        local_volume::default_backing(obj);
        local_volume::default_finalizers(obj);
    }
    keep_claim_volume_uid(rt, obj, None)
}

fn claim_volume_uid<'a>(rt: &ResourceType, obj: &'a Value) -> Option<&'a Value> {
    use super::controllers::local_volume::BOUND_VOLUME_UID;

    if rt.group.is_empty() && rt.plural == "persistentvolumeclaims" {
        meta(obj).get("annotations")?.get(BOUND_VOLUME_UID)
    } else {
        None
    }
}

/// The local binder owns the reverse identity used to protect volumes from reclaim.
fn keep_claim_volume_uid(rt: &ResourceType, obj: &mut Value, uid: Option<&Value>) -> Result<(), ApiError> {
    use super::controllers::local_volume::BOUND_VOLUME_UID;

    if claim_volume_uid(rt, obj) == uid {
        return Ok(());
    }
    if let Some(uid) = uid {
        let metadata = obj.get_mut("metadata").and_then(Value::as_object_mut)
            .ok_or_else(|| ApiError::bad_request("metadata must be an object"))?;
        let annotations = metadata.entry("annotations").or_insert_with(|| json!({}));
        if annotations.is_null() {
            *annotations = json!({});
        }
        annotations.as_object_mut()
            .ok_or_else(|| ApiError::bad_request("metadata.annotations must be an object"))?
            .insert(BOUND_VOLUME_UID.into(), uid.clone());
    } else if let Some(annotations) = obj.pointer_mut("/metadata/annotations").and_then(Value::as_object_mut) {
        annotations.remove(BOUND_VOLUME_UID);
    }
    Ok(())
}

/// Keep binding and reclaim preconditions tied to the same stored revision,
/// including updates whose request does not supply a resourceVersion.
fn validate_volume_update(
    rt: &ResourceType,
    old: &Value,
    new: &Value,
    name: &str,
    expected: Option<u64>,
) -> Result<Option<u64>, ApiError> {
    use super::controllers::csi::VOLUME_PROTECTION;
    use super::controllers::local_volume::{PV_PROVISIONER, RECLAIM_FINALIZER, has_finalizer, has_local_source, reclaim_owner_changed, source_fields, volume_mode};
    use super::controllers::util::{is_deleting, s};

    if !rt.group.is_empty()
        || !matches!(rt.plural.as_str(), "persistentvolumeclaims" | "persistentvolumes")
    {
        return Ok(expected);
    }
    if is_deleting(old)
        && let Some(finalizers) = meta(new).get("finalizers").and_then(Value::as_array)
    {
        let existing = meta(old).get("finalizers").and_then(Value::as_array);
        if finalizers.iter().any(|item| !existing.is_some_and(|old| old.contains(item))) {
            return Err(ApiError::invalid_fields(
                rt,
                name,
                &["metadata.finalizers: Forbidden: cannot add a finalizer after deletion starts".into()],
            ));
        }
    }
    match rt.plural.as_str() {
        "persistentvolumeclaims" => {
            let assigned = s(old, "/spec/volumeName");
            if !assigned.is_empty() && new.pointer("/spec/volumeName").and_then(Value::as_str) != Some(assigned) {
                return Err(ApiError::invalid_fields(
                    rt,
                    name,
                    &["spec.volumeName: Forbidden: an assigned volume cannot be changed".into()],
                ));
            }
        }
        "persistentvolumes" => {
            if reclaim_owner_changed(old, new) {
                return Err(ApiError::invalid_fields(rt, name, &[format!(
                    "metadata.annotations[{PV_PROVISIONER}]: cannot change the owner of a bundled PV with a reclaim finalizer"
                )]));
            }
            if let Some(error) = super::controllers::local_volume::backing_update_error(old, new) {
                return Err(ApiError::invalid_fields(rt, name, &[format!(
                    "metadata.annotations[{}]: {error}", super::controllers::local_volume::LOCAL_BACKING
                )]));
            }
            if has_local_source(old) || has_local_source(new)
                || old["spec"]["nfs"].is_object() || new["spec"]["nfs"].is_object()
            {
                if !source_fields(old).eq(source_fields(new)) {
                    return Err(ApiError::invalid_fields(
                        rt,
                        name,
                        &["spec.persistentvolumesource: Forbidden: field is immutable".into()],
                    ));
                }
                let old_affinity = old.pointer("/spec/nodeAffinity").filter(|value| !value.is_null());
                if old_affinity.is_some_and(|affinity| Some(affinity) != new.pointer("/spec/nodeAffinity")) {
                    return Err(ApiError::invalid_fields(
                        rt,
                        name,
                        &["spec.nodeAffinity: Forbidden: field is immutable".into()],
                    ));
                }
                if volume_mode(old) != volume_mode(new) {
                    return Err(ApiError::invalid_fields(
                        rt,
                        name,
                        &["spec.volumeMode: Forbidden: field is immutable".into()],
                    ));
                }
            }
            if is_deleting(old) && has_finalizer(old, RECLAIM_FINALIZER)
                && old.get("spec") != new.get("spec")
            {
                let mut retain = old["spec"].clone();
                let can_retain = has_finalizer(old, VOLUME_PROTECTION)
                    && s(old, "/spec/persistentVolumeReclaimPolicy") == "Delete"
                    && retain.is_object();
                if can_retain {
                    retain["persistentVolumeReclaimPolicy"] = json!("Retain");
                }
                if !can_retain || new.get("spec") != Some(&retain) {
                    return Err(ApiError::bad_request("cannot change the spec of a local persistentvolume during deletion"));
                }
            }
        }
        _ => return Ok(expected),
    }
    let observed = resource_version(old);
    if expected.is_some() && expected != observed {
        return Err(ApiError::from_store(StoreError::Conflict, rt, name));
    }
    Ok(observed)
}

#[cfg(test)]
mod tests {
    use http_body_util::BodyExt;
    use hyper::body::Bytes;
    use hyper::{Method, StatusCode};

    use super::*;
    use crate::kube::agent::protocol::{Frame, Message, read_frame, write_frame};

    async fn mock_agent(api: Arc<ApiState>, node: Value) -> anyhow::Result<(tokio::io::DuplexStream, tokio::task::JoinHandle<Result<()>>)> {
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let connection = tokio::spawn(AgentHub::serve_agent(api, server, "127.0.0.1".into(), 6443, None));
        write_frame(&mut client, &Frame::Control(Message::Hello { node, features: vec![] })).await?;
        Ok((client, connection))
    }

    async fn mock_agent_until(client: &mut tokio::io::DuplexStream, done: impl Fn(Message) -> bool) -> anyhow::Result<()> {
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(frame) = read_frame(client).await? {
                if let Frame::Control(message) = frame && done(message) {
                    return Ok(());
                }
            }
            anyhow::bail!("mock agent disconnected")
        }).await?
    }

    #[tokio::test]
    async fn external_cloud_node_bootstraps_and_keeps_ccm_state_on_reconnect() -> anyhow::Result<()> {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.integrations.cloud_provider = crate::integrations::CloudProvider::External;
        let api = Arc::new(api);
        let auth = format!("Bearer {}", api.join_secret());
        let password = "0123456789abcdef0123";
        let join = || join::handle_join(&api, &auth, password, br#"{"node":"worker","providedNodeIP":"192.0.2.1"}"#);
        let joined = join::handle_join(&api, &auth, password, br#"{"node":"worker"}"#)?;
        let get = || api.get_object("", "nodes", "", "worker").unwrap();
        assert!(get()["metadata"]["annotations"][join::PROVIDED_NODE_IP].is_null());
        assert_eq!(join()?["podCidr"], joined["podCidr"]);
        assert_eq!(get()["metadata"]["annotations"][join::PROVIDED_NODE_IP], "192.0.2.1");
        let uninitialized = json!({"key": "node.cloudprovider.kubernetes.io/uninitialized", "value": "true", "effect": "NoSchedule"});
        assert_eq!(get()["spec"]["taints"], json!([uninitialized]));
        let mut announced = json!({
            "metadata": {
                "name": "worker",
                "labels": {"node.kubernetes.io/instance-type": "litek8s",
                    "kubernetes.io/arch": "amd64", "beta.kubernetes.io/arch": "amd64",
                    "kubernetes.io/os": "linux", "beta.kubernetes.io/os": "linux"},
                "annotations": {"provider.example/instance": "stale"},
            },
            "spec": {"podCIDR": joined["podCidr"]},
            "status": {
                "capacity": {"cpu": "2", "memory": "2Gi", "pods": "110"},
                "allocatable": {"cpu": "2", "memory": "2Gi", "pods": "110"},
                "addresses": [{"type": "InternalIP", "address": "192.0.2.1"}],
                "conditions": [{"type": "Ready", "status": "True"}],
            },
        });
        let (mut client, connection) = mock_agent(api.clone(), announced.clone()).await?;
        mock_agent_until(&mut client, |m| matches!(m, Message::SyncDone)).await?;
        let mut cloud = get();
        assert_eq!(cloud["spec"]["taints"], json!([uninitialized]));
        assert!(cloud["metadata"]["labels"].get("node.kubernetes.io/instance-type").is_none());
        assert_eq!(cloud["status"]["conditions"][0]["status"], "True");

        cloud["spec"]["providerID"] = json!("mock://42");
        cloud["spec"]["taints"] = json!([{"key": "operator.example/keep", "effect": "PreferNoSchedule"}]);
        cloud["metadata"]["labels"]["node.kubernetes.io/instance-type"] = json!("mock-standard");
        cloud["metadata"]["labels"]["topology.kubernetes.io/zone"] = json!("mock-zone");
        cloud["metadata"]["labels"]["cloud.example/keep"] = json!("provider");
        cloud["metadata"]["labels"]["kubernetes.io/os"] = json!("stale");
        cloud["metadata"]["labels"]["beta.kubernetes.io/os"] = json!("stale");
        cloud["metadata"]["annotations"]["provider.example/instance"] = json!("42");
        let mut cloud = api.update_object("", "nodes", cloud)?;
        let addresses = json!([
            {"type": "InternalIP", "address": "192.0.2.2"},
            {"type": "InternalIP", "address": "2001:db8::2"},
            {"type": "ExternalIP", "address": "198.51.100.2"},
        ]);
        let network = json!({"type": "NetworkUnavailable", "status": "False", "reason": "RouteCreated"});
        cloud["status"]["addresses"] = addresses.clone();
        cloud["status"]["conditions"].as_array_mut().unwrap().push(network.clone());
        let initialized = api.update_status("", "nodes", cloud)?;
        drop(client);
        connection.await??;

        // Reconnect while the mock controller is down.
        assert_eq!(join()?["podCidr"], joined["podCidr"]);
        announced["metadata"]["labels"]["kubernetes.io/arch"] = json!("arm64");
        announced["metadata"]["labels"]["beta.kubernetes.io/arch"] = json!("arm64");
        announced["metadata"]["labels"]["cloud.example/keep"] = json!("stale");
        announced["metadata"]["annotations"][join::PROVIDED_NODE_IP] = json!("192.0.2.3");
        let mut expected_labels = initialized["metadata"]["labels"].clone();
        for key in ["kubernetes.io/arch", "beta.kubernetes.io/arch", "kubernetes.io/os", "beta.kubernetes.io/os"] {
            expected_labels[key] = announced["metadata"]["labels"][key].clone();
        }
        let (mut client, connection) = mock_agent(api.clone(), announced.clone()).await?;
        mock_agent_until(&mut client, |m| matches!(m, Message::SyncDone)).await?;
        let check_provider = |node: &Value| {
            assert_eq!(node["metadata"]["uid"], initialized["metadata"]["uid"]);
            assert_eq!(node["metadata"]["labels"], expected_labels);
            assert_eq!(node["metadata"]["annotations"], initialized["metadata"]["annotations"]);
            assert_eq!(node["spec"], initialized["spec"]);
            assert_eq!(node["status"]["addresses"], addresses);
            assert!(node["status"]["conditions"].as_array().unwrap().contains(&network));
        };
        let mut stale = get();
        check_provider(&stale);
        stale["status"]["conditions"][0]["status"] = json!("Unknown");
        api.update_status("", "nodes", stale)?;
        write_frame(&mut client, &Frame::Control(Message::Heartbeat)).await?;
        mock_agent_until(&mut client, |m| matches!(m, Message::HeartbeatAck)).await?;
        let ready = get();
        assert_eq!(ready["status"]["conditions"][0]["status"], "True");
        check_provider(&ready);
        drop(client);
        connection.await??;

        // If the Node was deleted while the agent was disconnected, Hello
        // must publish the explicit address on the new bootstrap object.
        api.store().delete(&ObjectKey::new("", "nodes", "", "worker"), None).unwrap();
        let (mut client, connection) = mock_agent(api.clone(), announced).await?;
        mock_agent_until(&mut client, |m| matches!(m, Message::SyncDone)).await?;
        let recreated = get();
        assert_ne!(recreated["metadata"]["uid"], initialized["metadata"]["uid"]);
        assert!(join::cloud_uninitialized(&recreated));
        assert_eq!(recreated["metadata"]["annotations"][join::PROVIDED_NODE_IP], "192.0.2.3");
        drop(client);
        connection.await??;
        Ok(())
    }

    #[tokio::test]
    async fn external_cloud_dual_stack_provided_node_ip_survives_join_and_recreation() -> anyhow::Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let mut api = ApiState::open(None, addr.to_string(), false)?;
        api.integrations.cloud_provider = crate::integrations::CloudProvider::External;
        api.network.cluster_cidr_v6 = Some("fd42:42:42::/56".into());
        api.network.service_cidr_v6 = Some("fd42:43:43::/112".into());
        let api = Arc::new(api);
        let server = tokio::spawn(serve_listener(api.clone(), listener));
        let dir = tempfile::tempdir()?;
        let mut client = join::Client::new(&format!("https://{addr}"), &api.join_token(), "worker", dir.path())?;
        let get = || api.get_object("", "nodes", "", "worker").unwrap();
        let key = join::PROVIDED_NODE_IP;
        let options = Default::default();
        let ipv4 = Some("192.0.2.4".parse()?);

        let joined = client.join_with_network(&options, ipv4, Some("2001:db8::4".parse()?)).await?;
        let cidrs = json!([joined.pod_cidr, joined.pod_cidr_v6.as_deref().unwrap()]);
        let initial = get();
        assert!(join::cloud_uninitialized(&initial));
        assert_eq!(initial["metadata"]["annotations"][key], "192.0.2.4,2001:db8::4");
        assert_eq!(initial["spec"]["podCIDRs"], cidrs);
        assert_eq!(initial["spec"]["podCIDR"], joined.pod_cidr);

        let rejoined = client.join_with_network(&options, ipv4, Some("2001:db8::5".parse()?)).await?;
        assert_eq!(rejoined.pod_cidr, joined.pod_cidr);
        assert_eq!(rejoined.pod_cidr_v6, joined.pod_cidr_v6);
        let mut initialized = get();
        assert_eq!(initialized["metadata"]["annotations"][key], "192.0.2.4,2001:db8::5");
        initialized["spec"]["taints"] = json!([]);
        initialized["spec"]["providerID"] = json!("mock://dual-stack");
        api.update_object("", "nodes", initialized)?;

        client.join_with_network(&options, ipv4, Some("2001:db8::6".parse()?)).await?;
        let announced = json!({
            "metadata": {"name": "worker", "annotations": {(key): "192.0.2.4,2001:db8::6"}},
            "spec": {"podCIDR": joined.pod_cidr, "podCIDRs": cidrs},
        });
        let (mut stream, connection) = mock_agent(api.clone(), announced.clone()).await?;
        mock_agent_until(&mut stream, |m| matches!(m, Message::SyncDone)).await?;
        assert_eq!(get()["metadata"]["annotations"][key], "192.0.2.4,2001:db8::5");
        assert_eq!(get()["spec"]["providerID"], "mock://dual-stack");
        drop(stream);
        connection.await??;

        api.store().delete(&ObjectKey::new("", "nodes", "", "worker"), None).unwrap();
        let (mut stream, connection) = mock_agent(api.clone(), announced).await?;
        mock_agent_until(&mut stream, |m| matches!(m, Message::SyncDone)).await?;
        let recreated = get();
        assert_ne!(recreated["metadata"]["uid"], initial["metadata"]["uid"]);
        assert!(join::cloud_uninitialized(&recreated));
        assert_eq!(recreated["metadata"]["annotations"][key], "192.0.2.4,2001:db8::6");
        assert_eq!(recreated["spec"]["podCIDRs"], cidrs);
        assert_eq!(recreated["spec"]["podCIDR"], joined.pod_cidr);
        drop(stream);
        connection.await??;
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn embedded_node_ip_is_available_before_external_cloud_initialization() -> anyhow::Result<()> {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let ip = "2001:db8::15".parse()?;
        let annotation = |node: &Value| node["metadata"]["annotations"][join::PROVIDED_NODE_IP].clone();
        api.allocate_local_pod_cidrs("plain", None, Some(ip), None).await?;
        assert!(annotation(&api.get_object("", "nodes", "", "plain").unwrap()).is_null());

        api.integrations.cloud_provider = crate::integrations::CloudProvider::External;
        api.allocate_local_pod_cidrs("configured", None, Some(ip), None).await?;
        api.allocate_local_pod_cidrs("detected", None, None, None).await?;
        api.allocate_local_pod_cidrs("unspecified", None, Some("::".parse()?), None).await?;
        assert_eq!(annotation(&api.get_object("", "nodes", "", "configured").unwrap()), "2001:db8::15");
        for name in ["detected", "unspecified"] {
            assert!(annotation(&api.get_object("", "nodes", "", name).unwrap()).is_null());
        }
        api.network.cluster_cidr_v6 = Some("fd42:42:42::/56".into());
        let cidrs = api.allocate_local_pod_cidrs("dual", None, Some("192.0.2.15".parse()?), Some("2001:db8::15".parse()?)).await?;
        let dual = api.get_object("", "nodes", "", "dual").unwrap();
        assert_eq!(annotation(&dual), "192.0.2.15,2001:db8::15");
        assert!(join::cloud_uninitialized(&dual));
        assert_eq!(dual["spec"]["podCIDRs"], json!(cidrs));
        assert_eq!(cidrs.len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn lease_expiry_preserves_route_conditions_and_network_taint() -> anyhow::Result<()> {
        use crate::kube::controllers::util;
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.integrations.cloud_provider = crate::integrations::CloudProvider::External;
        api.integrations.pod_routes_owner = crate::integrations::PodRoutesOwner::External;
        api.lifecycle.grace = Duration::from_secs(1);
        let api = Arc::new(api);
        let announced = json!({
            "metadata": {"name": "worker"},
            "status": {"conditions": [
                {"type": "Ready", "status": "True"},
                {"type": "MemoryPressure", "status": "False"},
                {"type": "DiskPressure", "status": "False"},
                {"type": "PIDPressure", "status": "False"},
            ]},
        });
        let (mut client, connection) = mock_agent(api.clone(), announced.clone()).await?;
        mock_agent_until(&mut client, |m| matches!(m, Message::SyncDone)).await?;
        let get = || api.get_object("", "nodes", "", "worker").unwrap();
        let network = json!({"type": "NetworkUnavailable", "status": "True", "reason": "NoRouteCreated",
            "lastTransitionTime": "2026-01-01T00:00:00Z"});
        let custom = json!({"type": "ProviderHealthy", "status": "True", "reason": "Healthy"});
        let mut node = get();
        node["status"]["conditions"].as_array_mut().unwrap().extend([network.clone(), custom.clone()]);
        api.update_status("", "nodes", node)?;
        let controllers = tokio::spawn(crate::kube::controllers::run(api.clone()));
        let tainted = |node: &Value| {
            node["spec"]["taints"].as_array().is_some_and(|taints| taints.contains(
                &json!({"key": "node.kubernetes.io/network-unavailable", "effect": "NoSchedule"})))
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            while !tainted(&get()) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;
        assert!(util::condition_true(&get(), "Ready"));

        drop(client);
        connection.await??;
        let expired = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let node = get();
                if util::condition(&node, "Ready").is_some_and(|c| c["status"] == "Unknown") {
                    break node;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;
        for kind in ["Ready", "MemoryPressure", "DiskPressure", "PIDPressure"] {
            assert_eq!(util::condition(&expired, kind).unwrap()["status"], "Unknown");
        }
        assert_eq!(util::condition(&expired, "NetworkUnavailable"), Some(&network));
        assert_eq!(util::condition(&expired, "ProviderHealthy"), Some(&custom));
        assert!(tainted(&expired));

        let (mut client, connection) = mock_agent(api.clone(), announced).await?;
        mock_agent_until(&mut client, |m| matches!(m, Message::SyncDone)).await?;
        let mut ready = get();
        assert!(util::condition_true(&ready, "Ready"));
        assert_eq!(util::condition(&ready, "NetworkUnavailable"), Some(&network));
        for condition in ready["status"]["conditions"].as_array_mut().unwrap() {
            if condition["type"] == "NetworkUnavailable" {
                condition["status"] = json!("False");
                condition["reason"] = json!("RouteCreated");
            }
        }
        api.update_status("", "nodes", ready)?;
        tokio::time::timeout(Duration::from_secs(5), async {
            while tainted(&get()) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;
        drop(client);
        connection.await??;
        controllers.abort();
        Ok(())
    }

    #[tokio::test]
    async fn external_pod_routes_feed_node_ports_without_enabling_wireguard() -> anyhow::Result<()> {
        use super::super::agent::overlay::{ANNOTATION_ENDPOINT, ANNOTATION_PUBLIC_KEY};
        let source_session = "litek8s.dev/wireguard-host-source-session";

        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.integrations.pod_routes_owner = crate::integrations::PodRoutesOwner::External;
        let api = Arc::new(api);
        let auth = format!("Bearer {}", api.join_secret());
        let answer = join::handle_join(&api, &auth, "0123456789abcdef0123", br#"{"node":"worker"}"#)?;
        assert_eq!(answer["podRoutesOwner"], "external");
        let joined: join::JoinResponse = serde_json::from_value(answer)?;
        assert!(!joined.pod_routes_owner.is_bundled());
        let mut worker = api.get_object("", "nodes", "", "worker").unwrap();
        assert!(worker.pointer("/spec/taints").is_none());
        worker["status"]["addresses"] = json!([{"type": "InternalIP", "address": "192.0.2.10"}]);
        worker["metadata"]["annotations"][source_session] = json!("42");
        let mut stale = worker.clone();
        stale["metadata"]["annotations"][ANNOTATION_PUBLIC_KEY] = json!("stale");
        api.update_object("", "nodes", stale)?;
        api.create_object("", "nodes", None, json!({
            "metadata": {"name": "peer", "annotations": {
                (ANNOTATION_PUBLIC_KEY): "stale", (ANNOTATION_ENDPOINT): "192.0.2.11:51820",
                "litek8s.dev/wireguard-host-source": "192.0.2.11", (source_session): "99",
            }},
            "spec": {"podCIDR": "10.42.1.0/24"},
        }))?;
        let mut peer = api.get_object("", "nodes", "", "peer").unwrap();
        peer["status"]["addresses"] = json!([
            {"type": "InternalIP", "address": "192.0.2.11"},
            {"type": "ExternalIP", "address": "198.51.100.11"},
        ]);
        api.update_status("", "nodes", peer)?;

        let mut old_agent = worker.clone();
        old_agent["metadata"]["annotations"][ANNOTATION_PUBLIC_KEY] = json!("old");
        let (_client, connection) = mock_agent(api.clone(), old_agent).await?;
        assert!(connection.await?.unwrap_err().to_string().contains("external Pod routes"));

        let (mut client, connection) = mock_agent(api.clone(), worker).await?;
        mock_agent_until(&mut client, |m| match m {
            Message::Welcome { overlay_status, host_source_ack, .. } => {
                assert!(!overlay_status && !host_source_ack);
                true
            }
            _ => false,
        }).await?;
        mock_agent_until(&mut client, |m| match m {
            Message::Peers { peers, relay, node_port_ips, service_sync: true } => {
                assert!(peers.is_empty() && !relay);
                assert_eq!(node_port_ips, [std::net::Ipv4Addr::new(192, 0, 2, 11), std::net::Ipv4Addr::new(198, 51, 100, 11)]);
                true
            }
            _ => false,
        }).await?;
        mock_agent_until(&mut client, |m| matches!(m, Message::SyncDone)).await?;
        let current = api.get_object("", "nodes", "", "worker").unwrap();
        for key in [ANNOTATION_PUBLIC_KEY, source_session] {
            assert!(current["metadata"]["annotations"].get(key).is_none());
        }

        let mut peer = api.get_object("", "nodes", "", "peer").unwrap();
        peer["status"]["addresses"] = json!([{"type": "InternalIP", "address": "192.0.2.22"}]);
        api.update_status("", "nodes", peer)?;
        mock_agent_until(&mut client, |m| match m {
            Message::Peers { peers, relay, node_port_ips, service_sync: false } => {
                assert!(peers.is_empty() && !relay);
                assert_eq!(node_port_ips, [std::net::Ipv4Addr::new(192, 0, 2, 22)]);
                true
            }
            _ => false,
        }).await?;
        drop(client);
        connection.await??;
        Ok(())
    }

    #[tokio::test]
    async fn apf_openapi_render_keeps_its_seat_when_the_caller_cancels() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let apf = apf::Apf::default();
        let attrs = super::super::rbac::Attributes::non_resource("get", "/openapi/v2");
        let seat = apf.admit(api.store(), None, &attrs, None).await.1.unwrap().unwrap();
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, hold) = tokio::sync::oneshot::channel();
        let caller = tokio::spawn(openapi_blocking(Some(seat), move || {
            let _ = started.send(());
            let _ = hold.blocking_recv();
        }));
        let executing = || {
            let mut metrics = String::new();
            apf.render(&mut metrics);
            metrics.lines().any(|line| line.starts_with("litek8s_apf_executing_requests{") && line.ends_with(" 1"))
        };
        tokio::time::timeout(Duration::from_secs(2), running).await??;
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        assert!(executing());
        let _ = release.send(());
        tokio::time::timeout(Duration::from_secs(2), async {
            while executing() {
                tokio::task::yield_now().await;
            }
        }).await?;
        Ok(())
    }

    #[tokio::test]
    async fn apf_body_read_is_bounded_by_its_deadline() {
        let stalled = StreamBody::new(futures_util::stream::pending::<Result<hyper::body::Frame<Bytes>, Infallible>>());
        let received = Instant::now() - Duration::from_secs(5);
        let deadline = ordinary_request_deadline(received, Some("3s")).unwrap();
        assert_eq!(deadline.into_std(), received + Duration::from_secs(3));
        let access = std::future::pending::<Result<(), ApiError>>();
        assert_eq!(before_deadline(Some(deadline), access).await.unwrap_err().code, StatusCode::GATEWAY_TIMEOUT);
        let result = read_request_body(stalled, deadline).await;
        assert_eq!(result.unwrap_err().code, StatusCode::GATEWAY_TIMEOUT);
        let regular = Full::new(Bytes::from_static(b"{}"));
        let deadline = ordinary_request_deadline(Instant::now(), Some("1s")).unwrap();
        assert_eq!(read_request_body(regular, deadline).await.unwrap(), "{}");
        let invalid = ordinary_request_deadline(received, Some("invalid")).unwrap_err();
        assert_eq!(invalid.code, StatusCode::BAD_REQUEST);
        assert!(invalid.message.contains("invalid timeout specified in the request URL"));
        for timeout in ["0s", "3m"] {
            let deadline = ordinary_request_deadline(received, Some(timeout)).unwrap();
            assert_eq!(deadline.into_std(), received + DEFAULT_REQUEST_TIMEOUT);
        }
    }

    #[tokio::test]
    async fn apf_list_checkpoint_checks_deadline_and_yields_after_a_work_slice() {
        let now = tokio::time::Instant::now();
        let mut started = now - LIST_WORK_SLICE;
        let expired = list_work_checkpoint(Some(now), &mut started).await.unwrap_err();
        assert_eq!(expired.code, StatusCode::GATEWAY_TIMEOUT);

        let mut checkpoint = std::pin::pin!(list_work_checkpoint(None, &mut started));
        assert!(futures_util::poll!(&mut checkpoint).is_pending());
        checkpoint.await.unwrap();
    }

    #[test]
    fn apparmor_annotations_set_the_named_containers_profile_on_create() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let mut pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "annotated", "annotations": {
                "container.apparmor.security.beta.kubernetes.io/app": "localhost/example",
                "container.apparmor.security.beta.kubernetes.io/init": "runtime/default"
            }},
            "spec": {
                "initContainers": [{"name": "init", "image": "busybox"}],
                "containers": [
                    {"name": "other", "image": "busybox"},
                    {"name": "app", "image": "busybox", "securityContext": {"runAsUser": 1000}}
                ]
            }
        }))?;
        let profile = json!({"type": "Localhost", "localhostProfile": "example"});
        let app = &pod["spec"]["containers"][1]["securityContext"];
        assert_eq!(app["appArmorProfile"], profile);
        assert_eq!(app["runAsUser"], 1000);
        assert!(pod["spec"]["containers"][0]["securityContext"]["appArmorProfile"].is_null());
        assert_eq!(pod["spec"]["initContainers"][0]["securityContext"]["appArmorProfile"]["type"], "RuntimeDefault");

        // Metadata edits must not retarget an admitted container.
        pod["metadata"]["annotations"]["container.apparmor.security.beta.kubernetes.io/app"] = json!("localhost/other");
        let updated = api.update_object("", "pods", pod)?;
        assert_eq!(updated["spec"]["containers"][1]["securityContext"]["appArmorProfile"], profile);
        Ok(())
    }

    #[tokio::test]
    async fn file_key_ref_rejects_missing_and_non_empty_dir_volumes_at_admission() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let reader = |name| json!({"name": "reader", "image": "x", "env": [{
            "name": "CONFIG", "valueFrom": {"fileKeyRef": {
                "volumeName": name, "path": "config.env", "key": "CONFIG", "optional": true
            }}
        }]});
        let create = |name| api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": name},
            "spec": {"containers": [reader(name)], "volumes": [
                {"name": "secret", "secret": {"secretName": "config"}},
                {"name": "scratch", "emptyDir": {}}, {"name": "implicit"}
            ]}
        }));
        for (name, reason, message) in [
            ("secret", "FieldValueInvalid", "referenced volume must be of type emptyDir"),
            ("absent", "FieldValueNotFound", "Not found: \"absent\""),
        ] {
            let error = create(name).expect_err("optional does not excuse an invalid volume");
            assert_eq!(error.code, StatusCode::UNPROCESSABLE_ENTITY);
            let details = error.details.unwrap();
            let cause = &details["causes"][0];
            assert_eq!(cause["field"], "spec.containers[0].env[0].valueFrom.fileKeyRef.volumeName");
            assert_eq!(cause["reason"], reason);
            assert!(cause["message"].as_str().unwrap().contains(message), "{cause}");
        }
        create("scratch")?;
        create("implicit")?;
        let mut debug = reader("secret");
        debug["name"] = json!("debug");
        let body = json!({"spec": {"ephemeralContainers": [debug]}}).to_string();
        let req = Req::for_test(Method::PATCH, "", "application/merge-patch+json", body.as_bytes());
        let err = api.patch(&api.builtin("", "pods"), Some("default"), "scratch", Some("ephemeralcontainers"), &req)
            .await.unwrap_err();
        assert_eq!(err.details.unwrap()["causes"][0]["field"], "spec.ephemeralContainers[0].env[0].valueFrom.fileKeyRef.volumeName");
        debug["env"][0]["valueFrom"]["fileKeyRef"]["volumeName"] = json!("scratch");
        let body = json!({"spec": {"ephemeralContainers": [debug]}}).to_string();
        let req = Req::for_test(Method::PATCH, "", "application/merge-patch+json", body.as_bytes());
        api.patch(&api.builtin("", "pods"), Some("default"), "scratch", Some("ephemeralcontainers"), &req).await?;
        Ok(())
    }

    #[tokio::test]
    async fn pod_level_defaults_survive_annotation_patch_and_stay_out_of_templates() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let budget = json!({"cpu": "50m", "memory": "50Mi"});
        let expected = json!({"requests": budget, "limits": budget});
        let mut template = json!({"metadata": {"name": "partial"}, "spec": {
            "resources": {"requests": {"cpu": "50m"}},
            "containers": [{"name": "app", "image": "busybox", "resources": expected}]
        }});
        defaults::pod_template(&mut template, "");
        assert_eq!(template["spec"]["resources"], json!({"requests": {"cpu": "50m"}}));
        let pod = api.create_object("", "pods", Some("default"), template)?;
        assert_eq!(pod["spec"]["resources"], expected);
        assert_eq!(pod["status"]["qosClass"], "Guaranteed");
        let req = Req::for_test(Method::PATCH, "", "application/merge-patch+json",
            br#"{"metadata":{"annotations":{"test":"updated"}}}"#);
        api.patch(&api.builtin("", "pods"), Some("default"), "partial", None, &req).await?;
        let mut updated = api.get_object("", "pods", "default", "partial").unwrap();
        assert_eq!(updated["metadata"]["annotations"]["test"], "updated");
        assert_eq!(updated["spec"]["resources"], expected);
        assert_eq!(updated["metadata"]["generation"], pod["metadata"]["generation"]);
        updated["spec"].as_object_mut().unwrap().remove("resources");
        let preserved = api.update_object("", "pods", updated)?;
        assert_eq!(preserved["spec"]["resources"], expected);
        Ok(())
    }

    #[test]
    fn pod_level_defaults_use_container_peaks_after_limit_range_admission() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.create_object("", "limitranges", Some("default"), json!({
            "metadata": {"name": "defaults"}, "spec": {"limits": [
                {"type": "Container", "default": {"cpu": "100m"}, "defaultRequest": {"cpu": "50m"}}
            ]}
        }))?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "peaks"}, "spec": {
                "resources": {"requests": {"memory": "200Mi"}},
                "initContainers": [
                    {"name": "sidecar", "image": "x", "restartPolicy": "Always", "resources": {"limits": {"memory": "20Mi"}}},
                    {"name": "init", "image": "x", "resources": {"limits": {"cpu": "250m", "memory": "40Mi"}}}
                ],
                "containers": [{"name": "app", "image": "x", "resources": {"limits": {"memory": "100Mi"}}}]
            }
        }))?;
        assert_eq!(pod["spec"]["resources"], json!({
            "requests": {"cpu": "300m", "memory": "200Mi"},
            "limits": {"cpu": "350m", "memory": "200Mi"}
        }));
        Ok(())
    }

    #[test]
    fn negative_pod_grace_period_defaults_on_create_and_update() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        for (name, seconds, expected) in [("negative", -1, 1), ("zero", 0, 0), ("positive", 5, 5)] {
            let mut pod = api.create_object("", "pods", Some("default"), json!({
                "metadata": {"name": name},
                "spec": {"containers": [{"name": "app", "image": "busybox"}], "terminationGracePeriodSeconds": seconds}
            }))?;
            assert_eq!(pod["spec"]["terminationGracePeriodSeconds"], expected);
            let generation = pod["metadata"]["generation"].clone();
            pod["spec"]["terminationGracePeriodSeconds"] = json!(seconds);
            let updated = api.update_object("", "pods", pod)?;
            assert_eq!(updated["spec"]["terminationGracePeriodSeconds"], expected);
            assert_eq!(updated["metadata"]["generation"], generation);
        }
        let mut template = json!({"spec": {"terminationGracePeriodSeconds": -8}});
        defaults::pod_template(&mut template, "");
        assert_eq!(template["spec"]["terminationGracePeriodSeconds"], -8);

        // Older snapshots may contain negative values. GET and LIST must
        // agree without rewriting the stored Pod.
        let key = ObjectKey::new("", "pods", "default", "legacy");
        let stored = api.store.create(key.clone(), json!({
            "metadata": {"name": "legacy"},
            "spec": {"schedulerName": "alternate", "terminationGracePeriodSeconds": -8}
        })).unwrap();
        let served = serve_builtin(&api.builtin("", "pods"), stored.clone());
        assert_eq!(served["spec"]["terminationGracePeriodSeconds"], 1);
        let listed = api.store.list_one(&key, true).0.unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&listed)?, served);
        assert_eq!(api.store.get(&key), Some(stored));
        Ok(())
    }

    #[test]
    fn internal_pod_writes_enforce_the_scheduler_selected_node_and_owner() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "assign"},
            "spec": {"containers": [{"name": "app", "image": "busybox"}]}
        }))?;
        let rt = api.builtin("", "pods");
        let mut admitted = pod.clone();
        admitted["spec"]["nodeName"] = json!("other");
        assert_eq!(api.update_object("", "pods", admitted.clone()).unwrap_err().code, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(finish_pod_update(&rt, "assign", &pod, &mut admitted, Some("chosen")).is_err());
        admitted["spec"]["nodeName"] = json!("chosen");
        admitted["spec"]["schedulerName"] = json!("alternate");
        assert!(finish_pod_update(&rt, "assign", &pod, &mut admitted, Some("chosen")).is_err());
        assert_eq!(api.get_object("", "pods", "default", "assign"), Some(pod.clone()));
        let bound = api.bind_scheduled_pod(pod, "chosen")?;
        assert_eq!(bound["spec"]["nodeName"], "chosen");
        assert_eq!(bound["spec"]["schedulerName"], defaults::DEFAULT_SCHEDULER);
        Ok(())
    }

    #[test]
    fn scheduler_profiles_serve_the_same_default_name_on_legacy_pods() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let rt = api.builtin("", "pods");
        for name in [Value::Null, json!(""), json!("alternate")] {
            let key = ObjectKey::new("", "pods", "default", "legacy");
            let raw_pod = json!({"metadata": {"name": "legacy"}, "spec": {"schedulerName": name}});
            let stored = api.store.create(key.clone(), raw_pod).unwrap();
            let pod = serve_builtin(&rt, stored.clone());
            let expected = if name == "alternate" { "alternate" } else { defaults::DEFAULT_SCHEDULER };
            assert_eq!(pod["spec"]["schedulerName"], expected);
            let raw = api.store.list_one(&key, true).0.unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&raw)?, pod);
            let (listed, _) = api.store.list_raw_for_api("", "pods", Some("default"), false);
            assert!(listed.iter().any(|item| item.cursor.is_none() && Arc::ptr_eq(&raw, &item.json)));
            let original = api.store.get_raw(&key).unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&original)?, stored);
            assert_eq!(Arc::ptr_eq(&raw, &original), name == "alternate");
            api.store.delete(&key, None).unwrap();
        }
        Ok(())
    }

    #[test]
    fn force_delete_preserves_pod_when_storage_cannot_record_grace() -> anyhow::Result<()> {
        use crate::kube::store::Replicator;

        struct UnavailableStorage;
        impl Replicator for UnavailableStorage {
            fn replicate(&self, mutation: Mutation) -> Result<Value, StoreError> {
                assert_eq!(mutation.kind, MutationKind::Update);
                Err(StoreError::Unavailable("etcdserver: mvcc: database space exceeded".into()))
            }
        }

        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "assigned"},
            "spec": {
                "nodeName": "worker",
                "terminationGracePeriodSeconds": 30,
                "containers": [{"name": "app", "image": "busybox"}]
            }
        }))?;
        let key = ObjectKey::new("", "pods", "default", "assigned");
        let expected = resource_version(&pod);
        api.store.set_replicator(Arc::new(UnavailableStorage));

        let failure = api.delete_object_grace(&api.builtin("", "pods"), &key, pod.clone(), expected, Some(0), None);
        assert!(matches!(failure, Err(StoreError::Unavailable(_))));
        assert_eq!(api.store.get(&key), Some(pod));
        Ok(())
    }

    #[test]
    fn negative_delete_grace_is_one_second() -> anyhow::Result<()> {
        use super::super::controllers::util;
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let node = api.create_object("", "nodes", None, json!({"metadata": {"name": "worker"}}))?;
        util::write_status(&api, "", "nodes", &node, json!({"conditions": [{"type": "Ready", "status": "True"}]}))?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "example"},
            "spec": {"nodeName": "worker", "containers": [{"name": "app", "image": "busybox"}]}
        }))?;
        let key = ObjectKey::new("", "pods", "default", "example");
        let expected = resource_version(&pod);
        let marked = api.delete_object_grace(&api.builtin("", "pods"), &key, pod, expected, Some(-1), None)
            .expect("delete with normalized grace");
        assert_eq!(marked["metadata"]["deletionGracePeriodSeconds"], 1);
        assert!(api.store().get(&key).is_some());
        Ok(())
    }

    #[test]
    fn graceful_pod_deletion_waits_for_both_the_agent_and_user_finalizers() -> anyhow::Result<()> {
        use super::super::controllers::util;
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let node = api.create_object("", "nodes", None, json!({"metadata":{"name":"worker"}}))?;
        util::write_status(&api, "", "nodes", &node, json!({"conditions":[{"type":"Ready","status":"True"}]}))?;
        for name in ["agent-first", "user-first", "forced"] {
            let pod = api.create_object("", "pods", Some("default"), json!({
                "metadata":{"name":name,"finalizers":["example.org/hold"]},
                "spec":{"nodeName":"worker","containers":[{"name":"app","image":"busybox"}]}
            }))?;
            let uid = util::uid(&pod);
            let get = || api.get_object("", "pods", "default", name);
            let stopped = || api.finish_pod_deletion("worker", "default", name, &uid, false, false);
            let mut marked = api.delete_named("", "pods", "default", name)?;
            if name == "agent-first" {
                stopped();
                marked = get().expect("the user finalizer must still hold the Pod");
                assert_eq!(marked["metadata"]["deletionGracePeriodSeconds"], 0);
            }
            marked["metadata"]["finalizers"] = json!([]);
            api.update_object("", "pods", marked)?;
            if name != "agent-first" {
                let current = get().expect("finalizer removal cannot shorten grace");
                if name == "forced" {
                    let key = ObjectKey::new("", "pods", "default", name);
                    let expected = resource_version(&current);
                    api.delete_object_grace(&api.builtin("", "pods"), &key, current, expected, Some(0), None).unwrap();
                } else {
                    stopped();
                }
            }
            assert!(get().is_none(), "{name}");
        }
        Ok(())
    }

    #[test]
    fn pod_generation_changes_on_the_first_graceful_delete() -> anyhow::Result<()> {
        use super::super::controllers::util;
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let node = api.create_object("", "nodes", None, json!({"metadata": {"name": "worker"}}))?;
        util::write_status(&api, "", "nodes", &node, json!({"conditions": [{"type": "Ready", "status": "True"}]}))?;
        let mut pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "example", "generation": 100},
            "spec": {"nodeName": "worker", "containers": [{"name": "app", "image": "busybox"}]}
        }))?;
        assert_eq!(pod["metadata"]["generation"], 1);
        pod["metadata"]["generation"] = json!(100);
        pod["metadata"]["annotations"] = json!({"edited": "yes"});
        let mut pod = api.update_object("", "pods", pod)?;
        assert_eq!(pod["metadata"]["generation"], 1);
        pod["spec"]["activeDeadlineSeconds"] = json!(5000);
        let pod = api.update_object("", "pods", pod)?;
        assert_eq!(pod["metadata"]["generation"], 2);

        let key = ObjectKey::new("", "pods", "default", "example");
        let rt = api.builtin("", "pods");
        let expected = resource_version(&pod);
        let marked = api.delete_object_grace(&rt, &key, pod, expected, Some(60), None).unwrap();
        assert_eq!(marked["metadata"]["generation"], 3);
        let expected = resource_version(&marked);
        let shortened = api.delete_object_grace(&rt, &key, marked, expected, Some(30), None).unwrap();
        assert_eq!(shortened["metadata"]["generation"], 3);
        assert_eq!(shortened["metadata"]["deletionGracePeriodSeconds"], 30);
        Ok(())
    }

    #[test]
    fn kubernetes_service_publishes_only_a_reachable_ipv4_listener() {
        let coverage = |bound: &str| {
            let addr: SocketAddr = bound.parse().unwrap();
            ApiListener { addr, ipv4: match addr { SocketAddr::V4(addr) => Some(addr), _ => None } }
        };
        let target = |bound: &str, extra: Option<&str>, gateway: Option<&str>, overlay: bool, ha: bool| {
            let gateway = gateway.map(|ip| ip.parse().unwrap());
            select_api_endpoint("192.168.1.20", coverage(bound), extra.map(coverage), gateway, gateway.filter(|_| overlay), ha)
        };
        let published = target("10.8.0.5:6443", None, Some("10.42.0.1"), false, false);
        assert_eq!(published, Some("10.8.0.5:6443".parse().unwrap()));
        assert_eq!(target("0.0.0.0:6443", None, None, false, false), Some("192.168.1.20:6443".parse().unwrap()));
        assert_eq!(target("0.0.0.0:6443", None, Some("10.42.0.1"), false, true), Some("192.168.1.20:6443".parse().unwrap()));
        assert_eq!(target("0.0.0.0:6443", None, Some("10.42.0.1"), true, true), Some("10.42.0.1:6443".parse().unwrap()));
        assert_eq!(target("10.42.0.1:443", None, Some("10.42.0.1"), false, false), Some("10.42.0.1:443".parse().unwrap()));
        assert_eq!(target("127.0.0.1:6443", None, None, false, false), None);
        assert_eq!(target("127.0.0.1:6443", Some("10.31.0.12:7443"), None, false, false), Some("10.31.0.12:7443".parse().unwrap()));
        assert_eq!(target("[2001:db8::5]:6443", None, None, false, false), None);
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.publish_api_endpoint(published).unwrap();
        let eps = api.get_object("", "endpoints", "default", "kubernetes").unwrap();
        assert_eq!(eps.pointer("/subsets/0/addresses/0/ip"), Some(&json!("10.8.0.5")));
        assert_eq!(eps.pointer("/subsets/0/ports/0/port"), Some(&json!(6443)));
        api.publish_api_endpoint(None).unwrap();
        let eps = api.get_object("", "endpoints", "default", "kubernetes").unwrap();
        assert_eq!(eps["subsets"], json!([]));
        let slice = api.get_object("discovery.k8s.io", "endpointslices", "default", "kubernetes").unwrap();
        assert_eq!(slice["addressType"], "IPv4");
        assert_eq!(slice["endpoints"], json!([]));
    }

    #[tokio::test]
    async fn dual_stack_api_wildcard_covers_the_ipv4_service() -> anyhow::Result<()> {
        for ipv6_only in [false, true] {
            let socket = socket2::Socket::new(socket2::Domain::IPV6, socket2::Type::STREAM, None)?;
            socket.set_only_v6(ipv6_only)?;
            socket.set_nonblocking(true)?;
            socket.bind(&SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, 0)).into())?;
            socket.listen(1)?;
            let listener = TcpListener::from_std(socket.into())?;
            let coverage = ApiListener::inspect(&listener)?;
            let expected = (!ipv6_only).then(|| SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 20), coverage.addr.port()));
            assert_eq!(select_api_endpoint("192.168.1.20", coverage, None, None, None, true), expected);
        }
        Ok(())
    }

    #[test]
    fn requested_external_node_takeover_failure_stops_startup() {
        let takeover = anyhow::Error::from(super::super::agent::ExternalTakeover {
            message: "bundled Service chain LITEK8S-SERVICES remains in iptables nat".into(),
        });
        assert!(accept_local_node::<()>(Err(takeover)).is_err());
        assert!(accept_local_node::<()>(Err(anyhow::anyhow!("runtime missing"))).unwrap().is_none());
        assert!(accept_local_node(Ok(())).unwrap().is_some());
    }

    fn writer_test_request(method: Method, path: &str) -> Req {
        let mut req = Req::for_test(method, "", "", b"");
        req.path = path.into();
        req
    }

    #[test]
    fn standby_readiness_follows_the_observed_writer() {
        assert!(matches!(observe_writer("a:6443", None, true, false), ObservedWriter::NotReady));
        assert!(matches!(observe_writer("a:6443", Some("a:6443"), true, false), ObservedWriter::Ready));
        assert!(matches!(observe_writer("a:6443", Some("a:6443"), false, false), ObservedWriter::NotReady));
        assert!(matches!(observe_writer("a:6443", Some("b:6443"), true, false), ObservedWriter::Probe));
        assert!(matches!(observe_writer("a:6443", Some("b:6443"), false, true), ObservedWriter::NotReady));
    }

    #[test]
    fn ordinary_live_agent_reads_target_the_writer() {
        let metrics = writer_test_request(Method::GET, "/apis/metrics.k8s.io/v1beta1/nodes");
        let logs = writer_test_request(Method::GET, "/litek8s/v1/logs");
        let pod = writer_test_request(Method::GET, "/api/v1/namespaces/default/pods/web");
        let pod_log = writer_test_request(Method::GET, "/api/v1/namespaces/default/pods/web/log");
        let node_pods = writer_test_request(Method::GET, "/api/v1/nodes/n1:10250/proxy/pods");
        let write = writer_test_request(Method::POST, "/api/v1/namespaces/default/configmaps");
        assert!(uses_etcd_writer(&metrics));
        assert!(!uses_etcd_writer(&logs), "log search is forwarded before the local observability route");
        assert!(!uses_etcd_writer(&pod));
        assert!(uses_etcd_writer(&pod_log));
        assert!(uses_etcd_writer(&node_pods));
        for suffix in ["metrics", "metrics/resource"] {
            let path = format!("/api/v1/nodes/n1:10250/proxy/{suffix}");
            assert!(uses_etcd_writer(&writer_test_request(Method::GET, &path)));
        }
        assert!(uses_etcd_writer(&write));
        assert!(is_machine_report(&Method::GET, CPU_PATH));
        assert!(is_machine_report(&Method::GET, MEMORY_PATH));
        assert!(is_machine_report(&Method::GET, DISK_PATH));
        assert!(!is_machine_report(&Method::POST, CPU_PATH));
        assert!(
            !uses_etcd_writer(&writer_test_request(Method::GET, CPU_PATH)),
            "machine reports are forwarded with log search"
        );
        assert!(!machine_report_follows_writer(None, "standby"));
        assert!(!machine_report_follows_writer(Some("standby"), "standby"));
        assert!(machine_report_follows_writer(Some("other"), "standby"));
        assert!(machine_report_follows_writer(Some("*"), "standby"));
    }

    #[test]
    fn etcd_peer_replays_impersonation_with_the_original_actor() -> anyhow::Result<()> {
        use super::super::authn::FORWARDED_USER_HEADER;
        let mut req = writer_test_request(Method::POST, "/api/v1/namespaces/default/configmaps");
        req.user = Some(super::super::rbac::UserInfo { username: "effective".into(), ..Default::default() });
        req.impersonator = Some(super::super::rbac::UserInfo { username: "actor".into(), ..Default::default() });
        req.headers.insert("impersonate-user", HeaderValue::from_static("effective"));
        req.headers.append("impersonate-group", HeaderValue::from_static("example"));
        req.headers.insert(FORWARDED_USER_HEADER, HeaderValue::from_static("ignored"));
        let peer = forwarded_request(&req, "writer:6443", &req.path, "fixture-secret", Some(7))?;
        let conveyed = base64::engine::general_purpose::STANDARD.decode(peer.headers()[FORWARDED_USER_HEADER].to_str()?)?;
        let actor: super::super::rbac::UserInfo = serde_json::from_slice(&conveyed)?;
        assert_eq!(actor.username, "actor");
        assert_eq!(peer.headers()["impersonate-user"], "effective");
        assert_eq!(peer.headers()["impersonate-group"], "example");

        req.impersonator = None;
        let peer = forwarded_request(&req, "writer:6443", &req.path, "fixture-secret", Some(7))?;
        assert!(!peer.headers().contains_key("impersonate-user"));
        assert!(!peer.headers().contains_key("impersonate-group"));
        Ok(())
    }

    #[tokio::test]
    async fn dual_stack_http_claims_addresses_once_and_reloads_them() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let network = join::ClusterNetwork {
            cluster_cidr_v6: Some("fd42:42:42::/56".into()),
            service_cidr_v6: Some("fd43:43:43::/112".into()),
            ..Default::default()
        };
        let open = |network| -> Result<ApiState> {
            let store = Arc::new(Store::open(Some(dir.path()))?);
            let mut state = ApiState::open_with(store, Some(dir.path()), addr.to_string(), false)?;
            state.network = network;
            state.bootstrap()?;
            Ok(state)
        };
        let state = Arc::new(open(network.clone())?);
        let config = dir.path().join("test.kubeconfig");
        write_admin_kubeconfig(&config, state.tls().unwrap(), addr)?;
        let doc = serde_yaml::from_str(&std::fs::read_to_string(config)?)?;
        let client = crate::ui::kube_endpoint_for(&doc, "litek8s", dir.path())?;
        let open_store = Arc::downgrade(&state.store);
        let task = tokio::spawn(serve_listener(state, listener));
        let body = |name| json!({
            "metadata": {"name": name},
            "spec": {
                "ports": [{"port": 80}],
                "ipFamilyPolicy": "RequireDualStack",
                "clusterIPs": ["10.43.0.254", "fd43:43:43::254"],
            }
        });
        let uri = "/api/v1/namespaces/default/services";
        let post = |name| client.send_with(
            Method::POST, uri, &[("connection", "close")], Some("application/json"),
            serde_json::to_vec(&body(name)).unwrap(),
        );
        let (a, b) = tokio::try_join!(post("a"), post("b"))?;
        let (stored, rejected) = match (a.status(), b.status()) {
            (StatusCode::CREATED, StatusCode::UNPROCESSABLE_ENTITY) => (a, b),
            (StatusCode::UNPROCESSABLE_ENTITY, StatusCode::CREATED) => (b, a),
            statuses => panic!("expected one claimant, got {statuses:?}"),
        };
        let stored: Value = serde_json::from_slice(&stored.into_body().collect().await?.to_bytes())?;
        rejected.into_body().collect().await?;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        // The listener spawns a separate task for each accepted connection.
        tokio::time::timeout(Duration::from_secs(5), async {
            while open_store.strong_count() != 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.context("HTTP connections retained the WAL after shutdown")?;

        let reloaded = Arc::new(open(network.clone())?);
        let claimed = reloaded.store.list("", "services", Some("default")).0.into_iter()
            .filter(|s| matches!(s["metadata"]["name"].as_str(), Some("a" | "b")))
            .collect::<Vec<_>>();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0]["spec"], stored["spec"]);

        let rt = reloaded.builtin("networking.k8s.io", "servicecidrs");
        let key = key_for(&rt, None, "kubernetes");
        let cidr = reloaded.store.get(&key).unwrap();
        let patch = |body: Value| storage_test_request(Method::PATCH, "application/merge-patch+json", &body);
        reloaded.patch(&rt, None, "kubernetes", None, &patch(json!({
            "metadata": {"annotations": {"litek8s.dev/ipv6-pod-network": "edited"}}
        }))).await?;
        let change = patch(json!({"spec": {"cidrs": ["10.43.0.0/16", "fd43:ffff::/112"]}}));
        assert_eq!(reloaded.patch(&rt, None, "kubernetes", None, &change).await.unwrap_err().code,
            StatusCode::UNPROCESSABLE_ENTITY);
        let delete = storage_test_request(Method::DELETE, "application/json", &json!({"propagationPolicy": "Foreground"}));
        assert_eq!(reloaded.delete(&rt, None, "kubernetes", &delete).await.unwrap_err().code,
            StatusCode::FORBIDDEN);
        assert_eq!(reloaded.delete_collection(&rt, None, &delete).await.unwrap_err().code,
            StatusCode::FORBIDDEN);
        drop(reloaded);

        let reloaded = open(network.clone())?;
        assert_eq!(reloaded.store.get(&key).unwrap()["spec"], cidr["spec"]);
        // Simulate a missing public object in a restored store.
        reloaded.store.delete(&key, None).unwrap();
        drop(reloaded);
        assert!(open(join::ClusterNetwork::default()).is_err());
        let mut changed_network = network.clone();
        changed_network.node_mask_v6 = 65;
        assert!(open(changed_network).is_err());
        let reloaded = open(network)?;
        assert_eq!(reloaded.store.get(&key).unwrap()["spec"], cidr["spec"]);
        Ok(())
    }

    #[test]
    fn etcd_proxy_response_marker_is_reserved_for_peer_responses() {
        let mut req = writer_test_request(Method::POST, "/apis/example.test/v1/widgets");
        let mut extension = Response::new(full(Bytes::new()));
        extension.headers_mut().insert(ETCD_PROXY_RESPONSE, HeaderValue::from_static("extension"));
        let public = req.proxied(extension);
        assert!(!public.headers().contains_key(ETCD_PROXY_RESPONSE));
        req.etcd_forwarded = true;
        let peer = req.proxied(Response::new(full(Bytes::new())));
        assert_eq!(peer.headers()[ETCD_PROXY_RESPONSE], "1");
        assert!(follows_live_log_writer(&writer_test_request(Method::POST, "/litek8s/v1/logs")));
        assert!(!follows_live_log_writer(&writer_test_request(Method::PUT, "/litek8s/v1/logs")));
    }

    #[tokio::test]
    async fn etcd_standby_audits_builtin_metrics_and_excludes_proxied_metrics() -> anyhow::Result<()> {
        use super::super::audit::{Audit, Options, RequestAudit};

        let temp = tempfile::tempdir()?;
        let policy = temp.path().join("policy.yaml");
        let log = temp.path().join("audit.jsonl");
        std::fs::write(&policy, "apiVersion: audit.k8s.io/v1\nkind: Policy\nrules:\n- level: RequestResponse\n")?;
        let audit = Audit::open(&Options {
            audit_policy_file: Some(policy),
            audit_log_path: Some(log.clone()),
            ..Default::default()
        })?.unwrap();
        let path = "/apis/metrics.k8s.io/v1beta1/nodes";
        for (id, status, payload, proxy) in [
            ("builtin", StatusCode::OK, json!({"kind": "NodeMetricsList", "items": []}), false),
            ("missing", StatusCode::NOT_FOUND, json!({"kind": "Status", "status": "Failure", "reason": "NotFound"}), false),
            ("aggregate", StatusCode::OK, json!({"kind": "NodeMetricsList", "items": [{"metadata": {"name": "extension"}}]}), true),
        ] {
            let (client, server) = tokio::io::duplex(4096);
            let response_payload = payload.clone();
            let serve = tokio::spawn(async move {
                let service = hyper::service::service_fn(|_: Request<Incoming>| async {
                    let mut req = writer_test_request(Method::GET, path);
                    req.etcd_forwarded = true;
                    let response = json_response(status, &response_payload);
                    Ok::<_, std::convert::Infallible>(if proxy { req.proxied(response) } else { response })
                });
                hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(server), service).await
            });
            let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(client)).await?;
            let connection = tokio::spawn(connection);
            let incoming = sender.send_request(Request::get(path).header("host", "writer").body(full(Bytes::new()))?).await?;
            assert_eq!(incoming.headers().contains_key(ETCD_PROXY_RESPONSE), proxy);

            let request = Request::get(path).header("audit-id", id).body(())?;
            let mut record = RequestAudit::new(audit.clone(), &request, std::net::Ipv4Addr::LOCALHOST.into());
            assert!(record.begin("GET", path, &Default::default(), None, None).await);
            let mut req = writer_test_request(Method::GET, path);
            req.content_type = "application/json".into();
            req.body = Bytes::from_static(br#"{"metadata":{"name":"ignored-request-body"}}"#);
            req.audit = record.capture();
            let response = record.finish(relay_etcd_response(&req, incoming)).await;
            assert_eq!(response.status(), status);
            assert!(!response.headers().contains_key(ETCD_PROXY_RESPONSE));
            assert_eq!(serde_json::from_slice::<Value>(&response.into_body().collect().await?.to_bytes())?, payload);
            drop(sender);
            connection.await??;
            serve.await??;
        }

        // Dropping a proxied response queues its completion without waiting
        // for the audit writer. Only parse complete JSON Lines records.
        let events = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let contents = std::fs::read_to_string(&log)?;
                if contents.ends_with('\n') {
                    let events = contents
                        .lines()
                        .map(serde_json::from_str::<Value>)
                        .collect::<Result<Vec<_>, _>>()?;
                    if events.iter().any(|e| e["auditID"] == "aggregate" && e["stage"] == "ResponseComplete") {
                        return Ok::<_, anyhow::Error>(events);
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .context("waiting for the final metrics audit event")??;
        let completed = |id: &str| events.iter().find(|event| event["auditID"] == id && event["stage"] == "ResponseComplete").unwrap();
        assert_eq!(completed("builtin")["responseObject"]["kind"], "NodeMetricsList");
        assert!(completed("builtin").get("requestObject").is_none());
        assert!(completed("builtin")["objectRef"].get("name").is_none());
        assert_eq!(completed("missing")["responseStatus"]["reason"], "NotFound");
        assert!(completed("aggregate").get("responseObject").is_none());
        Ok(())
    }

    #[test]
    fn peer_readiness_uses_the_internal_term() {
        use super::super::{
            authn::FORWARDED_AUTH_HEADER,
            etcd::multi::{TERM_HEADER, WRITER_PROBE, WRITER_READY_PATH},
        };
        let request = writer_probe_request("b:6443", "secret", 7).unwrap();
        assert_eq!(request.uri().path(), WRITER_READY_PATH);
        assert!(
            request
                .headers()
                .get(hyper::header::AUTHORIZATION)
                .is_none()
        );
        assert_eq!(
            request.headers().get(FORWARDED_AUTH_HEADER).unwrap(),
            "secret"
        );
        assert_eq!(request.headers().get(TERM_HEADER).unwrap(), "7");
        assert!(request.headers().get(WRITER_PROBE).is_some());
        assert!(writer_probe_succeeded(
            StatusCode::OK,
            writer_ready_body(7).as_bytes(),
            7
        ));
        assert!(
            !writer_probe_succeeded(StatusCode::OK, b"ok", 7),
            "public readiness is not a writer probe"
        );
        assert!(!writer_probe_succeeded(
            StatusCode::OK,
            writer_ready_body(8).as_bytes(),
            7
        ));
        assert!(!writer_probe_succeeded(
            StatusCode::SERVICE_UNAVAILABLE,
            writer_ready_body(7).as_bytes(),
            7
        ));
        assert!(local_writer_serves("a:6443", true, Some(("a:6443", 7)), 7));
        assert!(!local_writer_serves("a:6443", true, Some(("a:6443", 7)), 8));
        assert!(!local_writer_serves("a:6443", false, Some(("a:6443", 7)), 7));
        assert!(!local_writer_serves("a:6443", true, Some(("b:6443", 7)), 7));
        assert!(!local_writer_serves("a:6443", true, None, 7));
        let mut headers = hyper::HeaderMap::new();
        headers.insert(WRITER_PROBE, hyper::header::HeaderValue::from_static("1"));
        headers.insert(
            hyper::header::AUTHORIZATION,
            hyper::header::HeaderValue::from_static("Bearer predecessor-secret"),
        );
        assert!(
            is_writer_probe("/readyz", &headers),
            "a predecessor probe is intercepted before bearer authentication"
        );
        assert!(is_writer_probe(WRITER_READY_PATH, &hyper::HeaderMap::new()));
        assert!(!is_writer_probe("/readyz", &hyper::HeaderMap::new()));
    }

    #[test]
    fn default_ingress_class_is_create_only_with_newest_then_lowest_name() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let group = "networking.k8s.io";
        let create = |name: &str| api.create_object(group, "ingresses", Some("default"),
            json!({"metadata":{"name":name},"spec":{}}));
        let original = create("none")?;
        assert!(original["spec"]["ingressClassName"].is_null());
        let class = |name: &str, timestamp: &str| {
            api.store.create(ObjectKey::new(group, "ingressclasses", "", name), json!({
                "metadata":{"name":name, "creationTimestamp":timestamp,
                    "annotations":{"ingressclass.kubernetes.io/is-default-class":"true"}},
                "spec":{"controller":"example.com/ingress"}
            }))
        };
        class("a", "2026-01-01T00:00:00Z").unwrap();
        assert_eq!(create("one")?["spec"]["ingressClassName"], "a");
        class("c", "2026-01-02T00:00:00Z").unwrap();
        class("b", "2026-01-02T00:00:00Z").unwrap();
        assert_eq!(create("many")?["spec"]["ingressClassName"], "b");
        let updated = api.update_object(group, "ingresses", original)?;
        assert!(updated["spec"]["ingressClassName"].is_null());
        let explicit = api.create_object(group, "ingresses", Some("default"), json!({
            "metadata":{"name":"explicit"}, "spec":{"ingressClassName":"custom"}
        }))?;
        assert_eq!(explicit["spec"]["ingressClassName"], "custom");
        let legacy = api.create_object(group, "ingresses", Some("default"), json!({
            "metadata":{"name":"legacy","annotations":{"kubernetes.io/ingress.class":""}}, "spec":{}
        }))?;
        assert!(legacy["spec"]["ingressClassName"].is_null());
        Ok(())
    }

    #[test]
    fn pod_resource_names_reject_unqualified_extensions_before_storage() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let pod = || json!({
            "metadata":{"name":"resources"},
            "spec":{"containers":[{"name":"app","image":"example"}],
                    "initContainers":[{"name":"init","image":"example"}]}
        });
        for (field, list, resource) in [
            ("containers", "requests", "invalid_resource_name"),
            ("containers", "limits", "requests.example.org/gpu"),
            ("initContainers", "requests", "bad_domain/gpu"),
            ("initContainers", "limits", "pods"),
        ] {
            let mut invalid = pod();
            invalid["spec"][field][0]["resources"][list][resource] = json!("1");
            let err = api.create_object("", "pods", Some("default"), invalid).unwrap_err();
            assert_eq!(err.code, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(err.reason, "Invalid");
            assert!(err.message.contains(&format!("spec.{field}[0].resources.{list}")), "{err:?}");
            assert!(err.message.contains(resource), "{err:?}");
            assert!(api.get_object("", "pods", "default", "resources").is_none());
        }
        let mut valid = pod();
        valid["spec"]["containers"][0]["resources"]["limits"] = json!({
            "cpu":"1","memory":"64Mi","ephemeral-storage":"1Gi",
            "hugepages-2Mi":"2Mi","example.org/gpu":"1","kubernetes.io/custom":"1"
        });
        api.create_object("", "pods", Some("default"), valid).unwrap();
    }

    #[test]
    fn service_ports_report_node_port_range_on_create_and_update() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let service = |port| json!({
            "metadata": {"name": "range"},
            "spec": {"type": "NodePort", "ports": [{"port": 80, "nodePort": port}]}
        });
        let created = api.create_object("", "services", Some("default"), service(29999)).unwrap_err();
        let mut valid = api.create_object("", "services", Some("default"), service(30000)).unwrap();
        valid["spec"]["ports"][0]["nodePort"] = json!(32768);
        let updated = api.update_object("", "services", valid).unwrap_err();
        for (port, err) in [(29999, created), (32768, updated)] {
            assert_eq!(err.code, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(err.reason, "Invalid");
            assert!(err.message.contains(&format!(
                "spec.ports[0].nodePort: Invalid value: {port}: provided port is not in the valid range. The range of valid ports is 30000-32767"
            )), "{}", err.message);
        }
    }

    #[test]
    fn service_ports_keep_health_checks_reserved() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.create_object("", "services", Some("default"), json!({
            "metadata": {"name": "held"},
            "spec": {"type": "LoadBalancer", "externalTrafficPolicy": "Local", "healthCheckNodePort": 30050, "ports": [{"port": 80, "nodePort": 30080}]}
        }))
        .unwrap();
        let auto = api
            .create_object("", "services", Some("default"), json!({
                "metadata": {"name": "auto"},
                "spec": {"type": "NodePort", "ports": [{"port": 81}]}
            }))
            .unwrap();
        let assigned = auto["spec"]["ports"][0]["nodePort"].as_i64().unwrap();
        assert_ne!(assigned, 30050);
        assert_ne!(assigned, 30080);
        let explicit = api
            .create_object("", "services", Some("default"), json!({
                "metadata": {"name": "explicit"},
                "spec": {"type": "NodePort", "ports": [{"port": 82, "nodePort": 30050}]}
            }))
            .unwrap_err();
        assert_eq!(explicit.code, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(explicit.reason, "Invalid");
        assert!(explicit.message.contains("spec.ports[0].nodePort: Invalid value: 30050: provided port is already allocated"), "{}", explicit.message);
        let health = api
            .create_object("", "services", Some("default"), json!({
                "metadata": {"name": "health"},
                "spec": {"type": "LoadBalancer", "externalTrafficPolicy": "Local", "healthCheckNodePort": 30080, "ports": [{"port": 83, "nodePort": 30081}]}
            }))
            .unwrap_err();
        assert!(
            health.message.contains(
                "spec.healthCheckNodePort: Invalid value: 30080: provided port is already allocated"
            ),
            "{}",
            health.message
        );
        let udp = api.create_object("", "services", Some("default"), json!({
            "metadata": {"name": "udp"},
            "spec": {"type": "NodePort", "ports": [{"name": "dns", "port": 53, "protocol": "UDP", "nodePort": 30080}]}
        }))
        .unwrap_err();
        assert!(
            udp.message.contains(
                "spec.ports[0].nodePort: Invalid value: 30080: provided port is already allocated"
            ),
            "{}",
            udp.message
        );
        api.create_object("", "services", Some("default"), json!({
            "metadata": {"name": "health-udp"},
            "spec": {"type": "LoadBalancer", "externalTrafficPolicy": "Local", "healthCheckNodePort": 30111, "ports": [{"name": "dns", "port": 53, "protocol": "UDP", "nodePort": 30110}]}
        }))
        .unwrap();
        let health_on_udp = api.create_object("", "services", Some("default"), json!({
            "metadata": {"name": "health-on-udp"},
            "spec": {"type": "LoadBalancer", "externalTrafficPolicy": "Local", "healthCheckNodePort": 30110, "ports": [{"name": "dns", "port": 54, "protocol": "UDP", "nodePort": 30113}]}
        }))
        .unwrap_err();
        assert!(
            health_on_udp.message.contains(
                "spec.healthCheckNodePort: Invalid value: 30110: provided port is already allocated"
            ),
            "{}",
            health_on_udp.message
        );
        let matched = api.create_object("", "services", Some("default"), json!({
            "metadata": {"name": "matched"},
            "spec": {"type": "LoadBalancer", "externalTrafficPolicy": "Local", "healthCheckNodePort": 30111, "ports": [{"port": 84, "protocol": "TCP", "nodePort": 30112}]}
        }))
        .unwrap_err();
        assert!(matched.message.contains("spec.healthCheckNodePort: Invalid value: 30111: provided port is already allocated"), "{}", matched.message);
        let shared = api.create_object("", "services", Some("default"), json!({
            "metadata": {"name": "shared"},
            "spec": {"type": "NodePort", "ports": [
                {"name": "dns-tcp", "port": 53, "protocol": "TCP"},
                {"name": "dns-udp", "port": 53, "protocol": "UDP"}
            ]}
        }))
        .unwrap();
        assert_eq!(shared["spec"]["ports"][0]["nodePort"], shared["spec"]["ports"][1]["nodePort"]);
    }

    #[test]
    fn explicit_service_health_port_precedes_automatic_allocation_and_survives_omission() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let mut service = api.create_object("", "services", Some("default"), json!({
            "metadata": {"name": "health"},
            "spec": {"type": "LoadBalancer", "externalTrafficPolicy": "Local",
                "healthCheckNodePort": 30000, "ports": [{"port": 80}]}
        })).unwrap();
        assert_eq!(service["spec"]["healthCheckNodePort"], 30000);
        assert_ne!(service["spec"]["ports"][0]["nodePort"], 30000);
        service["spec"].as_object_mut().unwrap().remove("healthCheckNodePort");
        let replaced = api.update_object("", "services", service).unwrap();
        assert_eq!(replaced["spec"]["healthCheckNodePort"], 30000);
    }

    #[tokio::test]
    async fn service_health_port_is_released_when_local_policy_ends() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let service = api.create_object("", "services", Some("default"), json!({
            "metadata": {"name": "health"},
            "spec": {"type": "LoadBalancer", "externalTrafficPolicy": "Local",
                "healthCheckNodePort": 30080, "ports": [{"port": 80}]}
        })).unwrap();
        assert_eq!(service["spec"]["healthCheckNodePort"], 30080);
        let rt = api.builtin("", "services");
        let mut patch = writer_test_request(Method::PATCH, "/api/v1/namespaces/default/services/health");
        patch.content_type = "application/merge-patch+json".into();
        patch.body = Bytes::from_static(br#"{"spec":{"externalTrafficPolicy":"Cluster"}}"#);
        let response = api.patch(&rt, Some("default"), "health", None, &patch).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let key = ObjectKey::new("", "services", "default", "health");
        assert!(api.store.get(&key).unwrap().pointer("/spec/healthCheckNodePort").is_none());
        let reused = api.create_object("", "services", Some("default"), json!({
            "metadata": {"name": "reuse"},
            "spec": {"type": "NodePort", "ports": [{"port": 81, "nodePort": 30080}]}
        })).unwrap();
        assert_eq!(reused["spec"]["ports"][0]["nodePort"], 30080);
    }

    #[tokio::test]
    async fn admitted_local_service_preserves_or_allocates_its_health_port() {
        use super::super::admission::tests::{review, server, url_hook, webhook_config};
        use base64::Engine;

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let rt = api.builtin("", "services");
        for (name, policy) in [("existing", "Local"), ("new-local", "Cluster")] {
            api.create_object("", "services", Some("default"), json!({
                "metadata": {"name": name},
                "spec": {"type": "LoadBalancer", "externalTrafficPolicy": policy, "ports": [{"port": 80}]}
            })).unwrap();
        }
        let key = |name| ObjectKey::new("", "services", "default", name);
        let existing = service_health_port(&api.store.get(&key("existing")).unwrap()["spec"]).unwrap();
        let hook = server(Duration::ZERO, Box::new(|_, request| {
            let patch = base64::engine::general_purpose::STANDARD.encode(
                br#"[{"op":"replace","path":"/spec/externalTrafficPolicy","value":"Local"}]"#);
            review(request, json!({"allowed": true, "patchType": "JSONPatch", "patch": patch}))
        })).await;
        webhook_config(&api, true, "make-local", json!([url_hook("local.spec12.test", &hook, "/local", json!({
            "rules": [{"operations": ["UPDATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["services"]}]
        }))]));

        for name in ["existing", "new-local"] {
            let mut patch = writer_test_request(Method::PATCH, &format!("/api/v1/namespaces/default/services/{name}"));
            patch.content_type = "application/merge-patch+json".into();
            patch.body = Bytes::from_static(br#"{"spec":{"externalTrafficPolicy":"Cluster"}}"#);
            assert_eq!(api.patch(&rt, Some("default"), name, None, &patch).await.unwrap().status(), StatusCode::OK);
            let service = api.store.get(&key(name)).unwrap();
            assert_eq!(service["spec"]["externalTrafficPolicy"], "Local");
            let port = service_health_port(&service["spec"]).unwrap();
            if name == "existing" {
                assert_eq!(port, existing);
            } else {
                assert_ne!(port, existing);
                assert_ne!(service["spec"]["ports"][0]["nodePort"], port);
            }
        }
    }

    #[tokio::test]
    async fn pod_resize_rechecks_quota_after_validating_webhook() -> anyhow::Result<()> {
        use super::super::admission::tests::{review, server, url_hook, webhook_config};
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let make_pod = |name: &str| json!({"metadata":{"name":name},"spec":{
            "resources":{"requests":{"cpu":"100m"}},"containers":[{"name":"app","image":"nginx"}]
        }});
        let mut first = api.create_object("", "pods", Some("default"), make_pod("first"))?;
        let peer = api.create_object("", "pods", Some("default"), make_pod("second"))?;
        api.create_object("", "resourcequotas", Some("default"), json!({
            "metadata":{"name":"budget"},"spec":{"hard":{"requests.cpu":"500m"}}
        }))?;
        let other_resize = {
            let api = api.clone();
            Box::new(move |_: &str, request: &Value| {
                // Both resizes fit at admission. The peer commits first.
                let mut next = peer.clone();
                next["spec"]["resources"]["requests"]["cpu"] = json!("300m");
                api.store.update(ObjectKey::new("", "pods", "default", "second"), next, resource_version(&peer)).unwrap();
                review(request, json!({"allowed":true}))
            })
        };
        let webhook = server(Duration::ZERO, other_resize).await;
        webhook_config(&api, false, "resize-quota", json!([url_hook("resize.spec12.test", &webhook, "/check", json!({
            "rules":[{"operations":["UPDATE"],"apiGroups":[""],"apiVersions":["v1"],"resources":["pods/resize"]}]
        }))]));
        first["spec"]["resources"]["requests"]["cpu"] = json!("300m");
        let mut put = writer_test_request(Method::PUT, "/api/v1/namespaces/default/pods/first/resize");
        put.content_type = "application/json".into();
        put.body = Bytes::from(first.to_string());
        let result = api.update(&api.builtin("", "pods"), Some("default"), "first", Some("resize"), &put).await;
        let request = |name| api.get_object("", "pods", "default", name).unwrap()["spec"]["resources"]["requests"]["cpu"].clone();
        assert_eq!(request("second"), "300m");
        assert_eq!(result.unwrap_err().code, StatusCode::FORBIDDEN);
        assert_eq!(request("first"), "100m");
        Ok(())
    }

    #[tokio::test]
    async fn unconditional_service_put_cannot_restore_a_port_reserved_during_admission() {
        use super::super::admission::tests::{review, server, url_hook, webhook_config};

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let key = ObjectKey::new("", "services", "default", "first");
        let mut service = api.create_object("", "services", Some("default"), json!({
            "metadata": {"name": "first"},
            "spec": {"type": "NodePort", "ports": [{"port": 80, "nodePort": 30080}]}
        })).unwrap();
        let stored_rv = resource_version(&service);
        service["metadata"].as_object_mut().unwrap().remove("resourceVersion");
        let release = {
            let api = api.clone();
            let key = key.clone();
            Box::new(move |_: &str, request: &Value| {
                let mut service = api.store.get(&key).unwrap();
                if resource_version(&service) == stored_rv {
                    service["spec"]["ports"][0]["nodePort"] = json!(30081);
                    api.store.update(key.clone(), service, stored_rv).unwrap();
                    // The next create has reserved the number and is awaiting admission.
                    assert!(api.allocated.lock().unwrap().insert(super::super::store::service_port_claim(30080)));
                }
                review(request, json!({"allowed": true}))
            })
        };
        let webhook = server(Duration::ZERO, release).await;
        webhook_config(&api, true, "release-port", json!([url_hook("release.spec12.test", &webhook, "/release", json!({
            "rules": [{"operations": ["UPDATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["services"]}]
        }))]));
        let rt = api.builtin("", "services");
        let mut put = writer_test_request(Method::PUT, "/api/v1/namespaces/default/services/first");
        put.content_type = "application/json".into();
        put.body = Bytes::from(service.to_string());
        let err = api.update(&rt, Some("default"), "first", None, &put).await.unwrap_err();
        assert_eq!(err.code, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(err.message.contains("30080"), "{}", err.message);
        assert_eq!(api.store.get(&key).unwrap()["spec"]["ports"][0]["nodePort"], 30081);
    }

    #[test]
    fn service_addresses_and_ports_cannot_take_another_requests_reservations() {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.network.service_cidr_v6 = Some("fd43:43:43::/112".into());
        let rt = api.builtin("", "services");
        let mut first = json!({"metadata": {"name": "first"}, "spec": {
            "type": "NodePort", "ports": [{"port": 80, "nodePort": 30080}],
            "ipFamilyPolicy": "RequireDualStack", "clusterIPs": ["fd43:43:43::25", "10.43.0.25"],
        }});
        let mut held = api.service_allocation(false);
        let attrs = admission::Attributes {
            rt: &rt, operation: "CREATE", namespace: "default", name: "first",
            sub: None, old: None, dry_run: false, user: None,
        };
        api.settle_admitted_write(&attrs, &mut first, &mut held, false).unwrap();

        let attrs = admission::Attributes { name: "second", ..attrs };
        let mut second = json!({"metadata": {"name": "second"}, "spec": {
            "type": "LoadBalancer", "externalTrafficPolicy": "Local", "healthCheckNodePort": 30080,
            "ports": [{"port": 80}], "ipFamilyPolicy": "RequireDualStack",
            "clusterIPs": ["10.43.0.26", "fd43:43:43:0::25"],
        }});
        {
            let mut incoming = api.service_allocation(false);
            let conflict = api.settle_admitted_write(&attrs, &mut second.clone(), &mut incoming, false).unwrap_err();
            assert!(conflict.message.contains("spec.clusterIPs[1]"), "{conflict}");
        }
        second["spec"]["clusterIPs"][1] = json!("fd43:43:43::26");
        {
            let mut incoming = api.service_allocation(false);
            let conflict = api.settle_admitted_write(&attrs, &mut second.clone(), &mut incoming, false).unwrap_err();
            assert!(conflict.message.contains("spec.healthCheckNodePort"), "{conflict}");
        }
        assert_eq!(api.allocated.lock().unwrap().len(), 3);

        drop(held);
        let mut incoming = api.service_allocation(false);
        api.settle_admitted_write(&attrs, &mut second, &mut incoming, false).unwrap();
        assert!(incoming.reserved.iter().any(|claim| claim == "port:30080"));
        assert_eq!(second["spec"]["ipFamilies"], json!(["IPv4", "IPv6"]));
        assert_ne!(second["spec"]["ports"][0]["nodePort"], 30080);
    }

    #[test]
    fn dry_run_service_allocation_reserves_nothing() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let services = api.builtin("", "services");
        let mut dry = json!({
            "metadata": {"name": "dry", "namespace": "default"},
            "spec": {"type": "NodePort", "ports": [{"port": 80}]}
        });
        {
            let mut allocation = api.service_allocation(true);
            api.default_service(&services, &mut dry, None, &mut allocation)
                .unwrap();
            assert!(allocation.reserved.is_empty());
        }
        let chosen = dry["spec"]["ports"][0]["nodePort"].as_i64().unwrap();
        assert!(api.allocated.lock().unwrap().is_empty());
        let mut live = json!({
            "metadata": {"name": "live", "namespace": "default"},
            "spec": {"type": "NodePort", "ports": [{"port": 81}]}
        });
        {
            let mut allocation = api.service_allocation(false);
            api.default_service(&services, &mut live, None, &mut allocation)
                .unwrap();
            assert_eq!(
                live["spec"]["ports"][0]["nodePort"].as_i64().unwrap(),
                chosen
            );
            assert!(
                allocation
                    .reserved
                    .iter()
                    .any(|claim| claim.starts_with("port:"))
            );
            assert!(!api.allocated.lock().unwrap().is_empty());
        }
        assert!(
            api.allocated.lock().unwrap().is_empty(),
            "a finished request releases its reservation"
        );
    }

    #[test]
    fn failed_service_port_can_be_reused_immediately() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let rejected = api
            .create_object(
                "",
                "services",
                Some("default"),
                json!({
                    "metadata": {"name": "rejected"},
                    "spec": {"type": "NodePort", "ports": [{"nodePort": 30040}]}
                }),
            )
            .unwrap_err();
        assert!(!rejected.message.is_empty());
        assert!(api.allocated.lock().unwrap().is_empty());
        let created = api
            .create_object(
                "",
                "services",
                Some("default"),
                json!({
                    "metadata": {"name": "taken"},
                    "spec": {"type": "NodePort", "ports": [{"port": 80, "nodePort": 30040}]}
                }),
            )
            .unwrap();
        assert_eq!(created["spec"]["ports"][0]["nodePort"], 30040);
        let mut updated = created.clone();
        updated["spec"]["ports"][0]
            .as_object_mut()
            .unwrap()
            .remove("nodePort");
        updated["metadata"]["labels"] = json!({"kept": "yes"});
        let updated = api.update_object("", "services", updated).unwrap();
        assert_eq!(updated["spec"]["ports"][0]["nodePort"], 30040);
        assert_eq!(
            updated["spec"]["ports"][0]["name"],
            created["spec"]["ports"][0]["name"]
        );
    }

    #[test]
    fn historical_service_ports_stay_writable() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let legacy = json!({
            "apiVersion": "v1",
            "kind": "Service",
            "metadata": {"name": "legacy", "namespace": "default", "uid": "legacy"},
            "spec": {"type": "LoadBalancer", "clusterIP": "10.43.0.20", "ports": [{"name": "web", "port": 80, "protocol": "TCP", "nodePort": 30060, "targetPort": 80}], "healthCheckNodePort": 30060}
        });
        api.store()
            .apply(
                &crate::kube::store::Mutation::new(
                    crate::kube::store::MutationKind::Create,
                    ObjectKey::new("", "services", "default", "legacy"),
                    Some(legacy),
                    None,
                )
                .unwrap(),
            )
            .unwrap();
        let mut stored = api.get_object("", "services", "default", "legacy").unwrap();
        stored["status"] = json!({"loadBalancer": {"ingress": [{"ip": "192.0.2.20"}]}});
        let status = api.update_status("", "services", stored.clone()).unwrap();
        assert_eq!(status["spec"]["healthCheckNodePort"], 30060);
        assert_eq!(
            status["status"]["loadBalancer"]["ingress"][0]["ip"],
            "192.0.2.20"
        );
        let mut labeled = status;
        labeled["metadata"]["labels"] = json!({"kept": "yes"});
        let labeled = api.update_object("", "services", labeled).unwrap();
        assert_eq!(labeled["spec"]["ports"][0]["nodePort"], 30060);
        assert_eq!(labeled["spec"]["healthCheckNodePort"], 30060);
        assert_eq!(labeled["metadata"]["labels"]["kept"], "yes");
    }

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

    #[tokio::test]
    async fn pod_eviction_reports_the_budget_cause_while_the_controller_catches_up() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let mut pod = api.create_object("", "pods", Some("default"), json!({
            "metadata":{"name":"web","labels":{"app":"web"}},
            "spec":{"containers":[{"name":"web","image":"nginx"}]}
        }))?;
        pod["status"] = json!({"phase":"Running","conditions":[{"type":"Ready","status":"True"}]});
        api.update_status("", "pods", pod)?;
        let mut pdb = api.create_object("policy", "poddisruptionbudgets", Some("default"), json!({
            "metadata":{"name":"guard"},
            "spec":{"selector":{"matchLabels":{"app":"web"}},"minAvailable":"90%"}
        }))?;
        for stale in [false, true] {
            if stale {
                pdb["status"] = json!({"observedGeneration":0,"disruptionsAllowed":1});
                pdb = api.update_status("policy", "poddisruptionbudgets", pdb)?;
            }
            let req = Req::for_test(Method::POST, "", "application/json", br#"{"metadata":{"name":"web"}}"#);
            let path = ["namespaces", "default", "pods", "web", "eviction"];
            let error = resource_request(&api, &req, "", "v1", &path, None).await.expect_err("pending budget");
            assert_eq!(error.code, StatusCode::TOO_MANY_REQUESTS);
            let details = error.details.unwrap_or_default();
            assert_eq!(details["causes"][0]["reason"], "DisruptionBudget");
            assert_eq!(details["retryAfterSeconds"], 10);
            assert!(api.get_object("", "pods", "default", "web").is_some());
            assert_eq!(api.get_object("policy", "poddisruptionbudgets", "default", "guard").unwrap(), pdb);
        }
        Ok(())
    }

    #[tokio::test]
    async fn pod_eviction_applies_unhealthy_policy_only_to_unready_pods() -> anyhow::Result<()> {
        for policy in [Some("AlwaysAllow"), None, Some("IfHealthyBudget")] {
            for (healthy, desired, expected) in [
                (3, 2, 1), // Ready Pods must spend the single available disruption.
                (0, 2, if policy == Some("AlwaysAllow") { 3 } else { 0 }),
                (2, 2, 1), // Only the unready Pod can leave a healthy application.
                (0, 0, if policy == Some("AlwaysAllow") { 3 } else { 0 }),
            ] {
                let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
                let mut budget = json!({
                    "metadata": {"name": "guard"},
                    "spec": {"selector": {"matchLabels": {"app": "web"}}, "maxUnavailable": 3 - desired}
                });
                if let Some(policy) = policy {
                    budget["spec"]["unhealthyPodEvictionPolicy"] = json!(policy);
                }
                let mut pdb = api.create_object("policy", "poddisruptionbudgets", Some("default"), budget)?;
                let allowed = (healthy - desired).max(0);
                pdb["status"] = json!({
                    "observedGeneration": pdb["metadata"]["generation"], "expectedPods": 3,
                    "currentHealthy": healthy, "desiredHealthy": desired, "disruptionsAllowed": allowed
                });
                let original = api.update_status("policy", "poddisruptionbudgets", pdb)?;
                let pods = ["web-0", "web-1", "web-2"];
                for (n, name) in pods.iter().enumerate() {
                    let mut pod = api.create_object("", "pods", Some("default"), json!({
                        "metadata": {"name": name, "labels": {"app": "web"}},
                        "spec": {"containers": [{"name": "web", "image": "nginx"}]}
                    }))?;
                    pod["status"] = json!({"phase": "Running", "conditions": [
                        {"type": "Ready", "status": if n < healthy as usize { "True" } else { "False" }}
                    ]});
                    api.update_status("", "pods", pod)?;
                }
                let mut evicted = 0;
                for name in pods {
                    let body = json!({"apiVersion": "policy/v1", "kind": "Eviction", "metadata": {"name": name, "namespace": "default"}});
                    let req = Req::for_test(Method::POST, "", "application/json", &serde_json::to_vec(&body)?);
                    let path = ["namespaces", "default", "pods", name, "eviction"];
                    let response = Box::pin(resource_request(&api, &req, "", "v1", &path, None)).await;
                    let remaining = api.get_object("", "pods", "default", name);
                    match response {
                        Ok(response) => {
                            assert_eq!(response.status(), StatusCode::CREATED);
                            assert!(remaining.is_none());
                            evicted += 1;
                        }
                        Err(error) => {
                            assert_eq!(error.code, StatusCode::TOO_MANY_REQUESTS);
                            assert_eq!(error.details.unwrap()["causes"][0]["reason"], "DisruptionBudget");
                            assert!(remaining.is_some());
                        }
                    }
                }
                assert_eq!(evicted, expected, "{policy:?}, healthy={healthy}, desired={desired}");
                let final_pdb = api.get_object("policy", "poddisruptionbudgets", "default", "guard").unwrap();
                if allowed == 0 {
                    assert_eq!(final_pdb, original);
                } else {
                    assert_eq!(final_pdb["status"]["disruptionsAllowed"], 0);
                    assert!(final_pdb["status"]["disruptedPods"]["web-0"].is_string());
                }
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn pod_delete_retries_status_conflicts_without_deleting_a_replacement() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let rt = api.builtin("", "pods");
        let key = ObjectKey::new("", "pods", "default", "job");
        let manifest = json!({"metadata":{"name":"job"},"spec":{"containers":[{"name":"task","image":"busybox"}]}});
        let old = api.create_object("", "pods", Some("default"), manifest.clone())?;
        let mut finished = old.clone();
        finished["status"]["phase"] = json!("Failed");
        let finished = api.store.update(key.clone(), finished, resource_version(&old))
            .map_err(|e| ApiError::from_store(e, &rt, &key.name))?;

        let conditional = json!({"preconditions":{"resourceVersion":old["metadata"]["resourceVersion"]}}).to_string();
        let req = Req::for_test(Method::DELETE, "", "application/json", conditional.as_bytes());
        assert!(api.delete(&rt, Some("default"), "job", &req).await.unwrap_err().is_conflict());

        let req = Req::for_test(Method::DELETE, "", "application/json", b"{}");
        let removed = api.delete_pod_with_retry(&rt, &key, old, None, &req).await?;
        assert_eq!(removed["status"]["phase"], "Failed");
        assert!(api.store.get(&key).is_none());

        let replacement = api.create_object("", "pods", Some("default"), manifest)?;
        assert_ne!(replacement["metadata"]["uid"], finished["metadata"]["uid"]);
        assert!(api.delete_pod_with_retry(&rt, &key, finished, None, &req).await.unwrap_err().is_conflict());
        assert_eq!(api.store.get(&key), Some(replacement));
        Ok(())
    }

    fn event_request(method: Method, body: Value) -> Req {
        Req::for_test(method, "", "application/json", &serde_json::to_vec(&body).unwrap())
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
        let mut core_watch = api.watch(&core, ns, &watch, None).await?;
        let mut alternate_watch = api.watch(&alternate, ns, &watch, None).await?;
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
    async fn replication_controller_delete_defaults_to_orphan_unless_overridden() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let rt = api.resource("", "replicationcontrollers").unwrap();
        for (name, query, mut opts, expected) in [
            ("default", "", json!({}), Some("orphan")),
            ("old-cascade", "", json!({"orphanDependents":false}), None),
            ("query-cascade", "orphanDependents=false", json!({}), None),
            ("existing", "", json!({}), Some("foregroundDeletion")),
            ("background", "", json!({"propagationPolicy":"Background"}), None),
            ("foreground", "propagationPolicy=Foreground", json!({}), Some("foregroundDeletion")),
            ("orphan", "", json!({"propagationPolicy":"Orphan"}), Some("orphan")),
        ] {
            let finalizers = if name == "existing" { json!(["foregroundDeletion"]) } else { json!([]) };
            let rc = api.create_object("", "replicationcontrollers", Some("default"), json!({
                "metadata":{"name":name,"finalizers":finalizers},
                "spec":{"selector":{"app":name},"template":{"metadata":{"labels":{"app":name}},
                    "spec":{"containers":[{"name":"app","image":"busybox"}]}}}
            }))?;
            opts["preconditions"] = json!({"uid":rc["metadata"]["uid"]});
            let req = Req::for_test(Method::DELETE, query, "application/json", &serde_json::to_vec(&opts)?);
            api.delete(&rt, Some("default"), name, &req).await?;
            let marked = api.get_object("", "replicationcontrollers", "default", name);
            if let Some(finalizer) = expected {
                let marked = marked.expect("GC must decide dependent ownership before removing the controller");
                assert!(marked["metadata"]["deletionTimestamp"].is_string());
                assert_eq!(marked["metadata"]["finalizers"], json!([finalizer]), "{name}");
            } else {
                assert!(marked.is_none(), "{name}");
            }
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
                let req = Req::for_test(Method::DELETE, "propagationPolicy=Foreground", "application/json", b"");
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
    async fn event_delete_retries_preserve_cross_group_gc_propagation() -> anyhow::Result<()> {
        for (first_group, first_policy, retry_group, retry_policy, finalizer) in [
            ("", "Foreground", "events.k8s.io", "Orphan", "foregroundDeletion"),
            ("events.k8s.io", "Orphan", "", "Foreground", "orphan"),
        ] {
            let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
            let ns = Some("default");
            let name = "owner";
            let owner = api.create_object("", "events", ns, json!({"metadata":{"name":name}}))?;
            let refs = json!([{"apiVersion":"v1", "kind":"Event", "name":name,
                "uid":owner["metadata"]["uid"], "blockOwnerDeletion":true}]);
            let dependent = ObjectKey::new("", "configmaps", "default", "dependent");
            api.create_object("", "configmaps", ns, json!({
                "metadata":{"name":dependent.name, "ownerReferences":refs}
            }))?;
            let response = api.delete(&api.builtin(first_group, "events"), ns, name,
                &event_request(Method::DELETE, json!({"propagationPolicy":first_policy}))).await?;
            let first: Value = serde_json::from_slice(&response.into_body().collect().await?.to_bytes())?;
            let response = api.delete(&api.builtin(retry_group, "events"), ns, name,
                &event_request(Method::DELETE, json!({"propagationPolicy":retry_policy}))).await?;
            let retry: Value = serde_json::from_slice(&response.into_body().collect().await?.to_bytes())?;
            assert_eq!(retry["metadata"]["finalizers"], json!([finalizer]));
            assert_eq!(retry["metadata"]["resourceVersion"], first["metadata"]["resourceVersion"]);
            assert_eq!(retry["metadata"]["deletionTimestamp"], first["metadata"]["deletionTimestamp"]);
            assert_eq!(api.store.get(&dependent).unwrap()["metadata"]["ownerReferences"], refs);

            let controllers = tokio::spawn(super::super::controllers::run(api.clone()));
            let done = tokio::time::timeout(Duration::from_secs(5), async {
                while EVENT_GROUPS.iter().any(|group| api.store.get(&ObjectKey::new(group, "events", "default", name)).is_some()) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await;
            controllers.abort();
            done.context("controllers did not finish Event deletion")?;
            if first_policy == "Foreground" {
                assert!(api.store.get(&dependent).is_none());
            } else {
                let dependent = api.store.get(&dependent).context("orphaned dependent was deleted")?;
                assert_eq!(dependent["metadata"]["ownerReferences"], json!([]));
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn event_delete_uses_only_same_uid_peer_intent() -> anyhow::Result<()> {
        for same_uid in [true, false] {
            let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
            let core = ObjectKey::new("", "events", "default", "held");
            let alternate = event_peer(&core).unwrap();
            let mut core_event = json!({"apiVersion":"v1", "kind":"Event",
                "metadata":{"name":"held", "namespace":"default", "uid":"owner"}});
            let alternate_event = events::convert(&alternate.group, core_event.clone());
            core_event["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
            core_event["metadata"]["finalizers"] = json!(["orphan"]);
            let marked = api.store.create(core.clone(), core_event).unwrap();
            let mut alternate_event = alternate_event;
            alternate_event["note"] = json!("newer payload");
            if !same_uid {
                alternate_event["metadata"]["uid"] = json!("other-owner");
            }
            let unmarked = api.store.create(alternate.clone(), alternate_event).unwrap();
            let req = event_request(Method::DELETE, json!({"propagationPolicy":"Foreground"}));
            let rt = api.builtin(&alternate.group, "events");
            let response = api.delete(&rt, Some("default"), "held", &req).await;
            assert_eq!(api.store.get(&core).unwrap(), marked);
            let current = api.store.get(&alternate).unwrap();
            if same_uid {
                let result: Value = serde_json::from_slice(&response?.into_body().collect().await?.to_bytes())?;
                assert_eq!(current, unmarked);
                assert_eq!(result["metadata"]["deletionTimestamp"], marked["metadata"]["deletionTimestamp"]);
                assert_eq!(result["metadata"]["finalizers"], json!(["orphan"]));

                let dependent = ObjectKey::new("", "configmaps", "default", "dependent");
                api.store.create(dependent.clone(), json!({
                    "apiVersion":"v1", "kind":"ConfigMap", "metadata":{
                        "name":"dependent", "namespace":"default", "uid":"dependent-uid",
                        "ownerReferences":[{"apiVersion":"v1", "kind":"Event", "name":"held", "uid":"owner",
                            "blockOwnerDeletion":true}]
                    }
                })).unwrap();
                assert_eq!(api.get_logical_object(&alternate).unwrap()["metadata"]["finalizers"], json!(["orphan"]));
                api.reconcile_event_delete("default", "held")?;
                for key in [&core, &alternate] {
                    let observed = api.store.get(key).context("deletion reconciliation discarded the Event")?;
                    assert_eq!(observed["metadata"]["finalizers"], json!(["orphan"]));
                }
                assert_eq!(api.get_logical_object(&alternate).unwrap()["note"], "newer payload");
                let controllers = tokio::spawn(super::super::controllers::run(api.clone()));
                let done = tokio::time::timeout(Duration::from_secs(5), async {
                    while api.store.get(&core).is_some() || api.store.get(&alternate).is_some() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }).await;
                controllers.abort();
                done.context("controllers did not finish the orphaned Event deletion")?;
                let dependent = api.store.get(&dependent).context("orphaned dependent was deleted")?;
                assert_eq!(dependent["metadata"]["ownerReferences"], json!([]));
            } else {
                // The existing mirror conflict follows the committed local mark.
                assert_eq!(response.unwrap_err().code, StatusCode::GATEWAY_TIMEOUT);
                assert_eq!(current["metadata"]["uid"], "other-owner");
                assert_eq!(current["metadata"]["finalizers"], json!(["foregroundDeletion"]));
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn event_delete_acknowledges_an_identical_mirror_written_during_reconciliation() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let core = ObjectKey::new("", "events", "default", "held");
        let alternate = event_peer(&core).unwrap();
        api.create_object("", "events", Some("default"), json!({
            "metadata": {"name":"held", "finalizers":["fixture.test/hold"]}
        }))?;
        let mut marked = api.store.get(&core).unwrap();
        let old_revision = resource_version(&marked);
        let peer = api.observe_event_peer(&core, &marked).unwrap().unwrap();
        marked["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
        let stored = api.store.update(core.clone(), marked, old_revision).unwrap();
        api.reconcile_event_delete("default", "held")?;
        assert!(events::is_mirror(&api.store.get(&alternate).unwrap(), &stored));
        api.mirror_event("", &stored, Some(&peer)).unwrap();

        let mut newer = api.store.get(&alternate).unwrap();
        let revision = resource_version(&newer);
        newer["metadata"]["finalizers"] = json!(["fixture.test/hold", "fixture.test/new"]);
        api.store.update(alternate.clone(), newer, revision).unwrap();
        assert_eq!(api.mirror_event("", &stored, Some(&peer)), Err(StoreError::Conflict));

        let mut source = api.store.get(&alternate).unwrap();
        source["deprecatedSource"] = json!({"host":"node1"});
        source["reportingController"] = json!("fixture.test/controller");
        let revision = resource_version(&source);
        let source = api.store.update(alternate.clone(), source, revision).unwrap();
        let peer = api.observe_event_peer(&alternate, &source).unwrap().unwrap();
        let mut lossy = events::convert("", source.clone());
        lossy["source"].as_object_mut().unwrap().remove("host");
        events::mark_mirror(&mut lossy, resource_version(&source).unwrap());
        let test_peer = api.store.update(core, lossy, peer.revision).unwrap();
        assert!(events::is_mirror(&test_peer, &source), "the legacy read still accepts the older shape");
        assert_eq!(api.mirror_event(&alternate.group, &source, Some(&peer)), Err(StoreError::Conflict));
        Ok(())
    }

    #[tokio::test]
    async fn event_collection_ttl_and_patch_preserve_an_older_orphan_policy() -> anyhow::Result<()> {
        for operation in ["collection", "ttl", "patch"] {
            let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
            let core = ObjectKey::new("", "events", "default", "held");
            let alternate = event_peer(&core).unwrap();
            let current = json!({"apiVersion":"v1", "kind":"Event", "message":"current",
                "metadata":{"name":"held", "namespace":"default", "uid":"owner"}});
            let mut marked = events::convert(&alternate.group, current.clone());
            marked["note"] = json!("older");
            marked["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
            marked["metadata"]["finalizers"] = json!(["orphan"]);
            api.store.create(alternate.clone(), marked).unwrap();
            api.store.create(core.clone(), current).unwrap();
            let dependent = ObjectKey::new("", "configmaps", "default", "dependent");
            api.store.create(dependent.clone(), json!({
                "apiVersion":"v1", "kind":"ConfigMap", "metadata":{
                    "name":"dependent", "namespace":"default", "uid":"dependent-uid",
                    "ownerReferences":[{"apiVersion":"v1", "kind":"Event", "name":"held", "uid":"owner",
                        "blockOwnerDeletion":true}]
                }
            })).unwrap();

            let rt = api.builtin("", "events");
            match operation {
                "collection" => {
                    let req = Req::for_test(Method::DELETE, "fieldSelector=metadata.name=held", "", b"");
                    assert_eq!(api.delete_collection(&rt, Some("default"), &req).await?.status(), StatusCode::OK);
                }
                // This is the deletion entry point used by Event TTL cleanup.
                "ttl" => { api.delete_named("", "events", "default", "held")?; }
                "patch" => {
                    let req = Req::for_test(Method::PATCH, "", "application/merge-patch+json",
                        br#"{"metadata":{"labels":{"updated":"yes"}}}"#);
                    assert_eq!(api.patch(&rt, Some("default"), "held", None, &req).await?.status(), StatusCode::OK);
                }
                _ => unreachable!(),
            }
            let pending = api.get_logical_object(&core).with_context(|| format!("{operation} removed the Event before GC"))?;
            assert_eq!(pending["metadata"]["finalizers"], json!(["orphan"]), "{operation}");
            assert_eq!(pending["message"], "current", "{operation}");

            let controllers = tokio::spawn(super::super::controllers::run(api.clone()));
            let done = tokio::time::timeout(Duration::from_secs(5), async {
                while api.store.get(&core).is_some() || api.store.get(&alternate).is_some() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await;
            controllers.abort();
            done.with_context(|| format!("controllers did not finish Event deletion after {operation}"))?;
            let dependent = api.store.get(&dependent).with_context(|| format!("{operation} caused GC to delete the dependent"))?;
            assert_eq!(dependent["metadata"]["ownerReferences"], json!([]), "{operation}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn event_initial_watch_times_out_and_preserves_snapshot_handoff() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let ns = Some("default");
        let rt = api.builtin("events.k8s.io", "events");
        for i in 0..128 {
            api.create_object("", "events", ns, json!({"metadata":{"name":format!("ignored-{i:03}")}}))?;
        }
        let before = api.create_object("", "events", ns, json!({"message":"before", "metadata":{"name":"target"}}))?;
        let snapshot_rv = api.store.current_rv().to_string();
        let apf = apf::Apf::default();
        let attrs = super::super::rbac::Attributes::non_resource("get", "/openapi/v2");
        let seat = apf.admit(api.store(), None, &attrs, None).await.1.unwrap().unwrap();
        let executing = || {
            let mut metrics = String::new();
            apf.render(&mut metrics);
            metrics.lines().any(|line| line.starts_with("litek8s_apf_executing_requests{") && line.ends_with(" 1"))
        };
        let query = "watch=true&sendInitialEvents=true&fieldSelector=metadata.name=target";
        let req = Req::for_test(Method::GET, &format!("{query}&timeoutSeconds=1"), "", b"");
        let mut expired = std::pin::pin!(api.watch(&rt, ns, &req, Some(seat)));
        assert!(futures_util::poll!(&mut expired).is_pending());
        assert!(executing());
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(expired.await.unwrap_err().code, StatusCode::GATEWAY_TIMEOUT);
        assert!(!executing());

        let req = Req::for_test(Method::GET, &format!("{query}&timeoutSeconds=5"), "", b"");
        let mut initializing = std::pin::pin!(api.watch(&rt, ns, &req, None));
        assert!(futures_util::poll!(&mut initializing).is_pending());
        // Change the selected Event before initialization reaches its pair.
        // The initial stream sees the captured pair and then the live change.
        let mut after = before.clone();
        after["message"] = json!("after");
        let after = api.update_object("", "events", after)?;
        let mut watch = initializing.await?;
        for (kind, object) in [("ADDED", Some(before)), ("BOOKMARK", None), ("MODIFIED", Some(after))] {
            let frame = tokio::time::timeout(Duration::from_secs(2), watch.body_mut().frame())
                .await?.context("watch ended")??;
            let event: Value = serde_json::from_slice(&frame.into_data().unwrap())?;
            assert_eq!(event["type"], kind);
            if let Some(object) = object {
                assert_eq!(event["object"], events::convert(&rt.group, object));
            } else {
                assert_eq!(event["object"]["metadata"]["resourceVersion"], snapshot_rv);
                assert_eq!(event["object"]["metadata"]["annotations"]["k8s.io/initial-events-end"], "true");
            }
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
        let req = Req::for_test(Method::GET, &format!("watch=true&resourceVersion={}", base + 2), "", b"");
        let rt = api.resource("events.k8s.io", "events").unwrap();
        let mut resp = api.watch(&rt, Some("default"), &req, None).await?;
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
            let live = api.watch(&alternate, ns, &watch, None).await?;

            let delete = event_request(Method::DELETE, json!({"preconditions":{"uid":"removed"}}));
            let deleted = body(api.delete(&alternate, ns, "collision", &delete).await?).await?;
            assert_eq!(deleted["metadata"]["uid"], "removed");
            assert_expired(live).await?;
            // Reconnecting at the last pre-collision list cursor also gets
            // the relist signal. The error itself advertises no cursor.
            assert_expired(api.watch(&alternate, ns, &watch, None).await?).await?;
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
            assert_expired(api.watch(&alternate, ns, &watch, None).await?).await?;
            watch.query.insert("resourceVersion".into(), survivor["metadata"]["resourceVersion"].as_str().unwrap().into());
            assert_expired(api.watch(&alternate, ns, &watch, None).await?).await?;
            assert_eq!(body(api.get(&alternate, ns, "collision", &get).await?).await?, *survivor);
            let listed = body(api.list(&alternate, ns, &get).await?).await?;
            assert_eq!(listed["items"], json!([survivor]));
            watch.query.insert("resourceVersion".into(), listed["metadata"]["resourceVersion"].as_str().unwrap().into());
            let mut resumed = api.watch(&alternate, ns, &watch, None).await?;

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
            let api = &api;
            let rt = &rt;
            async move { api.watch(rt, ns, &req, None).await }
        };
        for replay in [false, true] {
            let mut old = open(Some("default"), "track=old", "reason=Old").await?;
            let mut new = open(Some("default"), "track=new", "reason=New").await?;
            let mut unaffected = open(Some("default"), "track=old", "reason=New").await?;
            let mut by_name = open(Some("default"), "", "metadata.name=sibling").await?;
            let mut by_namespace = open(Some("other"), "", "metadata.name=collision").await?;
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
    fn fresh_watch_only_tracks_matching_objects() {
        use super::super::store::EventType;

        let mut seen = HashMap::new();
        let mut event = WatchEvent {
            rv: 1, key: ObjectKey::new("", "pods", "default", "web"),
            event: EventType::Added, object: Value::Null,
        };
        assert_eq!(classify_watch_change(&event, &mut seen, false, false), None);
        assert!(seen.is_empty());
        event.event = EventType::Modified;
        assert_eq!(classify_watch_change(&event, &mut seen, false, false), None);
        assert!(seen.is_empty());
        assert_eq!(classify_watch_change(&event, &mut seen, false, true), Some("ADDED"));
        assert_eq!(classify_watch_change(&event, &mut seen, false, true), Some("MODIFIED"));
        assert_eq!(classify_watch_change(&event, &mut seen, false, false), Some("DELETED"));
        assert!(seen.is_empty());
    }

    #[tokio::test]
    async fn resumed_watch_delivers_first_selector_exit_once() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let rt = api.builtin("", "configmaps");
        let key = ObjectKey::new("", "configmaps", "test", "web");
        let cm = |track| json!({"metadata":{"name":"web","namespace":"test","labels":{"track":track}}});
        api.store.create(key.clone(), cm("yes")).unwrap();
        let req = Req::for_test(Method::GET, &format!(
            "watch=true&labelSelector=track%3Dyes&resourceVersion={}&timeoutSeconds=2", api.store.current_rv()
        ), "", b"");
        let changed = api.store.update(key.clone(), cm("no"), None).unwrap();
        let mut response = api.watch(&rt, Some("test"), &req, None).await?;
        api.store.delete(&key, None).unwrap();
        let recreated = api.store.create(key, cm("yes")).unwrap();
        // The selector exit is replayed. The physical delete must not
        // produce another DELETED before the live re-creation.
        for (kind, object) in [("DELETED", changed), ("ADDED", recreated)] {
            let frame = response.body_mut().frame().await.context("watch ended")??;
            let event: Value = serde_json::from_slice(&frame.into_data().unwrap())?;
            assert_eq!(event["type"], kind);
            assert_eq!(event["object"], object);
        }
        Ok(())
    }

    #[test]
    fn resumed_watch_forgets_deletions_but_remembers_selector_exits() {
        use super::super::store::EventType;

        let mut seen = HashMap::new();
        let mut event = WatchEvent {
            rv: 1, key: ObjectKey::new("", "pods", "default", "web"),
            event: EventType::Modified, object: Value::Null,
        };
        assert_eq!(classify_watch_change(&event, &mut seen, true, true), Some("MODIFIED"));
        assert_eq!(classify_watch_change(&event, &mut seen, true, false), Some("DELETED"));
        assert_eq!(classify_watch_change(&event, &mut seen, true, true), Some("ADDED"));
        assert_eq!(classify_watch_change(&event, &mut seen, true, false), Some("DELETED"));
        assert_eq!(seen.get("default/web"), Some(&false));
        event.event = EventType::Deleted;
        assert_eq!(classify_watch_change(&event, &mut seen, true, false), None);
        assert!(seen.is_empty());
        event.event = EventType::Modified;
        assert_eq!(classify_watch_change(&event, &mut seen, true, true), Some("MODIFIED"));
        event.event = EventType::Deleted;
        assert_eq!(classify_watch_change(&event, &mut seen, true, false), Some("DELETED"));
        assert!(seen.is_empty());
        assert_eq!(classify_watch_change(&event, &mut seen, true, false), None);
        assert!(seen.is_empty());
    }

    #[tokio::test]
    async fn resumed_crd_watch_matches_previous_object_in_served_version() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let mut crd = namespaced_crd("example.test", "widgets", "Widget");
        crd["spec"]["versions"].as_array_mut().unwrap().push(json!({
            "name":"v2", "served":true, "storage":false,
            "schema":{"openAPIV3Schema":{"type":"object","properties":{
                "spec":{"type":"object","properties":{"track":{"type":"string","default":"yes"}}}
            }}}
        }));
        api.store.create(ObjectKey::new(CRD_GROUP, CRD_RESOURCE, "", "widgets.example.test"), crd).unwrap();
        api.register_stored_crds();
        let rt = api.registry.find("example.test", "v2", "widgets").unwrap();
        let key = ObjectKey::new("example.test", "widgets", "test", "web");
        let mut widget = json!({
            "apiVersion":"example.test/v1", "kind":"Widget",
            "metadata":{"namespace":"test","name":"web"}, "spec":{}
        });
        api.store.create(key.clone(), widget.clone()).unwrap();
        let req = Req::for_test(Method::GET, &format!(
            "watch=true&fieldSelector=spec.track%3Dyes&resourceVersion={}&timeoutSeconds=2", api.store.current_rv()
        ), "", b"");
        let mut response = api.watch(&rt, Some("test"), &req, None).await?;
        widget["spec"]["track"] = json!("no");
        api.store.update(key, widget, None).unwrap();
        let frame = response.body_mut().frame().await.context("watch ended")??;
        let event: Value = serde_json::from_slice(&frame.into_data().unwrap())?;
        assert_eq!(event["type"], "DELETED");
        assert_eq!(event["object"]["apiVersion"], "example.test/v2");
        Ok(())
    }

    #[tokio::test]
    async fn typed_lists_match_the_object_decoded_by_client_go() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let ns = Some("default");
        let mut req = Req::for_test(Method::GET, "labelSelector=app%3Dweb", "", b"");
        for (plural, kind, fields) in [
            ("secrets", "Secret", json!({"data":{"kind":"eA==","apiVersion":"eQ=="}})),
            ("services", "Service", json!({"spec":{"ports":[{"port":80}]}})),
        ] {
            let rt = api.builtin("", plural);
            let mut obj = fields;
            obj["metadata"] = json!({"name":"web","labels":{"app":"web"}});
            let mut created = api.create_object("", plural, ns, obj)?;
            // Typed client-go decoders clear the type of the response object
            // but leave any explicit types inside the collection intact.
            created.as_object_mut().unwrap().remove("apiVersion");
            created.as_object_mut().unwrap().remove("kind");
            for accept in [
                "application/json",
                "application/json,application/vnd.kubernetes.protobuf",
                "application/vnd.kubernetes.protobuf;q=0,application/json",
                "application/vnd.kubernetes.protobuf,application/json",
            ] {
                req.accept = accept.into();
                let typed = response_json(api.list(&rt, ns, &req).await?).await;
                assert_eq!(typed["kind"], format!("{kind}List"));
                assert_eq!(typed["apiVersion"], "v1");
                assert_eq!(typed["items"], json!([created]), "{accept}");
            }
            let read = response_json(api.get(&rt, ns, "web", &req).await?).await;
            assert_eq!(read["kind"], kind);
            assert_eq!(read["apiVersion"], "v1");
        }
        Ok(())
    }

    #[tokio::test]
    async fn metadata_list_for_typed_informers_matches_the_watch_row() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let rt = api.builtin("", "secrets");
        let ns = Some("default");
        let created = api.create_object("", "secrets", ns, json!({
            "metadata":{"name":"web"}, "data":{"field":"eA=="}
        }))?;
        let mut req = Req::for_test(Method::GET, "", "", b"");
        req.accept = "application/json;as=PartialObjectMetadataList;g=meta.k8s.io;v=v1".into();
        let json_list = response_json(api.list(&rt, ns, &req).await?).await;
        assert_eq!(json_list["items"][0], partial_metadata(&created));

        req.accept = format!("application/vnd.kubernetes.protobuf;as=PartialObjectMetadataList;g=meta.k8s.io;v=v1,{},application/json", req.accept);
        let list = response_json(api.list(&rt, ns, &req).await?).await;
        assert_eq!(list["kind"], "PartialObjectMetadataList");
        assert_eq!(list["apiVersion"], "meta.k8s.io/v1");
        let mut watch = Req::for_test(Method::GET, "watch=true&sendInitialEvents=true&timeoutSeconds=5", "", b"");
        watch.accept = req.accept.replace("PartialObjectMetadataList", "PartialObjectMetadata");
        let mut response = api.watch(&rt, ns, &watch, None).await?;
        let frame = response.body_mut().frame().await.context("watch ended")??;
        let event: Value = serde_json::from_slice(&frame.into_data().unwrap())?;
        assert_eq!(event["type"], "ADDED");
        assert_eq!(event["object"], partial_metadata(&created));
        // client-go clears the type fields of each separately decoded event.
        assert_eq!(list["items"], json!([{"metadata":event["object"]["metadata"]}]));
        Ok(())
    }

    #[tokio::test]
    async fn table_watch_keeps_the_initial_bookmark_in_the_negotiated_format() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let rt = api.builtin("", "secrets");
        let ns = Some("default");
        api.create_object("", "secrets", ns, json!({"metadata":{"name":"web"}}))?;
        let mut req = Req::for_test(Method::GET, "watch=true&sendInitialEvents=true&allowWatchBookmarks=true&timeoutSeconds=5", "", b"");
        req.accept = "application/json;as=Table;g=meta.k8s.io;v=v1".into();
        let mut response = api.watch(&rt, ns, &req, None).await?;
        for kind in ["ADDED", "BOOKMARK"] {
            let frame = response.body_mut().frame().await.context("watch ended")??;
            let event: Value = serde_json::from_slice(&frame.into_data().unwrap())?;
            assert_eq!(event["type"], kind);
            let table = &event["object"];
            assert_eq!(table["kind"], "Table");
            assert_eq!(table["apiVersion"], "meta.k8s.io/v1");
            let row = &table["rows"][0]["object"];
            assert_eq!(row["kind"], "PartialObjectMetadata");
            assert_eq!(row["metadata"]["resourceVersion"], table["metadata"]["resourceVersion"]);
            if kind == "BOOKMARK" {
                assert_eq!(row["metadata"]["annotations"]["k8s.io/initial-events-end"], "true");
                assert!(table["metadata"]["annotations"].is_null());
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn table_watch_emits_column_definitions_once_per_stream() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let rt = api.builtin("", "configmaps");
        let ns = Some("default");
        for name in ["first", "second"] {
            api.create_object("", "configmaps", ns, json!({"metadata":{"name":name}}))?;
        }
        let mut req = Req::for_test(Method::GET, "watch=true&sendInitialEvents=true&timeoutSeconds=5", "", b"");
        req.accept = "application/json;as=Table;g=meta.k8s.io;v=v1".into();
        for _ in 0..2 {
            let mut watch = api.watch(&rt, ns, &req, None).await?;
            for (i, name) in ["first", "second"].into_iter().enumerate() {
                let frame = watch.body_mut().frame().await.context("watch ended")??;
                let event: Value = serde_json::from_slice(&frame.into_data().unwrap())?;
                let table = &event["object"];
                assert_eq!(table["rows"][0]["cells"][0], name);
                if i == 0 {
                    assert_eq!(table["columnDefinitions"][0]["name"], "Name");
                } else {
                    assert_eq!(table.get("columnDefinitions"), Some(&Value::Null));
                }
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn healthy_live_watch_preserves_buffered_event_at_expiry() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let rt = api.builtin("", "configmaps");
        let req = Req::for_test(Method::GET, "watch=true&sendInitialEvents=true&timeoutSeconds=1", "", b"");
        let mut response = api.watch(&rt, Some("test"), &req, None).await?;
        let frame = response.body_mut().frame().await.context("initial bookmark")??;
        assert_eq!(serde_json::from_slice::<Value>(&frame.into_data().unwrap())?["type"], "BOOKMARK");
        tokio::time::sleep(Duration::from_millis(750)).await;
        let object = api.store.create(ObjectKey::new("", "configmaps", "test", "last"),
            json!({"metadata":{"name":"last","namespace":"test"}})).unwrap();
        // Leave the frame queued until the producer has exited.
        tokio::time::timeout(Duration::from_secs(3), async {
            while api.metrics.open_watches() > 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;
        let frame = response.body_mut().frame().await.context("buffered event")??;
        let event: Value = serde_json::from_slice(&frame.into_data().unwrap())?;
        assert_eq!(event["type"], "ADDED");
        assert_eq!(event["object"], object);
        assert!(response.body_mut().frame().await.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn stalled_live_watch_expires_and_releases_queued_frames() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let rt = api.builtin("", "configmaps");
        let req = Req::for_test(Method::GET, "watch=true&sendInitialEvents=true&timeoutSeconds=1", "", b"");
        let mut response = api.watch(&rt, Some("test"), &req, None).await?;
        let frame = response.body_mut().frame().await.context("initial bookmark")??;
        assert_eq!(serde_json::from_slice::<Value>(&frame.into_data().unwrap())?["type"], "BOOKMARK");
        // Fill the channel and leave the live producer blocked on its next send.
        for i in 0..65 {
            let name = format!("item-{i}");
            api.store.create(ObjectKey::new("", "configmaps", "test", &name),
                json!({"metadata":{"name":name,"namespace":"test"}})).unwrap();
        }
        assert_eq!(api.metrics.open_watches(), 1);
        tokio::time::timeout(Duration::from_secs(3), async {
            while api.metrics.open_watches() > 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;
        assert!(response.body_mut().frame().await.is_none());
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
        let req = Req::for_test(Method::GET, &format!("watch=true&resourceVersion={}", base + 2), "", b"");
        let rt = api.resource("", "configmaps").unwrap();
        let mut resp = api.watch(&rt, Some("default"), &req, None).await?;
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
        let req = Req::for_test(Method::PATCH, "", "application/json-patch+json", br#"[{"op":"add","path":"/metadata/labels","value":{"side":"stale"}}]"#);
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
        let req = Req::for_test(Method::DELETE, "propagationPolicy=Foreground", "application/json", b"");
        let alt_rt = api.resource("events.k8s.io", "events").unwrap();
        assert_eq!(
            api.delete(&alt_rt, Some("default"), "dying", &req).await?.status(),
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
        let req = Req::for_test(Method::PATCH, "", "application/json-patch+json", br#"[{"op":"remove","path":"/metadata/finalizers/0"}]"#);
        let error = api.patch(&rt, Some("default"), "event", None, &req).await.unwrap_err();
        assert_eq!(error.code, StatusCode::GATEWAY_TIMEOUT);
        assert!(error.message.contains("the Event write committed"));
        let stored = api.get_object("", "events", "default", "event").unwrap();
        assert_eq!(stored["metadata"]["finalizers"], json!(["example.dev/second"]));
        Ok(())
    }

    #[tokio::test]
    async fn health_slis_track_actual_probe_results_separately_from_main_metrics() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let api = Arc::new(ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false)?);
        let req = Req::for_test(Method::GET, "", "", b"");
        let scrape = async || -> anyhow::Result<String> {
            let response = route(&api, "/metrics/slis", &req, None).await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[CONTENT_TYPE], "text/plain; version=0.0.4");
            Ok(String::from_utf8(response.into_body().collect().await?.to_bytes().to_vec())?)
        };
        let initial = scrape().await?;
        assert!(initial.lines().any(|line| line.starts_with("process_start_time_seconds ")));
        assert!(!initial.contains("kubernetes_healthcheck{"));
        route(&api, "/readyz", &req, None).await?;
        route(&api, "/livez", &req, None).await?;
        let healthy = scrape().await?;
        assert!(healthy.contains(r#"kubernetes_healthcheck{name="storage",type="readyz"} 1"#));
        assert!(healthy.contains(r#"kubernetes_healthchecks_total{name="ping",type="livez",status="success"} 1"#));
        assert!(!healthy.contains("apiserver_request_total"));
        assert_eq!(healthy, scrape().await?);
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
        let slis = api.metrics.render_slis();
        assert!(slis.contains(r#"kubernetes_healthcheck{name="storage",type="readyz"} 0"#));
        for status in ["success", "error"] {
            assert!(slis.contains(&format!(r#"kubernetes_healthchecks_total{{name="storage",type="readyz",status="{status}"}} 1"#)));
        }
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
    fn installed_pod_security_defaults_apply_only_to_new_clusters() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut fresh = ApiState::open_with(
            Arc::new(Store::open(Some(temp.path()))?),
            Some(temp.path()),
            "127.0.0.1:0".into(),
            false,
        )?;
        fresh.pod_security_baseline_on_install = true;
        fresh.bootstrap()?;
        assert!(fresh.baseline_for("default"));
        assert!(!fresh.baseline_for("kube-system"));
        drop(fresh);

        let reopened = ApiState::open(Some(temp.path()), "127.0.0.1:0".into(), false)?;
        assert!(reopened.baseline_for("default"));
        assert_eq!(reopened.local_security()["podSecurityDefault"], "baseline");

        let mut existing = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        existing.pod_security_baseline_on_install = true;
        existing.bootstrap()?;
        assert!(!existing.baseline_for("default"));
        assert_eq!(existing.local_security()["podSecurityDefault"], "privileged");
        Ok(())
    }

    #[test]
    fn dual_stack_bootstrap_adopts_the_legacy_network_marker() -> Result<()> {
        let mut api = ApiState::open_with(Arc::new(Store::open(None)?), None, "127.0.0.1:0".into(), false)?;
        api.network.cluster_cidr_v6 = Some("fd42:42:42::/56".into());
        api.network.service_cidr_v6 = Some("fd43:43:43::/112".into());
        let key = ObjectKey::new("networking.k8s.io", "servicecidrs", "", "kubernetes");
        api.store.create(key.clone(), json!({
            "metadata": {"name": "kubernetes", "annotations": {
                "litek8s.dev/ipv6-pod-network": "fd42:42:42::/56,64,10.42.0.0/16,24",
            }},
            "spec": {"cidrs": api.network.service_cidrs()},
        })).unwrap();
        api.bootstrap()?;
        api.store.delete(&key, None).unwrap();
        api.bootstrap()?;
        assert_eq!(api.store.get(&key).unwrap()["spec"]["cidrs"], json!(api.network.service_cidrs()));
        Ok(())
    }

    #[tokio::test]
    async fn dual_stack_profile_uid_survives_wal_migration() -> Result<()> {
        use super::super::etcd::migration::Command;

        let temp = tempfile::tempdir()?;
        let source = temp.path().join("source");
        let restored = temp.path().join("restored");
        let archive = temp.path().join("cluster.json");
        let key = ObjectKey::new(super::super::registry::INTERNAL_GROUP, "cluster-network", "", "service-network");
        let open = |dir: &Path| -> Result<ApiState> {
            let store = Arc::new(Store::open(Some(dir))?);
            let mut api = ApiState::open_with(store, Some(dir), "127.0.0.1:0".into(), false)?;
            api.network.cluster_cidr_v6 = Some("fd42:42:42::/56".into());
            api.network.service_cidr_v6 = Some("fd43:43:43::/112".into());
            api.bootstrap()?;
            Ok(api)
        };

        let api = open(&source)?;
        let mut legacy = api.store.get(&key).unwrap();
        assert!(!legacy["metadata"]["uid"].as_str().unwrap().is_empty());
        legacy["metadata"].as_object_mut().unwrap().remove("uid");
        api.store.update(key.clone(), legacy, None).unwrap();
        drop(api);

        let api = open(&source)?;
        let profile = api.store.get(&key).unwrap();
        assert!(!profile["metadata"]["uid"].as_str().unwrap().is_empty());
        drop(api);
        Command::ExportLocal { wal: Some(source.join("objects.wal")), raft_snapshot: None, output: archive.clone() }.run().await?;
        Command::ImportWal { input: archive, data_dir: restored.clone() }.run().await?;
        let api = open(&restored)?;
        let imported = api.store.get(&key).unwrap();
        assert_eq!(profile["metadata"]["uid"], imported["metadata"]["uid"]);
        assert_eq!(profile["profile"], imported["profile"]);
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
    fn namespace_delete_records_intent_while_another_cleanup_is_running() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.create_object("", "namespaces", None, json!({"metadata": {"name": "work"}}))?;
        api.create_object("", "configmaps", Some("work"), json!({"metadata": {"name": "config"}}))?;

        api.namespace_cleanup.lock().unwrap().insert("work".into());
        let namespace = api.delete_named("", "namespaces", "", "work")?;
        assert_eq!(namespace["status"]["phase"], "Terminating");
        assert!(namespace["metadata"]["deletionTimestamp"].is_string());
        assert!(api.get_object("", "configmaps", "work", "config").is_some());
        api.namespace_cleanup.lock().unwrap().remove("work");

        assert!(!api.resume_namespace_deletion(namespace)?);
        assert!(api.get_object("", "namespaces", "", "work").is_none());
        assert!(api.get_object("", "configmaps", "work", "config").is_none());
        Ok(())
    }

    #[test]
    fn namespace_deletion_keeps_other_objects_until_pod_finalization() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.create_object("", "namespaces", None, json!({"metadata": {"name": "work"}}))?;
        api.create_object("", "configmaps", Some("work"), json!({"metadata": {"name": "config"}}))?;
        api.create_object("", "pods", Some("work"), json!({
            "metadata": {"name": "app", "finalizers": ["example.dev/cleanup"]},
            "spec": {"containers": [{"name": "app", "image": "busybox"}]}
        }))?;

        let namespace = api.delete_named("", "namespaces", "", "work")?;
        assert_eq!(namespace["status"]["phase"], "Terminating");
        assert!(api.get_object("", "configmaps", "work", "config").is_some());
        let mut pod = api.get_object("", "pods", "work", "app").unwrap();
        assert!(pod["metadata"]["deletionTimestamp"].is_string());
        let condition = super::super::controllers::util::condition(&namespace, "NamespaceDeletionContentFailure").unwrap();
        assert_eq!(condition["status"], "False");
        assert!(api.resume_namespace_deletion(namespace.clone())?);
        assert!(api.get_object("", "configmaps", "work", "config").is_some());

        pod["metadata"]["finalizers"] = json!([]);
        api.update_object("", "pods", pod)?;
        assert!(api.get_object("", "pods", "work", "app").is_none());
        assert!(!api.resume_namespace_deletion(namespace)?);
        assert!(api.get_object("", "configmaps", "work", "config").is_none());
        Ok(())
    }

    #[tokio::test]
    async fn dra_claim_ordinary_writes_preserve_status_and_its_owner() {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.enable_dra_for_test();
        let api = Arc::new(api);
        let rt = api.registry.find("resource.k8s.io", "v1beta1", "resourceclaims").unwrap();
        let request = |method, content_type: &str, manager: &str, body: Value| Req {
            method,
            path: String::new(),
            query: HashMap::from([("fieldManager".into(), manager.into())]),
            raw_query: String::new(),
            watching: false, deadline: None, audit: None,
            accept: String::new(),
            content_type: content_type.into(),
            body: Bytes::from(body.to_string()),
            headers: hyper::HeaderMap::new(),
            upgrade: std::sync::Mutex::new(None),
            user: None,
            impersonator: None, etcd_forwarded: false, peer: None,
        };
        let spec = json!({"devices": {"requests": [{"name": "gpu", "deviceClassName": "gpu.example.com"}]}});
        let wanted = json!({"allocation": {"devices": {"results": [
            {"driver": "gpu.example.com", "pool": "pool", "device": "a", "request": "gpu"}
        ]}}});
        let create = request(Method::POST, "application/json", "creator", json!({
            "metadata": {"name": "claim"}, "spec": spec, "status": wanted
        }));
        api.create(&rt, Some("default"), &create).await.unwrap();
        let read = || api.get_object("resource.k8s.io", "resourceclaims", "default", "claim").unwrap();
        assert!(read().get("status").is_none());

        let mut claim = read();
        claim["status"] = wanted.clone();
        api.update_status("resource.k8s.io", "resourceclaims", claim).unwrap();
        let applied = request(Method::PATCH, "application/apply-patch+yaml", "owner", json!({
            "apiVersion": "resource.k8s.io/v1beta1", "kind": "ResourceClaim",
            "metadata": {"name": "claim", "labels": {"project": "fixture"}},
            "status": {"allocation": null}
        }));
        api.patch(&rt, Some("default"), "claim", None, &applied).await.unwrap();
        assert_eq!(read()["status"], wanted);

        let replace = request(Method::PUT, "application/json", "editor", json!({
            "metadata": {"name": "claim", "labels": {"project": "edited"}}, "spec": spec
        }));
        api.update(&rt, Some("default"), "claim", None, &replace).await.unwrap();
        let merge = request(Method::PATCH, "application/merge-patch+json", "editor", json!({
            "metadata": {"annotations": {"note": "ordinary patch"}}, "status": null
        }));
        api.patch(&rt, Some("default"), "claim", None, &merge).await.unwrap();
        let claim = read();
        assert_eq!(claim["status"], wanted);
        let fields = claim["metadata"]["managedFields"].as_array().unwrap();
        assert!(fields.iter().any(|entry| entry["subresource"] == "status" && entry["fieldsV1"].get("f:status").is_some()));
        assert!(fields.iter().filter(|entry| entry["subresource"] != "status").all(|entry| entry["fieldsV1"].get("f:status").is_none()));
    }

    #[tokio::test]
    async fn dra_claim_explicit_versions_are_checked_even_on_dry_run() {
        const GROUP: &str = "resource.k8s.io";
        let mut state = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        state.enable_dra_for_test();
        let api = Arc::new(state);
        let rt = api.registry.find(GROUP, "v1beta1", "resourceclaims").unwrap();
        let mut old = api.create_object(GROUP, "resourceclaims", Some("default"), json!({
            "metadata": {"name": "claim"},
            "spec": {"devices": {"requests": [{"name": "gpu", "deviceClassName": "gpu.example.com"}]}}
        })).unwrap();
        let stale = old["metadata"]["resourceVersion"].clone();
        old["metadata"]["labels"] = json!({"project": "current"});
        let expected = api.update_object(GROUP, "resourceclaims", old).unwrap();
        let current_rv = expected["metadata"]["resourceVersion"].clone();
        let future_rv = json!((resource_version(&expected).unwrap() + 1).to_string());
        for (version, matches) in [(stale, false), (future_rv, false), (current_rv, true)] {
            for (method, content_type, body) in [
                (Method::PUT, "application/json", json!({
                    "metadata": {"name": "claim", "resourceVersion": version, "labels": {"project": "dry-run"}},
                    "spec": expected["spec"]
                })),
                (Method::PATCH, "application/merge-patch+json", json!({
                    "metadata": {"resourceVersion": version, "labels": {"project": "dry-run"}}
                })),
                (Method::PATCH, "application/json-patch+json", json!([
                    {"op": "replace", "path": "/metadata/resourceVersion", "value": version},
                    {"op": "replace", "path": "/metadata/labels/project", "value": "dry-run"}
                ])),
                (Method::PATCH, "application/apply-patch+yaml", json!({
                    "apiVersion": "resource.k8s.io/v1beta1", "kind": "ResourceClaim",
                    "metadata": {"name": "claim", "resourceVersion": version, "labels": {"project": "dry-run"}},
                    "spec": expected["spec"]
                })),
            ] {
                let req = Req {
                    method: method.clone(),
                    path: String::new(),
                    query: HashMap::from([("dryRun".into(), "All".into()), ("fieldManager".into(), "tester".into()), ("force".into(), "true".into())]),
                    raw_query: String::new(),
                    watching: false, deadline: None, audit: None,
                    accept: String::new(),
                    content_type: content_type.into(),
                    body: Bytes::from(body.to_string()),
                    headers: hyper::HeaderMap::new(),
                    upgrade: std::sync::Mutex::new(None),
                    user: None,
                    impersonator: None, etcd_forwarded: false, peer: None,
                };
                let result = if method == Method::PUT {
                    api.update(&rt, Some("default"), "claim", None, &req).await
                } else {
                    api.patch(&rt, Some("default"), "claim", None, &req).await
                };
                if matches {
                    let response = result.unwrap();
                    assert_eq!(response.status(), StatusCode::OK, "{content_type}");
                    let bytes = response.into_body().collect().await.unwrap().to_bytes();
                    let body: Value = serde_json::from_slice(&bytes).unwrap();
                    assert_eq!(body["metadata"]["resourceVersion"], version, "{content_type}");
                } else {
                    assert_eq!(result.unwrap_err().code, StatusCode::CONFLICT, "{content_type}");
                }
                assert_eq!(api.get_object(GROUP, "resourceclaims", "default", "claim").unwrap(), expected);
            }
        }
    }

    #[test]
    fn dynamic_storage_classes_default_before_provisioning_and_keep_retention_explicit() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let group = "storage.k8s.io";
        for name in ["omitted", "null", "retain"] {
            let mut request = json!({"metadata":{"name":name}, "provisioner":"test.csi"});
            if name == "null" {
                request["reclaimPolicy"] = Value::Null;
                request["volumeBindingMode"] = Value::Null;
            } else if name == "retain" {
                request["reclaimPolicy"] = json!("Retain");
                request["volumeBindingMode"] = json!("WaitForFirstConsumer");
            }
            api.create_object(group, "storageclasses", None, request)?;
            let mut stored = api.get_object(group, "storageclasses", "", name).unwrap();
            let (policy, binding) = if name == "retain" { ("Retain", "WaitForFirstConsumer") } else { ("Delete", "Immediate") };
            assert_eq!(stored["reclaimPolicy"], policy);
            assert_eq!(stored["volumeBindingMode"], binding);
            stored["metadata"]["labels"] = json!({"verified":"true"});
            let mut updated = api.update_object(group, "storageclasses", stored)?;
            assert_eq!(updated["reclaimPolicy"], policy);
            if name == "retain" {
                updated.as_object_mut().unwrap().remove("reclaimPolicy");
                assert!(api.update_object(group, "storageclasses", updated).is_err());
                assert_eq!(api.get_object(group, "storageclasses", "", name).unwrap()["reclaimPolicy"], "Retain");
            }
        }
        Ok(())
    }

    #[test]
    fn preassigned_pod_writes_a_claim_reservation_and_preserves_its_assignment() -> anyhow::Result<()> {
        use super::super::controllers::{csi, util};

        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.integrations.enable_csi = true;
        api.create_object("storage.k8s.io", "storageclasses", None, json!({
            "metadata": {"name": "external"}, "provisioner": "test.csi",
        }))?;
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata": {"name": "data"},
            "spec": {"storageClassName": "external", "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "1Gi"}}},
        }))?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "consumer", "annotations": {csi::VOLUME_ASSIGNMENT: "wrong=fake"}},
            "spec": {"nodeName": "worker", "containers": [{"name": "app", "image": "busybox"}],
                "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}]},
        }))?;
        assert_eq!(csi::assignment_annotation(&pod), format!("data={}", util::uid(&claim)));
        let protected = api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        assert!(csi::claim_protected(&protected));
        assert!(resource_version(&protected) < resource_version(&pod));

        let mut held = pod.clone();
        held["metadata"]["finalizers"] = json!([csi::POD_PROTECTION]);
        let pod = api.update_object("", "pods", held)?;
        let mut update = pod.clone();
        update["metadata"]["annotations"][csi::VOLUME_ASSIGNMENT] = json!("data=edited");
        update["metadata"].as_object_mut().unwrap().remove("finalizers");
        let updated = api.update_object("", "pods", update)?;
        assert!(csi::pod_protected(&updated));
        assert_eq!(csi::assignment_annotation(&updated), csi::assignment_annotation(&pod));
        Ok(())
    }

    #[tokio::test]
    async fn csr_identifies_the_requester_and_preserves_the_original_request() -> anyhow::Result<()> {
        use super::super::{certificates::GROUP, rbac::UserInfo};
        use base64::Engine;

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let rt = api.builtin(GROUP, "certificatesigningrequests");
        let key = rcgen::KeyPair::generate()?;
        let csr = rcgen::CertificateParams::default().serialize_request(&key)?;
        let user = UserInfo {
            username: "requester".into(), uid: "123".into(), groups: vec!["developers".into()],
            extra: [("example.com/project".into(), vec!["app".into()])].into(),
            ..Default::default()
        };
        let mut req = storage_test_request(Method::POST, "application/json", &json!({
            "metadata":{"name":"client"},
            "spec":{
                "request":base64::engine::general_purpose::STANDARD.encode(csr.pem()?),
                "signerName":"kubernetes.io/kube-apiserver-client", "usages":["client auth"],
                "username":"other", "uid":"fake", "groups":["other"], "extra":{"test":["other"]}
            },
            "status":{"conditions":[{"type":"Approved","status":"True"}]}
        }));
        req.user = Some(user.clone());
        api.create(&rt, None, &req).await?;
        let read = || api.get_object(GROUP, &rt.plural, "", "client").unwrap();
        let created = read();
        for field in ["username", "uid", "groups", "extra"] {
            assert_eq!(created["spec"][field], user.to_json()[field], "{field}");
        }
        assert!(created["status"]["conditions"].as_array().is_none_or(Vec::is_empty));
        let mut patch = storage_test_request(Method::PATCH, "application/merge-patch+json", &json!({
            "metadata":{"labels":{"updated":"true"}},
            "spec":{"username":"other", "request":"changed", "signerName":"example.org/changed"}
        }));
        patch.user = Some(UserInfo::anonymous());
        api.patch(&rt, None, "client", None, &patch).await?;
        let updated = read();
        assert_eq!(updated["metadata"]["labels"]["updated"], "true");
        assert_eq!(updated["spec"], created["spec"]);
        assert_eq!(updated["metadata"]["generation"], created["metadata"]["generation"]);
        Ok(())
    }

    #[tokio::test]
    async fn csr_approval_and_status_require_separate_signer_permissions() -> anyhow::Result<()> {
        use super::super::{certificates::GROUP, rbac};
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.set_authorization_mode(rbac::Mode::Rbac);
        let api = Arc::new(api);
        let rt = api.builtin(GROUP, "certificatesigningrequests");
        let original = api.create_object(GROUP, &rt.plural, None, json!({
            "metadata":{"name":"client"}, "spec":{"signerName":"example.org/client", "usages":["client auth"]}
        }))?;
        let mut approval = original.clone();
        approval["status"] = json!({"conditions":[{"type":"Approved","status":"True"}],"certificate":"ZmFrZQ=="});
        let mut put = storage_test_request(Method::PUT, "application/json", &approval);
        put.user = Some(rbac::UserInfo { username:"reviewer".into(), ..Default::default() });
        let err = api.update(&rt, None, "client", Some("approval"), &put).await.unwrap_err();
        assert_eq!(err.code, StatusCode::FORBIDDEN);

        api.create_object(rbac::GROUP, "clusterroles", None, json!({
            "metadata":{"name":"review"},
            "rules":[{"apiGroups":[GROUP],"resources":["signers"],"verbs":["approve"],"resourceNames":["example.org/*"]}]
        }))?;
        api.create_object(rbac::GROUP, "clusterrolebindings", None, json!({
            "metadata":{"name":"review"},
            "roleRef":{"apiGroup":rbac::GROUP,"kind":"ClusterRole","name":"review"},
            "subjects":[{"apiGroup":rbac::GROUP,"kind":"User","name":"reviewer"}]
        }))?;
        api.update(&rt, None, "client", Some("approval"), &put).await?;
        let read = || api.get_object(GROUP, &rt.plural, "", "client").unwrap();
        let approved = read();
        assert_eq!(approved["status"]["conditions"][0]["type"], "Approved");
        assert!(approved["status"]["certificate"].is_null());
        let (pem, _) = api.tls().unwrap().client_ca().issue("alice", None)?;
        let mut patch = storage_test_request(Method::PATCH, "application/merge-patch+json", &json!({
            "status":{"certificate":base64::Engine::encode(&base64::engine::general_purpose::STANDARD, pem)}
        }));
        patch.user = put.user;
        let err = api.patch(&rt, None, "client", Some("status"), &patch).await.unwrap_err();
        assert_eq!(err.code, StatusCode::FORBIDDEN);
        let mut undo = storage_test_request(Method::PATCH, "application/merge-patch+json", &json!({
            "status":{"conditions":[]}
        }));
        undo.user = Some(rbac::UserInfo { groups:vec![rbac::MASTERS.into()], ..Default::default() });
        for sub in ["status", "approval"] {
            let err = api.patch(&rt, None, "client", Some(sub), &undo).await.unwrap_err();
            assert_eq!(err.code, StatusCode::UNPROCESSABLE_ENTITY);
        }
        assert_eq!(read(), approved);
        Ok(())
    }

    #[tokio::test]
    async fn csr_client_issuance_requires_an_authorized_fresh_approval() -> anyhow::Result<()> {
        use super::super::{certificates::GROUP, rbac, x509};
        use base64::{Engine, engine::general_purpose::STANDARD};
        use rustls::pki_types::{CertificateDer, UnixTime, pem::PemObject};
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_RSA_SHA256)?;
        let mut params = rcgen::CertificateParams::default();
        params.distinguished_name.push(rcgen::DnType::CommonName, "alice");
        let request = params.serialize_request(&key)?;
        for mode in [rbac::Mode::AlwaysAllow, rbac::Mode::RbacAudit, rbac::Mode::Rbac] {
            let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
            api.set_authorization_mode(mode);
            let api = Arc::new(api);
            let rt = api.builtin(GROUP, "certificatesigningrequests");
            let mut csr = api.create_object(GROUP, &rt.plural, None, json!({
                "metadata":{"name":"client"}, "spec":{"signerName":"kubernetes.io/kube-apiserver-client",
                    "usages":["client auth","digital signature","key encipherment"],"expirationSeconds":1800,"request":STANDARD.encode(request.pem()?)}
            }))?;
            let read = || api.get_object(GROUP, &rt.plural, "", "client").unwrap();
            csr["status"] = json!({"conditions":[{"type":"Approved","status":"True"}]});
            let mut put = storage_test_request(Method::PUT, "application/json", &csr);
            put.user = Some(rbac::UserInfo { username:"operator".into(), groups:vec![rbac::MASTERS.into()], ..Default::default() });
            put.query.insert("dryRun".into(), "All".into());
            api.update(&rt, None, "client", Some("approval"), &put).await?;
            assert!(!super::super::controllers::util::condition_true(&read(), "Approved"));
            put.query.clear();
            if mode == rbac::Mode::Rbac {
                // A delegated reviewer may approve a request for an external
                // signer without gaining the ability to use the cluster CA.
                api.create_object(rbac::GROUP, "clusterroles", None, json!({
                    "metadata":{"name":"client-review"},
                    "rules":[{"apiGroups":[GROUP],"resources":["signers"],"verbs":["approve"],
                        "resourceNames":["kubernetes.io/kube-apiserver-client"]}]
                }))?;
                api.create_object(rbac::GROUP, "clusterrolebindings", None, json!({
                    "metadata":{"name":"client-review"},
                    "roleRef":{"apiGroup":rbac::GROUP,"kind":"ClusterRole","name":"client-review"},
                    "subjects":[{"apiGroup":rbac::GROUP,"kind":"User","name":"reviewer"}]
                }))?;
                let mut other = api.create_object(GROUP, &rt.plural, None, json!({
                    "metadata":{"name":"delegated"}, "spec":csr["spec"]
                }))?;
                other["status"] = csr["status"].clone();
                let mut review = storage_test_request(Method::PUT, "application/json", &other);
                review.user = Some(rbac::UserInfo { username:"reviewer".into(), ..Default::default() });
                api.update(&rt, None, "delegated", Some("approval"), &review).await?;
                let stored = api.get_object(GROUP, &rt.plural, "", "delegated").unwrap();
                assert!(super::super::controllers::util::condition_true(&stored, "Approved"));
                assert!(stored["status"]["certificate"].is_null());
                let mut retry = storage_test_request(Method::PUT, "application/json", &stored);
                retry.user = put.user.clone();
                api.update(&rt, None, "delegated", Some("approval"), &retry).await?;
                assert!(api.get_object(GROUP, &rt.plural, "", "delegated").unwrap()["status"]["certificate"].is_null());
            }
            api.update(&rt, None, "client", Some("approval"), &put).await?;
            let issued = read();
            assert!(super::super::controllers::util::condition_true(&issued, "Approved"));
            if mode != rbac::Mode::Rbac {
                assert!(issued["status"]["certificate"].is_null());
                continue;
            }
            let pem = STANDARD.decode(issued["status"]["certificate"].as_str().expect("issued client certificate"))?;
            let leaf = CertificateDer::from_pem_slice(&pem)?;
            let mut roots = rustls::RootCertStore::empty();
            roots.add(CertificateDer::from_pem_slice(api.tls().unwrap().client_ca().cert_pem().as_bytes())?)?;
            let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
                Arc::new(roots), Arc::new(rustls::crypto::aws_lc_rs::default_provider())
            ).build()?;
            verifier.verify_client_cert(&leaf, &[], UnixTime::now())?;
            let parsed = x509::parse_certificate(&leaf).unwrap();
            assert_eq!(parsed.public_key.spki, key.public_key_der());
            assert!(!parsed.is_ca);
            assert!(parsed.not_after - parsed.not_before <= 1860);
            let identity = tls::certificate_identity(&leaf).unwrap().unwrap();
            assert_eq!(identity.user, "alice");
            assert!(identity.groups.is_empty());
            let mut again = storage_test_request(Method::PUT, "application/json", &issued);
            again.user = put.user;
            api.update(&rt, None, "client", Some("approval"), &again).await?;
            assert_eq!(read()["status"]["certificate"], issued["status"]["certificate"]);
        }
        Ok(())
    }

    #[tokio::test]
    async fn csr_client_publication_obeys_status_admission() -> anyhow::Result<()> {
        use super::super::{certificates::GROUP, rbac};
        use base64::Engine;
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.set_authorization_mode(rbac::Mode::Rbac);
        let api = Arc::new(api);
        let rt = api.builtin(GROUP, "certificatesigningrequests");
        let key = rcgen::KeyPair::generate()?;
        let request = rcgen::CertificateParams::default().serialize_request(&key)?;
        let original = api.create_object(GROUP, &rt.plural, None, json!({
            "metadata":{"name":"client"},"spec":{"signerName":"kubernetes.io/kube-apiserver-client",
                "usages":["client auth","digital signature"],
                "request":base64::engine::general_purpose::STANDARD.encode(request.pem()?)}
        }))?;
        let group = "admissionregistration.k8s.io";
        api.store.create(ObjectKey::new(group, "validatingadmissionpolicies", "", "review"), json!({
            "apiVersion":"admissionregistration.k8s.io/v1", "kind":"ValidatingAdmissionPolicy",
            "metadata":{"name":"review"},
            "spec":{"matchConstraints":{"resourceRules":[{
                "operations":["UPDATE"],"apiGroups":[GROUP],"apiVersions":["v1"],"resources":["certificatesigningrequests/status"]
            }]},"validations":[{
                "expression":"!has(object.status.certificate) || request.userInfo.username != 'operator'",
                "message":"certificate publication denied"
            }]}
        })).unwrap();
        api.store.create(ObjectKey::new(group, "validatingadmissionpolicybindings", "", "review"), json!({
            "apiVersion":"admissionregistration.k8s.io/v1", "kind":"ValidatingAdmissionPolicyBinding",
            "metadata":{"name":"review"}, "spec":{"policyName":"review","validationActions":["Deny"]}
        })).unwrap();
        let patch = json!({"metadata":{"resourceVersion":original["metadata"]["resourceVersion"]},
            "status":{"conditions":[{"type":"Approved","status":"True"}]}});
        let mut req = storage_test_request(Method::PATCH, "application/merge-patch+json", &patch);
        req.user = Some(rbac::UserInfo { username:"operator".into(), groups:vec![rbac::MASTERS.into()], ..Default::default() });
        let err = api.patch(&rt, None, "client", Some("approval"), &req).await.unwrap_err();
        assert!(err.message.contains("certificate publication denied"), "{err}");
        assert_eq!(api.get_object(GROUP, &rt.plural, "", "client").unwrap(), original);
        Ok(())
    }

    fn storage_test_request(method: Method, content_type: &str, value: &Value) -> Req {
        Req {
            method, path: String::new(), query: HashMap::new(), raw_query: String::new(),
            watching: false, deadline: None, audit: None,
            accept: String::new(), content_type: content_type.into(), body: Bytes::from(value.to_string()),
            headers: hyper::HeaderMap::new(), upgrade: std::sync::Mutex::new(None), user: None, impersonator: None, etcd_forwarded: false, peer: None,
        }
    }

    #[test]
    fn nfs_pv_source_and_mode_cannot_change_under_a_grant() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let rt = api.builtin("", "persistentvolumes");
        let pv = api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name":"export"}, "spec": {
                "nfs": {"server":"10.0.0.1","path":"/data"},
                "capacity":{"storage":"1Gi"},"accessModes":["ReadWriteMany"]
            }
        }))?;
        for (key, replacement) in [
            ("nfs", json!({"server":"10.0.0.2","path":"/other"})),
            ("nfs", Value::Null),
            ("volumeMode", json!("Block")),
        ] {
            let mut changed = pv.clone();
            changed["spec"][key] = replacement;
            assert!(validate_volume_update(&rt, &pv, &changed, "export", None).is_err(), "{key}");
        }
        let mut reserved = pv.clone();
        reserved["spec"]["claimRef"] = json!({"name":"data","namespace":"default"});
        validate_volume_update(&rt, &pv, &reserved, "export", None)?;
        assert!(api.create_object("", "persistentvolumes", None, json!({
            "metadata":{"name":"bad"}, "spec":"invalid"
        })).is_err());
        Ok(())
    }

    #[test]
    fn persistent_volume_timestamps_follow_phase_transitions() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let mut pv = api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name": "disk"},
            "spec": {"nfs": {"server": "storage.example", "path": "/exports"},
                "capacity": {"storage": "1Gi"}, "accessModes": ["ReadWriteOnce"]},
        }))?;
        assert_eq!(pv["status"]["phase"], "Available");
        assert_eq!(pv["spec"]["volumeMode"], "Filesystem");
        assert_eq!(pv["spec"]["persistentVolumeReclaimPolicy"], "Retain");
        let valid_time = |pv: &Value| pv["status"]["lastPhaseTransitionTime"].as_str()
            .is_some_and(|t| chrono::DateTime::parse_from_rfc3339(t).is_ok());
        assert!(valid_time(&pv));
        let old = "2020-01-01T00:00:00Z";
        pv["status"]["lastPhaseTransitionTime"] = json!(old);
        let mut pv = api.update_status("", "persistentvolumes", pv)?;
        assert_eq!(pv["status"]["lastPhaseTransitionTime"], old);
        pv["status"] = json!({"phase":"Available", "message":"unchanged phase"});
        let mut pv = api.update_status("", "persistentvolumes", pv)?;
        assert_eq!(pv["status"]["lastPhaseTransitionTime"], old);
        pv["status"]["phase"] = json!("Bound");
        let mut pv = api.update_status("", "persistentvolumes", pv)?;
        assert!(valid_time(&pv));
        assert_ne!(pv["status"]["lastPhaseTransitionTime"], old);
        pv["status"] = json!({"phase":"Released"});
        assert!(valid_time(&api.update_status("", "persistentvolumes", pv)?));
        Ok(())
    }

    #[tokio::test]
    async fn clients_cannot_forge_csi_publication_records() -> anyhow::Result<()> {
        let annotation = "storage.litek8s.dev/csi-publications";
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let rt = api.builtin("", "persistentvolumes");
        let request = storage_test_request(Method::POST, "application/json", &json!({
            "metadata": {"name": "disk", "annotations": {(annotation): "fake"}},
            "spec": {"csi": {"driver": "test.csi", "volumeHandle": "disk"},
                "capacity": {"storage": "1Gi"}, "accessModes": ["ReadWriteOnce"]},
        }));
        api.create(&rt, None, &request).await?;
        let volume = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        assert!(volume["metadata"]["annotations"][annotation].is_null());
        Ok(())
    }

    #[tokio::test]
    async fn attach_and_detach_merge_patches_address_one_generation() -> anyhow::Result<()> {
        use super::super::controllers::csi;

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata": {"name": "data"},
            "spec": {"storageClassName": "", "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "1Gi"}}},
        }))?;
        let pv = api.create_object("", "persistentvolumes", None, json!({
            "metadata": {"name": "disk"},
            "spec": {"capacity": {"storage": "1Gi"}, "accessModes": ["ReadWriteOnce"],
                "csi": {"driver": "test.csi", "volumeHandle": "handle"}},
        }))?;
        csi::bind(&api, &claim, pv)?;
        api.create_object(csi::GROUP, "csinodes", None, json!({
            "metadata": {"name": "node"}, "spec": {"drivers": [{"name": "test.csi", "nodeID": "node"}]},
        }))?;
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "user"},
            "spec": {"nodeName": "node", "containers": [{"name": "app", "image": "busybox"}],
                "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "data"}}]},
        }))?;
        let current = || {
            let attachments = api.store().list(csi::GROUP, "volumeattachments", None).0;
            assert_eq!(attachments.len(), 1);
            attachments.into_iter().next().unwrap()
        };
        let rt = api.builtin(csi::GROUP, "volumeattachments");
        csi::reconcile_volume(&api, "disk")?;
        let first = name_of(&current());
        let attach = storage_test_request(Method::PATCH, "application/merge-patch+json", &json!({
            "status": {"attached": true, "attachmentMetadata": {"identity": "one"}},
        }));
        api.patch(&rt, None, &first, Some("status"), &attach).await?;
        assert_eq!(current()["status"]["attachmentMetadata"]["identity"], "one");

        let detach = storage_test_request(Method::PATCH, "application/merge-patch+json", &json!({
            "status": {"attached": false, "attachmentMetadata": null},
        }));
        api.patch(&rt, None, &first, Some("status"), &detach).await?;
        assert_eq!(current()["status"]["attached"], false);
        api.delete_named(csi::GROUP, "volumeattachments", "", &first)?;

        csi::reconcile_volume(&api, "disk")?;
        let second = name_of(&current());
        assert_ne!(second, first);
        assert!(matches!(api.patch(&rt, None, &first, Some("status"), &attach).await, Err(error) if error.is_not_found()));
        assert!(current()["status"]["attachmentMetadata"].is_null());
        api.patch(&rt, None, &second, Some("status"), &attach).await?;
        assert_eq!(current()["status"]["attached"], true);
        Ok(())
    }

    #[test]
    fn namespace_deletion_waits_for_a_protected_claim_and_its_stopping_pod() -> anyhow::Result<()> {
        use super::super::controllers::{csi, util};

        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.integrations.enable_csi = true;
        api.create_object("", "namespaces", None, json!({"metadata": {"name": "work"}}))?;
        let node = api.create_object("", "nodes", None, json!({"metadata": {"name": "worker"}}))?;
        util::write_status(&api, "", "nodes", &node, json!({"conditions": [{"type": "Ready", "status": "True"}]}))?;
        let claim = api.create_object("", "persistentvolumeclaims", Some("work"), json!({
            "metadata": {"name": "data", "finalizers": ["kubernetes.io/pvc-protection"],
                "annotations": {"pv.kubernetes.io/bind-completed": "yes"}},
            "spec": {"volumeName": "disk", "storageClassName": "", "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "1Gi"}}}
        }))?;
        api.create_object("", "persistentvolumes", None, json!({"metadata": {"name": "disk"}, "spec": {
            "hostPath": {"path": "/volume"}, "claimRef": {"namespace": "work", "name": "data", "uid": util::uid(&claim)}
        }}))?;
        util::write_status(&api, "", "persistentvolumeclaims", &claim, json!({"phase": "Bound"}))?;
        let pod = api.create_object("", "pods", Some("work"), json!({
            "metadata": {"name": "consumer"}, "spec": {"nodeName": "worker",
                "containers": [{"name": "app", "image": "busybox"}],
                "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}]
            }
        }))?;

        let get_claim = || api.get_object("", "persistentvolumeclaims", "work", "data");
        api.delete_named("", "persistentvolumeclaims", "work", "data")?;
        super::super::controllers::local_volume::reconcile_claim(&api, "work", "data")?;
        assert!(get_claim().is_some());

        api.delete_named("", "namespaces", "", "work")?;
        csi::reconcile_namespace(&api, "work")?;
        let stopping = api.get_object("", "pods", "work", "consumer").unwrap();
        assert!(util::is_deleting(&stopping));
        super::super::controllers::local_volume::reconcile_claim(&api, "work", "data")?;
        assert!(get_claim().is_some());
        assert!(api.get_object("", "namespaces", "", "work").is_some());

        api.finish_pod_deletion("worker", "work", "consumer", &util::uid(&pod), false, false);
        super::super::controllers::local_volume::reconcile_claim(&api, "work", "data")?;
        assert!(get_claim().is_none());
        csi::reconcile_namespace(&api, "work")?;
        assert!(api.get_object("", "namespaces", "", "work").is_none());
        Ok(())
    }

    #[test]
    fn namespace_deletion_preserves_distinct_event_uids_at_the_same_name() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.create_object("", "namespaces", None, json!({"metadata": {"name": "work"}}))?;
        let core = ObjectKey::new("", "events", "work", "collision");
        let alternate = event_peer(&core).unwrap();
        let fixture = |key: &ObjectKey, uid, finalizer| events::convert(&key.group, json!({
            "apiVersion": "v1", "kind": "Event",
            "metadata": {"name": key.name, "namespace": key.namespace, "uid": uid, "finalizers": [finalizer]},
        }));
        api.store.create(core.clone(), fixture(&core, "core", "example.dev/core")).unwrap();
        api.store.create(alternate.clone(), fixture(&alternate, "alternate", "example.dev/alternate")).unwrap();

        let namespace = api.delete_named("", "namespaces", "", "work")?;
        assert_eq!(namespace["status"]["phase"], "Terminating");
        for (key, uid, finalizer) in [(&core, "core", "example.dev/core"), (&alternate, "alternate", "example.dev/alternate")] {
            let mut event = api.store.get(key).unwrap();
            assert_eq!(event["metadata"]["uid"], uid);
            assert_eq!(event["metadata"]["finalizers"], json!([finalizer]));
            assert!(event["metadata"]["deletionTimestamp"].is_string());
            event["metadata"]["finalizers"] = json!([]);
            api.update_object(&key.group, "events", event)?;
            assert!(api.store.get(key).is_none());
            assert!(api.get_object("", "namespaces", "", "work").is_some());
        }
        assert!(!api.resume_namespace_deletion(namespace)?);
        Ok(())
    }

    #[test]
    fn decodes_query_strings() {
        let q = parse_query(Some("labelSelector=app%3Dweb%2Ctier+in+%28a%29&watch=true&x"));
        assert_eq!(q["labelSelector"], "app=web,tier in (a)");
        assert_eq!(q["watch"], "true");
        assert_eq!(q["x"], "");
        assert_eq!(parse_query(Some("watch=True&watch=false"))["watch"], "true");
        let q = parse_query(Some("watch=%xy&watch=false&timeout=5ms;bad&ok=%3B&err=%"));
        assert_eq!(q["watch"], "false");
        assert_eq!(q["ok"], ";");
        assert!(!q.contains_key("timeout") && !q.contains_key("err"));
    }

    #[test]
    fn kubernetes_query_booleans_use_the_first_value() {
        for (query, expected) in [
            ("", false),
            ("follow=true&follow=false", true),
            ("follow=false&follow=true", false),
            ("follow=0", false),
            ("follow=FaLsE", false),
            ("follow=TRUE", true),
            ("follow=", true),
            ("follow=%xx&follow=false", false),
            ("follow=true;other=1&follow=false", false),
            ("follow=true%3Bother&follow=false", true),
        ] {
            assert_eq!(first_query_bool(query, "follow"), expected, "{query}");
        }
        let query = parse_query(Some(
            "watch=false&watch=true&fieldSelector=metadata.name%3Dfirst&fieldSelector=metadata.name%3Dlast",
        ));
        assert_eq!(query["watch"], "false");
        assert_eq!(query["fieldSelector"], "metadata.name=first");
        let query = parse_query(Some("watch=false;broken=1&watch=true"));
        assert_eq!(query["watch"], "true");
    }

    #[tokio::test]
    async fn crd_ratcheted_message_cost_warns_and_stops_evaluation() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let mut crd = api.create_object("apiextensions.k8s.io", "customresourcedefinitions", None, json!({
            "metadata": {"name": "widgets.example.dev"},
            "spec": {
                "group": "example.dev", "scope": "Namespaced",
                "names": {"plural": "widgets", "singular": "widget", "kind": "Widget"},
                "versions": [{"name": "v1", "served": true, "storage": true}]
            }
        })).unwrap();
        let values = vec!["a".repeat(20); 725];
        api.create_object("example.dev", "widgets", Some("default"), json!({
            "metadata": {"name": "widget"}, "spec": {"values": values}
        })).unwrap();
        // Install stored rules directly so the runtime limit can be tested
        // independently of CRD creation's static cost limit.
        crd["spec"]["versions"][0]["schema"]["openAPIV3Schema"] = json!({
            "type": "object", "properties": {"spec": {"type": "object", "properties": {"values": {
                "type": "array", "items": {"type": "string"},
                "x-kubernetes-validations": [
                    {"rule": "false", "messageExpression": "self.all(x, self.all(y, y == x)) ? 'expensive' : 'other'"},
                    {"rule": "self != oldSelf", "message": "later transition must not run"}
                ]
            }}}}
        });
        let key = ObjectKey::new("apiextensions.k8s.io", "customresourcedefinitions", "", "widgets.example.dev");
        api.store.update(key, crd.clone(), resource_version(&crd)).unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = crate::ui::client::Endpoint::parse_http(&format!("http://{}", listener.local_addr().unwrap()), None).unwrap();
        tokio::spawn(serve_listener(api, listener));
        let path = "/apis/example.dev/v1/namespaces/default/widgets/widget";
        let response = endpoint.send(Method::PATCH, path, Some("application/merge-patch+json"),
            br#"{"metadata":{"labels":{"edited":"true"}}}"#.to_vec()).await.unwrap();
        let warning = response.headers()[hyper::header::WARNING].to_str().unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(warning.starts_with("299 - \"spec.values: Invalid value:"), "{warning}");
        assert!(warning.contains("no further validation rules will be run due to call cost exceeds limit for messageExpression"), "{warning}");

        let changed = json!({"spec": {"values": vec!["b".repeat(20); 725]}});
        let error = endpoint.json_typed(Method::PATCH, path, "application/merge-patch+json", Some(&changed)).await.unwrap_err();
        assert!(error.to_string().contains("no further validation rules will be run due to call cost exceeds limit for messageExpression"), "{error}");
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
        assert!(me["status"]["userInfo"]["groups"].as_array().unwrap().contains(&json!(tls::ADMIN_GROUP)));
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

    #[tokio::test]
    async fn plaintext_opt_in_preserves_rbac_and_adds_warning() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        for allow_http in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let mut state = ApiState::open(None, addr.to_string(), false).unwrap();
            state.set_authorization_mode(super::super::rbac::Mode::Rbac);
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("kubeconfig");
            write_admin_kubeconfig(&path, state.tls().unwrap(), addr).unwrap();
            let mut doc: serde_yaml::Value = serde_yaml::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            doc["users"][0]["user"] = serde_yaml::Value::Mapping(Default::default());
            let tls = crate::ui::kube_endpoint_for(&doc, "litek8s", directory.path()).unwrap();
            let plain = crate::ui::client::Endpoint::parse_http(&format!("http://{addr}"), None).unwrap();
            let server = tokio::spawn(serve_listener_filtered(Arc::new(state), listener, false, allow_http));
            let request = |endpoint: crate::ui::client::Endpoint, path| async move {
                let mut stream = endpoint.connect().await.unwrap();
                let request = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
                stream.write_all(request.as_bytes()).await.unwrap();
                let mut response = Vec::new();
                let _ = tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut response)).await.unwrap();
                String::from_utf8(response).unwrap()
            };
            for (path, code) in [("/readyz", "200"), ("/api/v1/namespaces/default/secrets", "401")] {
                let secure = request(tls.clone(), path).await;
                assert!(secure.starts_with(&format!("HTTP/1.1 {code} ")), "{secure}");
                assert!(!secure.contains("plaintext HTTP"));
                let insecure = request(plain.clone(), path).await;
                if allow_http {
                    assert!(insecure.starts_with(&format!("HTTP/1.1 {code} ")), "{insecure}");
                    assert!(insecure.contains("used plaintext HTTP"), "{insecure}");
                } else {
                    assert!(!insecure.starts_with("HTTP/"), "{insecure}");
                }
            }
            if allow_http {
                for path in ["/apis/agent.litek8s.dev/v1/connect", "/apis//agent.litek8s.dev/v1/connect"] {
                    let insecure = request(plain.clone(), path).await;
                    assert!(insecure.starts_with("HTTP/1.1 400 "), "{insecure}");
                    assert!(insecure.contains("verified TLS is required"), "{insecure}");
                }
            }
            server.abort();
        }
    }

    #[tokio::test]
    async fn kubelet_can_create_only_its_own_lease() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        api.create_object("", "nodes", None, json!({"metadata": {"name": "worker"}})).unwrap();
        let user = super::super::rbac::UserInfo {
            username: "system:node:worker".into(),
            groups: vec![super::super::authn::NODES.into()], ..Default::default()
        };
        let resource = api.resource("coordination.k8s.io", "leases").unwrap();
        let path = "/apis/coordination.k8s.io/v1/namespaces/kube-node-lease/leases";
        let attrs = super::super::rbac::attributes_of("POST", path, &Default::default());
        assert!(super::super::node_authz::decide(&api, &user, &attrs).is_some_and(|decision| decision.allowed));
        for (namespace, name, expected) in [("kube-node-lease", "worker", StatusCode::CREATED),
            ("kube-node-lease", "other", StatusCode::FORBIDDEN), ("default", "worker", StatusCode::FORBIDDEN)] {
            let body = json!({"apiVersion": "coordination.k8s.io/v1", "kind": "Lease", "metadata": {"name": name}});
            let mut req = Req::for_test(Method::POST, "", "application/json", body.to_string().as_bytes());
            req.user = Some(user.clone());
            let code = match api.create(&resource, Some(namespace), &req).await {
                Ok(response) => response.status(),
                Err(error) => error.code,
            };
            assert_eq!(code, expected);
        }
        let mut req = Req::for_test(Method::PATCH, "fieldManager=kubelet", "application/apply-patch+yaml",
            br#"{"apiVersion":"coordination.k8s.io/v1","kind":"Lease","metadata":{"name":"worker"}}"#);
        req.user = Some(user);
        let response = api.patch(&resource, Some("kube-node-lease"), "other", None, &req).await;
        assert!(response.is_err_and(|error| error.code == StatusCode::BAD_REQUEST));
        assert!(api.get_object("coordination.k8s.io", "leases", "kube-node-lease", "other").is_none());
    }

    #[tokio::test]
    async fn queued_worker_reads_recheck_the_authenticated_credential() {
        use super::super::{authn, join, rbac};
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.authz.mode = rbac::Mode::Rbac;
        let worker = ObjectKey::new("", "nodes", "", "worker");
        api.store().create(worker, json!({"metadata":{"name":"worker","uid":"original"}})).unwrap();
        let secret = join::worker_credential_key("worker");
        api.store().create(secret.clone(), json!({"metadata":{}})).unwrap();
        let rv = api.store().resource_version_of(&secret).unwrap();
        let mut req = Req::for_test(Method::GET, "fieldSelector=spec.nodeName%3Dworker", "", b"");
        req.user = Some(rbac::UserInfo {
            username: "system:node:worker".into(), groups: vec![authn::NODES.into()],
            node_password: Some(("original".into(), rv)), ..Default::default()
        });
        let pods = api.resource("", "pods").unwrap();
        let attrs = rbac::attributes_of("GET", "/api/v1/nodes/worker", &req.query);
        assert!(authn::authorization_decision(&api, req.user.as_ref().unwrap(), &attrs).allowed);
        assert!(api.list(&pods, None, &req).await.is_ok());
        api.store().update(secret, json!({"metadata":{}}), Some(rv)).unwrap();
        assert!(!authn::authorization_decision(&api, req.user.as_ref().unwrap(), &attrs).allowed);
        for accept in ["application/json", "application/json;as=Table;g=meta.k8s.io;v=v1",
            "application/json;as=PartialObjectMetadataList;g=meta.k8s.io;v=v1"] {
            req.accept = accept.into();
            assert_eq!(api.list(&pods, None, &req).await.err().unwrap().code, StatusCode::FORBIDDEN);
        }
    }

    #[tokio::test]
    async fn kubelet_lists_and_watches_only_its_assignment() -> anyhow::Result<()> {
        use super::super::{node_authz, rbac};

        let mut state = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        state.authz.mode = rbac::Mode::Rbac;
        let api = Arc::new(state);
        let user = rbac::UserInfo {
            username: "system:node:worker".into(),
            groups: vec![super::super::authn::NODES.into()], ..Default::default()
        };
        let worker = ObjectKey::new("", "nodes", "", "worker");
        let pod = |name, node| json!({"metadata": {"name": name, "namespace": "default"}, "spec": {"nodeName": node}});
        api.store().create(worker.clone(), json!({"metadata": {"name": "worker", "uid": "original"}}))
            .map_err(|err| anyhow::anyhow!("{err:?}"))?;
        for (name, node) in [("own", "worker"), ("other", "another-node")] {
            api.store().create(ObjectKey::new("", "pods", "default", name), pod(name, node))
                .map_err(|err| anyhow::anyhow!("{err:?}"))?;
        }
        let before_replacement = api.store().current_rv();
        let path = "/api/v1/pods";
        for (query, allowed) in [("fieldSelector=spec.nodeName%3Dworker", true),
            ("fieldSelector=spec.nodeName%3Dworker&watch=true", true),
            ("fieldSelector=spec.nodeName%3Danother-node&watch=true", false),
            ("fieldSelector=spec.nodeName%21%3Dother", false), ("", false)] {
            let attrs = rbac::attributes_of("GET", path, &Req::for_test(Method::GET, query, "", b"").query);
            assert_eq!(node_authz::decide(&api, &user, &attrs).is_some(), allowed, "{query}");
        }
        let named = rbac::attributes_of("GET", "/api/v1/watch/namespaces/default/pods/other",
            &Req::for_test(Method::GET, "fieldSelector=spec.nodeName%3Dworker", "", b"").query);
        assert!(node_authz::decide(&api, &user, &named).is_none());
        for selector in [json!({"rawSelector":"spec.nodeName=worker"}),
            json!({"requirements":[{"key":"spec.nodeName","operator":"In","values":["worker"]}]})] {
            let spec = json!({"resourceAttributes":{"group":"","resource":"pods","verb":"watch","fieldSelector":selector}});
            assert_eq!(rbac::review_access(&api, rbac::Mode::Rbac, &user, &spec, None)["allowed"], true);
        }

        for spec in [json!({"resourceAttributes": {"resource": "pods", "verb": "watch", "name": "other",
            "fieldSelector": {"rawSelector": "spec.nodeName=worker"}}}),
            json!({"resourceAttributes": {"resource": "pods", "verb": "watch",
                "fieldSelector": {"requirements": [
                    {"key": "spec.nodeName", "operator": "In", "values": ["worker"]},
                    {"key": "metadata.name", "operator": "invalid", "values": ["other"]}
                ]}}})] {
            assert_eq!(rbac::review_access(&api, rbac::Mode::Rbac, &user, &spec, None)["allowed"], false);
        }

        for selector in [json!({"rawSelector": "spec.nodeName=worker", "requirements": {}}),
            json!({"rawSelector": true, "requirements": [{"key":"spec.nodeName","operator":"In","values":["worker"]}]})] {
            let spec = json!({"resourceAttributes":{"resource":"pods","verb":"watch","fieldSelector":selector}});
            assert_eq!(rbac::review_access(&api, rbac::Mode::Rbac, &user, &spec, None)["allowed"], false);
        }
        let mut req = Req::for_test(Method::GET,
            "fieldSelector=spec.nodeName%3Dworker&watch=true&sendInitialEvents=true", "", b"");
        req.user = Some(user.clone());
        let pods = api.resource("", "pods").unwrap();
        let mut watch = api.watch(&pods, None, &req, None).await.map_err(|err| anyhow::anyhow!(err.message))?.into_body();
        let initial = watch.frame().await.unwrap()?.into_data().unwrap();
        let initial: Value = serde_json::from_slice(&initial)?;
        assert_eq!(initial["object"]["metadata"]["name"], "own");
        let bookmark = watch.frame().await.unwrap()?.into_data().unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&bookmark)?["type"], "BOOKMARK");

        let own = ObjectKey::new("", "pods", "default", "own");
        let mut owner_pod = api.store().get(&own).unwrap();
        owner_pod["status"]["phase"] = json!("Pending");
        api.store().update(own.clone(), owner_pod.clone(), None).map_err(|err| anyhow::anyhow!("{err:?}"))?;
        let mut phase = Req::for_test(Method::GET, &format!(
            "fieldSelector=spec.nodeName%3Dworker,status.phase%3DPending&watch=true&resourceVersion={}",
            api.store().current_rv()
        ), "", b"");
        phase.user = Some(user.clone());
        let mut phase_watch = api.watch(&pods, None, &phase, None).await.map_err(|err| anyhow::anyhow!(err.message))?.into_body();
        owner_pod["status"]["phase"] = json!("Running");
        api.store().update(own, owner_pod, None).map_err(|err| anyhow::anyhow!("{err:?}"))?;
        let departed = tokio::time::timeout(Duration::from_secs(2), phase_watch.frame()).await?.unwrap()?.into_data().unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&departed)?["type"], "DELETED");
        // Drain the earlier live Pod changes before evaluating the old watch.
        for _ in 0..2 {
            let _ = tokio::time::timeout(Duration::from_secs(2), watch.frame()).await?.unwrap()?;
        }

        api.store().delete(&worker, None).map_err(|err| anyhow::anyhow!("{err:?}"))?;
        api.store().create(worker, json!({"metadata": {"name": "worker", "uid": "replacement"}}))
            .map_err(|err| anyhow::anyhow!("{err:?}"))?;
        api.store().create(ObjectKey::new("", "pods", "default", "next"), pod("next", "worker"))
            .map_err(|err| anyhow::anyhow!("{err:?}"))?;
        assert!(tokio::time::timeout(Duration::from_secs(2), watch.frame()).await?.is_none());
        let mut old = Req::for_test(Method::GET,
            &format!("fieldSelector=spec.nodeName%3Dworker&watch=true&resourceVersion={before_replacement}"), "", b"");
        old.user = Some(user.clone());
        let response = api.watch(&pods, None, &old, None).await.map_err(|err| anyhow::anyhow!(err.message))?.into_body();
        let message: Value = serde_json::from_slice(&response.collect().await?.to_bytes())?;
        assert_eq!(message["object"]["code"], 410);

        let mut list = Req::for_test(Method::GET,
            &format!("fieldSelector=spec.nodeName%3Dworker&resourceVersionMatch=Exact&resourceVersion={before_replacement}"), "", b"");
        list.user = Some(user);
        assert!(api.list(&pods, None, &list).await.is_err_and(|error| error.code == StatusCode::GONE));

        Ok(())
    }

    fn request(method: Method, query: &str, content_type: &str, body: &[u8]) -> Req {
        Req::for_test(method, query, content_type, body)
    }

    fn merged_selector(pod: &Value) -> Value {
        pod["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"][0]
            ["labelSelector"]["matchExpressions"]
            .clone()
    }

    #[tokio::test]
    async fn collection_delete_obeys_each_selected_objects_admission_policy() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let group = "admissionregistration.k8s.io";
        api.store.create(ObjectKey::new(group, "validatingadmissionpolicies", "", "protect"), json!({
            "apiVersion": "admissionregistration.k8s.io/v1", "kind": "ValidatingAdmissionPolicy",
            "metadata": {"name": "protect"},
            "spec": {
                "matchConstraints": {"resourceRules": [{
                    "operations": ["DELETE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["configmaps"]
                }]},
                "validations": [{
                    "expression": "request.name == oldObject.metadata.name && request.namespace == 'default' && request.name == 'allowed'",
                    "message": "protected ConfigMap"
                }]
            }
        })).unwrap();
        api.store.create(ObjectKey::new(group, "validatingadmissionpolicybindings", "", "protect"), json!({
            "apiVersion": "admissionregistration.k8s.io/v1", "kind": "ValidatingAdmissionPolicyBinding",
            "metadata": {"name": "protect"},
            "spec": {"policyName": "protect", "validationActions": ["Deny"]}
        })).unwrap();
        let key = |name| ObjectKey::new("", "configmaps", "default", name);
        for name in ["allowed", "protected"] {
            api.store.create(key(name), json!({
                "apiVersion": "v1", "kind": "ConfigMap",
                "metadata": {"name": name, "namespace": "default", "labels": {"batch": "yes"}}
            })).unwrap();
        }
        let rt = api.builtin("", "configmaps");
        let delete = |query: &str, body: &[u8]| Req::for_test(Method::DELETE, query, "application/json", body);
        for query in ["labelSelector=batch=yes&dryRun=All", "labelSelector=batch=yes"] {
            let error = api.delete_collection(&rt, Some("default"), &delete(query, b"")).await.unwrap_err();
            assert!(error.message.contains("protected ConfigMap"), "{}", error.message);
            assert!(api.store.get(&key("protected")).is_some());
        }
        let selected = "fieldSelector=metadata.name=allowed";
        api.delete_collection(&rt, Some("default"), &delete(selected, br#"{"dryRun":["All"]}"#)).await?;
        assert!(api.store.get(&key("allowed")).is_some());
        api.delete_collection(&rt, Some("default"), &delete(selected, b"")).await?;
        assert!(api.store.get(&key("allowed")).is_none());
        assert!(api.store.get(&key("protected")).is_some());
        Ok(())
    }

    #[tokio::test]
    async fn match_label_keys_expand_on_create_and_survive_an_equivalent_apply() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let policy = json!({
            "apiVersion": "admissionregistration.k8s.io/v1",
            "kind": "ValidatingAdmissionPolicy",
            "metadata": {"name": "merged"},
            "spec": {
                "matchConstraints": {"resourceRules": [{"operations": ["CREATE", "UPDATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["pods"]}]},
                "validations": [{"expression": "object.spec.affinity.podAffinity.requiredDuringSchedulingIgnoredDuringExecution[0].labelSelector.matchExpressions[1].key == 'cohort' && object.spec.affinity.podAffinity.requiredDuringSchedulingIgnoredDuringExecution[0].labelSelector.matchExpressions[1].values[0] == 'first' && object.spec.affinity.podAffinity.requiredDuringSchedulingIgnoredDuringExecution[0].labelSelector.matchExpressions[2].operator == 'NotIn'"}],
            },
        });
        api.store()
            .create(
                ObjectKey::new(
                    "admissionregistration.k8s.io",
                    "validatingadmissionpolicies",
                    "",
                    "merged",
                ),
                policy,
            )
            .unwrap();
        api.store()
            .create(
                ObjectKey::new(
                    "admissionregistration.k8s.io",
                    "validatingadmissionpolicybindings",
                    "",
                    "merged",
                ),
                json!({
                    "apiVersion": "admissionregistration.k8s.io/v1",
                    "kind": "ValidatingAdmissionPolicyBinding",
                    "metadata": {"name": "merged"},
                    "spec": {"policyName": "merged", "validationActions": ["Deny"]},
                }),
            )
            .unwrap();
        let expected = json!([
            {"key": "track", "operator": "In", "values": ["yes"]},
            {"key": "cohort", "operator": "In", "values": ["first"]},
            {"key": "tenant", "operator": "NotIn", "values": ["blue"]},
        ]);
        let affinity = json!({"podAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": [{
            "topologyKey": "zone",
            "labelSelector": {"matchLabels": {"app": "web"}, "matchExpressions": [{"key": "track", "operator": "In", "values": ["yes"]}]},
            "matchLabelKeys": ["cohort", "missing"],
            "mismatchLabelKeys": ["tenant"],
        }]}});
        let pod = |name: &str| {
            json!({
                "apiVersion": "v1", "kind": "Pod",
                "metadata": {"name": name, "namespace": "default", "labels": {"cohort": "first", "tenant": "blue"}},
                "spec": {"containers": [{"name": "c", "image": "pause"}], "affinity": affinity},
            })
        };

        let posted = request(
            Method::POST,
            "",
            "application/json",
            &serde_json::to_vec(&pod("posted")).unwrap(),
        );
        assert_eq!(
            route(&api, "/api/v1/namespaces/default/pods", &posted, None)
                .await
                .unwrap()
                .status(),
            StatusCode::CREATED
        );
        assert_eq!(
            merged_selector(&api.get_object("", "pods", "default", "posted").unwrap()),
            expected
        );

        let applied = request(
            Method::PATCH,
            "fieldManager=kubectl",
            "application/apply-patch+yaml",
            &serde_json::to_vec(&pod("applied")).unwrap(),
        );
        assert_eq!(
            route(&api, "/api/v1/namespaces/default/pods/applied", &applied, None)
                .await
                .unwrap()
                .status(),
            StatusCode::CREATED
        );
        assert_eq!(
            merged_selector(&api.get_object("", "pods", "default", "applied").unwrap()),
            expected
        );

        let internal = api
            .create_object("", "pods", Some("default"), pod("internal"))
            .unwrap();
        assert_eq!(merged_selector(&internal), expected);

        let changed = request(
            Method::PATCH,
            "",
            "application/merge-patch+json",
            br#"{"metadata":{"labels":{"cohort":"second","tenant":"blue"}}}"#,
        );
        assert_eq!(
            route(&api, "/api/v1/namespaces/default/pods/applied", &changed, None)
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            merged_selector(&api.get_object("", "pods", "default", "applied").unwrap()),
            expected
        );

        let mut relabeled = pod("applied");
        relabeled["metadata"]
            .as_object_mut()
            .unwrap()
            .remove("labels");
        let again = request(
            Method::PATCH,
            "fieldManager=kubectl",
            "application/apply-patch+yaml",
            &serde_json::to_vec(&relabeled).unwrap(),
        );
        assert_eq!(
            route(&api, "/api/v1/namespaces/default/pods/applied", &again, None)
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let stored = api.get_object("", "pods", "default", "applied").unwrap();
        assert_eq!(merged_selector(&stored), expected);
        assert_ne!(
            stored
                .pointer("/metadata/labels/cohort")
                .and_then(Value::as_str),
            Some("first")
        );

        relabeled["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"]
            [0]["topologyKey"] = json!("rack");
        let edited = request(
            Method::PATCH,
            "fieldManager=kubectl",
            "application/apply-patch+yaml",
            &serde_json::to_vec(&relabeled).unwrap(),
        );
        let err = route(&api, "/api/v1/namespaces/default/pods/applied", &edited, None)
            .await
            .unwrap_err();
        assert!(
            err.message
                .contains("pod updates may not change fields other than"),
            "{}",
            err.message
        );
        assert_eq!(
            merged_selector(&api.get_object("", "pods", "default", "applied").unwrap()),
            expected
        );

        let heavy = json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": "heavy"}, "spec": {
            "containers": [{"name": "c", "image": "pause"}],
            "affinity": {"podAffinity": {"preferredDuringSchedulingIgnoredDuringExecution": [{"weight": 101, "podAffinityTerm": {"topologyKey": "zone", "labelSelector": {"matchLabels": {"app": "web"}}}}]}},
        }});
        let rejected = request(
            Method::POST,
            "",
            "application/json",
            &serde_json::to_vec(&heavy).unwrap(),
        );
        let err = route(&api, "/api/v1/namespaces/default/pods", &rejected, None)
            .await
            .unwrap_err();
        assert!(
            err.message.contains("must be in the range 1-100"),
            "{}",
            err.message
        );
    }

    #[test]
    fn snapshot_restore_claim_sources_follow_pvc_writes() {
        const CLAIMS: &str = "persistentvolumeclaims";
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let snapshot = json!({"apiGroup": "snapshot.storage.k8s.io", "kind": "VolumeSnapshot", "name": "backup"});
        let claim = |name: &str, spec: Value| json!({"metadata": {"name": name}, "spec": spec});
        for (name, spec) in [
            ("ref-only", json!({"dataSourceRef": snapshot})),
            ("source-only", json!({"dataSource": snapshot})),
        ] {
            let stored = api.create_object("", CLAIMS, Some("default"), claim(name, spec)).unwrap();
            assert_eq!(stored["spec"]["dataSource"], snapshot);
            assert_eq!(stored["spec"]["dataSourceRef"], snapshot);
        }
        let mut old = api.get_object("", CLAIMS, "default", "ref-only").unwrap();
        old["spec"].as_object_mut().unwrap().remove("dataSourceRef");
        old["metadata"]["finalizers"] = json!(["test.example/keep"]);
        let stored = api.update_object("", CLAIMS, old).unwrap();
        assert_eq!(stored["spec"]["dataSourceRef"], snapshot);
        assert_eq!(stored["metadata"]["finalizers"], json!(["test.example/keep"]));

        let mut legacy = stored.clone();
        legacy["metadata"]["name"] = json!("legacy");
        legacy["spec"].as_object_mut().unwrap().remove("dataSource");
        let mut legacy = api.store().create(ObjectKey::new("", CLAIMS, "default", "legacy"), legacy).unwrap();
        legacy["metadata"]["labels"] = json!({"updated": "yes"});
        let legacy = api.update_object("", CLAIMS, legacy).unwrap();
        assert_eq!(legacy["spec"]["dataSource"], snapshot);

        let mut other = snapshot.clone();
        other["name"] = json!("other");
        let mut updated = stored;
        updated["spec"]["dataSource"] = other.clone();
        updated["spec"]["dataSourceRef"] = other.clone();
        let error = api.update_object("", CLAIMS, updated).unwrap_err();
        assert!(error.message.contains("snapshot source is immutable"), "{}", error.message);

        let error = api.create_object("", CLAIMS, Some("default"), claim("conflicting",
            json!({"dataSource": snapshot, "dataSourceRef": other}))).unwrap_err();
        assert!(error.message.contains("must match dataSourceRef"), "{}", error.message);

        let mut remote = snapshot.clone();
        remote["namespace"] = json!("other");
        let error = api.create_object("", CLAIMS, Some("default"), claim("remote",
            json!({"dataSourceRef": remote}))).unwrap_err();
        assert!(error.message.contains("cross-namespace snapshot restore is unsupported"), "{}", error.message);

        let mut legacy_remote = legacy;
        legacy_remote["metadata"]["name"] = json!("remote-legacy");
        legacy_remote["spec"] = json!({
            "accessModes": ["ReadWriteOnce"],
            "resources": {"requests": {"storage": "64Mi"}},
            "volumeMode": "Filesystem",
            "dataSourceRef": remote,
        });
        let mut legacy_remote = api.store().create(ObjectKey::new("", CLAIMS, "default", "remote-legacy"), legacy_remote).unwrap();
        legacy_remote["metadata"]["labels"] = json!({"updated": "yes"});
        let legacy_remote = api.update_object("", CLAIMS, legacy_remote).unwrap();
        assert_eq!(legacy_remote["metadata"]["labels"]["updated"], "yes");
        assert!(legacy_remote["spec"].get("dataSource").is_none());
        assert_eq!(legacy_remote["spec"]["dataSourceRef"]["namespace"], "other");
        assert_eq!(legacy_remote["spec"]["dataSourceRef"]["name"], "backup");

        let mut relocated = legacy_remote.clone();
        relocated["spec"]["dataSourceRef"]["namespace"] = json!("third");
        let error = api.update_object("", CLAIMS, relocated).unwrap_err();
        assert!(error.message.contains("snapshot source is immutable"), "{}", error.message);

        let mut local = legacy_remote;
        local["spec"]["dataSource"] = snapshot.clone();
        local["spec"]["dataSourceRef"] = snapshot.clone();
        let error = api.update_object("", CLAIMS, local).unwrap_err();
        assert!(error.message.contains("snapshot source is immutable"), "{}", error.message);

        // The mismatch text does not name either snapshot, so ratcheting it
        // must not allow either side of a stored conflict to move.
        let mut split = json!({
            "apiVersion": "v1",
            "kind": "PersistentVolumeClaim",
            "metadata": {"name": "split-source", "namespace": "default", "uid": "uid-split"},
            "spec": {
                "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "64Mi"}},
                "volumeMode": "Filesystem",
                "dataSource": snapshot,
                "dataSourceRef": other,
            },
            "status": {"phase": "Pending"},
        });
        split = api
            .store()
            .create(ObjectKey::new("", CLAIMS, "default", "split-source"), split)
            .unwrap();
        split["metadata"]["labels"] = json!({"updated": "yes"});
        let split = api.update_object("", CLAIMS, split).unwrap();
        assert_eq!(split["metadata"]["labels"]["updated"], "yes");
        assert_eq!(split["spec"]["dataSource"]["name"], "backup");
        assert_eq!(split["spec"]["dataSourceRef"]["name"], "other");

        let mut retarget_ref = split.clone();
        retarget_ref["spec"]["dataSourceRef"]["name"] = json!("third");
        let error = api.update_object("", CLAIMS, retarget_ref).unwrap_err();
        assert!(
            error.message.contains("snapshot source is immutable"),
            "{}",
            error.message
        );
        let mut retarget_source = split.clone();
        retarget_source["spec"]["dataSource"] = other;
        let error = api.update_object("", CLAIMS, retarget_source).unwrap_err();
        assert!(
            error.message.contains("snapshot source is immutable"),
            "{}",
            error.message
        );
        let stored = api
            .get_object("", CLAIMS, "default", "split-source")
            .unwrap();
        assert_eq!(stored["spec"]["dataSource"]["name"], "backup");
        assert_eq!(stored["spec"]["dataSourceRef"]["name"], "other");

        let key = ObjectKey::new("", CLAIMS, "default", "mixed-source");
        let mixed = json!({
            "metadata": {"name": "mixed-source", "namespace": "default"},
            "spec": {
                "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "64Mi"}},
                "dataSource": stored["spec"]["dataSource"],
                "dataSourceRef": {"kind": "PersistentVolumeClaim", "name": "copy"}
            }
        });
        let mut mixed = api.store().create(key, mixed).unwrap();
        let snapshot = mixed["spec"]["dataSource"].clone();
        mixed["spec"]["dataSource"] = mixed["spec"]["dataSourceRef"].clone();
        mixed["spec"]["dataSourceRef"] = snapshot;
        let error = api.update_object("", CLAIMS, mixed).unwrap_err();
        assert!(error.message.contains("snapshot source is immutable"), "{}", error.message);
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
        api.expire_event("default","old").unwrap();
        assert!(api.expire_event("default","new").unwrap().is_some());
        assert!(api.get_object("", "events", "default", "old").is_none());
        assert!(api.get_object("events.k8s.io", "events", "default", "old").is_none());
        assert!(api.get_object("", "events", "default", "new").is_some());
    }

    #[tokio::test]
    async fn binding_defers_an_impossible_cpu_request_to_node_admission() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let mut node = api.create_object("", "nodes", None, json!({"metadata":{"name":"worker"}})).unwrap();
        node["status"] = json!({"allocatable":{"cpu":"1"}, "nodeInfo":{"containerRuntimeVersion":"crun://1"}});
        api.update_status("", "nodes", node).unwrap();
        let rt = api.builtin("", "pods");
        for (name, cpu) in [("resident", "600m"), ("competing", "500m"), ("oversized", "1000000000000")] {
            let original = api.create_object("", "pods", Some("default"), json!({
                "metadata":{"name":name}, "spec":{"containers":[{"name":"c","image":"x",
                    "resources":{"requests":{"cpu":cpu}}}]}
            })).unwrap();
            let binding = json!({"apiVersion":"v1", "kind":"Binding", "metadata":{"name":name,"uid":original["metadata"]["uid"]},
                "target":{"kind":"Node", "name":"worker"}}).to_string();
            for query in ["dryRun=All", ""] {
                let req = Req::for_test(Method::POST, query, "application/json", binding.as_bytes());
                let result = api.bind(&rt, "default", name, &req).await;
                if name == "competing" {
                    assert!(result.unwrap_err().message.contains("Insufficient cpu"));
                } else {
                    result.unwrap();
                }
                let pod = api.get_object("", "pods", "default", name).unwrap();
                if query.is_empty() && name != "competing" {
                    assert_eq!(pod["spec"]["nodeName"], "worker");
                    assert_eq!(pod["metadata"]["generation"], 1);
                    assert_eq!(pod["status"]["qosClass"], original["status"]["qosClass"]);
                } else {
                    assert_eq!(pod, original);
                }
            }
        }
    }

    #[tokio::test]
    async fn binding_rechecks_capacity_and_pressure_even_on_dry_run() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let mut node = api.create_object("", "nodes", None, json!({"metadata":{"name":"worker"}})).unwrap();
        node["status"] = json!({"allocatable":{"ephemeral-storage":"1Mi"}});
        let mut node = api.update_status("", "nodes", node).unwrap();
        let original = api.create_object("", "pods", Some("default"), json!({
            "metadata":{"name":"pending"}, "spec":{"containers":[{"name":"c", "image":"x",
                "resources":{"requests":{"ephemeral-storage":"2Mi"}}}]}
        })).unwrap();
        let binding = json!({"apiVersion":"v1", "kind":"Binding", "metadata":{"name":"pending"},
            "target":{"kind":"Node", "name":"worker"}}).to_string();
        let rt = api.builtin("", "pods");
        for expected in ["Insufficient ephemeral-storage", "DiskPressure"] {
            for query in ["dryRun=All", ""] {
                let req = Req::for_test(Method::POST, query, "application/json", binding.as_bytes());
                let err = api.bind(&rt, "default", "pending", &req).await.unwrap_err();
                assert!(err.message.contains(expected), "{err}");
                assert_eq!(api.get_object("", "pods", "default", "pending").unwrap(), original);
            }
            node["status"]["allocatable"]["ephemeral-storage"] = json!("2Mi");
            node["status"]["conditions"] = json!([{"type":"DiskPressure","status":"True"}]);
            node = api.update_status("", "nodes", node).unwrap();
        }
        node["status"]["conditions"][0]["status"] = json!("False");
        api.update_status("", "nodes", node).unwrap();
        let req = Req::for_test(Method::POST, "", "application/json", binding.as_bytes());
        api.bind(&rt, "default", "pending", &req).await.unwrap();
    }

    #[tokio::test]
    async fn pod_binding_endpoint_rejects_deleting_pvc() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        api.create_object(
            "",
            "persistentvolumeclaims",
            Some("default"),
            json!({
                "metadata": {"name": "data", "finalizers": ["kubernetes.io/pvc-protection"]},
                "spec": {"accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": "1Gi"}}}
            }),
        )
        .unwrap();
        api.create_object(
            "",
            "pods",
            Some("default"),
            json!({
                "metadata": {"name": "pending"},
                "spec": {
                    "containers": [{"name": "app", "image": "busybox"}],
                    "volumes": [{"name": "d", "persistentVolumeClaim": {"claimName": "data"}}]
                }
            }),
        )
        .unwrap();
        api.delete_named("", "persistentvolumeclaims", "default", "data").unwrap();
        let req = storage_test_request(Method::POST, "application/json", &json!({
                "apiVersion": "v1",
                "kind": "Binding",
                "metadata": {"name": "pending", "namespace": "default"},
                "target": {"kind": "Node", "name": "worker"}
        }));
        let err = api.bind(&api.builtin("", "pods"), "default", "pending", &req).await.unwrap_err();
        assert!(err.message.contains("being deleted"), "{}", err.message);
        let pod = api.get_object("", "pods", "default", "pending").unwrap();
        assert_eq!(pod.pointer("/spec/nodeName"), None);
    }

    #[tokio::test]
    async fn pod_binding_rejects_resource_claims_even_on_dry_run() {
        use super::super::controllers::dra;

        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.enable_dra_for_test();
        let api = Arc::new(api);
        let rt = api.builtin("", "pods");
        for (name, entry, finalizers) in [
            ("direct", json!({"name": "gpu", "resourceClaimName": "gpu"}), json!([])),
            ("template", json!({"name": "gpu", "resourceClaimTemplateName": "gpu"}), json!([dra::POD_PROTECTION])),
        ] {
            let original = api.create_object("", "pods", Some("default"), json!({
                "metadata": {"name": name, "finalizers": finalizers},
                "spec": {"containers": [{"name": "app", "image": "busybox"}], "resourceClaims": [entry]},
            })).unwrap();
            let binding = json!({
                "apiVersion": "v1", "kind": "Binding",
                "metadata": {"name": name, "uid": original["metadata"]["uid"],
                    "resourceVersion": original["metadata"]["resourceVersion"],
                    "annotations": {"example.com/binding": "must not be stored"}},
                "target": {"kind": "Node", "name": "worker"},
            });
            for query in ["dryRun=All", ""] {
                let req = Req::for_test(Method::POST, query, "application/json", binding.to_string().as_bytes());
                let error = api.bind(&rt, "default", name, &req).await.unwrap_err();
                assert_eq!(error.code, StatusCode::UNPROCESSABLE_ENTITY);
                assert!(error.message.contains("must be bound by the DRA scheduler"), "{}", error.message);
                assert_eq!(api.get_object("", "pods", "default", name).unwrap(), original);
            }
        }
    }

    fn snapshot_request(method: Method, body: Value, content_type: &str, query: &[(&str, &str)]) -> Req {
        let query = query.iter().map(|(key, value)| format!("{key}={value}")).collect::<Vec<_>>().join("&");
        Req::for_test(method, &query, content_type, &serde_json::to_vec(&body).unwrap())
    }

    fn get_request() -> Req {
        snapshot_request(Method::GET, Value::Null, "", &[])
    }

    async fn response_json(response: Response<Body>) -> Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn pvc_resize_quota_charges_only_growth_and_rejects_overcommit() -> anyhow::Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let ns = Some("default");
        let rt = api.resource("", "persistentvolumeclaims").unwrap();
        api.create_object("", "resourcequotas", ns, json!({
            "metadata": {"name": "budget"},
            "spec": {"hard": {"requests.storage": "6Gi", "persistentvolumeclaims": "2"}}
        }))?;
        for name in ["data", "other"] {
            api.create_object("", "persistentvolumeclaims", ns, json!({
                "metadata": {"name": name}, "spec": {"accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": "1Gi"}}}
            }))?;
        }
        let resize = |size, query: &[(&str, &str)]| snapshot_request(Method::PATCH, json!({
            "spec": {"resources": {"requests": {"storage": size}}}
        }), "application/merge-patch+json", query);
        let read = || api.get_object("", "persistentvolumeclaims", "default", "data").unwrap();
        api.patch(&rt, ns, "data", None, &resize("5Gi", &[])).await?;
        let before = read();
        assert_eq!(before["spec"]["resources"]["requests"]["storage"], "5Gi");
        for query in [&[("dryRun", "All")][..], &[]] {
            let error = api.patch(&rt, ns, "data", None, &resize("6Gi", query)).await.unwrap_err();
            assert!(error.is_forbidden() && error.message.contains("requests.storage=1Gi"), "{error}");
        }
        let mut claim = read();
        claim["status"]["allocatedResources"] = json!({"storage": "6Gi"});
        assert!(api.update_status("", "persistentvolumeclaims", claim).unwrap_err().is_forbidden());
        assert_eq!(read(), before);
        let mut claim = before;
        claim["status"]["allocatedResources"] = json!({"storage": "5Gi"});
        api.update_status("", "persistentvolumeclaims", claim)?;
        api.patch(&rt, ns, "data", None, &resize("4Gi", &[])).await?;
        Ok(())
    }

    fn legacy_claim(name: &str, namespace: &str, source: Value, field: &str) -> Value {
        let mut claim = json!({
            "apiVersion": "v1",
            "kind": "PersistentVolumeClaim",
            "metadata": {"name": name, "namespace": namespace, "uid": format!("uid-{name}")},
            "spec": {
                "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "64Mi"}},
            },
            "status": {"phase": "Pending"},
        });
        claim["spec"][field] = source;
        claim
    }

    #[tokio::test]
    async fn legacy_snapshot_claims_are_visible_without_a_store_write() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let ns = "legacy-snaps";
        let snapshot = json!({"apiGroup": "snapshot.storage.k8s.io", "kind": "VolumeSnapshot", "name": "backup"});
        let mut remote = snapshot.clone();
        remote["namespace"] = json!("other");
        let claims = [
            ("ref-only", "dataSourceRef", snapshot.clone()),
            ("source-only", "dataSource", snapshot.clone()),
            ("remote", "dataSourceRef", remote),
        ];
        for (name, field, source) in claims {
            api.store()
                .create(
                    ObjectKey::new("", "persistentvolumeclaims", ns, name),
                    legacy_claim(name, ns, source, field),
                )
                .unwrap();
        }
        let before = api
            .get_object("", "persistentvolumeclaims", ns, "ref-only")
            .unwrap();
        let revision = resource_version(&before);

        let rt = api.resource("", "persistentvolumeclaims").unwrap();
        let listed = response_json(api.list(&rt, Some(ns), &get_request()).await.unwrap()).await;
        let item = |name: &str| {
            listed["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["metadata"]["name"] == name)
                .unwrap()
                .clone()
        };
        assert_eq!(item("ref-only")["spec"]["dataSource"], snapshot);
        assert_eq!(item("ref-only")["spec"]["dataSourceRef"], snapshot);
        assert!(item("ref-only")["spec"].get("volumeMode").is_none());
        assert_eq!(item("source-only")["spec"]["dataSourceRef"], snapshot);
        assert!(item("remote")["spec"].get("dataSource").is_none());
        assert_eq!(
            item("remote")["spec"]["dataSourceRef"]["namespace"],
            "other"
        );

        let fetched = response_json(
            api.get(&rt, Some(ns), "ref-only", &get_request())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(fetched["spec"]["dataSource"], snapshot);
        assert_eq!(
            fetched["metadata"]["resourceVersion"],
            revision.unwrap().to_string()
        );
        assert_eq!(
            api.get_object("", "persistentvolumeclaims", ns, "ref-only")
                .unwrap(),
            before
        );

        let watch = api.clone().watch(&rt, Some(ns), &get_request(), None).await.unwrap();
        let mut body = watch.into_body();
        let mut saw_ref = false;
        for _ in 0..4 {
            let frame = tokio::time::timeout(Duration::from_secs(2), body.frame())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let event: Value = serde_json::from_slice(&frame.into_data().unwrap()).unwrap();
            if event["object"]["metadata"]["name"] == "ref-only" {
                assert_eq!(event["type"], "ADDED");
                assert_eq!(event["object"]["spec"]["dataSource"], snapshot);
                assert_eq!(event["object"]["spec"]["dataSourceRef"], snapshot);
                assert_eq!(
                    event["object"]["metadata"]["resourceVersion"],
                    revision.unwrap().to_string()
                );
                saw_ref = true;
                break;
            }
        }
        assert!(saw_ref, "watch initial list omitted the legacy claim");
        drop(body);
        assert_eq!(
            api.get_object("", "persistentvolumeclaims", ns, "ref-only")
                .unwrap(),
            before
        );

        let mut status = before.clone();
        status["status"]["accessModes"] = json!(["ReadWriteOnce"]);
        let updated = api
            .update_status("", "persistentvolumeclaims", status)
            .unwrap();
        assert!(updated["spec"].get("dataSource").is_none());
        assert!(updated["spec"].get("volumeMode").is_none());
        assert_eq!(updated["status"]["accessModes"], json!(["ReadWriteOnce"]));

        let patched = response_json(api.patch(&rt, Some(ns), "ref-only", None, &snapshot_request(
            Method::PATCH,
            json!([
                {"op": "test", "path": "/spec/dataSource", "value": snapshot},
                {"op": "test", "path": "/spec/dataSourceRef", "value": snapshot},
                {"op": "add", "path": "/metadata/labels", "value": {"patched": "yes"}},
            ]),
            "application/json-patch+json",
            &[],
        )).await.unwrap()).await;
        assert_eq!(patched["metadata"]["labels"]["patched"], "yes");
        assert_eq!(patched["spec"]["dataSource"], snapshot);

        let stored_source = api.get_object("", "persistentvolumeclaims", ns, "source-only").unwrap();
        assert!(stored_source["spec"].get("dataSourceRef").is_none());
        let status_patch = response_json(api.patch(&rt, Some(ns), "source-only", Some("status"), &snapshot_request(
            Method::PATCH,
            json!([
                {"op": "test", "path": "/spec/dataSourceRef", "value": snapshot},
                {"op": "add", "path": "/status/capacity", "value": {"storage": "64Mi"}},
            ]),
            "application/json-patch+json",
            &[],
        )).await.unwrap()).await;
        assert_eq!(status_patch["status"]["capacity"]["storage"], "64Mi");
        let stored_source = api.get_object("", "persistentvolumeclaims", ns, "source-only").unwrap();
        assert!(stored_source["spec"].get("dataSourceRef").is_none());
        assert_eq!(stored_source["spec"]["dataSource"], snapshot);
        assert_eq!(stored_source["status"]["capacity"]["storage"], "64Mi");
    }

    #[test]
    fn crd_resync_evicts_only_missing_or_changed_parsed_definitions() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let key = ObjectKey::new(CRD_GROUP, CRD_RESOURCE, "", "widgets.example.test");
        let crd = api.store.create(key.clone(), namespaced_crd("example.test", "widgets", "Widget")).unwrap();
        api.register_stored_crds();
        let rt = api.registry.find("example.test", "v1", "widgets").unwrap();
        let schema = api.crd_schema(&rt).unwrap();
        api.register_stored_crds();
        assert!(Arc::ptr_eq(&schema, &api.crd_schema(&rt).unwrap()));
        api.store.update(key.clone(), crd, None).unwrap();
        api.register_stored_crds();
        assert!(!api.crd_cache.lock().unwrap().contains_key(&key.name));
        assert!(api.crd_schema(&rt).is_some());
        api.store.delete(&key, None).unwrap();
        api.register_stored_crds();
        assert!(!api.crd_cache.lock().unwrap().contains_key(&key.name));
        Ok(())
    }

    fn namespaced_crd(group: &str, plural: &str, kind: &str) -> Value {
        json!({
            "apiVersion": "apiextensions.k8s.io/v1",
            "kind": "CustomResourceDefinition",
            "metadata": {"name": format!("{plural}.{group}")},
            "spec": {
                "group": group,
                "scope": "Namespaced",
                "names": {"plural": plural, "singular": kind.to_lowercase(), "kind": kind},
                "versions": [{
                    "name": "v1",
                    "served": true,
                    "storage": true,
                    "schema": {"openAPIV3Schema": {
                        "type": "object",
                        "properties": {"spec": {"type": "object", "x-kubernetes-preserve-unknown-fields": true}}
                    }}
                }]
            }
        })
    }

    #[test]
    fn namespace_deletion_leaves_snapshot_finalizers_to_the_csi_controller() {
        use crate::kube::controllers::csi::{self, NAMESPACE_PROTECTION};
        const SNAPSHOTS: &str = "volumesnapshots";
        const SNAPSHOT_GROUP: &str = "snapshot.storage.k8s.io";
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.integrations.enable_csi = true;
        api.create_object(
            "apiextensions.k8s.io",
            "customresourcedefinitions",
            None,
            namespaced_crd(SNAPSHOT_GROUP, SNAPSHOTS, "VolumeSnapshot"),
        )
        .unwrap();
        api.create_object(
            "apiextensions.k8s.io",
            "customresourcedefinitions",
            None,
            namespaced_crd("example.com", "widgets", "Widget"),
        )
        .unwrap();
        api.create_object(
            "",
            "namespaces",
            None,
            json!({"metadata": {"name": "snapns"}}),
        )
        .unwrap();
        let snapshot = json!({
            "apiVersion": format!("{SNAPSHOT_GROUP}/v1"),
            "kind": "VolumeSnapshot",
            "metadata": {
                "name": "backup",
                "finalizers": ["snapshot.storage.kubernetes.io/volumesnapshot-bound-protection"]
            },
            "spec": {"source": {"persistentVolumeClaimName": "source"}}
        });
        api.create_object(SNAPSHOT_GROUP, SNAPSHOTS, Some("snapns"), snapshot)
            .unwrap();
        let widget = json!({
            "apiVersion": "example.com/v1",
            "kind": "Widget",
            "metadata": {"name": "extra", "finalizers": ["example.com/keep"]},
            "spec": {"color": "blue"}
        });
        api.create_object("example.com", "widgets", Some("snapns"), widget)
            .unwrap();

        let held = api.delete_named("", "namespaces", "", "snapns").unwrap();
        assert!(
            held["metadata"]["finalizers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry == NAMESPACE_PROTECTION)
        );
        assert!(
            api.get_object(SNAPSHOT_GROUP, SNAPSHOTS, "snapns", "backup")
                .unwrap()["metadata"]
                .get("deletionTimestamp")
                .is_none()
        );
        assert!(
            api.get_object("example.com", "widgets", "snapns", "extra")
                .is_some()
        );

        assert!(csi::reconcile_namespace(&api, "snapns").unwrap().is_some());
        let deleting = api
            .get_object(SNAPSHOT_GROUP, SNAPSHOTS, "snapns", "backup")
            .unwrap();
        assert!(deleting["metadata"].get("deletionTimestamp").is_some());
        assert_eq!(
            deleting["metadata"]["finalizers"],
            json!(["snapshot.storage.kubernetes.io/volumesnapshot-bound-protection"])
        );
        let widget = api
            .get_object("example.com", "widgets", "snapns", "extra")
            .unwrap();
        assert!(widget["metadata"].get("deletionTimestamp").is_none());
        assert_eq!(
            widget["metadata"]["finalizers"],
            json!(["example.com/keep"])
        );

        let mut finished = deleting;
        finished["metadata"]["finalizers"] = json!([]);
        api.update_object(SNAPSHOT_GROUP, SNAPSHOTS, finished)
            .unwrap();
        assert!(
            api.get_object(SNAPSHOT_GROUP, SNAPSHOTS, "snapns", "backup")
                .is_none(),
            "removing the snapshot finalizer deletes it"
        );
        assert!(csi::reconcile_namespace(&api, "snapns").unwrap().is_none());
        assert!(api.get_object("", "namespaces", "", "snapns").is_none());
        assert!(
            api.get_object("example.com", "widgets", "snapns", "extra")
                .is_none(),
            "other CRDs are still removed directly"
        );

        api.integrations.enable_csi = false;
        api.create_object(
            "",
            "namespaces",
            None,
            json!({"metadata": {"name": "plain"}}),
        )
        .unwrap();
        api.create_object(SNAPSHOT_GROUP, SNAPSHOTS, Some("plain"), json!({
            "metadata": {"name": "backup", "finalizers": ["snapshot.storage.kubernetes.io/volumesnapshot-bound-protection"]},
            "spec": {"source": {"persistentVolumeClaimName": "source"}}
        })).unwrap();
        api.delete_named("", "namespaces", "", "plain").unwrap();
        assert!(api.get_object("", "namespaces", "", "plain").is_none());
        assert!(
            api.get_object(SNAPSHOT_GROUP, SNAPSHOTS, "plain", "backup")
                .is_none()
        );
    }

    struct HookServer {
        port: u16,
        ca: String,
    }

    async fn snapshot_webhook() -> HookServer {
        use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
        let ca_key = KeyPair::generate().unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec!["localhost".to_string()])
            .unwrap()
            .signed_by(&key, &ca, &ca_key)
            .unwrap();
        let config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der()).unwrap(),
        )
        .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let svc = hyper::service::service_fn(
                        |req: hyper::Request<hyper::body::Incoming>| async move {
                            let bytes = req
                                .into_body()
                                .collect()
                                .await
                                .map(|collected| collected.to_bytes())
                                .unwrap_or_default();
                            let body: Value = serde_json::from_slice(&bytes).unwrap_or_default();
                            let name = body
                                .pointer("/request/name")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let operation = body
                                .pointer("/request/operation")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let object = body.pointer("/request/object");
                            let source = object.and_then(|object| object.pointer("/spec/dataSource"));
                            let reference = object.and_then(|object| object.pointer("/spec/dataSourceRef"));
                            let sources_differ = source.is_none() || source.is_some_and(Value::is_null) || source != reference;
                            let sub = body.pointer("/request/subResource").and_then(Value::as_str).unwrap_or("");
                            let ops = if name.contains("must-match") && sources_differ {
                                json!([])
                            } else if name.contains("conflict") {
                                json!([{"op": "replace", "path": "/spec/dataSource/name", "value": "other"}])
                            } else if name.contains("rename") && operation == "UPDATE" {
                                json!([
                                    {"op": "replace", "path": "/spec/dataSource/name", "value": "other"},
                                    {"op": "replace", "path": "/spec/dataSourceRef/name", "value": "other"}
                                ])
                            } else if name.contains("remote") {
                                json!([
                                    {"op": "remove", "path": "/spec/dataSource"},
                                    {"op": "add", "path": "/spec/dataSourceRef/namespace", "value": "other"}
                                ])
                            } else if name.contains("status-rewrite") && sub == "status" {
                                json!([
                                    {"op": "add", "path": "/metadata/annotations", "value": {"rewritten": "yes"}},
                                    {"op": "replace", "path": "/spec/dataSource/name", "value": "stolen"},
                                    {"op": "replace", "path": "/spec/dataSourceRef/name", "value": "stolen"}
                                ])
                            } else if name.contains("drop") || name.contains("must-match") {
                                json!([{"op": "remove", "path": "/spec/dataSource"}])
                            } else {
                                json!([])
                            };
                            let mut response = json!({"uid": body.pointer("/request/uid").cloned().unwrap_or_default(), "allowed": true});
                            if name.contains("must-match") && sources_differ {
                                response["allowed"] = json!(false);
                                response["status"] = json!({"code": 422, "message": "spec.dataSource: Invalid value: must match dataSourceRef"});
                            }
                            if ops.as_array().is_some_and(|ops| !ops.is_empty()) {
                                response["patchType"] = json!("JSONPatch");
                                response["patch"] = json!(
                                    base64::engine::general_purpose::STANDARD
                                        .encode(serde_json::to_vec(&ops).unwrap())
                                );
                            }
                            let review = json!({"apiVersion": "admission.k8s.io/v1", "kind": "AdmissionReview", "response": response});
                            let reply = Bytes::from(serde_json::to_vec(&review).unwrap());
                            Ok::<_, std::convert::Infallible>(hyper::Response::new(
                                http_body_util::Full::new(reply),
                            ))
                        },
                    );
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(hyper_util::rt::TokioIo::new(tls), svc)
                        .await;
                });
            }
        });
        HookServer {
            port,
            ca: base64::engine::general_purpose::STANDARD.encode(ca.pem()),
        }
    }

    fn restore_claim(name: &str) -> Value {
        json!({
            "metadata": {"name": name},
            "spec": {
                "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "64Mi"}},
                "dataSourceRef": {"apiGroup": "snapshot.storage.k8s.io", "kind": "VolumeSnapshot", "name": "backup"}
            }
        })
    }

    fn snapshot_pair() -> Value {
        json!({"apiGroup": "snapshot.storage.k8s.io", "kind": "VolumeSnapshot", "name": "backup"})
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn admitted_snapshot_claims_are_normalized_for_every_writer() {
        let hook = snapshot_webhook().await;
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        api.adopt();
        api.create_object("admissionregistration.k8s.io", "mutatingwebhookconfigurations", None, json!({
            "apiVersion": "admissionregistration.k8s.io/v1",
            "kind": "MutatingWebhookConfiguration",
            "metadata": {"name": "snapshot-sources"},
            "webhooks": [{
                "name": "sources.example.com",
                "sideEffects": "None",
                "admissionReviewVersions": ["v1"],
                "timeoutSeconds": 5,
                "clientConfig": {"url": format!("https://localhost:{}/", hook.port), "caBundle": hook.ca},
                "rules": [{"operations": ["CREATE", "UPDATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["persistentvolumeclaims", "persistentvolumeclaims/status"]}]
            }]
        })).unwrap();
        api.create_object("admissionregistration.k8s.io", "validatingwebhookconfigurations", None, json!({
            "apiVersion": "admissionregistration.k8s.io/v1",
            "kind": "ValidatingWebhookConfiguration",
            "metadata": {"name": "snapshot-sources"},
            "webhooks": [{
                "name": "sources.example.com",
                "sideEffects": "None",
                "admissionReviewVersions": ["v1"],
                "timeoutSeconds": 5,
                "clientConfig": {"url": format!("https://localhost:{}/", hook.port), "caBundle": hook.ca},
                "rules": [{"operations": ["CREATE", "UPDATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["persistentvolumeclaims", "persistentvolumeclaims/status"]}]
            }]
        })).unwrap();
        let claims = api.resource("", "persistentvolumeclaims").unwrap();
        let sources = snapshot_pair();

        let stored = api
            .create_object(
                "",
                "persistentvolumeclaims",
                Some("default"),
                restore_claim("drop-source"),
            )
            .unwrap();
        assert_eq!(stored["spec"]["dataSource"], sources);
        assert_eq!(stored["spec"]["dataSourceRef"], sources);

        let remote = api
            .create_object(
                "",
                "persistentvolumeclaims",
                Some("default"),
                restore_claim("remote-source"),
            )
            .unwrap_err();
        assert!(
            remote
                .message
                .contains("cross-namespace snapshot restore is unsupported"),
            "{}",
            remote.message
        );
        assert!(
            api.get_object("", "persistentvolumeclaims", "default", "remote-source")
                .is_none()
        );

        let created = api
            .create_object(
                "",
                "persistentvolumeclaims",
                Some("default"),
                restore_claim("rename-source"),
            )
            .unwrap();
        let mut labeled = created.clone();
        labeled["metadata"]["labels"] = json!({"updated": "yes"});
        let renamed = api
            .update_object("", "persistentvolumeclaims", labeled)
            .unwrap_err();
        assert!(
            renamed.message.contains("snapshot source is immutable"),
            "{}",
            renamed.message
        );
        assert_eq!(
            api.get_object("", "persistentvolumeclaims", "default", "rename-source")
                .unwrap()["spec"]["dataSource"],
            sources
        );

        let http_conflict = api
            .create(
                &claims,
                Some("default"),
                &snapshot_request(
                    Method::POST,
                    restore_claim("conflict-source"),
                    "application/json",
                    &[],
                ),
            )
            .await
            .unwrap_err();
        assert!(
            http_conflict.message.contains("must match dataSourceRef"),
            "{}",
            http_conflict.message
        );
        assert!(
            api.get_object("", "persistentvolumeclaims", "default", "conflict-source")
                .is_none()
        );

        let created = api
            .create_object(
                "",
                "persistentvolumeclaims",
                Some("default"),
                restore_claim("put-drop"),
            )
            .unwrap();
        let mut put = created.clone();
        put["metadata"]["labels"] = json!({"put": "yes"});
        let put = response_json(
            api.update(
                &claims,
                Some("default"),
                "put-drop",
                None,
                &snapshot_request(Method::PUT, put, "application/json", &[]),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(put["spec"]["dataSource"], sources);
        assert_eq!(put["metadata"]["labels"]["put"], "yes");

        api.create_object(
            "",
            "persistentvolumeclaims",
            Some("default"),
            restore_claim("patch-drop"),
        )
        .unwrap();
        let patched = response_json(
            api.patch(
                &claims,
                Some("default"),
                "patch-drop",
                None,
                &snapshot_request(
                    Method::PATCH,
                    json!({"metadata": {"labels": {"patched": "yes"}}}),
                    "application/merge-patch+json",
                    &[],
                ),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(patched["spec"]["dataSource"], sources);
        assert_eq!(patched["metadata"]["labels"]["patched"], "yes");

        let applied = response_json(
            api.patch(
                &claims,
                Some("default"),
                "apply-drop",
                None,
                &snapshot_request(
                    Method::PATCH,
                    json!({
                        "apiVersion": "v1",
                        "kind": "PersistentVolumeClaim",
                        "metadata": {"name": "apply-drop"},
                        "spec": {
                            "accessModes": ["ReadWriteOnce"],
                            "resources": {"requests": {"storage": "64Mi"}},
                            "dataSourceRef": sources
                        }
                    }),
                    "application/apply-patch+yaml",
                    &[("fieldManager", "test")],
                ),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(applied["spec"]["dataSource"], sources);
        assert_eq!(applied["spec"]["dataSourceRef"], sources);

        let mut legacy = legacy_claim("status-legacy", "default", sources.clone(), "dataSourceRef");
        legacy = api
            .store()
            .create(
                ObjectKey::new("", "persistentvolumeclaims", "default", "status-legacy"),
                legacy,
            )
            .unwrap();
        legacy["status"]["accessModes"] = json!(["ReadWriteOnce"]);
        let status = response_json(
            api.patch(
                &claims,
                Some("default"),
                "status-legacy",
                Some("status"),
                &snapshot_request(
                    Method::PATCH,
                    json!({"status": {"phase": "Pending", "accessModes": ["ReadWriteOnce"]}}),
                    "application/merge-patch+json",
                    &[],
                ),
            )
            .await
            .unwrap(),
        )
        .await;
        assert!(
            api.get_object("", "persistentvolumeclaims", "default", "status-legacy")
                .unwrap()["spec"]
                .get("dataSource")
                .is_none()
        );
        assert_eq!(status["status"]["accessModes"], json!(["ReadWriteOnce"]));

        let matched = api.create_object("", "persistentvolumeclaims", Some("default"), restore_claim("drop-must-match")).unwrap();
        assert_eq!(matched["spec"]["dataSource"], sources);
        assert_eq!(matched["spec"]["dataSourceRef"], sources);

        let created = api.create_object("", "persistentvolumeclaims", Some("default"), restore_claim("status-rewrite")).unwrap();
        let spec = created["spec"].clone();
        let mut status_body = created.clone();
        status_body["status"]["accessModes"] = json!(["ReadWriteOnce"]);
        let put = response_json(api.update(&claims, Some("default"), "status-rewrite", Some("status"), &snapshot_request(Method::PUT, status_body, "application/json", &[])).await.unwrap()).await;
        assert_eq!(put["status"]["accessModes"], json!(["ReadWriteOnce"]));
        let stored = api.get_object("", "persistentvolumeclaims", "default", "status-rewrite").unwrap();
        assert_eq!(stored["spec"], spec);
        assert_eq!(stored["metadata"]["annotations"]["rewritten"], "yes");

        let patched = response_json(api.patch(&claims, Some("default"), "status-rewrite", Some("status"), &snapshot_request(
            Method::PATCH,
            json!({"status": {"phase": "Pending", "capacity": {"storage": "64Mi"}}}),
            "application/merge-patch+json",
            &[],
        )).await.unwrap()).await;
        assert_eq!(patched["status"]["capacity"]["storage"], "64Mi");
        let stored = api.get_object("", "persistentvolumeclaims", "default", "status-rewrite").unwrap();
        assert_eq!(stored["spec"], spec);
        assert_eq!(stored["metadata"]["annotations"]["rewritten"], "yes");

        let mut current = stored;
        current["status"]["phase"] = json!("Pending");
        let internal = api.update_status("", "persistentvolumeclaims", current).unwrap();
        assert_eq!(internal["spec"], spec);
        assert_eq!(internal["metadata"]["annotations"]["rewritten"], "yes");
        assert_eq!(internal["status"]["phase"], "Pending");
    }

    async fn status_race_webhook(api: Arc<ApiState>) -> HookServer {
        use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
        let ca_key = KeyPair::generate().unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec!["localhost".to_string()])
            .unwrap()
            .signed_by(&key, &ca, &ca_key)
            .unwrap();
        let config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der()).unwrap(),
        )
        .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let acceptor = acceptor.clone();
                let api = api.clone();
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let svc = hyper::service::service_fn(
                        move |req: hyper::Request<hyper::body::Incoming>| {
                            let api = api.clone();
                            async move {
                                let bytes = req
                                    .into_body()
                                    .collect()
                                    .await
                                    .map(|collected| collected.to_bytes())
                                    .unwrap_or_default();
                                let body: Value =
                                    serde_json::from_slice(&bytes).unwrap_or_default();
                                let name = body
                                    .pointer("/request/name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                let sub = body
                                    .pointer("/request/subResource")
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                let dry_run =
                                    body.pointer("/request/dryRun").and_then(Value::as_bool)
                                        == Some(true);
                                let races = name == "racy-status" || name == "guarded-status";
                                if races && sub == "status" && !dry_run {
                                    let key = ObjectKey::new(
                                        "",
                                        "persistentvolumeclaims",
                                        "default",
                                        name,
                                    );
                                    if let Some(mut current) = api.store().get(&key) {
                                        if current["spec"].get("volumeName").is_none() {
                                            current["spec"]["volumeName"] = json!("bound-disk");
                                            current["spec"]["resources"]["requests"]["storage"] =
                                                json!("2Gi");
                                            let rv = resource_version(&current);
                                            api.store().update(key, current, rv).unwrap();
                                        }
                                    }
                                }
                                let ops = if races && sub == "status" {
                                    json!([
                                        {"op": "add", "path": "/metadata/annotations", "value": {"admitted": "yes"}},
                                        {"op": "add", "path": "/spec/dataSource", "value": {"apiGroup": "snapshot.storage.k8s.io", "kind": "VolumeSnapshot", "name": "stolen"}},
                                    ])
                                } else {
                                    json!([])
                                };
                                let mut response = json!({"uid": body.pointer("/request/uid").cloned().unwrap_or_default(), "allowed": true});
                                if ops.as_array().is_some_and(|ops| !ops.is_empty()) {
                                    response["patchType"] = json!("JSONPatch");
                                    response["patch"] = json!(
                                        base64::engine::general_purpose::STANDARD
                                            .encode(serde_json::to_vec(&ops).unwrap())
                                    );
                                }
                                let review = json!({"apiVersion": "admission.k8s.io/v1", "kind": "AdmissionReview", "response": response});
                                let reply = Bytes::from(serde_json::to_vec(&review).unwrap());
                                Ok::<_, std::convert::Infallible>(hyper::Response::new(
                                    http_body_util::Full::new(reply),
                                ))
                            }
                        },
                    );
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(hyper_util::rt::TokioIo::new(tls), svc)
                        .await;
                });
            }
        });
        HookServer {
            port,
            ca: base64::engine::general_purpose::STANDARD.encode(ca.pem()),
        }
    }

    #[tokio::test]
    async fn node_status_zero_version_preserves_spec_and_checks_identity() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let nodes = api.resource("", "nodes").unwrap();
        let original = api.create_object("", "nodes", None, json!({
            "metadata": {"name": "worker"}, "spec": {"unschedulable": true}
        })).unwrap();
        let put = |body: &Value| storage_test_request(Method::PUT, "application/json", body);
        let mut body = original.clone();
        body["metadata"]["resourceVersion"] = json!("0");
        body["spec"]["unschedulable"] = json!(false);
        body["status"]["capacity"] = json!({"example.com/units": "1000"});
        let stored = response_json(api.update(&nodes, None, "worker", Some("status"), &put(&body)).await.unwrap()).await;
        assert_eq!(stored["spec"], original["spec"]);
        assert_eq!(stored["status"]["capacity"]["example.com/units"], "1000");
        assert_ne!(resource_version(&stored), resource_version(&original));

        let mut foreign = body.clone();
        foreign["metadata"]["uid"] = json!("different-worker");
        for rejected in [original, foreign] {
            let error = api.update(&nodes, None, "worker", Some("status"), &put(&rejected)).await.unwrap_err();
            assert!(error.is_conflict());
        }
        body["status"]["capacity"] = json!({});
        let removed = response_json(api.update(&nodes, None, "worker", Some("status"), &put(&body)).await.unwrap()).await;
        assert!(removed["status"]["capacity"].get("example.com/units").is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unconditional_status_put_keeps_the_live_pvc_spec() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        api.adopt();
        let hook = status_race_webhook(api.clone()).await;
        api.create_object("admissionregistration.k8s.io", "mutatingwebhookconfigurations", None, json!({
            "apiVersion": "admissionregistration.k8s.io/v1",
            "kind": "MutatingWebhookConfiguration",
            "metadata": {"name": "status-race"},
            "webhooks": [{
                "name": "status.example.com",
                "sideEffects": "None",
                "admissionReviewVersions": ["v1"],
                "timeoutSeconds": 5,
                "clientConfig": {"url": format!("https://localhost:{}/", hook.port), "caBundle": hook.ca},
                "rules": [{"operations": ["UPDATE"], "apiGroups": [""], "apiVersions": ["v1"], "resources": ["persistentvolumeclaims/status"]}]
            }]
        })).unwrap();
        let claims = api.resource("", "persistentvolumeclaims").unwrap();
        let source = snapshot_pair();
        let mut legacy = legacy_claim("racy-status", "default", source.clone(), "dataSourceRef");
        legacy = api
            .store()
            .create(
                ObjectKey::new("", "persistentvolumeclaims", "default", "racy-status"),
                legacy,
            )
            .unwrap();
        let stored_before = legacy.clone();
        let mut dry_body = legacy.clone();
        dry_body["status"]["capacity"] = json!({"storage": "64Mi"});
        dry_body["spec"]["dataSource"] = json!({"apiGroup": "snapshot.storage.k8s.io", "kind": "VolumeSnapshot", "name": "stolen"});
        let dry_put = response_json(
            api.update(
                &claims,
                Some("default"),
                "racy-status",
                Some("status"),
                &snapshot_request(
                    Method::PUT,
                    dry_body,
                    "application/json",
                    &[("dryRun", "All")],
                ),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(dry_put["spec"]["dataSource"], source);
        assert_eq!(dry_put["spec"]["dataSourceRef"], source);
        assert_eq!(dry_put["status"]["capacity"]["storage"], "64Mi");
        assert_eq!(dry_put["metadata"]["annotations"]["admitted"], "yes");
        assert!(dry_put["spec"].get("volumeName").is_none());
        assert_eq!(
            api.get_object("", "persistentvolumeclaims", "default", "racy-status")
                .unwrap(),
            stored_before
        );

        let dry_patch = response_json(
            api.patch(
                &claims,
                Some("default"),
                "racy-status",
                Some("status"),
                &snapshot_request(
                    Method::PATCH,
                    json!({"status": {"phase": "Pending", "capacity": {"storage": "32Mi"}}}),
                    "application/merge-patch+json",
                    &[("dryRun", "All")],
                ),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(dry_patch["spec"]["dataSource"], source);
        assert_eq!(dry_patch["spec"]["dataSourceRef"], source);
        assert_eq!(dry_patch["status"]["capacity"]["storage"], "32Mi");
        assert_eq!(dry_patch["metadata"]["annotations"]["admitted"], "yes");
        assert_eq!(
            api.get_object("", "persistentvolumeclaims", "default", "racy-status")
                .unwrap(),
            stored_before
        );

        let mut unconditional = stored_before.clone();
        unconditional["metadata"]
            .as_object_mut()
            .unwrap()
            .remove("resourceVersion");
        unconditional["status"]["capacity"] = json!({"storage": "64Mi"});
        unconditional["spec"]["dataSource"] = json!({"apiGroup": "snapshot.storage.k8s.io", "kind": "VolumeSnapshot", "name": "stolen"});
        unconditional["spec"]["resources"]["requests"]["storage"] = json!("64Mi");
        let put = response_json(
            api.update(
                &claims,
                Some("default"),
                "racy-status",
                Some("status"),
                &snapshot_request(Method::PUT, unconditional, "application/json", &[]),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(put["spec"]["dataSource"], source);
        assert_eq!(put["spec"]["dataSourceRef"], source);
        assert_eq!(put["spec"]["volumeName"], "bound-disk");
        assert_eq!(put["spec"]["resources"]["requests"]["storage"], "2Gi");
        assert_eq!(put["status"]["capacity"]["storage"], "64Mi");
        assert_eq!(put["metadata"]["annotations"]["admitted"], "yes");
        let stored = api
            .get_object("", "persistentvolumeclaims", "default", "racy-status")
            .unwrap();
        assert!(stored["spec"].get("dataSource").is_none());
        assert_eq!(stored["spec"]["dataSourceRef"], source);
        assert_eq!(stored["spec"]["volumeName"], "bound-disk");
        assert_eq!(stored["spec"]["resources"]["requests"]["storage"], "2Gi");
        assert_eq!(stored["status"]["capacity"]["storage"], "64Mi");
        assert_eq!(stored["metadata"]["annotations"]["admitted"], "yes");

        let mut guarded =
            legacy_claim("guarded-status", "default", source.clone(), "dataSourceRef");
        guarded = api
            .store()
            .create(
                ObjectKey::new("", "persistentvolumeclaims", "default", "guarded-status"),
                guarded,
            )
            .unwrap();
        guarded["status"]["capacity"] = json!({"storage": "64Mi"});
        let conflict = api
            .update(
                &claims,
                Some("default"),
                "guarded-status",
                Some("status"),
                &snapshot_request(Method::PUT, guarded, "application/json", &[]),
            )
            .await
            .unwrap_err();
        assert_eq!(conflict.code, StatusCode::CONFLICT);
        let guarded = api
            .get_object("", "persistentvolumeclaims", "default", "guarded-status")
            .unwrap();
        assert_eq!(guarded["spec"]["volumeName"], "bound-disk");
        assert_eq!(guarded["spec"]["resources"]["requests"]["storage"], "2Gi");
        assert!(guarded["spec"].get("dataSource").is_none());
        assert_eq!(guarded["spec"]["dataSourceRef"], source);
        assert!(guarded["status"].get("capacity").is_none());
        assert!(guarded["metadata"].get("annotations").is_none());

        for (uid, revision) in [("replaced-claim", "0"), ("uid-guarded-status", "1")] {
            let mut stale = guarded.clone();
            stale["metadata"]["uid"] = json!(uid);
            stale["metadata"]["resourceVersion"] = json!(revision);
            let conflict = api.update(
                &claims, Some("default"), "guarded-status", Some("status"),
                &snapshot_request(Method::PUT, stale, "application/json", &[("dryRun", "All")]),
            ).await.unwrap_err();
            assert_eq!(conflict.code, StatusCode::CONFLICT);
        }
    }

    #[test]
    fn independent_namespace_cascades_do_not_conflict() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        for name in ["first", "second"] {
            api.create_object("", "namespaces", None, json!({"metadata": {"name": name}})).unwrap();
        }
        api.namespace_cleanup.lock().unwrap().insert("first".into());
        let first = api.delete_named("", "namespaces", "", "first").unwrap();
        assert_eq!(first["status"]["phase"], "Terminating");
        api.delete_named("", "namespaces", "", "second").unwrap();
        assert!(api.get_object("", "namespaces", "", "second").is_none());
        api.namespace_cleanup.lock().unwrap().remove("first");
        api.delete_named("", "namespaces", "", "first").unwrap();
    }

    #[test]
    fn csi_disabled_namespace_cleanup_does_not_wait_on_snapshot_finalizers() {
        use crate::kube::controllers::csi;
        use crate::kube::controllers::local_volume::{self, NAMESPACE_PROTECTION};
        const SNAPSHOTS: &str = "volumesnapshots";
        const SNAPSHOT_GROUP: &str = "snapshot.storage.k8s.io";
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.create_object(
            "apiextensions.k8s.io",
            "customresourcedefinitions",
            None,
            namespaced_crd(SNAPSHOT_GROUP, SNAPSHOTS, "VolumeSnapshot"),
        )
        .unwrap();
        api.create_object("", "namespaces", None, json!({"metadata": {"name": "localns"}})).unwrap();
        api.create_object("", "persistentvolumeclaims", Some("localns"), json!({
            "metadata": {
                "name": "data",
                "annotations": {"volume.kubernetes.io/storage-provisioner": local_volume::PROVISIONER},
                "finalizers": ["kubernetes.io/pvc-protection"],
            },
            "spec": {
                "accessModes": ["ReadWriteOnce"],
                "resources": {"requests": {"storage": "1Gi"}},
                "storageClassName": "local-path",
            }
        })).unwrap();
        api.create_object(SNAPSHOT_GROUP, SNAPSHOTS, Some("localns"), json!({
            "metadata": {
                "name": "backup",
                "finalizers": ["snapshot.storage.kubernetes.io/volumesnapshot-bound-protection"],
            },
            "spec": {"source": {"persistentVolumeClaimName": "data"}},
        })).unwrap();

        let held = api.delete_named("", "namespaces", "", "localns").unwrap();
        assert!(held["metadata"]["finalizers"].as_array().unwrap().iter().any(|entry| entry == NAMESPACE_PROTECTION));
        api.store().delete(&ObjectKey::new("", "persistentvolumeclaims", "localns", "data"), None).unwrap();
        assert!(csi::reconcile_namespace(&api, "localns").unwrap().is_none());
        assert!(api.get_object("", "namespaces", "", "localns").is_none());
        assert!(api.get_object(SNAPSHOT_GROUP, SNAPSHOTS, "localns", "backup").is_none());
    }

    #[test]
    fn service_restart_preserves_cluster_ip_ownership_and_allocation() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let open = || ApiState::open(Some(dir.path()), "127.0.0.1:0".into(), false);
        let service = |name| json!({
            "metadata": {"name": name},
            "spec": {"ports": [{"port": 80}]}
        });
        let first = open()?.create_object("", "services", Some("default"), service("first"))?;
        let ip = first["spec"]["clusterIP"].as_str().unwrap();
        let api = open()?;
        // A fresh allocation might happen to avoid a lost reservation.
        // Ask for the original address explicitly before allocating a new one.
        let mut duplicate = service("second");
        duplicate["spec"]["clusterIP"] = json!(ip);
        let err = api.create_object("", "services", Some("default"), duplicate).unwrap_err();
        assert!(err.message.contains("already allocated"), "{err}");
        let second = api.create_object("", "services", Some("default"), service("second"))?;
        assert_ne!(second["spec"]["clusterIP"].as_str().unwrap(), ip);
        drop(api);

        let reopened = open()?;
        for expected in [first, second] {
            let actual = reopened.get_object("", "services", "default", &name_of(&expected)).unwrap();
            assert_eq!(actual["metadata"]["uid"], expected["metadata"]["uid"]);
            assert_eq!(actual["spec"]["clusterIP"], expected["spec"]["clusterIP"]);
        }
        Ok(())
    }

    #[tokio::test]
    async fn service_ip_commit_rechecks_a_concurrent_owner_and_allows_reuse() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let rt = api.resource("", "services").unwrap();
        let mut svc = json!({"metadata":{"name":"sample","namespace":"default"},"spec":{"ports":[{"port":80}]}});
        let mut allocation = api.service_allocation(false);
        api.default_service(&rt, &mut svc, None, &mut allocation).unwrap();
        let key = ObjectKey::new("", "services", "other", "concurrent");
        let ip = &svc["spec"]["clusterIP"];
        api.store().create(key.clone(), json!({
            "metadata":{"name":"concurrent","namespace":"other"}, "spec":{"clusterIP":ip}
        })).unwrap();
        let err = api.lock_service_ips(&rt, &svc, None).await.unwrap_err();
        assert_eq!(err.reason, "Invalid");
        assert!(err.message.contains("already allocated"));
        api.store().delete(&key, None).unwrap();
        let _guard = api.lock_service_ips(&rt, &svc, None).await.unwrap().unwrap();
    }

    #[test]
    fn service_defaults_fill_client_ip_timeout_and_empty_protocol_before_allocation() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let rt = api.resource("", "services").unwrap();
        let mut plain = json!({
            "metadata": {"name": "plain", "namespace": "default"},
            "spec": {"ports": [{"name": "http", "port": 80, "protocol": ""}]},
        });
        ApiState::default_service_fields(&rt, &mut plain).unwrap();
        assert_eq!(plain["spec"]["sessionAffinity"], "None");
        assert!(plain["spec"].get("sessionAffinityConfig").is_none(), "{}", plain["spec"]);
        assert_eq!(plain["spec"]["ports"][0]["protocol"], "TCP");
        assert!(plain["spec"].get("externalTrafficPolicy").is_none(), "{}", plain["spec"]);
        assert!(plain["spec"]["ports"][0].get("nodePort").is_none(), "{}", plain["spec"]);

        let mut obj = json!({
            "metadata": {"name": "svc", "namespace": "default"},
            "spec": {
                "type": "LoadBalancer",
                "sessionAffinity": "ClientIP",
                "sessionAffinityConfig": {"clientIP": {"timeoutSeconds": null}},
                "ports": [
                    {"name": "http", "port": 80, "protocol": ""},
                    {"name": "dns", "port": 53, "protocol": "UDP"}
                ]
            }
        });
        ApiState::default_service_fields(&rt, &mut obj).unwrap();
        assert_eq!(obj["spec"]["sessionAffinityConfig"]["clientIP"]["timeoutSeconds"], 10800);
        assert_eq!(obj["spec"]["ports"][0]["protocol"], "TCP");
        assert_eq!(obj["spec"]["ports"][1]["protocol"], "UDP");
        assert_eq!(obj["spec"]["externalTrafficPolicy"], "Cluster");
        assert_eq!(obj["spec"]["allocateLoadBalancerNodePorts"], true);
        assert!(obj["spec"]["ports"][0].get("nodePort").is_none(), "allocation stays later: {}", obj["spec"]);

        obj["spec"]["sessionAffinityConfig"]["clientIP"]["timeoutSeconds"] = json!(30);
        obj["spec"]["ports"][0]["protocol"] = json!("");
        ApiState::default_service_fields(&rt, &mut obj).unwrap();
        assert_eq!(obj["spec"]["sessionAffinityConfig"]["clientIP"]["timeoutSeconds"], 30);
        assert_eq!(obj["spec"]["ports"][0]["protocol"], "TCP");

        let mut allocation = api.service_allocation(false);
        api.default_service(&rt, &mut obj, None, &mut allocation).unwrap();
        let node_port = obj["spec"]["ports"][0]["nodePort"].as_i64().unwrap();
        let dns_port = obj["spec"]["ports"][1]["nodePort"].as_i64().unwrap();
        assert!((30000..=32767).contains(&node_port) && (30000..=32767).contains(&dns_port) && node_port != dns_port);
        assert_eq!(obj["spec"]["sessionAffinityConfig"]["clientIP"]["timeoutSeconds"], 30);
        assert_eq!(obj["spec"]["ports"][0]["protocol"], "TCP");
        assert_eq!(obj["spec"]["ports"][1]["protocol"], "UDP");
        assert!(obj["spec"]["clusterIP"].as_str().unwrap().starts_with("10.43."));
    }

    fn scale_req(method: Method, content_type: &str, body: &str) -> Req {
        let query = if content_type == "application/apply-patch+yaml" {
            "fieldManager=scale-test&force=true"
        } else {
            "fieldManager=scale-test"
        };
        Req::for_test(method, query, content_type, body.as_bytes())
    }

    fn widget_crd(versions: Value) -> Value {
        json!({
            "apiVersion": "apiextensions.k8s.io/v1", "kind": "CustomResourceDefinition",
            "metadata": {"name": "widgets.example.test"},
            "spec": {"group": "example.test", "scope": "Namespaced",
                "names": {"plural": "widgets", "kind": "Widget"},
                "versions": versions}
        })
    }

    fn preserved_schema() -> Value {
        json!({"openAPIV3Schema": {"type": "object", "x-kubernetes-preserve-unknown-fields": true}})
    }

    #[test]
    fn stored_crd_with_an_incomplete_scale_path_is_served_and_deleted() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let stored = widget_crd(json!([
            {"name": "v1beta1", "served": false, "storage": false,
                "subresources": {"scale": {"specReplicasPath": "not-a-path"}}},
            {"name": "v1", "served": true, "storage": true, "schema": preserved_schema(),
                "subresources": {"scale": {"specReplicasPath": ".spec.count", "statusReplicasPath": "status.replicas"}}}
        ]));
        api.store().create(ObjectKey::new("apiextensions.k8s.io", "customresourcedefinitions", "", "widgets.example.test"), stored).unwrap();
        api.register_stored_crds();
        let served = api.registry.find("example.test", "v1", "widgets").expect("served version");
        assert!(!served.has_scale, "an incomplete scale declaration is not advertised");
        assert!(api.registry.find("example.test", "v1beta1", "widgets").is_none());
        api.store().create(ObjectKey::new("example.test", "widgets", "default", "one"), json!({"metadata": {"name": "one", "namespace": "default"}})).unwrap();
        let mut labeled = api.get_object("apiextensions.k8s.io", "customresourcedefinitions", "", "widgets.example.test").unwrap();
        labeled["metadata"]["labels"] = json!({"keep": "yes"});
        api.update_object("apiextensions.k8s.io", "customresourcedefinitions", labeled).unwrap();
        api.delete_named("apiextensions.k8s.io", "customresourcedefinitions", "", "widgets.example.test").unwrap();
        api.reconcile_crd_cleanup("widgets.example.test").unwrap();
        assert!(api.get_object("example.test", "widgets", "default", "one").is_none());
        assert!(api.registry.find("example.test", "v1", "widgets").is_none());

        let rejected = api.create_object(
            "apiextensions.k8s.io", "customresourcedefinitions", None,
            widget_crd(json!([{"name": "v1", "served": true, "storage": true, "schema": preserved_schema(),
                "subresources": {"scale": {"specReplicasPath": ".spec.count", "statusReplicasPath": "status.replicas"}}}])),
        ).unwrap_err();
        assert!(rejected.message.contains("statusReplicasPath"), "{}", rejected.message);
    }

    #[test]
    fn hpa_prefers_a_stable_scale_version_and_an_omitted_core_group() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let rc = api.hpa_scale_resource(&json!({"kind": "ReplicationController", "name": "web"})).unwrap();
        assert_eq!((rc.group.as_str(), rc.plural.as_str()), ("", "replicationcontrollers"));
        assert!(api.hpa_scale_resource(&json!({"apiVersion": "apps/v1/extra", "kind": "Deployment", "name": "web"})).is_none());
        let scale = |path: &str| json!({"specReplicasPath": path, "statusReplicasPath": ".status.replicas"});
        api.create_object("apiextensions.k8s.io", "customresourcedefinitions", None, json!({
            "apiVersion": "apiextensions.k8s.io/v1", "kind": "CustomResourceDefinition",
            "metadata": {"name": "pools.order.example.test"},
            "spec": {"group": "order.example.test", "scope": "Namespaced",
                "names": {"plural": "pools", "kind": "Pool"},
                "versions": [
                    {"name": "v1beta1", "served": true, "storage": false, "schema": preserved_schema(), "subresources": {"scale": scale(".spec.beta")}},
                    {"name": "v1", "served": true, "storage": true, "schema": preserved_schema(), "subresources": {"scale": scale(".spec.stable")}}
                ]}
        })).unwrap();
        let found = api.hpa_scale_resource(&json!({"apiVersion": "order.example.test/v1beta1", "kind": "Pool", "name": "p"})).unwrap();
        assert_eq!(found.version, "v1");
    }

    #[test]
    fn discovery_restmapper_and_aggregated_share_kube_aware_preference() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let scale = |path: &str| json!({"specReplicasPath": path, "statusReplicasPath": ".status.replicas"});
        api.create_object("apiextensions.k8s.io", "customresourcedefinitions", None, json!({
            "apiVersion": "apiextensions.k8s.io/v1", "kind": "CustomResourceDefinition",
            "metadata": {"name": "pools.order.example.test"},
            "spec": {"group": "order.example.test", "scope": "Namespaced",
                "names": {"plural": "pools", "kind": "Pool"},
                "versions": [
                    {"name": "v2beta1", "served": true, "storage": false, "schema": preserved_schema(), "subresources": {"scale": scale(".spec.beta")}},
                    {"name": "foo", "served": true, "storage": false, "schema": preserved_schema()},
                    {"name": "v1", "served": true, "storage": true, "schema": preserved_schema(), "subresources": {"scale": scale(".spec.stable")}},
                    {"name": "bar", "served": true, "storage": false, "schema": preserved_schema()},
                    {"name": "v10beta1", "served": true, "storage": false, "schema": preserved_schema()},
                    {"name": "v01", "served": true, "storage": false, "schema": preserved_schema(), "subresources": {"scale": scale(".spec.stable")}}
                ]}
        })).unwrap();
        // v1 and v01 compare equal. Discovery keeps the first registered; the
        // mapper must not prefer the later one.
        let expected = ["v1", "v01", "v10beta1", "v2beta1", "bar", "foo"];
        let groups = discovery::group_list(&api);
        let group = groups["groups"].as_array().unwrap().iter().find(|g| g["name"] == "order.example.test").unwrap();
        let listed: Vec<&str> = group["versions"].as_array().unwrap().iter().map(|v| v["version"].as_str().unwrap()).collect();
        assert_eq!(listed, expected);
        assert_eq!(group["preferredVersion"]["version"], "v1");
        let aggregated = discovery::aggregated(&api, false);
        let item = aggregated["items"].as_array().unwrap().iter().find(|g| g["metadata"]["name"] == "order.example.test").unwrap();
        let aggregated_versions: Vec<&str> = item["versions"].as_array().unwrap().iter().map(|v| v["version"].as_str().unwrap()).collect();
        assert_eq!(aggregated_versions, expected);
        assert_eq!(api.resource("order.example.test", "pools").unwrap().version, "v1");
        assert_eq!(api.resource_for_kind("order.example.test", "Pool").unwrap().version, "v1");
        let hpa = api.hpa_scale_resource(&json!({"apiVersion": "order.example.test/v2beta1", "kind": "Pool", "name": "p"})).unwrap();
        assert_eq!(hpa.version, "v1");
    }

    #[tokio::test]
    async fn scale_patch_media_follows_custom_and_builtin_routes() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let scale = json!({"specReplicasPath": ".spec.replicas", "statusReplicasPath": ".status.replicas", "labelSelectorPath": ".status.selector"});
        api.create_object("apiextensions.k8s.io", "customresourcedefinitions", None, widget_crd(json!([
            {"name": "v1", "served": true, "storage": true, "schema": preserved_schema(),
                "subresources": {"status": {}, "scale": scale}}
        ]))).unwrap();
        api.create_object("example.test", "widgets", Some("default"), json!({
            "apiVersion": "example.test/v1", "kind": "Widget", "metadata": {"name": "one"},
            "spec": {"replicas": 1}
        })).unwrap();
        api.update_status("example.test", "widgets", json!({
            "apiVersion": "example.test/v1", "kind": "Widget",
            "metadata": {"name": "one", "namespace": "default"},
            "status": {"replicas": 7, "selector": "app=web"}
        })).unwrap();
        let rt = api.registry.find("example.test", "v1", "widgets").unwrap();
        let strategic = api.scale(&rt, Some("default"), "one", &Method::PATCH, &scale_req(Method::PATCH, "application/strategic-merge-patch+json", r#"{"spec":{"replicas":2}}"#)).await.unwrap_err();
        assert_eq!(strategic.code, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        let plain = api.scale(&rt, Some("default"), "one", &Method::PATCH, &scale_req(Method::PATCH, "application/json", r#"{"spec":{"replicas":9}}"#)).await.unwrap_err();
        assert_eq!(plain.code, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(api.get_object("example.test", "widgets", "default", "one").unwrap()["spec"]["replicas"], 1);
        api.scale(&rt, Some("default"), "one", &Method::PATCH, &scale_req(Method::PATCH, "application/apply-patch+yaml", "apiVersion: autoscaling/v1\nkind: Scale\nspec:\n  replicas: 9\n")).await.unwrap();
        assert_eq!(api.get_object("example.test", "widgets", "default", "one").unwrap()["spec"]["replicas"], 9);
        api.scale(&rt, Some("default"), "one", &Method::PATCH, &scale_req(Method::PATCH, "application/merge-patch+json", r#"{"spec":{"replicas":3}}"#)).await.unwrap();
        api.scale(&rt, Some("default"), "one", &Method::PATCH, &scale_req(Method::PATCH, "application/json-patch+json", r#"[{"op":"replace","path":"/spec/replicas","value":4}]"#)).await.unwrap();
        assert_eq!(api.get_object("example.test", "widgets", "default", "one").unwrap()["spec"]["replicas"], 4);

        api.create_object("apps", "deployments", Some("default"), json!({
            "metadata": {"name": "web"},
            "spec": {"replicas": 1, "selector": {"matchLabels": {"app":"web"}}, "template": {
                "metadata": {"labels": {"app":"web"}}, "spec": {"containers": [{"name":"app","image":"nginx"}]}
            }}
        })).unwrap();
        let deploy = api.registry.find("apps", "v1", "deployments").unwrap();
        let before = api.get_object("apps", "deployments", "default", "web").unwrap();
        api.scale(&deploy, Some("default"), "web", &Method::PATCH, &scale_req(Method::PATCH, "application/merge-patch+json", r#"{"spec":{"replicas":1}}"#)).await.unwrap();
        let unchanged = api.get_object("apps", "deployments", "default", "web").unwrap();
        assert_eq!(unchanged["spec"]["replicas"], 1);
        assert_eq!(unchanged["spec"]["template"], before["spec"]["template"]);
        assert_eq!(unchanged["metadata"]["managedFields"], before["metadata"]["managedFields"]);
        api.scale(&deploy, Some("default"), "web", &Method::PATCH, &scale_req(Method::PATCH, "application/apply-patch+yaml", "apiVersion: autoscaling/v1\nkind: Scale\nspec:\n  replicas: 4\n")).await.unwrap();
        api.scale(&deploy, Some("default"), "web", &Method::PATCH, &scale_req(Method::PATCH, "application/strategic-merge-patch+json", r#"{"spec":{"replicas":5}}"#)).await.unwrap();
        assert_eq!(api.get_object("apps", "deployments", "default", "web").unwrap()["spec"]["replicas"], 5);

        api.store().create(ObjectKey::new("admissionregistration.k8s.io", "validatingadmissionpolicies", "", "projected"), json!({
            "metadata": {"name": "projected"},
            "spec": {"failurePolicy": "Fail", "matchConstraints": {"resourceRules": [
                {"operations": ["UPDATE"], "apiGroups": ["example.test"], "apiVersions": ["v1"], "resources": ["widgets/scale"]}
            ]}, "validations": [{"expression": "object.spec.replicas == 4 && object.status.replicas == 7 && object.status.selector == 'app=web'", "message": "stale scale"}]}
        })).unwrap();
        api.store().create(ObjectKey::new("admissionregistration.k8s.io", "validatingadmissionpolicybindings", "", "projected"), json!({
            "metadata": {"name": "projected"},
            "spec": {"policyName": "projected", "validationActions": ["Deny"]}
        })).unwrap();
        let stale = r#"{"apiVersion":"autoscaling/v1","kind":"Scale","metadata":{"name":"one","namespace":"default"},"spec":{"replicas":4},"status":{"replicas":999,"selector":"stale"}}"#;
        api.scale(&rt, Some("default"), "one", &Method::PUT, &scale_req(Method::PUT, "application/json", stale)).await.unwrap();
        let stored = api.get_object("example.test", "widgets", "default", "one").unwrap();
        assert_eq!(stored["spec"]["replicas"], 4);
        assert_eq!(stored["status"]["replicas"], 7);
        assert_eq!(stored["status"]["selector"], "app=web");
    }

    #[tokio::test]
    async fn scale_ownership_follows_each_versions_replica_path() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let version = |name: &str, storage: bool, path: &str| json!({
            "name": name, "served": true, "storage": storage, "schema": preserved_schema(),
            "subresources": {"scale": {"specReplicasPath": path, "statusReplicasPath": ".status.replicas"}}
        });
        api.create_object("apiextensions.k8s.io", "customresourcedefinitions", None, widget_crd(json!([
            version("v1", true, ".spec.count"),
            version("v2", false, ".spec.capacity.wanted")
        ]))).unwrap();
        let v1 = api.registry.find("example.test", "v1", "widgets").unwrap();
        let created = r#"{"apiVersion":"example.test/v1","kind":"Widget","metadata":{"name":"one"},"spec":{"count":1,"capacity":{"wanted":1}}}"#;
        api.create(&v1, Some("default"), &scale_req(Method::POST, "application/json", created)).await.unwrap();
        let v2 = api.registry.find("example.test", "v2", "widgets").unwrap();
        let body = r#"{"apiVersion":"autoscaling/v1","kind":"Scale","metadata":{"name":"one","namespace":"default"},"spec":{"replicas":4}}"#;
        api.scale(&v2, Some("default"), "one", &Method::PUT, &scale_req(Method::PUT, "application/json", body)).await.unwrap();
        let stored = api.get_object("example.test", "widgets", "default", "one").unwrap();
        assert_eq!(stored["spec"]["capacity"]["wanted"], 4);
        let fields = stored["metadata"]["managedFields"].as_array().unwrap();
        assert!(fields.iter().all(|entry| entry.pointer("/fieldsV1/f:spec/f:count").is_none()), "{fields:?}");
        assert!(fields.iter().any(|entry| entry["manager"] == "scale-test" && entry.pointer("/fieldsV1/f:spec/f:capacity/f:wanted").is_some()), "{fields:?}");
    }
}
