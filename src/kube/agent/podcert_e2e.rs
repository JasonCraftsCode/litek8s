//! A pod with `podCertificate` and `clusterTrustBundle` projections, run by
//! a real agent against an in-process API server, with a runtime that only
//! records what it would run and a test signer issuing the requests
//! through `/status` (docs/specs/09-pod-certificates.md).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, bail};
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::runtime::*;
use super::{Agent, AgentConfig, ImagePullPolicy};
use crate::kube::{ApiState, certificates, x509};

type ScriptedInspections = HashMap<String, VecDeque<Result<Option<ContainerInfo>>>>;
type ImageVolumeRequest = (String, String, String, ImagePullPolicy, Option<(String, String)>);

/// Containers "run" forever; their specs are kept for the test to look at.
#[derive(Default)]
pub(super) struct FakeRuntime {
    pub(super) cri: bool,
    pub(super) microvm: bool,
    resize: bool,
    pub(super) pod_cgroups: Mutex<Vec<Value>>,
    pub(super) reject_pod_cgroup: std::sync::atomic::AtomicBool,
    pub(super) resize_failures: Mutex<usize>,
    pub(super) blocked_resize: Mutex<Option<String>>,
    resize_restarts: Mutex<Vec<String>>,
    pub(super) prepared_volume_roots: Mutex<Vec<(String, String)>>,
    pub(super) sandboxes: Mutex<Vec<SandboxSpec>>,
    pub(super) containers: Mutex<HashMap<String, ContainerSpec>>,
    pub(super) image_pulls: Mutex<Vec<bool>>,
    pub(super) image_cache: Option<Arc<super::crun::image::ImageStore>>,
    pub(super) image_volume_gate: Option<Arc<tokio::sync::Semaphore>>,
    pub(super) image_volume_requests: Mutex<Vec<ImageVolumeRequest>>,
    pub(super) removed_image_volumes: Mutex<Vec<String>>,
    pub(super) service_rules: Mutex<FakeIptables>,
    pub(super) peer_rules: Mutex<FakeIptables>,
    pod_cidr: Option<String>,
    pub(super) stops: Mutex<Vec<(String, Duration)>>,
    pub(super) started: Mutex<Vec<(String, Vec<String>)>>,
    exits: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
    pub(super) removal_blocked: std::sync::atomic::AtomicBool,
    pub(super) removal_is_unconfirmed: std::sync::atomic::AtomicBool,
    pub(super) stop_attempts: std::sync::atomic::AtomicUsize,
    pub(super) remove_attempts: std::sync::atomic::AtomicUsize,
    /// `stop` fails while the workload is still alive. Removal must still run.
    pub(super) stop_fails: std::sync::atomic::AtomicBool,
    /// List reports the container, but not whether it is still running.
    pub(super) state_unknown: std::sync::atomic::AtomicBool,
    /// `inspect` fails instead of reporting absence or an exit.
    pub(super) inspect_fails: std::sync::atomic::AtomicBool,
    /// `inspect` reports a proven non-zero exit.
    pub(super) force_exited: std::sync::atomic::AtomicBool,
    /// Test hook for the runtime exit stream. Filled when `exits` is taken.
    pub(super) exit_tx: Mutex<Option<tokio::sync::mpsc::UnboundedSender<String>>>,
    pub(super) create_calls: Mutex<Vec<String>>,
    pub(super) create_gate: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    pub(super) split_start: std::sync::atomic::AtomicBool,
    pub(super) start_calls: Mutex<Vec<String>>,
    pub(super) start_results: Mutex<VecDeque<Result<()>>>,
    pub(super) exec_calls: Mutex<Vec<(String, Vec<String>)>>,
    pub(super) listed: Mutex<Vec<RuntimeContainer>>,
    pub(super) stopped: Mutex<Vec<String>>,
    pub(super) cascade_sandbox_remove: std::sync::atomic::AtomicBool,
    pub(super) stop_calls: Mutex<Vec<String>>,
    pub(super) removed: Mutex<Vec<String>>,
    pub(super) volumes: Mutex<Vec<String>>,
    pub(super) volume_paths: Mutex<HashMap<String, std::path::PathBuf>>,
    pub(super) ensured: Mutex<Vec<String>>,
    /// 1-based `list` calls that fail once. Adopt and terminal release share
    /// this counter, so a test can fail the release without failing adopt.
    pub(super) fail_list_calls: Mutex<Vec<usize>>,
    pub(super) list_calls: Mutex<usize>,
    /// The next this many `stop` calls fail and leave the container running.
    pub(super) stop_errors: Mutex<usize>,
    pub(super) remove_errors: Mutex<usize>,
    pub(super) volume_queries: Mutex<Vec<String>>,
    pub(super) inspect_results: Mutex<ScriptedInspections>,
    pub(super) refused_connections: Mutex<Vec<String>>,
    pub(super) connect_gate: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
}

impl FakeRuntime {
    pub(super) fn with_exits(rx: mpsc::UnboundedReceiver<String>) -> Self {
        Self { exits: Mutex::new(Some(rx)), ..Self::default() }
    }
}

impl FakeRuntime {
    pub(super) fn with_bundled_pods(cidr: &str) -> Self {
        Self { pod_cidr: Some(cidr.into()), ..Self::default() }
    }

    pub(super) fn with_resize() -> Self {
        Self { resize: true, split_start: true.into(), ..Self::default() }
    }
}

/// Models the proxy's iptables-restore --noflush operations and the
/// iptables-save output passed back to its next reconciliation.
#[derive(Default)]
pub(super) struct FakeIptables {
    tables: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    pub(super) applications: usize,
}

