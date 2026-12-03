//! A pod with `podCertificate` and `clusterTrustBundle` projections, run by
//! a real agent against an in-process API server, with a runtime that only
//! records what it would run and a test signer issuing the requests
//! through `/status` (docs/specs/09-pod-certificates.md).

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, bail};
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::runtime::*;
use super::{Agent, AgentConfig};
use crate::kube::{ApiState, certificates, x509};

/// Containers "run" forever; their specs are kept for the test to look at.
#[derive(Default)]
pub(super) struct FakeRuntime {
    pub(super) containers: Mutex<HashMap<String, ContainerSpec>>,
    pub(super) image_pulls: Mutex<Vec<bool>>,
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
    async fn machine(&self) -> Result<MachineInfo> {
        Ok(MachineInfo { cpus: 2, memory: 4 << 30, arch: "amd64".into(), os: "linux".into(), ..Default::default() })
    }
    async fn has_image(&self, image: &str) -> Result<bool> {
        Ok(image == "cached:test")
    }
    async fn pull_image(&self, _: &str, always: bool, _: Option<(String, String)>) -> Result<()> {
        self.image_pulls.lock().unwrap().push(always);
        Ok(())
    }
    async fn ensure_volume(&self, _: &str, _: HashMap<String, String>) -> Result<bool> {
        Ok(true)
    }
    async fn remove_volume(&self, _: &str) -> Result<()> {
        Ok(())
    }
    async fn list_volumes(&self, _: &str) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
    async fn run_sandbox(&self, spec: &SandboxSpec) -> Result<SandboxInfo> {
        Ok(SandboxInfo { id: format!("sb-{}", spec.name), ip: Some("10.42.0.2".into()), ip_v6: None })
    }
    async fn sandbox_ip(&self, _: &str) -> Result<Option<String>> {
        Ok(Some("10.42.0.2".into()))
    }
    async fn prepare_sandbox_dirs(&self, _: &str, _: Vec<String>, _: Vec<String>) -> Result<()> {
        Ok(())
    }
    async fn run_container(&self, _: &str, spec: &ContainerSpec) -> Result<String> {
        let id = format!("c-{}", spec.name);
        self.started.lock().unwrap().push((id.clone(), spec.env.clone()));
        self.containers.lock().unwrap().insert(id.clone(), spec.clone());
        Ok(id)
    }
    async fn inspect(&self, id: &str) -> Result<Option<ContainerInfo>> {
        if self.inspect_fails.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("container status unavailable");
        }
        let known = self.containers.lock().unwrap().contains_key(id);
        if !known {
            return Ok(None);
        }
        if self.force_exited.swap(false, std::sync::atomic::Ordering::Relaxed) {
            return Ok(Some(ContainerInfo {
                running: false,
                exit_code: Some(1),
                finished_at: Some("2026-01-01T00:00:01Z".into()),
                ..Default::default()
            }));
        }
        if self.state_unknown.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(Some(ContainerInfo { running: false, state_unknown: true, ..Default::default() }));
        }
        Ok(Some(ContainerInfo { running: true, started_at: Some("2026-01-01T00:00:00Z".into()), ..Default::default() }))
    }
    async fn stop(&self, id: &str, grace: Duration) -> Result<()> {
        self.stops.lock().unwrap().push((id.to_string(), grace));
        self.stop_attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.stop_fails.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("container still has live processes");
        }
        Ok(())
    }
    async fn remove(&self, id: &str) -> Result<()> {
        self.remove_attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        anyhow::ensure!(!self.removal_blocked.load(std::sync::atomic::Ordering::Relaxed), "runtime teardown failed");
        anyhow::ensure!(!self.state_unknown.load(std::sync::atomic::Ordering::Relaxed), "container state is unknown");
        if !self.removal_is_unconfirmed.load(std::sync::atomic::Ordering::Relaxed) {
            self.containers.lock().unwrap().remove(id);
        }
        Ok(())
    }
    async fn list(&self) -> Result<Vec<RuntimeContainer>> {
        let unknown = self.state_unknown.load(std::sync::atomic::Ordering::Relaxed);
        Ok(self.containers.lock().unwrap().iter().map(|(id, spec)| {
            let state_unknown = unknown && spec.labels.get(LABEL_ROLE).is_none_or(|role| role != "sandbox");
            RuntimeContainer { id: id.clone(), running: !state_unknown, state_unknown, labels: spec.labels.clone() }
        }).collect())
    }
    async fn exec(&self, _: &str, _: Vec<String>, _: bool, _: bool) -> Result<ExecSession> {
        bail!("no exec in the fake runtime")
    }
    async fn exec_exit_code(&self, _: &str) -> Result<Option<i64>> {
        Ok(None)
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
        let key = certificates::pcr_public_key(&pcr).unwrap();
        let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        p.not_before = time::OffsetDateTime::from_unix_timestamp(now).unwrap();
        p.not_after = time::OffsetDateTime::from_unix_timestamp(now + 6 * 3600).unwrap();
        let leaf = p.signed_by(&Spki(key), ca, ca_key).unwrap();
        pcr["status"] = json!({
            "conditions": [{"type": "Issued", "status": "True", "reason": "Issued", "message": "test signer", "lastTransitionTime": ts(now)}],
            "certificateChain": leaf.pem(),
            "notBefore": ts(now), "notAfter": ts(now + 6 * 3600), "beginRefreshAt": ts(now + 4 * 3600),
        });
        api.update_status(certificates::GROUP, "podcertificaterequests", pcr).unwrap();
        n += 1;
    }
    n
}

async fn eventually<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pod_gets_its_certificate_and_trust_bundle() {
    let api = Arc::new(ApiState::open(None, "127.0.0.1:6443".into(), false).unwrap());
    let root = tempfile::tempdir().unwrap();
    let agent = Agent::new(
        FakeRuntime::default(),
        AgentConfig { node_name: "n1".into(), root_dir: root.path().to_path_buf(), node: json!({"metadata": {"name": "n1"}}), node_ip: "10.0.0.5".into(), devices: Default::default(), enable_csi: false, service_dataplane: Default::default() },
    );
    let rt = agent.runtime().clone();
    tokio::spawn(super::run_local(api.clone(), agent, 6443));
    eventually("the node", || api.get_object("", "nodes", "", "n1")).await;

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
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    let bundle = read("credential-bundle.pem");
    let blocks = x509::pem_blocks(&bundle).unwrap();
    assert_eq!(blocks.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), ["PRIVATE KEY", "CERTIFICATE"]);
    let leaf = x509::parse_certificate(&blocks[1].der).unwrap();
    let key = rcgen::KeyPair::try_from(blocks[0].der.as_slice()).unwrap();
    assert_eq!(leaf.public_key.spki, key.public_key_der(), "the certificate is for the pod's key");
    assert_eq!(read("key.pem") + &read("chain.pem"), bundle);
    assert_eq!(read("trust-bundle.pem"), x509::pem_encode("CERTIFICATE", ca1.der()));
    assert!(!dir.join("egress.pem").exists(), "an optional bundle that does not exist writes nothing");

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
    // The certificate was not asked for again.
    let (pcrs, _) = api.store().list(certificates::GROUP, "podcertificaterequests", Some("default"));
    assert_eq!(pcrs.len(), 1);
}