impl FakeIptables {
    pub(super) fn restore(&mut self, input: &str) {
        let mut table = None;
        for line in input.lines() {
            if let Some(name) = line.strip_prefix('*') {
                table = Some(self.tables.entry(name.into()).or_default());
            } else if line == "COMMIT" {
                table = None;
            } else {
                let chains = table.as_deref_mut().unwrap();
                if let Some(declaration) = line.strip_prefix(':') {
                    let (chain, _) = declaration.split_once(' ').unwrap();
                    chains.entry(chain.into()).or_default().clear();
                    continue;
                }
                let (command, rule) = line.split_once(' ').unwrap();
                let (chain, args) = rule.split_once(' ').unwrap();
                let rules = chains.entry(chain.into()).or_default();
                match command {
                    "-A" => rules.push(args.into()),
                    "-I" => rules.insert(0, args.into()),
                    "-D" => {
                        let index = rules.iter().position(|old| old == args).unwrap();
                        rules.remove(index);
                    }
                    _ => panic!("unexpected iptables-restore command {command}"),
                }
            }
        }
        self.applications += 1;
    }

    pub(super) fn save(&self) -> String {
        let mut output = String::new();
        for (name, chains) in &self.tables {
            let _ = writeln!(output, "*{name}");
            for chain in chains.keys() {
                let _ = writeln!(output, ":{chain} - [0:0]");
            }
            for (chain, rules) in chains {
                for rule in rules {
                    let _ = writeln!(output, "-A {chain} {rule}");
                }
            }
            output.push_str("COMMIT\n");
        }
        output
    }

    fn apply(&mut self, update: RuleUpdate<'_>) -> Result<()> {
        self.restore(&update.restore_input(&self.save()));
        Ok(())
    }
}

impl PodRuntime for FakeRuntime {
    fn runtime_handlers(&self) -> RuntimeHandlers {
        if self.cri {
            RuntimeHandlers::External
        } else if self.microvm {
            RuntimeHandlers::CrunWithMicrovm
        } else {
            RuntimeHandlers::Builtin(if self.resize { "crun" } else { "docker" })
        }
    }

    fn scheme(&self) -> &'static str {
        if self.cri { "containerd" } else if self.resize { "crun" } else { "docker" }
    }
    fn container_scheme(&self, id: &str) -> &'static str {
        if self.microvm && id.starts_with("vm-") { "microvm" } else { self.scheme() }
    }
    async fn machine(&self) -> Result<MachineInfo> {
        Ok(MachineInfo { cpus: 2, memory: 4 << 30, arch: "amd64".into(), os: "linux".into(), ..Default::default() })
    }
    fn cached_image_digests(&self, image: &str) -> Option<(String, String)> {
        self.image_cache.as_ref()?.cached_image_digests(image)
    }
    async fn has_image(&self, image: &str) -> Result<bool> {
        Ok(image == "cached:test" || self.image_cache.as_ref().is_some_and(|store| store.get(image).is_some()))
    }
    async fn pull_image(&self, _: &str, always: bool, _: Option<(String, String)>) -> Result<()> {
        self.image_pulls.lock().unwrap().push(always);
        Ok(())
    }
    async fn prepare_image_volume(
        &self, uid: &str, name: &str, image: &str, policy: ImagePullPolicy, auth: Option<(String, String)>,
    ) -> Result<std::path::PathBuf> {
        let gate = self.image_volume_gate.as_ref().ok_or_else(|| anyhow::anyhow!("image volumes require the crun runtime"))?;
        self.image_volume_requests.lock().unwrap().push((uid.into(), name.into(), image.into(), policy, auth));
        gate.acquire().await?.forget();
        Ok(std::path::PathBuf::from("/test-image-volumes").join(uid).join(name))
    }
    fn remove_pod_image_volumes(&self, uid: &str) -> Result<()> {
        if self.image_volume_gate.is_some() {
            self.removed_image_volumes.lock().unwrap().push(uid.into());
        }
        Ok(())
    }
    async fn ensure_volume(&self, name: &str, _: HashMap<String, String>) -> Result<bool> {
        self.ensured.lock().unwrap().push(name.to_string());
        let mut volumes = self.volumes.lock().unwrap();
        let fresh = !volumes.iter().any(|volume| volume == name);
        if fresh {
            volumes.push(name.to_string());
        }
        Ok(fresh)
    }
    fn volume_path(&self, name: &str) -> Option<std::path::PathBuf> {
        self.volume_paths.lock().unwrap().get(name).cloned()
    }
    async fn remove_volume(&self, name: &str) -> Result<()> {
        self.volumes.lock().unwrap().retain(|volume| volume != name);
        Ok(())
    }
    async fn list_volumes(&self, label: &str) -> Result<Vec<String>> {
        self.volume_queries.lock().unwrap().push(label.to_string());
        Ok(self.volumes.lock().unwrap().clone())
    }
    async fn run_sandbox(&self, spec: &SandboxSpec) -> Result<SandboxInfo> {
        self.sandboxes.lock().unwrap().push(spec.clone());
        Ok(SandboxInfo { id: format!("sb-{}", spec.name), ip: Some("10.42.0.2".into()), ip_v6: None })
    }
    async fn sandbox_ip(&self, _: &str) -> Result<Option<String>> {
        Ok(Some("10.42.0.2".into()))
    }
    async fn prepare_sandbox_dirs(&self, sandbox: &str, roots: Vec<(String, String)>, _: Vec<String>) -> Result<()> {
        self.prepared_volume_roots.lock().unwrap().extend(
            roots.into_iter().map(|(_, volume)| (sandbox.to_owned(), volume)),
        );
        Ok(())
    }
    async fn run_container(&self, _: &str, spec: &ContainerSpec) -> Result<String> {
        let split = self.split_start.load(std::sync::atomic::Ordering::Relaxed);
        let id = {
            let mut calls = self.create_calls.lock().unwrap();
            let id = if split { format!("c-{}-{}", spec.name, calls.len()) } else { format!("c-{}", spec.name) };
            calls.push(id.clone());
            id
        };
        self.started.lock().unwrap().push((id.clone(), spec.env.clone()));
        self.containers.lock().unwrap().insert(id.clone(), spec.clone());
        if split {
            self.listed.lock().unwrap().push(RuntimeContainer {
                id: id.clone(),
                labels: spec.labels.clone(),
                state: RuntimeContainerState::Created,
            });
        }
        let gate = self.create_gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.acquire().await.unwrap().forget();
        }
        Ok(id)
    }
    async fn start_created(&self, id: &str) -> Result<()> {
        self.start_calls.lock().unwrap().push(id.to_string());
        self.start_results.lock().unwrap().pop_front().unwrap_or(Ok(()))?;
        if self.split_start.load(std::sync::atomic::Ordering::Relaxed)
            && let Some(container) = self.listed.lock().unwrap().iter_mut().find(|container| container.id == id)
        {
            container.state = RuntimeContainerState::Running;
        }
        Ok(())
    }
    async fn inspect(&self, id: &str) -> Result<Option<ContainerInfo>> {
        if let Some(result) = self.inspect_results.lock().unwrap().get_mut(id).and_then(VecDeque::pop_front) {
            return result;
        }
        if self.inspect_fails.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("container status unavailable");
        }
        let listed = self.listed.lock().unwrap().iter().find(|c| c.id == id).cloned();
        let mut state = match &listed {
            Some(container) => container.state,
            None if self.containers.lock().unwrap().contains_key(id) => RuntimeContainerState::Running,
            None => return Ok(None),
        };
        if self.force_exited.swap(false, std::sync::atomic::Ordering::Relaxed) {
            return Ok(Some(ContainerInfo {
                state: RuntimeContainerState::Exited,
                exit_code: Some(1),
                finished_at: Some("2026-01-01T00:00:01Z".into()),
                ..Default::default()
            }));
        }
        if self.state_unknown.load(std::sync::atomic::Ordering::Relaxed) {
            state = RuntimeContainerState::Unknown;
        }
        let labels = listed.map(|container| container.labels).unwrap_or_default();
        let unstarted = self.split_start.load(std::sync::atomic::Ordering::Relaxed)
            && state == RuntimeContainerState::Created
            && !self.start_calls.lock().unwrap().iter().any(|started| started == id);
        let configured_mounts = self.containers.lock().unwrap().get(id).into_iter()
            .flat_map(|spec| &spec.mounts)
            .filter_map(|mount| match &mount.source {
                MountSource::Bind(path) => Some((mount.target.clone(), path.clone())),
                _ => None,
            })
            .collect();
        let applied_limits = self.containers.lock().unwrap().get(id).map(super::runtime::ContainerLimits::from_spec);
        let restarting_for_resize = self.resize_restarts.lock().unwrap().iter().any(|attempt| attempt == id);
        Ok(Some(ContainerInfo {
            state,
            pod_resources: self.containers.lock().unwrap().get(id).and_then(|spec| spec.pod_resources.clone()),
            applied_limits,
            restarting_for_resize,
            exit_code: (state == RuntimeContainerState::Exited && restarting_for_resize).then_some(0),
            unstarted_service_env_hash: labels.get(LABEL_SERVICE_ENV_HASH).cloned().filter(|_| unstarted),
            volume_sources_hash: labels.get(LABEL_VOLUME_SOURCES_HASH).cloned(),
            configured_mounts,
            started_at: (state == RuntimeContainerState::Running).then(|| "2026-01-01T00:00:00Z".into()),
            ..Default::default()
        }))
    }
    async fn connect(&self, sandbox: &str, _: u16) -> std::io::Result<Option<tokio::net::TcpStream>> {
        self.refused_connections.lock().unwrap().push(sandbox.into());
        let gate = self.connect_gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.acquire().await.unwrap().forget();
        }
        Err(std::io::ErrorKind::ConnectionRefused.into())
    }
    fn supports_resize(&self) -> bool {
        self.resize
    }

    fn check_pod_resize(&self, _: &str, _: &Value) -> Result<()> {
        Ok(())
    }

    fn apply_pod_cgroup(&self, _uid: &str, spec: &Value) -> Result<()> {
        if self.reject_pod_cgroup.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("failed to apply Pod limit");
        }
        self.pod_cgroups.lock().unwrap().push(spec.clone());
        Ok(())
    }

    async fn update_resources(&self, id: &str, _: super::runtime::ResourceTarget<'_>, desired: super::runtime::ResourceTarget<'_>, spec_hash: &str) -> Result<()> {
        if self.blocked_resize.lock().unwrap().as_deref() == Some(id) {
            bail!("memory limit (16777216) below current usage (25000000)");
        }
        let mut failures = self.resize_failures.lock().unwrap();
        if *failures > 0 {
            *failures -= 1;
            bail!("memory limit (16777216) below current usage (25000000)");
        }
        let mut attempts = self.containers.lock().unwrap();
        let spec = attempts.get_mut(id).expect("running attempt");
        spec.pod_resources = Some(desired.declared.clone());
        spec.nano_cpus = Some(desired.limits.nano_cpus).filter(|n| *n > 0);
        spec.memory_limit = Some(desired.limits.memory).filter(|n| *n > 0);
        spec.cpu_request_milli = Some(desired.limits.cpu_request(desired.declared));
        drop(attempts);
        if let Some(container) = self.listed.lock().unwrap().iter_mut().find(|c| c.id == id) {
            container.labels.insert(LABEL_HASH.into(), spec_hash.into());
        }
        Ok(())
    }

    fn mark_resize_restart(&self, id: &str) -> Result<()> {
        self.resize_restarts.lock().unwrap().push(id.into());
        Ok(())
    }

    async fn stop(&self, id: &str, grace: Duration) -> Result<()> {
        self.stops.lock().unwrap().push((id.to_string(), grace));
        self.stop_attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.stop_fails.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("container still has live processes");
        }
        self.stop_calls.lock().unwrap().push(id.to_string());
        let fail = {
            let mut left = self.stop_errors.lock().unwrap();
            if *left > 0 {
                *left -= 1;
                true
            } else {
                false
            }
        };
        if fail {
            bail!("runtime stop unavailable");
        }
        self.stopped.lock().unwrap().push(id.to_string());
        for container in self.listed.lock().unwrap().iter_mut() {
            if container.id == id && container.state != RuntimeContainerState::Created {
                container.state = RuntimeContainerState::Exited;
            }
        }
        Ok(())
    }
    async fn remove(&self, id: &str) -> Result<()> {
        self.remove_attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        anyhow::ensure!(!self.removal_blocked.load(std::sync::atomic::Ordering::Relaxed), "runtime teardown failed");
        anyhow::ensure!(!self.state_unknown.load(std::sync::atomic::Ordering::Relaxed), "container state is unknown");
        if self.removal_is_unconfirmed.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        {
            let mut left = self.remove_errors.lock().unwrap();
            if *left > 0 {
                *left -= 1;
                bail!("runtime remove unavailable");
            }
        }
        // CRI RemovePodSandbox removes the sandbox and every container that
        // was retained in it. RemoveContainer removes only that container.
        let mut gone = vec![id.to_string()];
        if self.cascade_sandbox_remove.load(std::sync::atomic::Ordering::Relaxed) {
            let listed = self.listed.lock().unwrap();
            if let Some(uid) = listed
                .iter()
                .find(|container| {
                    container.id == id
                        && container.labels.get(LABEL_ROLE).map(String::as_str) == Some("sandbox")
                })
                .and_then(|container| container.labels.get(LABEL_POD_UID).cloned())
            {
                gone.extend(
                    listed
                        .iter()
                        .filter(|container| {
                            container.id != id && container.labels.get(LABEL_POD_UID) == Some(&uid)
                        })
                        .map(|container| container.id.clone()),
                );
            }
        }
        self.removed.lock().unwrap().extend(gone.iter().cloned());
        {
            let mut containers = self.containers.lock().unwrap();
            for id in &gone {
                containers.remove(id);
            }
        }
        self.listed
            .lock()
            .unwrap()
            .retain(|container| !gone.iter().any(|id| id == &container.id));
        Ok(())
    }
    async fn remove_unstarted(&self, id: &str) -> Result<()> {
        let Some(info) = self.inspect(id).await? else { return Ok(()) };
        anyhow::ensure!(info.unstarted_service_env_hash.is_some(), "container is no longer confirmed unstarted");
        self.remove(id).await
    }
    async fn list(&self) -> Result<Vec<RuntimeContainer>> {
        let call = {
            let mut calls = self.list_calls.lock().unwrap();
            *calls += 1;
            *calls
        };
        if self.fail_list_calls.lock().unwrap().contains(&call) {
            bail!("runtime list unavailable");
        }
        let mut listed = self.listed.lock().unwrap().clone();
        let stopped = self.stopped.lock().unwrap();
        let unknown = self.state_unknown.load(std::sync::atomic::Ordering::Relaxed);
        for (id, spec) in self.containers.lock().unwrap().iter() {
            if listed.iter().any(|container| container.id == *id) {
                continue;
            }
            let state = if unknown && spec.labels.get(LABEL_ROLE).is_none_or(|role| role != "sandbox") {
                RuntimeContainerState::Unknown
            } else if stopped.contains(id) {
                RuntimeContainerState::Exited
            } else {
                RuntimeContainerState::Running
            };
            listed.push(RuntimeContainer { id: id.clone(), labels: spec.labels.clone(), state });
        }
        Ok(listed)
    }
    async fn exec(&self, id: &str, command: Vec<String>, _: bool, _: bool) -> Result<ExecSession> {
        self.exec_calls.lock().unwrap().push((id.to_string(), command));
        Ok(ExecSession {
            id: "test-exec".into(),
            output: futures_util::stream::empty().boxed(),
            input: Box::pin(tokio::io::sink()),
        })
    }
    async fn exec_exit_code(&self, _: &str) -> Result<Option<i64>> {
        Ok(Some(0))
    }
    async fn resize_exec(&self, _: &str, _: u16, _: u16) -> Result<()> {
        Ok(())
    }
    fn logs(&self, _: &str, _: LogOptions) -> ByteStream {
        futures_util::stream::empty().boxed()
    }
    async fn stats(&self, _: &str) -> Result<Option<(u64, u64)>> {
        Ok(None)
    }
    async fn apply_service_rules(&self, update: RuleUpdate<'_>) -> Result<()> {
        self.service_rules.lock().unwrap().apply(update)
    }
    async fn apply_peer_node_port_rules(&self, update: RuleUpdate<'_>) -> Result<()> {
        self.peer_rules.lock().unwrap().apply(update)
    }
    fn bundled_pod_cidr(&self) -> Option<String> {
        self.pod_cidr.clone()
    }
    async fn host_gateway_ip(&self) -> Result<String> {
        Ok("10.42.0.1".into())
    }
    fn exits(&self) -> BoxStream<'static, String> {
        match self.exits.lock().unwrap().take() {
            Some(rx) => futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|id| (id, rx)) }).boxed(),
            None => {
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                *self.exit_tx.lock().unwrap() = Some(tx);
                futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|id| (id, rx)) }).boxed()
            }
        }
    }
}

/// The SubjectPublicKeyInfo of a request, for rcgen to sign.
struct Spki(x509::PublicKey);

impl rcgen::PublicKeyData for Spki {
    fn der_bytes(&self) -> &[u8] {
        &self.0.key
    }
    fn algorithm(&self) -> &rcgen::SignatureAlgorithm {
        &rcgen::PKCS_ECDSA_P256_SHA256
    }
}

fn ca(name: &str) -> (rcgen::Certificate, rcgen::KeyPair) {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
    let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    p.distinguished_name.push(rcgen::DnType::CommonName, name);
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    (p.self_signed(&key).unwrap(), key)
}

/// Sign every pending request for `signer` through `/status`, like an
/// external signer controller would.
fn sign_pending(api: &ApiState, signer: &str, ca: &rcgen::Certificate, ca_key: &rcgen::KeyPair) -> usize {
    let ts = |t: i64| chrono::DateTime::from_timestamp(t, 0).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let (pcrs, _) = api.store().list(certificates::GROUP, "podcertificaterequests", None);
    let mut n = 0;
    for mut pcr in pcrs.into_iter().filter(|p| p.pointer("/spec/signerName") == Some(&json!(signer)) && p.get("status").is_none_or(|s| s.get("conditions").is_none())) {
        let now = chrono::Utc::now().timestamp();
        let start = now - 120;
        let lifetime = pcr["spec"]["maxExpirationSeconds"].as_i64().unwrap().min(86400);
        let end = start + lifetime;
        let key = certificates::pcr_public_key(&pcr).unwrap();
        let default_path = format!("/ns/{}/sa/{}", pcr["metadata"]["namespace"].as_str().unwrap(), pcr["spec"]["serviceAccountName"].as_str().unwrap());
        let path = pcr["spec"]["unverifiedUserAnnotations"]["spiffe/path-overriding"].as_str().unwrap_or(&default_path);
        let mut p = rcgen::CertificateParams::new(vec!["server.default.svc".to_string()]).unwrap();
        p.subject_alt_names.push(rcgen::SanType::URI(format!("spiffe://cluster.local{path}").try_into().unwrap()));
        p.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
        p.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth, rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        p.not_before = time::OffsetDateTime::from_unix_timestamp(start).unwrap();
        p.not_after = time::OffsetDateTime::from_unix_timestamp(end).unwrap();
        let leaf = p.signed_by(&Spki(key), ca, ca_key).unwrap();
        pcr["status"] = json!({
            "conditions": [{"type": "Issued", "status": "True", "reason": "Issued", "message": "test signer", "lastTransitionTime": ts(now)}],
            "certificateChain": leaf.pem(),
            "notBefore": ts(start), "notAfter": ts(end), "beginRefreshAt": ts(end - 1800),
        });
        api.update_status(certificates::GROUP, "podcertificaterequests", pcr).unwrap();
        n += 1;
    }
    n
}

pub(super) async fn eventually<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    for _ in 0..200 {
        if let Some(v) = check() {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for {what}");
}

/// The files the container sees at `target`.
fn mounted(rt: &FakeRuntime, target: &str) -> Option<std::path::PathBuf> {
    rt.containers.lock().unwrap().values().flat_map(|c| c.mounts.clone()).find_map(|m| match m.source {
        MountSource::Bind(src) if m.target == target => Some(std::path::PathBuf::from(src)),
        _ => None,
    })
}

pub(super) async fn start_agent(root: &Path) -> (Arc<ApiState>, Arc<FakeRuntime>) {
    let (api, agent) = connected_agent(root).await;
    (api, agent.runtime().clone())
}

pub(super) async fn connected_agent(root: &Path) -> (Arc<ApiState>, Arc<Agent<FakeRuntime>>) {
    connected_agent_with_runtime(root, FakeRuntime::default()).await
}

async fn connected_agent_with_runtime(root: &Path, runtime: FakeRuntime) -> (Arc<ApiState>, Arc<Agent<FakeRuntime>>) {
    let api = Arc::new(ApiState::open(None, "127.0.0.1:6443".into(), false).unwrap());
    let agent = Agent::new(
        runtime,
        AgentConfig { node_name: "n1".into(), root_dir: root.to_path_buf(), node: json!({"metadata": {"name": "n1"}}), node_ip: "10.0.0.5".into(), devices: Default::default(), enable_csi: false, enable_dra: false, service_dataplane: Default::default() },
    );
    tokio::spawn(super::run_local(api.clone(), agent.clone(), 6443));
    eventually("the node", || api.get_object("", "nodes", "", "n1")).await;
    (api, agent)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pod_gets_its_certificate_and_trust_bundle() {
    check_certificate_projection(FakeRuntime::default(), json!({}), 0o644).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_certificate_projection_preserves_ownership_on_rotation() {
    // Exercise a real ownership transfer as root and the full mode checks otherwise.
    let (uid, gid) = match unsafe { libc::geteuid() } {
        0 => (1001, 1002),
        uid => (uid, unsafe { libc::getegid() }),
    };
    check_certificate_projection(FakeRuntime::with_resize(), json!({"runAsUser": uid}), 0o600).await;
    let cri = FakeRuntime { cri: true, ..Default::default() };
    check_certificate_projection(cri, json!({"runAsUser": uid, "fsGroup": gid}), 0o640).await;
}

async fn check_certificate_projection(runtime: FakeRuntime, security: Value, mode: u32) {
    use std::os::unix::fs::MetadataExt;
    let root = tempfile::tempdir().unwrap();
    let (api, agent) = connected_agent_with_runtime(root.path(), runtime).await;
    let rt = agent.runtime().clone();

    const SIGNER: &str = "podidentity.podcert.ate.dev/identity";
    let (ca1, ca1_key) = ca("ca-1");
    api.create_object(certificates::GROUP, "clustertrustbundles", None, json!({
        "metadata": {"name": "podidentity.podcert.ate.dev:identity:one", "labels": {"podcert.ate.dev/canarying": "live"}},
        "spec": {"signerName": SIGNER, "trustBundle": ca1.pem()},
    }))
    .unwrap();
    api.create_object("", "serviceaccounts", Some("default"), json!({"metadata": {"name": "worker"}})).unwrap();
    // What the root CA publisher would have made (the service account volume).
    api.create_object("", "configmaps", Some("default"), json!({"metadata": {"name": "kube-root-ca.crt"}, "data": {"ca.crt": ""}})).unwrap();
    // Substrate's worker volume, as its controller writes it.
    api.create_object("", "pods", Some("default"), json!({
        "metadata": {"name": "worker"},
        "spec": {
            "nodeName": "n1", "serviceAccountName": "worker",
            "securityContext": security,
            "containers": [{"name": "atelet", "image": "ate/atelet", "volumeMounts": [{"name": "identity", "mountPath": "/var/run/identity", "readOnly": true}]}],
            "volumes": [{"name": "identity", "projected": {"sources": [
                {"podCertificate": {"signerName": SIGNER, "keyType": "ECDSAP256", "credentialBundlePath": "credential-bundle.pem", "keyPath": "key.pem", "certificateChainPath": "chain.pem"}},
                {"clusterTrustBundle": {"signerName": SIGNER, "labelSelector": {"matchLabels": {"podcert.ate.dev/canarying": "live"}}, "path": "trust-bundle.pem"}},
                {"clusterTrustBundle": {"name": "egress-mitm", "path": "egress.pem", "optional": true}},
            ]}}],
        },
    }))
    .unwrap();

    // The node asks; the pod waits for the signer.
    let pcr = eventually("a PodCertificateRequest", || {
        let (pcrs, _) = api.store().list(certificates::GROUP, "podcertificaterequests", Some("default"));
        pcrs.into_iter().next()
    })
    .await;
    let pod = api.get_object("", "pods", "default", "worker").unwrap();
    assert_eq!(pcr["spec"]["podUID"], pod["metadata"]["uid"]);
    assert_eq!(pcr["spec"]["serviceAccountName"], json!("worker"));
    assert_eq!(pcr["metadata"]["ownerReferences"][0]["uid"], pod["metadata"]["uid"]);
    let waiting = eventually("the pod to say it waits", || {
        let pod = api.get_object("", "pods", "default", "worker")?;
        let msg = pod.pointer("/status/containerStatuses/0/state/waiting/message").and_then(Value::as_str)?.to_string();
        msg.contains("waiting for PodCertificateRequest").then_some(msg)
    })
    .await;
    assert!(waiting.contains(SIGNER), "{waiting}");
    assert!(mounted(&rt, "/var/run/identity").is_none());

    // The signer issues: the container starts with its files.
    assert_eq!(sign_pending(&api, SIGNER, &ca1, &ca1_key), 1);
    let dir = eventually("the container", || mounted(&rt, "/var/run/identity")).await;
    let check_permissions = || {
        for file in ["credential-bundle.pem", "key.pem", "chain.pem", "trust-bundle.pem", "egress.pem"] {
            let meta = std::fs::metadata(dir.join(file)).unwrap();
            assert_eq!(meta.mode() & 0o777, mode, "{file}");
            if let Some(uid) = security["runAsUser"].as_u64() {
                assert_eq!(u64::from(meta.uid()), uid, "{file}");
            }
            if let Some(gid) = security["fsGroup"].as_u64() {
                assert_eq!(u64::from(meta.gid()), gid, "{file}");
            }
        }
    };
    check_permissions();
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    let bundle = read("credential-bundle.pem");
    let blocks = x509::pem_blocks(&bundle).unwrap();
    assert_eq!(blocks.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), ["PRIVATE KEY", "CERTIFICATE"]);
    let leaf = x509::parse_certificate(&blocks[1].der).unwrap();
    let key = rcgen::KeyPair::try_from(blocks[0].der.as_slice()).unwrap();
    assert_eq!(leaf.public_key.spki, key.public_key_der(), "the certificate is for the pod's key");
    assert_eq!(read("key.pem") + &read("chain.pem"), bundle);
    assert_eq!(read("trust-bundle.pem"), x509::pem_encode("CERTIFICATE", ca1.der()));
    assert_eq!(std::fs::read(dir.join("egress.pem")).unwrap(), b"", "an optional missing bundle projects an empty file");

    // A second CA for the signer (rotation): the trust bundle follows.
    let (ca2, _) = ca("ca-2");
    api.create_object(certificates::GROUP, "clustertrustbundles", None, json!({
        "metadata": {"name": "podidentity.podcert.ate.dev:identity:two", "labels": {"podcert.ate.dev/canarying": "live"}},
        "spec": {"signerName": SIGNER, "trustBundle": ca2.pem()},
    }))
    .unwrap();
    let bundle = eventually("the second CA in the trust bundle", || {
        let b = read("trust-bundle.pem");
        (x509::pem_blocks(&b).ok()?.len() == 2).then_some(b)
    })
    .await;
    assert!(bundle.contains(&x509::pem_encode("CERTIFICATE", ca2.der())));
    check_permissions();
    // The certificate was not asked for again.
    let (pcrs, _) = api.store().list(certificates::GROUP, "podcertificaterequests", Some("default"));
    assert_eq!(pcrs.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn projected_pod_certificates_authenticate_both_tls_peers() {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const SIGNER: &str = "example.com/spiffe";
    const URI: &str = "spiffe://cluster.local/custom-workload";
    let root = tempfile::tempdir().unwrap();
    let (api, rt) = start_agent(root.path()).await;
    let (ca, ca_key) = ca("spiffe-ca");
    api.create_object(certificates::GROUP, "clustertrustbundles", None, json!({
        "metadata": {"name": "example.com:spiffe:primary"},
        "spec": {"signerName": SIGNER, "trustBundle": ca.pem()},
    })).unwrap();
    for name in ["server", "client"] {
        let mut certificate = json!({"signerName": SIGNER, "keyType": "ECDSAP256", "credentialBundlePath": "creds.pem"});
        if name == "client" {
            certificate["maxExpirationSeconds"] = json!(3600);
            certificate["userAnnotations"] = json!({"spiffe/path-overriding": "/custom-workload"});
        }
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": name},
            "spec": {"nodeName": "n1", "automountServiceAccountToken": false,
                "containers": [{"name": name, "image": "busybox", "volumeMounts": [{"name": "identity", "mountPath": format!("/{name}")}]}],
                "volumes": [{"name": "identity", "projected": {"sources": [
                    {"podCertificate": certificate},
                    {"clusterTrustBundle": {"signerName": SIGNER, "labelSelector": {}, "path": "trust.pem"}},
                ]}}]},
        })).unwrap();
    }
    let requests = eventually("both certificate requests", || {
        let (requests, _) = api.store().list(certificates::GROUP, "podcertificaterequests", Some("default"));
        (requests.len() == 2).then_some(requests)
    }).await;
    for request in requests {
        let spec = &request["spec"];
        if spec["podName"] == "client" {
            assert_eq!(spec["unverifiedUserAnnotations"], json!({"spiffe/path-overriding": "/custom-workload"}));
            assert_eq!(spec["maxExpirationSeconds"], 3600);
        } else {
            assert_eq!(spec["maxExpirationSeconds"], 86400);
        }
    }
    assert_eq!(sign_pending(&api, SIGNER, &ca, &ca_key), 2);
    let server = eventually("the server's certificate mount", || mounted(&rt, "/server")).await;
    let client = eventually("the client's certificate mount", || mounted(&rt, "/client")).await;
    let credentials = |dir: &Path, lifetime| {
        let pem = std::fs::read(dir.join("creds.pem")).unwrap();
        let chain = CertificateDer::pem_slice_iter(&pem).collect::<Result<Vec<_>, _>>().unwrap();
        let leaf = x509::parse_certificate(chain[0].as_ref()).unwrap();
        assert_eq!(leaf.not_after - leaf.not_before, lifetime);
        let key = PrivateKeyDer::from_pem_slice(&pem).unwrap();
        let mut roots = rustls::RootCertStore::empty();
        let pem = std::fs::read(dir.join("trust.pem")).unwrap();
        roots.add(CertificateDer::from_pem_slice(&pem).unwrap()).unwrap();
        (chain, key, roots)
    };
    let (server_chain, server_key, server_roots) = credentials(&server, 86400);
    let (client_chain, client_key, client_roots) = credentials(&client, 3600);
    let client_leaf = client_chain[0].clone();
    // URI GeneralName (context-specific tag 6) in the encoded certificate.
    let uri_san = [&[0x86, URI.len() as u8], URI.as_bytes()].concat();
    assert!(client_leaf.as_ref().windows(uri_san.len()).any(|bytes| bytes == uri_san));

    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(Arc::new(server_roots), provider.clone()).build().unwrap();
    let server_tls = rustls::ServerConfig::builder_with_provider(provider.clone()).with_safe_default_protocol_versions().unwrap()
        .with_client_cert_verifier(verifier).with_single_cert(server_chain, server_key).unwrap();
    let client_tls = rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap()
        .with_root_certificates(client_roots).with_client_auth_cert(client_chain, client_key).unwrap();
    let (server_io, client_io) = tokio::io::duplex(8192);
    tokio::time::timeout(Duration::from_secs(5), async {
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_tls));
        let connector = tokio_rustls::TlsConnector::from(Arc::new(client_tls));
        let (mut server, mut client) = tokio::try_join!(
            acceptor.accept(server_io), connector.connect("server.default.svc".try_into().unwrap(), client_io),
        ).unwrap();
        assert_eq!(server.get_ref().1.peer_certificates().unwrap(), [client_leaf]);
        server.write_all(b"authenticated").await.unwrap();
        let mut message = [0; 13];
        client.read_exact(&mut message).await.unwrap();
        assert_eq!(&message, b"authenticated");
    }).await.expect("mutual TLS must complete");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn projects_many_trust_bundles_by_name_and_signer() {
    const SIGNER: &str = "example.com/many";
    let root = tempfile::tempdir().unwrap();
    let (api, rt) = start_agent(root.path()).await;
    let mut certs = Vec::new();
    let mut sources = Vec::new();
    let mut volumes = Vec::new();
    let mut mounts = Vec::new();
    for i in 0..150 {
        let (cert, _) = ca(&format!("root-{i}"));
        let name = format!("example.com:many:{i}");
        api.create_object(certificates::GROUP, "clustertrustbundles", None, json!({
            "metadata": {"name": name, "labels": {"selection": if i < 2 { "yes" } else { "no" }}},
            "spec": {"signerName": SIGNER, "trustBundle": cert.pem()},
        })).unwrap();
        certs.push(x509::pem_encode("CERTIFICATE", cert.der()));
        sources.push(json!({"clusterTrustBundle": {"name": name, "path": format!("{i}.pem")}}));
        volumes.push(json!({"name": format!("root-{i}"), "projected": {"sources": [sources.last().unwrap()]}}));
        mounts.push(json!({"name": format!("root-{i}"), "mountPath": format!("/trust-{i}")}));
    }
    // A duplicate anchor in another object and a matching label on another signer.
    for (name, signer) in [("example.com:many:duplicate", SIGNER), ("example.com:other:foreign", "example.com/other")] {
        let (foreign, _) = ca("foreign-root");
        let pem = if signer == SIGNER { certs[0].clone() } else { foreign.pem() };
        api.create_object(certificates::GROUP, "clustertrustbundles", None, json!({
            "metadata": {"name": name, "labels": {"selection": "yes"}},
            "spec": {"signerName": signer, "trustBundle": pem},
        })).unwrap();
    }
    sources.extend([
        json!({"clusterTrustBundle": {"signerName": SIGNER, "labelSelector": {}, "path": "all.pem"}}),
        json!({"clusterTrustBundle": {"signerName": SIGNER, "labelSelector": {"matchLabels": {"selection": "yes"}}, "path": "selected.pem"}}),
        json!({"clusterTrustBundle": {"signerName": SIGNER, "labelSelector": {"matchExpressions": [{"key": "selection", "operator": "In", "values": ["yes"]}]}, "path": "expression.pem"}}),
        json!({"clusterTrustBundle": {"signerName": SIGNER, "optional": true, "path": "nil.pem"}}),
        json!({"clusterTrustBundle": {"signerName": SIGNER, "labelSelector": {"matchLabels": {"selection": "missing"}}, "optional": true, "path": "unmatched.pem"}}),
    ]);
    volumes.push(json!({"name": "combined", "projected": {"sources": sources}}));
    mounts.push(json!({"name": "combined", "mountPath": "/combined"}));
    api.create_object("", "pods", Some("default"), json!({
        "metadata": {"name": "all-trust"},
        "spec": {"nodeName": "n1", "automountServiceAccountToken": false, "volumes": volumes,
            "containers": [{"name": "mount-test", "image": "busybox", "volumeMounts": mounts}]},
    })).unwrap();
    let combined = eventually("the container with the trust bundles", || mounted(&rt, "/combined")).await;
    for (i, pem) in certs.iter().enumerate() {
        let file = format!("{i}.pem");
        let single = mounted(&rt, &format!("/trust-{i}")).unwrap();
        assert_eq!(&std::fs::read_to_string(single.join(&file)).unwrap(), pem);
        assert_eq!(&std::fs::read_to_string(combined.join(file)).unwrap(), pem);
    }
    let projected = |name: &str| {
        let content = std::fs::read_to_string(combined.join(name)).unwrap();
        let mut pems: Vec<_> = x509::pem_blocks(&content).unwrap().into_iter()
            .map(|block| x509::pem_encode("CERTIFICATE", &block.der)).collect();
        pems.sort_unstable();
        pems
    };
    let mut selected = certs[..2].to_vec();
    selected.sort_unstable();
    assert_eq!(projected("selected.pem"), selected);
    assert_eq!(projected("expression.pem"), selected);
    certs.sort_unstable();
    assert_eq!(projected("all.pem"), certs);
    for name in ["nil.pem", "unmatched.pem"] {
        let file = combined.join(name);
        assert_eq!(std::fs::read(&file).unwrap(), b"");
        assert_eq!(std::fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o644);
    }

    for (name, source) in [
        ("required-name", json!({"name": "missing", "optional": false, "path": "ca.pem"})),
        ("required-selector", json!({"signerName": SIGNER, "labelSelector": {"matchLabels": {"selection": "missing"}}, "optional": false, "path": "ca.pem"})),
    ] {
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": name},
            "spec": {"nodeName": "n1", "automountServiceAccountToken": false,
                "volumes": [{"name": "trust", "projected": {"sources": [{"clusterTrustBundle": source}]}}],
                "containers": [{"name": "mount-test", "image": "busybox", "volumeMounts": [{"name": "trust", "mountPath": "/required"}]}]},
        })).unwrap();
        let pending = eventually("a required trust bundle to block the Pod", || {
            let pod = api.get_object("", "pods", "default", name)?;
            let status = pod.get("status")?;
            let message = status.pointer("/containerStatuses/0/state/waiting/message")?.as_str()?;
            message.contains("MountVolume.SetUp failed").then(|| status.clone())
        }).await;
        assert_eq!(pending["phase"], "Pending");
        let ready = pending["conditions"].as_array().unwrap().iter().find(|c| c["type"] == "Ready").unwrap();
        assert_eq!(ready["status"], "False");
        assert_eq!(ready["reason"], "ContainersNotReady");
        assert_eq!(ready["message"], "containers with unready status: [mount-test]");
        assert!(mounted(&rt, "/required").is_none());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostpath_subpath_expr_requires_all_variables_before_mounting() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let (api, rt) = start_agent(root.path()).await;
    for (name, expr) in [("empty", "$(EMPTY)"), ("missing", "shared/$(MISSING)"), ("valid", "$(DIR)/$$(LITERAL)")] {
        api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": name},
            "spec": {
                "nodeName": "n1", "automountServiceAccountToken": false,
                "containers": [{"name": name, "image": "app",
                    "env": [{"name": "EMPTY", "value": ""}, {"name": "DIR", "value": "tenant"}],
                    "volumeMounts": [{"name": "data", "mountPath": "/data", "subPathExpr": expr}]
                }],
                "volumes": [{"name": "data", "hostPath": {"path": "/srv/vol"}}]
            }
        }))?;
        let state = eventually("subPathExpr resolution", || {
            let pod = api.get_object("", "pods", "default", name)?;
            let state = pod.pointer("/status/containerStatuses/0/state")?;
            (state.get("running").is_some() || state["waiting"]["reason"] == "CreateContainerConfigError").then(|| state.clone())
        }).await;
        if name == "valid" {
            assert!(state.get("running").is_some(), "{state}");
            assert!(rt.containers.lock().unwrap().values().any(|c| c.mounts.iter().any(|m|
                matches!(&m.source, MountSource::HostPath { subpath: Some(sub), .. } if sub == "tenant/$(LITERAL)"))));
        } else {
            assert_eq!(state["waiting"]["reason"], "CreateContainerConfigError", "{state}");
            assert!(state["waiting"]["message"].as_str().unwrap().contains("missing value for"));
            assert!(rt.containers.lock().unwrap().is_empty());
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inline_hostpath_keeps_subpath_separate_until_the_runtime_pins_it() {
    let root = tempfile::tempdir().unwrap();
    let (api, rt) = start_agent(root.path()).await;
    api.create_object("", "pods", Some("default"), json!({
        "metadata": {"name": "app"},
        "spec": {
            "nodeName": "n1", "automountServiceAccountToken": false,
            "containers": [{"name": "app", "image": "app", "volumeMounts": [
                {"name": "data", "mountPath": "/child", "subPath": "nested", "readOnly": true},
                {"name": "data", "mountPath": "/full"}
            ]}],
            "volumes": [{"name": "data", "hostPath": {"path": "/srv/vol"}}]
        }
    })).unwrap();
    let mounts = eventually("the volume consumer", || {
        rt.containers.lock().unwrap().values().map(|c| c.mounts.clone()).find(|m| m.iter().any(|m| m.target == "/child"))
    }).await;
    let child = mounts.iter().find(|m| m.target == "/child").unwrap();
    assert!(child.read_only);
    assert!(matches!(&child.source, MountSource::HostPath { path, subpath: Some(sub), .. }
        if path == "/srv/vol" && sub == "nested"));
    assert_eq!(mounted(&rt, "/full").unwrap(), Path::new("/srv/vol"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn api_data_volumes_are_mounted_read_only() {
    let root = tempfile::tempdir().unwrap();
    let (api, rt) = start_agent(root.path()).await;
    api.create_object("", "configmaps", Some("default"), json!({"metadata": {"name": "kube-root-ca.crt"}, "data": {"ca.crt": ""}})).unwrap();
    api.create_object("", "configmaps", Some("default"), json!({"metadata": {"name": "app"}, "data": {"app.yaml": "a: 1"}})).unwrap();
    api.create_object("", "pods", Some("default"), json!({
        "metadata": {"name": "app"},
        "spec": {
            "nodeName": "n1",
            "containers": [{"name": "app", "image": "app", "volumeMounts": [
                {"name": "config", "mountPath": "/etc/app"},
                {"name": "config", "mountPath": "/etc/app.yaml", "subPath": "app.yaml", "readOnly": false},
                {"name": "scratch", "mountPath": "/scratch"},
            ]}],
            "volumes": [{"name": "config", "configMap": {"name": "app"}}, {"name": "scratch", "emptyDir": {}}],
        },
    }))
    .unwrap();
    let mounts = eventually("the container", || {
        rt.containers.lock().unwrap().values().map(|c| c.mounts.clone()).find(|m| m.iter().any(|m| m.target == "/etc/app"))
    })
    .await;
    let read_only = |target: &str| mounts.iter().find(|m| m.target == target).map(|m| m.read_only);
    assert_eq!(read_only("/etc/app"), Some(true));
    assert_eq!(read_only("/etc/app.yaml"), Some(true), "readOnly: false does not make it writable");
    assert_eq!(read_only("/scratch"), Some(false));
}
