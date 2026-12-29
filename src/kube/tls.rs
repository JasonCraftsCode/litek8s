//! TLS for in-cluster clients.
//!
//! Pods reach the API server the way client-go's in-cluster config expects:
//! `https://kubernetes.default.svc` with the cluster CA from their service
//! account volume. The server makes its own CA and serving certificate on
//! first start (kept in the data directory when there is one) and serves TLS
//! on the same port as plain HTTP, telling them apart by the first byte.
//! Clients may present a certificate signed by the cluster's client CA
//! ([`ClientCa`], shared across HA frontends); its CN is the user, its O entries the
//! groups, and a single subject UID `1.3.6.1.4.1.57683.2` is `user.uid`.
//! Presenting none is fine at the TLS level (bearer tokens,
//! anonymous requests); `authn` decides what the request may do.
//!
//! rustls sends its whole first flight (ServerHello, Certificate,
//! ServerKeyExchange, ServerHelloDone) in a single TLS record. That is valid,
//! but busybox's built-in TLS client (`wget` in busybox images, common in
//! init containers and probes) expects one handshake message per record and
//! stalls. [`OneMessagePerRecord`] re-frames the plaintext handshake records
//! the server writes, which every client accepts; versions, cipher suites and
//! keys are rustls's defaults.

use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll, ready};

use anyhow::{Context, Result};
use base64::Engine;
use rcgen::{BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, pem::PemObject};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

pub(crate) mod client_ca_rotation;

/// Names the serving certificate is valid for.
const SERVER_NAMES: &[&str] = &[
    "localhost",
    "kubernetes",
    "kubernetes.default",
    "kubernetes.default.svc",
    "kubernetes.default.svc.cluster.local",
    "host.docker.internal",
    "127.0.0.1",
    "::1",
    "10.43.0.1",
];

#[derive(Serialize, Deserialize)]
struct Stored {
    ca_pem: String,
    ca_der: String,
    cert_der: String,
    key_der: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_ca_seed: Option<String>,
    /// The CA's key, to issue the serving certificate again when
    /// `--tls-san` changes. Files written before that flag lack it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ca_key_der: Option<String>,
    /// The `--tls-san` names the serving certificate holds (normalized).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    extra_names: Vec<String>,
}

/// One `--tls-san` value: an IP address or a DNS name (`*.` allowed as the
/// first label), lowercased.
pub fn parse_san(s: &str) -> Result<String> {
    let s = s.trim().trim_end_matches('.').to_ascii_lowercase();
    if let Ok(ip) = s.parse::<std::net::IpAddr>() {
        return Ok(ip.to_string());
    }
    let labels: Vec<&str> = s.split('.').collect();
    let valid = !s.is_empty()
        && s.len() <= 253
        && labels.iter().enumerate().all(|(i, l)| {
            (i == 0 && *l == "*" && labels.len() > 2)
                || (!l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        });
    anyhow::ensure!(valid, "{s:?} is neither an IP address nor a DNS name");
    Ok(s)
}

/// `names` parsed, sorted, without duplicates and built-in names.
fn extra_names(names: &[String]) -> Result<Vec<String>> {
    let mut out = names.iter().map(|n| parse_san(n)).collect::<Result<Vec<_>>>()?;
    out.retain(|n| !SERVER_NAMES.contains(&n.as_str()));
    out.sort();
    out.dedup();
    Ok(out)
}

pub struct ServerTls {
    config: Arc<rustls::ServerConfig>,
    /// Signs client certificates (the admin kubeconfig's).
    client_ca: ClientCa,
    client_ca_overlap: Option<Vec<u8>>,
    metrics_proxy_ca: String,
    legacy_proxy_ca: String,
    metrics_proxy_cert: CertificateDer<'static>,
    metrics_proxy_key: PrivateKeyDer<'static>,
    /// The same, with X25519MLKEM768 and X25519 as the only key exchange
    /// groups (see `accept`).
    x25519: Arc<rustls::ServerConfig>,
    /// For Raft connections between servers (ALPN [`RAFT_ALPN`]).
    raft: Arc<rustls::ServerConfig>,
    ca_pem: String,
}

/// The ALPN protocol of HA servers' Raft connections (their own listener).
pub const RAFT_ALPN: &[u8] = b"litek8s-raft";

fn offers_peer_protocol(hello: &rustls::server::ClientHello<'_>) -> bool {
    hello.alpn().is_some_and(|mut protocols| protocols.any(|protocol| protocol == super::ha::peer_tls::ALPN))
}

pub(crate) fn stored_ca(data_dir: &Path) -> Result<String> {
    let stored: Stored = serde_json::from_slice(&super::server::read_private(&data_dir.join("tls.json"))?)?;
    Ok(stored.ca_pem)
}

impl ServerTls {
    /// The serving certificate from `<data_dir>/tls.json` (created if
    /// missing), the human client CA, and the front-proxy certificate.
    pub fn load_or_create(data_dir: Option<&Path>, signer: &super::sa_token::TokenSigner) -> Result<Self> {
        Self::load_with_sans(data_dir, signer, &[], false)
    }

    pub(super) fn load_with_sans(data_dir: Option<&Path>, signer: &super::sa_token::TokenSigner, tls_sans: &[String], shared_identity: bool) -> Result<Self> {
        let extra_names = extra_names(tls_sans)?;
        if let Some(dir) = data_dir {
            std::fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
        }
        let path = data_dir.map(|d| d.join("tls.json"));
        let existing: Option<Stored> = match path.as_ref().filter(|p| p.exists()) {
            Some(p) => Some(serde_json::from_slice(&super::server::read_private(p)?)
                .with_context(|| format!("failed to read {}", p.display()))?),
            None => None,
        };
        // Certificates from before the authority key identifier was added are
        // rejected by strict verifiers (Python 3.13's ssl): make new ones.
        let previous_client_seed = existing.as_ref().map(|stored| stored.client_ca_seed.clone());
        let existing = match existing {
            Some(stored) => {
                let cert = base64::engine::general_purpose::STANDARD.decode(&stored.cert_der)
                    .context("invalid stored serving certificate")?;
                // Only migrate an otherwise valid legacy certificate.
                rustls::server::ParsedCertificate::try_from(&CertificateDer::from(cert.as_slice()))
                    .map_err(|err| anyhow::anyhow!("invalid stored serving certificate: {err}"))?;
                has_authority_key_identifier(&cert).then_some(stored)
            }
            None => None,
        };
        let fresh = match &existing {
            Some(s) if s.extra_names == extra_names => None,
            Some(s) if s.ca_key_der.is_none() => {
                eprintln!(
                    "apiserver: --tls-san not applied: this cluster's CA was made by an earlier litek8s that did not keep its key, \
                     so its serving certificate cannot be issued again (it keeps the names {:?})",
                    s.extra_names
                );
                None
            }
            Some(s) => Some(reissue(s, &extra_names)?),
            None => Some(generate(&extra_names)?),
        };
        let stored = match (fresh, existing) {
            (Some(mut fresh), _) => {
                if let Some(seed) = previous_client_seed {
                    fresh.client_ca_seed = seed;
                }
                // Multi-server etcd verifies the exact shared identity on
                // restart. Keep this frontend's extra names in memory only.
                if !shared_identity && let Some(p) = &path {
                    super::server::write_private(p, &serde_json::to_vec(&fresh)?)?;
                }
                fresh
            }
            (None, Some(s)) => s,
            (None, None) => unreachable!("a missing certificate is always generated"),
        };
        let tls = Self::from_stored(stored, data_dir, signer)?;
        if let Some(dir) = data_dir {
            tls.client_ca.write_files(dir)?;
        }
        Ok(tls)
    }

    pub(super) fn generate_identity() -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&generate(&[])?)?)
    }

    pub(super) fn from_identity(identity: &[u8], signer: &super::sa_token::TokenSigner) -> Result<Self> {
        let stored: Stored = serde_json::from_slice(identity)?;
        let cert = base64::engine::general_purpose::STANDARD.decode(&stored.cert_der)?;
        anyhow::ensure!(has_authority_key_identifier(&cert), "the existing serving certificate needs upgrading before enabling multi-server etcd");
        Self::from_stored(stored, None, signer)
    }

    pub(super) fn validate_bootstrap_identity(identity: &[u8], pinned_ca: &str) -> Result<()> {
        use rustls::client::danger::ServerCertVerifier;
        use rustls::pki_types::{ServerName, UnixTime};

        let stored: Stored = serde_json::from_slice(identity)?;
        anyhow::ensure!(stored.ca_pem == pinned_ca, "the returned serving identity uses a different API CA");
        let b64 = base64::engine::general_purpose::STANDARD;
        let ca = CertificateDer::from(b64.decode(&stored.ca_der)?);
        anyhow::ensure!(ca == CertificateDer::from_pem_slice(pinned_ca.as_bytes())?, "the returned API CA encodings disagree");
        let cert = CertificateDer::from(b64.decode(&stored.cert_der)?);
        let key = PrivatePkcs8KeyDer::from(b64.decode(&stored.key_der)?);
        let mut roots = rustls::RootCertStore::empty();
        roots.add(ca.clone())?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build()?;
        verifier.verify_server_cert(&cert, &[], &ServerName::try_from(super::join::SERVER_NAME)?, &[], UnixTime::now())?;
        rustls::ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions()?
            .with_no_client_auth().with_single_cert(vec![cert, ca], key.into())?;
        Ok(())
    }

    fn from_stored(stored: Stored, data_dir: Option<&Path>, signer: &super::sa_token::TokenSigner) -> Result<Self> {
        let b64 = base64::engine::general_purpose::STANDARD;
        let cert = CertificateDer::from(b64.decode(&stored.cert_der)?);
        let ca = CertificateDer::from(b64.decode(&stored.ca_der)?);
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(b64.decode(&stored.key_der)?));
        let human = client_ca_rotation::State::load(data_dir, &stored, signer)?;
        let client_ca = human.active()?;
        let client_ca_overlap = human.overlap_certificate()?;
        let proxy_ca = ClientCa::derive_named(
            signer.seed("aggregation-front-proxy-ca"),
            "litek8s-aggregation-proxy-ca",
        )?;
        // Recognize the earlier managed bundle so upgrades can replace it.
        let legacy_seed = aws_lc_rs::hmac::sign(
            &aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, &signer.seed("client-ca")),
            b"litek8s metrics front proxy CA",
        );
        let legacy_proxy_ca = ClientCa::derive_named(
            legacy_seed.as_ref().try_into().expect("SHA-256 length"),
            "litek8s-metrics-proxy-ca",
        )?.cert_pem();
        let (proxy_cert, proxy_key) = proxy_ca.issue(METRICS_PROXY_USER, None)?;
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from(client_ca.cert_der.clone()))?;
        if let Some(cert) = &client_ca_overlap {
            roots.add(CertificateDer::from(cert.clone()))?;
        }
        let roots = Arc::new(roots);
        let build = |provider: rustls::crypto::CryptoProvider| -> Result<Arc<rustls::ServerConfig>> {
            let provider = Arc::new(provider);
            let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(roots.clone(), provider.clone())
                .allow_unauthenticated()
                .build()?;
            let mut config = rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()?
                .with_client_cert_verifier(verifier)
                .with_single_cert(vec![cert.clone(), ca.clone()], key.clone_key())?;
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            Ok(Arc::new(config))
        };
        let mut x25519 = rustls::crypto::aws_lc_rs::default_provider();
        x25519.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768, rustls::crypto::aws_lc_rs::kx_group::X25519];
        let config = build(rustls::crypto::aws_lc_rs::default_provider())?;
        let mut raft = (*config).clone();
        raft.alpn_protocols = vec![RAFT_ALPN.to_vec()];
        Ok(Self {
            config,
            client_ca,
            client_ca_overlap,
            metrics_proxy_ca: proxy_ca.cert_pem(),
            legacy_proxy_ca,
            metrics_proxy_cert: CertificateDer::from_pem_slice(proxy_cert.as_bytes())?,
            metrics_proxy_key: PrivateKeyDer::from_pem_slice(proxy_key.as_bytes())?,
            x25519: build(x25519)?,
            raft: Arc::new(raft),
            ca_pem: stored.ca_pem,
        })
    }

    /// Accept a TLS connection. rustls takes the key exchange group the
    /// client lists first; busybox's client lists P-256 first, and its
    /// x86_64 P-256 code sends invalid key shares (rustls: InvalidKeyShare,
    /// the client sees alert 47). So a client that offers X25519 gets X25519,
    /// as many servers prefer anyway, or the post-quantum hybrid
    /// X25519MLKEM768 when it lists that first (Go 1.24+, so kubectl,
    /// client-go); others get the default groups, the hybrid among them.
    pub async fn accept<IO>(&self, io: IO) -> std::io::Result<tokio_rustls::server::TlsStream<IO>>
    where
        IO: AsyncRead + AsyncWrite + Unpin,
    {
        self.accept_api(io, None).await
    }

    pub(super) async fn accept_api<IO>(&self, io: IO, peer: Option<&super::ha::peer_tls::PeerTls>) -> std::io::Result<tokio_rustls::server::TlsStream<IO>>
    where
        IO: AsyncRead + AsyncWrite + Unpin,
    {
        let start = tokio_rustls::LazyConfigAcceptor::new(rustls::server::Acceptor::default(), io).await?;
        if let Some(peer) = peer && offers_peer_protocol(&start.client_hello()) {
            return start.into_stream(peer.server.clone()).await;
        }
        let offers_x25519 = start
            .client_hello()
            .named_groups()
            .is_some_and(|groups| groups.contains(&rustls::NamedGroup::X25519));
        let config = if offers_x25519 { self.x25519.clone() } else { self.config.clone() };
        start.into_stream(config).await
    }

    /// The cluster CA, as published in every namespace's `kube-root-ca.crt`.
    /// Accept a Raft connection (ALPN [`RAFT_ALPN`]).
    pub async fn accept_raft<IO>(&self, io: IO) -> std::io::Result<tokio_rustls::server::TlsStream<IO>>
    where
        IO: AsyncRead + AsyncWrite + Unpin,
    {
        tokio_rustls::TlsAcceptor::from(self.raft.clone()).accept(io).await
    }

    pub(super) async fn accept_peer_raft<IO>(&self, io: IO, peer: Option<&super::ha::peer_tls::PeerTls>) -> std::io::Result<tokio_rustls::server::TlsStream<IO>>
    where
        IO: AsyncRead + AsyncWrite + Unpin,
    {
        let Some(peer) = peer else { return self.accept_raft(io).await };
        let start = tokio_rustls::LazyConfigAcceptor::new(rustls::server::Acceptor::default(), io).await?;
        let config = if offers_peer_protocol(&start.client_hello()) { peer.server.clone() } else { self.raft.clone() };
        start.into_stream(config).await
    }

    pub fn ca_pem(&self) -> &str {
        &self.ca_pem
    }

    pub(crate) fn metrics_proxy_ca(&self) -> &str {
        &self.metrics_proxy_ca
    }

    pub(crate) fn legacy_proxy_ca(&self) -> &str {
        &self.legacy_proxy_ca
    }

    pub(crate) fn metrics_proxy_identity(&self) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        (self.metrics_proxy_cert.clone(), self.metrics_proxy_key.clone_key())
    }

    pub fn client_ca(&self) -> &ClientCa {
        &self.client_ca
    }

    pub(super) fn read_client_trust(path: &Path) -> Result<rustls::RootCertStore> {
        let read = || -> Result<rustls::RootCertStore> {
            let mut roots = rustls::RootCertStore::empty();
            for certificate in CertificateDer::pem_file_iter(path)? {
                let certificate = certificate?;
                anyhow::ensure!(client_ca_constraints(&certificate).is_some(),
                    "every certificate needs CA basic constraints and must permit certificate signing if it specifies key usage");
                roots.add(certificate)?;
            }
            anyhow::ensure!(!roots.is_empty(), "expected at least one PEM CA certificate");
            Ok(roots)
        };
        read().with_context(|| format!("invalid additional client CA bundle {}", path.display()))
    }

    /// Install externally managed trust for Kubernetes clients on the API listener.
    /// The Raft listener keeps its own verifier and the built-in local recovery CA stays trusted.
    pub(super) fn add_client_trust(&mut self, mut roots: rustls::RootCertStore) -> Result<()> {
        roots.add(CertificateDer::from(self.client_ca.cert_der.clone()))?;
        if let Some(cert) = &self.client_ca_overlap {
            roots.add(CertificateDer::from(cert.clone()))?;
        }
        let roots = Arc::new(roots);
        for prior in [&mut self.config, &mut self.x25519] {
            let provider = prior.crypto_provider().clone();
            let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(roots.clone(), provider.clone())
                .allow_unauthenticated().build()?;
            let mut config = rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()?
                .with_client_cert_verifier(verifier)
                .with_cert_resolver(prior.cert_resolver.clone());
            config.alpn_protocols = prior.alpn_protocols.clone();
            *prior = Arc::new(config);
        }
        Ok(())
    }

    /// A kubeconfig for `server` as a routine administrator.
    /// with a client certificate. `tls_server_name` when `server`'s host is
    /// not one the serving certificate names.
    pub fn admin_kubeconfig(&self, server: &str, tls_server_name: Option<&str>) -> Result<String> {
        self.operator_kubeconfig(server, tls_server_name, false)
    }

    fn operator_kubeconfig(&self, server: &str, tls_server_name: Option<&str>, recovery: bool) -> Result<String> {
        let group = if recovery { crate::kube::rbac::MASTERS } else { ADMIN_GROUP };
        let (cert, key) = self.client_ca.issue_client(
            ADMIN_USER, Some(group), None, if recovery { 3_600 } else { 7 * 86_400 },
        )?;
        let b64 = base64::engine::general_purpose::STANDARD;
        let name_line = tls_server_name.map(|n| format!("    tls-server-name: {n}\n")).unwrap_or_default();
        Ok(format!(
            "apiVersion: v1\nkind: Config\nclusters:\n- name: litek8s\n  cluster:\n    server: {server}\n    certificate-authority-data: {}\n{name_line}\
             contexts:\n- name: litek8s\n  context:\n    cluster: litek8s\n    user: litek8s\n\
             current-context: litek8s\nusers:\n- name: litek8s\n  user:\n    client-certificate-data: {}\n    client-key-data: {}\n",
            b64.encode(&self.ca_pem),
            b64.encode(cert),
            b64.encode(key),
        ))
    }
}

/// Mint a fresh operator credential using local access to the server's
/// persisted identity. Recovery uses a one-hour system:masters identity.
pub(crate) fn renew_kubeconfig(data: &Path, output: &Path, server: &str, recovery: bool) -> Result<()> {
    let uri: hyper::Uri = server.parse().context("invalid HTTPS server URL")?;
    anyhow::ensure!(uri.scheme_str() == Some("https") && uri.authority().is_some_and(|authority| !authority.as_str().contains('@'))
        && uri.query().is_none(), "use a verified HTTPS server URL");
    let stored: Stored = serde_json::from_slice(&super::server::read_private(&data.join("tls.json"))?)?;
    let signer = super::sa_token::TokenSigner::from_key(&super::server::read_private(&data.join("sa.key"))?)?;
    let tls = ServerTls::from_stored(stored, Some(data), &signer)?;
    if let Some(parent) = output.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let yaml = tls.operator_kubeconfig(server, Some(super::join::SERVER_NAME), recovery)?;
    super::server::write_private(output, yaml.as_bytes())
}

/// The user of the admin kubeconfig.
pub const ADMIN_USER: &str = "system:admin";
pub(super) const ADMIN_GROUP: &str = "system:litek8s:administrators";
pub(crate) const METRICS_PROXY_USER: &str = "front-proxy-client";

/// The CA that signs client certificates (kube-apiserver's
/// `--client-ca-file`). Its Ed25519 key and certificate are deterministic
/// across servers with the same seed. The human CA is also exported to
/// `<data dir>/client-ca.{crt,key}`.
pub struct ClientCa {
    issuer: rcgen::Certificate,
    key: KeyPair,
    cert_der: Vec<u8>,
}

impl ClientCa {
    pub fn derive(seed: [u8; 32]) -> Result<Self> {
        Self::derive_named(seed, "litek8s-client-ca")
    }

    pub(super) fn derive_named(seed: [u8; 32], name: &str) -> Result<Self> {
        // PKCS#8 v1 of an Ed25519 key is a fixed prefix and the seed.
        let mut pkcs8 = hex_bytes("302e020100300506032b657004220420");
        pkcs8.extend_from_slice(&seed);
        let key = KeyPair::from_pkcs8_der_and_sign_algo(&PrivatePkcs8KeyDer::from(pkcs8), &rcgen::PKCS_ED25519)?;
        let mut params = CertificateParams::new(Vec::<String>::new())?;
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.distinguished_name.push(DnType::CommonName, name);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign, KeyUsagePurpose::DigitalSignature];
        params.not_before = rcgen::date_time_ymd(2025, 1, 1);
        params.not_after = rcgen::date_time_ymd(2125, 1, 1);
        params.serial_number = Some(rcgen::SerialNumber::from(1u64));
        let issuer = params.self_signed(&key)?;
        let cert_der = issuer.der().to_vec();
        Ok(Self { issuer, key, cert_der })
    }

    pub fn cert_pem(&self) -> String {
        self.issuer.pem()
    }

    /// A client certificate and its key (PEM) for `user` in `group`, valid
    /// for ten years. (rcgen writes one entry per attribute type, so one
    /// group; certificates made elsewhere may name several.)
    pub fn issue(&self, user: &str, group: Option<&str>) -> Result<(String, String)> {
        self.issue_with_uid(user, group, None)
    }

    /// [`issue`] plus the Kubernetes v1.33.13 certificate UID attribute.
    pub fn issue_with_uid(&self, user: &str, group: Option<&str>, uid: Option<&str>) -> Result<(String, String)> {
        self.issue_client(user, group, uid, 3_650 * 86_400)
    }

    fn issue_client(&self, user: &str, group: Option<&str>, uid: Option<&str>, lifetime: i64) -> Result<(String, String)> {
        let key = KeyPair::generate()?;
        let cert = self.sign_client(&key, user, group, uid, lifetime, true)?;
        Ok((cert, key.serialize_pem()))
    }

    pub(super) fn sign_client_request(&self, der: &[u8], lifetime: i64, encipherment: bool) -> Result<Option<String>> {
        let Some((user, key)) = super::x509::client_request(der) else { return Ok(None) };
        self.sign_client(&key, user, None, None, lifetime, encipherment).map(Some)
    }

    fn sign_client(
        &self, key: &impl rcgen::PublicKeyData, user: &str, group: Option<&str>, uid: Option<&str>,
        lifetime: i64, encipherment: bool,
    ) -> Result<String> {
        let mut params = CertificateParams::new(Vec::<String>::new())?;
        params.distinguished_name.push(DnType::CommonName, user);
        if let Some(g) = group {
            params.distinguished_name.push(DnType::OrganizationName, g);
        }
        if let Some(uid) = uid {
            params.distinguished_name.push(DnType::from_oid(&[1, 3, 6, 1, 4, 1, 57683, 2]), uid);
        }
        params.use_authority_key_identifier_extension = true;
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        if encipherment {
            params.key_usages.push(KeyUsagePurpose::KeyEncipherment);
        }
        let now = chrono::Utc::now().timestamp();
        params.not_before = time::OffsetDateTime::from_unix_timestamp(now - 60)?;
        params.not_after = time::OffsetDateTime::from_unix_timestamp(now + lifetime)?;
        Ok(params.signed_by(key, &self.issuer, &self.key)?.pem())
    }

    pub(super) fn issue_kubelet(&self, node: &str, ips: &[std::net::IpAddr]) -> Result<(String, String)> {
        let key = KeyPair::generate()?;
        let mut params = CertificateParams::new(Vec::<String>::new())?;
        params.subject_alt_names.extend(ips.iter().copied().map(rcgen::SanType::IpAddress));
        if node.parse::<std::net::IpAddr>().is_err() {
            params.subject_alt_names.push(rcgen::SanType::DnsName(node.try_into()?));
        }
        anyhow::ensure!(!params.subject_alt_names.is_empty(), "the kubelet has no verified serving name");
        params.distinguished_name.push(DnType::CommonName, node);
        params.use_authority_key_identifier_extension = true;
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        let now = chrono::Utc::now().timestamp();
        params.not_before = time::OffsetDateTime::from_unix_timestamp(now - 60)?;
        params.not_after = time::OffsetDateTime::from_unix_timestamp(now + 3_600)?;
        let cert = params.signed_by(&key, &self.issuer, &self.key)?;
        Ok((cert.pem(), key.serialize_pem()))
    }

    /// `client-ca.crt` and `client-ca.key` (0600) in `dir`.
    fn write_files(&self, dir: &Path) -> Result<()> {
        let crt = dir.join("client-ca.crt");
        let key = dir.join("client-ca.key");
        let pem = self.cert_pem();
        if std::fs::read_to_string(&crt).ok().as_deref() != Some(pem.as_str()) {
            std::fs::write(&crt, &pem).with_context(|| format!("failed to write {}", crt.display()))?;
        }
        let key_pem = self.key.serialize_pem();
        match super::server::read_private(&key) {
            Ok(current) if current == key_pem.as_bytes() => {}
            Ok(_) => super::server::write_private(&key, key_pem.as_bytes())?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                super::server::write_private(&key, key_pem.as_bytes())?;
            }
            Err(err) => return Err(err).with_context(|| format!("read {}", key.display())),
        }
        Ok(())
    }
}

fn hex_bytes(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap_or_default()).collect()
}

/// Subject UID OID read by Kubernetes v1.33.13 (`AllowParsingUserUIDFromCertAuth` defaults on).
const KUBE_UID_OID: &str = "1.3.6.1.4.1.57683.2";

/// The user (CN), groups (O), and certificate UID a client certificate names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertificateIdentity {
    pub user: String,
    pub groups: Vec<String>,
    pub uid: String,
}

/// The user (CN), groups (O), and certificate UID a client certificate names.
///
/// `Ok(None)` when the certificate has no common name: stock
/// `CommonNameUserConversion` returns before it looks at the UID. `Err` when
/// a common name is present and the UID attribute is empty, not a string, or
/// repeated. DER is walked by hand (TBSCertificate → subject Name); rustls
/// already verified the chain.
pub fn certificate_identity(der: &[u8]) -> Result<Option<CertificateIdentity>, &'static str> {
    let Some(subject) = read_subject(der) else {
        return Ok(None);
    };
    let Some(user) = subject.user.filter(|user| !user.is_empty()) else {
        return Ok(None);
    };
    let uid = match subject.uids.as_slice() {
        [] => String::new(),
        [Ok(uid)] if !uid.is_empty() => uid.clone(),
        [Ok(_)] => return Err("UID cannot be an empty string"),
        [Err(())] => return Err("unable to parse UID into a string"),
        _ => return Err("expected 1 UID, but found multiple"),
    };
    Ok(Some(CertificateIdentity { user, groups: subject.groups, uid }))
}

/// The user (CN) and groups (O) a client certificate names.
pub fn certificate_subject(der: &[u8]) -> Option<(String, Vec<String>)> {
    match certificate_identity(der) {
        Ok(Some(identity)) => Some((identity.user, identity.groups)),
        _ => None,
    }
}

struct SubjectAttributes {
    user: Option<String>,
    groups: Vec<String>,
    /// `Ok` is a directory string. `Err` is a UID value that is not one.
    uids: Vec<Result<String, ()>>,
}

// (tag, content, rest)
fn tlv(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let tag = *b.first()?;
    let first = *b.get(1)? as usize;
    let (len, head) = if first < 0x80 {
        (first, 2)
    } else {
        let n = first & 0x7f;
        if n == 0 || n > 4 {
            return None;
        }
        let mut len = 0usize;
        for i in 0..n {
            len = (len << 8) | *b.get(2 + i)? as usize;
        }
        (len, 2 + n)
    };
    let end = head.checked_add(len)?;
    Some((tag, b.get(head..end)?, b.get(end..)?))
}

/// TLS trust anchors bypass normal issuer certificate checks. Enforce the
/// CA extensions so a client leaf pasted into a PEM bundle gains no trust.
fn client_ca_constraints(der: &[u8]) -> Option<()> {
    let (0x30, certificate, []) = tlv(der)? else { return None };
    let (0x30, tbs, _) = tlv(certificate)? else { return None };
    let (0xa0, [0x02, 0x01, 0x02], mut fields) = tlv(tbs)? else { return None };
    for _ in 0..6 {
        fields = tlv(fields)?.2;
    }
    while matches!(fields.first(), Some(0x81 | 0x82)) {
        fields = tlv(fields)?.2;
    }
    let (0xa3, extensions, []) = tlv(fields)? else { return None };
    let (0x30, mut extensions, []) = tlv(extensions)? else { return None };
    let mut signed_ca = false;
    let mut key_usage = false;
    while !extensions.is_empty() {
        let (0x30, extension, rest) = tlv(extensions)? else { return None };
        extensions = rest;
        let (0x06, oid, mut value) = tlv(extension)? else { return None };
        if value.first() == Some(&0x01) {
            value = tlv(value)?.2;
        }
        let (0x04, value, []) = tlv(value)? else { return None };
        match oid {
            [0x55, 0x1d, 0x13] if !signed_ca => {
                let (0x30, constraints, []) = tlv(value)? else { return None };
                let (0x01, [0xff], path_len) = tlv(constraints)? else { return None };
                if !path_len.is_empty() {
                    let (0x02, [first, ..], []) = tlv(path_len)? else { return None };
                    if first & 0x80 != 0 { return None; }
                }
                signed_ca = true;
            }
            [0x55, 0x1d, 0x0f] if !key_usage => {
                let (0x03, [unused @ 0..=7, usage @ ..], []) = tlv(value)? else { return None };
                if usage.first()? & 0x04 == 0 || usage.last()? & ((1u8 << unused) - 1) != 0 { return None; }
                key_usage = true;
            }
            [0x55, 0x1d, 0x13 | 0x0f] => return None,
            _ => {}
        }
    }
    signed_ca.then_some(())
}

fn read_subject(der: &[u8]) -> Option<SubjectAttributes> {
    let (_, cert, _) = tlv(der)?;
    let (_, mut tbs, _) = tlv(cert)?;
    // [0] version (optional), serial, signature algorithm, issuer, validity, subject
    if tbs.first() == Some(&0xa0) {
        tbs = tlv(tbs)?.2;
    }
    for _ in 0..4 {
        tbs = tlv(tbs)?.2;
    }
    let (_, mut name, _) = tlv(tbs)?;
    const CN: &[u8] = &[0x55, 0x04, 0x03];
    const O: &[u8] = &[0x55, 0x04, 0x0a];
    let mut subject = SubjectAttributes { user: None, groups: Vec::new(), uids: Vec::new() };
    while !name.is_empty() {
        let (_, mut rdn, rest) = tlv(name)?;
        name = rest;
        while !rdn.is_empty() {
            let (_, attr, rest) = tlv(rdn)?;
            rdn = rest;
            let (_, oid, value) = tlv(attr)?;
            let (tag, value, _) = tlv(value)?;
            let text = String::from_utf8_lossy(value).to_string();
            if oid == CN {
                subject.user = Some(text);
            } else if oid == O {
                subject.groups.push(text);
            } else if oid_text(oid) == KUBE_UID_OID {
                subject.uids.push(directory_string(tag, value).ok_or(()));
            }
        }
    }
    Some(subject)
}

/// End of validity for a verified leaf certificate.
pub(super) fn certificate_expiry(der: &[u8]) -> Option<i64> {
    let (0x30, certificate, []) = tlv(der)? else { return None };
    let (0x30, mut fields, _) = tlv(certificate)? else { return None };
    if fields.first() == Some(&0xa0) {
        fields = tlv(fields)?.2;
    }
    for _ in 0..3 {
        fields = tlv(fields)?.2;
    }
    let (0x30, validity, _) = tlv(fields)? else { return None };
    let (_, _, after) = tlv(validity)?;
    let (tag, value, []) = tlv(after)? else { return None };
    let value = std::str::from_utf8(value).ok()?;
    let date = match (tag, value.len()) {
        (0x17, 13) => {
            let year: u32 = value.get(..2)?.parse().ok()?;
            let century = if year < 50 { "20" } else { "19" };
            format!("{century}{value}")
        }
        (0x18, 15) => value.to_owned(),
        _ => return None,
    };
    Some(chrono::NaiveDateTime::parse_from_str(&date, "%Y%m%d%H%M%SZ").ok()?.and_utc().timestamp())
}

fn directory_string(tag: u8, value: &[u8]) -> Option<String> {
    // Go 1.25.11 `parseASN1String`. A value outside the string's repertoire
    // is not a UID string, so a later authenticator can still run.
    match tag {
        // UTF8String.
        0x0c => String::from_utf8(value.to_vec()).ok(),
        // NumericString.
        0x12 => value
            .iter()
            .all(|byte| byte.is_ascii_digit() || *byte == b' ')
            .then(|| String::from_utf8(value.to_vec()).unwrap()),
        // PrintableString.
        0x13 => value
            .iter()
            .all(|byte| is_printable(*byte))
            .then(|| String::from_utf8(value.to_vec()).unwrap()),
        // T61String / TeletexString. Decoded as Latin-1.
        0x14 => Some(value.iter().copied().map(char::from).collect()),
        // IA5String. ASCII only; a byte above 127 is not a UID string.
        0x16 => value
            .iter()
            .all(|byte| *byte <= 127)
            .then(|| String::from_utf8(value.to_vec()).unwrap()),
        // BMPString. One trailing NUL is stripped before the empty-UID check.
        0x1e => decode_bmp_string(value),
        _ => None,
    }
}

/// Go 1.25.11 `isPrintable`, including the extra `*` and `&` it allows.
fn is_printable(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || (b'\''..=b')').contains(&byte)
        || (b'+'..=b'/').contains(&byte)
        || matches!(byte, b' ' | b':' | b'=' | b'?' | b'*' | b'&')
}

fn decode_bmp_string(mut value: &[u8]) -> Option<String> {
    if !value.len().is_multiple_of(2) {
        return None;
    }
    if value.len() >= 2 && value[value.len() - 2] == 0 && value[value.len() - 1] == 0 {
        value = &value[..value.len() - 2];
    }
    let mut units = Vec::with_capacity(value.len() / 2);
    let mut rest = value;
    while !rest.is_empty() {
        let point = u16::from_be_bytes([rest[0], rest[1]]);
        // Noncharacters and UTF-16 surrogates. Go rejects these before decoding,
        // so a surrogate pair does not become one character.
        if point == 0xfffe
            || point == 0xffff
            || (0xfdd0..=0xfdef).contains(&point)
            || (0xd800..=0xdfff).contains(&point)
        {
            return None;
        }
        units.push(point);
        rest = &rest[2..];
    }
    String::from_utf16(&units).ok()
}

fn oid_text(bytes: &[u8]) -> String {
    let mut parts = Vec::new();
    let mut acc: u64 = 0;
    for &b in bytes {
        acc = (acc << 7) | (b & 0x7f) as u64;
        if b & 0x80 == 0 {
            if parts.is_empty() {
                let (a, b) = if acc < 40 { (0, acc) } else if acc < 80 { (1, acc - 40) } else { (2, acc - 80) };
                parts.push(a);
                parts.push(b);
            } else {
                parts.push(acc);
            }
            acc = 0;
        }
    }
    parts.iter().map(u64::to_string).collect::<Vec<_>>().join(".")
}

/// The cluster CA's certificate parameters. Issuing with them again over the
/// same key gives the issuer name and key identifier of the original, so
/// [`reissue`] needs only the key.
fn ca_params() -> Result<CertificateParams> {
    let mut ca_params = CertificateParams::new(Vec::<String>::new())?;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.distinguished_name.push(DnType::CommonName, "litek8s-ca");
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign, KeyUsagePurpose::DigitalSignature];
    ca_params.not_before = rcgen::date_time_ymd(2025, 1, 1);
    ca_params.not_after = rcgen::date_time_ymd(2125, 1, 1);
    Ok(ca_params)
}

fn generate(extra_names: &[String]) -> Result<Stored> {
    let ca_key = KeyPair::generate()?;
    let ca = ca_params()?.self_signed(&ca_key)?;
    let b64 = base64::engine::general_purpose::STANDARD;
    serving(ca.pem(), b64.encode(ca.der()), &ca, &ca_key, extra_names)
}

/// `stored` with a new serving certificate for `extra_names`, from the same CA.
fn reissue(stored: &Stored, extra_names: &[String]) -> Result<Stored> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let der = b64.decode(stored.ca_key_der.as_deref().context("no CA key")?)?;
    let ca_key = KeyPair::try_from(der.as_slice()).context("reading the CA key")?;
    let ca = ca_params()?.self_signed(&ca_key)?;
    serving(stored.ca_pem.clone(), stored.ca_der.clone(), &ca, &ca_key, extra_names)
}

fn serving(ca_pem: String, ca_der: String, ca: &rcgen::Certificate, ca_key: &KeyPair, extra_names: &[String]) -> Result<Stored> {
    let mut names: Vec<String> = SERVER_NAMES.iter().map(|s| s.to_string()).collect();
    if let Ok(host) = hostname() {
        names.push(host);
    }
    for name in extra_names {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    let server_key = KeyPair::generate()?;
    let mut params = CertificateParams::new(names)?;
    // Strict X.509 verification (Python 3.13's default ssl context, used by
    // e.g. the kubernetes Python client) requires it on non-root certificates.
    params.use_authority_key_identifier_extension = true;
    params.distinguished_name.push(DnType::CommonName, "kube-apiserver");
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature, KeyUsagePurpose::KeyEncipherment];
    params.not_before = rcgen::date_time_ymd(2025, 1, 1);
    params.not_after = rcgen::date_time_ymd(2125, 1, 1);
    let cert = params.signed_by(&server_key, ca, ca_key)?;

    let b64 = base64::engine::general_purpose::STANDARD;
    use aws_lc_rs::rand::SecureRandom;
    let mut client_ca_seed = [0; 32];
    aws_lc_rs::rand::SystemRandom::new().fill(&mut client_ca_seed)
        .map_err(|_| anyhow::anyhow!("generate the human client CA seed"))?;
    Ok(Stored {
        client_ca_seed: Some(b64.encode(client_ca_seed)),
        ca_pem,
        ca_der,
        cert_der: b64.encode(cert.der()),
        key_der: b64.encode(server_key.serialize_der()),
        ca_key_der: Some(b64.encode(ca_key.serialize_der())),
        extra_names: extra_names.to_vec(),
    })
}

/// Whether a DER certificate carries an authority key identifier extension
/// (OID 2.5.29.35).
fn has_authority_key_identifier(der: &[u8]) -> bool {
    der.windows(5).any(|w| w == [0x06, 0x03, 0x55, 0x1d, 0x23])
}

const CONTENT_HANDSHAKE: u8 = 22;
const RECORD_HEADER: usize = 5;

/// A server-side transport that splits each plaintext TLS handshake record
/// into one record per handshake message, until the server's first
/// ChangeCipherSpec, alert or application data record; after that bytes pass
/// through untouched. Reads are not affected.
pub struct OneMessagePerRecord<S> {
    inner: S,
    /// Bytes of an incomplete record written so far (only while splitting).
    partial: Vec<u8>,
    /// Re-framed bytes not yet written to `inner`.
    out: Vec<u8>,
    out_pos: usize,
    splitting: bool,
}

impl<S> OneMessagePerRecord<S> {
    pub fn new(inner: S) -> Self {
        Self { inner, partial: Vec::new(), out: Vec::new(), out_pos: 0, splitting: true }
    }

    /// Move every complete record in `partial` to `out`, re-framed.
    fn reframe(&mut self) {
        let mut pos = 0;
        while self.splitting && self.partial.len() - pos >= RECORD_HEADER {
            let header = &self.partial[pos..pos + RECORD_HEADER];
            let len = u16::from_be_bytes([header[3], header[4]]) as usize;
            if self.partial.len() - pos < RECORD_HEADER + len {
                break;
            }
            let record = &self.partial[pos..pos + RECORD_HEADER + len];
            if record[0] == CONTENT_HANDSHAKE {
                split_handshake_record(record, &mut self.out);
            } else {
                self.out.extend_from_slice(record);
                self.splitting = false;
            }
            pos += RECORD_HEADER + len;
        }
        if !self.splitting {
            // Whatever follows the last record we looked at is passed on as is.
            self.out.extend_from_slice(&self.partial[pos..]);
            self.partial = Vec::new();
        } else {
            self.partial.drain(..pos);
        }
    }
}

/// Append `record` to `out` as one record per handshake message. A record
/// that does not hold whole messages (a message split across records) is
/// appended unchanged.
fn split_handshake_record(record: &[u8], out: &mut Vec<u8>) {
    let body = &record[RECORD_HEADER..];
    let mut messages = Vec::new();
    let mut pos = 0;
    while body.len() - pos >= 4 {
        let len = 4 + u32::from_be_bytes([0, body[pos + 1], body[pos + 2], body[pos + 3]]) as usize;
        if body.len() - pos < len {
            break;
        }
        messages.push(&body[pos..pos + len]);
        pos += len;
    }
    if pos != body.len() || messages.len() < 2 {
        out.extend_from_slice(record);
        return;
    }
    for message in messages {
        out.extend_from_slice(&record[..3]);
        out.extend_from_slice(&(message.len() as u16).to_be_bytes());
        out.extend_from_slice(message);
    }
}

impl<S: AsyncWrite + Unpin> OneMessagePerRecord<S> {
    fn poll_drain(&mut self, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        while self.out_pos < self.out.len() {
            let n = ready!(Pin::new(&mut self.inner).poll_write(cx, &self.out[self.out_pos..]))?;
            if n == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            self.out_pos += n;
        }
        if self.splitting {
            self.out.clear();
        } else if !self.out.is_empty() {
            self.out = Vec::new();
        }
        self.out_pos = 0;
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for OneMessagePerRecord<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for OneMessagePerRecord<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        ready!(this.poll_drain(cx))?;
        if !this.splitting {
            return Pin::new(&mut this.inner).poll_write(cx, buf);
        }
        this.partial.extend_from_slice(buf);
        this.reframe();
        // The bytes are ours now; start sending them, finish in a later call.
        if let Poll::Ready(Err(e)) = this.poll_drain(cx) {
            return Poll::Ready(Err(e));
        }
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        ready!(self.poll_drain(cx))?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        ready!(self.poll_drain(cx))?;
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

fn hostname() -> Result<String> {
    let out = std::process::Command::new("hostname").output()?;
    let name = String::from_utf8(out.stdout)?.trim().to_lowercase();
    anyhow::ensure!(!name.is_empty(), "empty hostname");
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn accepted(server: &ServerTls, ca: &ClientCa) -> Result<bool> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from_pem_slice(server.ca_pem().as_bytes())?)?;
        let (cert, key) = ca.issue("jane", Some("devs"))?;
        let client = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()?.with_root_certificates(roots)
            .with_client_auth_cert(vec![CertificateDer::from_pem_slice(cert.as_bytes())?], PrivateKeyDer::from_pem_slice(key.as_bytes())?)?;
        let connector = tokio_rustls::TlsConnector::from(Arc::new(client));
        let (client_io, server_io) = tokio::io::duplex(16 * 1024);
        let (client, server) = tokio::join!(connector.connect("kubernetes.default.svc".try_into()?, client_io), server.accept(server_io));
        Ok(client.is_ok() && server.is_ok_and(|tls| tls.get_ref().1.peer_certificates().is_some()))
    }

    #[tokio::test]
    async fn trusts_both_client_cas_during_rotation() -> Result<()> {
        let signer = crate::kube::sa_token::TokenSigner::load_or_create(None)?;
        let mut server = ServerTls::load_or_create(None, &signer)?;
        let old = ClientCa::derive([5; 32])?;
        let next = ClientCa::derive([6; 32])?;
        let bundle = tempfile::NamedTempFile::new()?;
        std::fs::write(bundle.path(), format!("{}{}", old.cert_pem(), next.cert_pem()))?;
        server.add_client_trust(ServerTls::read_client_trust(bundle.path())?)?;


        assert!(accepted(&server, &old).await?);
        assert!(accepted(&server, &next).await?);
        assert!(accepted(&server, server.client_ca()).await?);
        std::fs::write(bundle.path(), next.cert_pem())?;
        server.add_client_trust(ServerTls::read_client_trust(bundle.path())?)?;
        assert!(!accepted(&server, &old).await?);
        assert!(accepted(&server, &next).await?);
        let (leaf, _) = next.issue("jane", Some("devs"))?;
        std::fs::write(bundle.path(), format!("{leaf}{}", next.cert_pem()))?;
        assert!(ServerTls::read_client_trust(bundle.path()).is_err());
        let key = KeyPair::generate()?;
        let mut cert = CertificateParams::new(Vec::<String>::new())?;
        cert.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        cert.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        std::fs::write(bundle.path(), cert.self_signed(&key)?.pem())?;
        assert!(ServerTls::read_client_trust(bundle.path()).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn rotates_the_built_in_client_ca_without_rotating_cluster_keys() -> Result<()> {
        use client_ca_rotation::{Action, Reconcile, install_bootstrap, read_record, reconcile, rotate, seed_shared};

        let directory = tempfile::tempdir()?;
        let data = directory.path();
        let bundle = data.join("rotation.json");
        let signer = crate::kube::sa_token::TokenSigner::load_or_create(Some(data))?;
        let token = signer.sign(&serde_json::json!({"sub": "system:serviceaccount:default:default"}));
        let initial = ServerTls::load_or_create(Some(data), &signer)?;
        let serving = std::fs::read(data.join("tls.json"))?;
        let original = initial.client_ca();
        rotate(data, Action::Generate(&bundle))?;
        let original_bundle = std::fs::read(&bundle)?;
        assert!(rotate(data, Action::Generate(&bundle)).is_err());
        assert_eq!(std::fs::read(&bundle)?, original_bundle);
        assert!(rotate(data, Action::Activate(&bundle)).is_err());
        assert!(rotate(data, Action::Retire(&bundle)).is_err());

        rotate(data, Action::Stage(&bundle))?;
        let staged = ServerTls::load_or_create(Some(data), &signer)?;
        assert_eq!(staged.client_ca().cert_pem(), original.cert_pem());
        let other = tempfile::tempdir()?;
        let divergent = tempfile::tempdir()?;
        for dest in [other.path(), divergent.path()] {
            for name in ["tls.json", "sa.key"] {
                std::fs::copy(data.join(name), dest.join(name))?;
            }
        }
        let other_bundle = divergent.path().join("rotation.json");
        rotate(divergent.path(), Action::Generate(&other_bundle))?;
        rotate(divergent.path(), Action::Stage(&other_bundle))?;
        rotate(divergent.path(), Action::Activate(&other_bundle))?;
        rotate(divergent.path(), Action::Retire(&other_bundle))?;
        let divergent_record = read_record(divergent.path())?.unwrap();
        let staged_record = read_record(data)?.unwrap();
        install_bootstrap(other.path(), Some(&staged_record), &serving, &signer)?;
        assert!(install_bootstrap(other.path(), Some(&divergent_record), &serving, &signer).is_err());
        assert!(matches!(reconcile(&serving, &signer, Some(&staged_record), None)?, Reconcile::Publish));
        let other_signer = crate::kube::sa_token::TokenSigner::load_or_create(None)?;
        assert!(reconcile(&serving, &other_signer, None, Some(&staged_record)).is_err());
        let mut second = ServerTls::load_or_create(Some(other.path()), &signer)?;
        let external = ClientCa::derive([31; 32])?;
        let external_bundle = data.join("external.pem");
        std::fs::write(&external_bundle, external.cert_pem())?;
        second.add_client_trust(ServerTls::read_client_trust(&external_bundle)?)?;

        rotate(data, Action::Activate(&bundle))?;
        let activated = ServerTls::load_or_create(Some(data), &signer)?;
        let next = activated.client_ca();
        assert_ne!(next.cert_pem(), original.cert_pem());
        for server in [&staged, &activated, &second] {
            assert!(accepted(server, original).await?);
            assert!(accepted(server, next).await?);
            assert_eq!(server.ca_pem(), initial.ca_pem());
            assert_eq!(server.metrics_proxy_ca(), initial.metrics_proxy_ca());
        }
        assert!(accepted(&second, &external).await?);
        let activated_record = read_record(data)?.unwrap();
        install_bootstrap(other.path(), Some(&activated_record), &serving, &signer)?;
        assert!(install_bootstrap(other.path(), Some(&staged_record), &serving, &signer).is_err());
        assert!(matches!(reconcile(&serving, &signer, Some(&activated_record), Some(&staged_record))?, Reconcile::Publish));

        rotate(data, Action::Retire(&bundle))?;
        rotate(data, Action::Retire(&bundle))?;
        assert!(rotate(data, Action::Stage(&bundle)).is_err());
        let retired_record = read_record(data)?.unwrap();
        assert!(matches!(reconcile(&serving, &signer, None, Some(&retired_record))?, Reconcile::Receive));
        assert!(matches!(reconcile(&serving, &signer, Some(&activated_record), Some(&retired_record))?, Reconcile::Receive));
        assert!(reconcile(&serving, &signer, Some(&retired_record), None).is_err());
        assert_eq!(seed_shared(data, &serving, &signer)?, Some(retired_record.clone()));
        install_bootstrap(other.path(), Some(&retired_record), &serving, &signer)?;
        let retired = ServerTls::load_or_create(Some(data), &signer)?;
        assert!(!accepted(&retired, original).await?);
        assert!(accepted(&retired, next).await?);
        assert_eq!(serving, std::fs::read(data.join("tls.json"))?);
        let after = crate::kube::sa_token::TokenSigner::load_or_create(Some(data))?;
        assert_eq!(after.verify(&token, false).unwrap()["sub"], "system:serviceaccount:default:default");

        let second_rotation = data.join("another-rotation.json");
        rotate(data, Action::Generate(&second_rotation))?;
        rotate(data, Action::Stage(&second_rotation))?;
        rotate(data, Action::Activate(&second_rotation))?;
        let later = read_record(data)?.unwrap();
        install_bootstrap(other.path(), Some(&later), &serving, &signer)?;
        assert_eq!(read_record(other.path())?, Some(later));
        Ok(())
    }

    fn record(kind: u8, body: &[u8]) -> Vec<u8> {
        let mut r = vec![kind, 3, 3];
        r.extend_from_slice(&(body.len() as u16).to_be_bytes());
        r.extend_from_slice(body);
        r
    }

    fn message(kind: u8, len: usize) -> Vec<u8> {
        let mut m = vec![kind, 0, (len >> 8) as u8, len as u8];
        m.extend(std::iter::repeat_n(kind, len));
        m
    }

    #[test]
    fn client_ca_is_deterministic_and_issues_certificates() {
        let a = ClientCa::derive([7; 32]).unwrap();
        let b = ClientCa::derive([7; 32]).unwrap();
        assert_eq!(a.cert_der, b.cert_der);
        assert_ne!(a.cert_der, ClientCa::derive([8; 32]).unwrap().cert_der);
        let (cert, _key) = a.issue("jane", Some("system:masters")).unwrap();
        use rustls::pki_types::pem::PemObject;
        let der = CertificateDer::from_pem_slice(cert.as_bytes()).unwrap();
        assert_eq!(certificate_subject(&der), Some(("jane".into(), vec!["system:masters".into()])));
        // Accepted by the verifier the server uses.
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from(b.cert_der.clone())).unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider).build().unwrap();
        verifier.verify_client_cert(&der, &[], rustls::pki_types::UnixTime::now()).unwrap();
        let other = ClientCa::derive([9; 32]).unwrap().issue("eve", Some("system:masters")).unwrap().0;
        let other = CertificateDer::from_pem_slice(other.as_bytes()).unwrap();
        assert!(verifier.verify_client_cert(&other, &[], rustls::pki_types::UnixTime::now()).is_err());
    }

    #[test]
    fn subject_with_several_organizations() {
        fn tlv(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
            let body = parts.concat();
            let mut out = vec![tag];
            if body.len() < 128 {
                out.push(body.len() as u8);
            } else {
                out.extend([0x81, body.len() as u8]);
            }
            out.extend(body);
            out
        }
        let attr = |oid: &[u8], v: &str| tlv(0x31, &[&tlv(0x30, &[&tlv(0x06, &[oid]), &tlv(0x0c, &[v.as_bytes()])])]);
        let subject = tlv(0x30, &[&attr(&[0x55, 4, 3], "jane"), &attr(&[0x55, 4, 10], "devs"), &attr(&[0x55, 4, 10], "ops")]);
        let empty = tlv(0x30, &[]);
        let tbs = tlv(0x30, &[&tlv(0xa0, &[&tlv(0x02, &[&[2]])]), &tlv(0x02, &[&[1]]), &empty, &empty, &empty, &subject]);
        let cert = tlv(0x30, &[&tbs, &empty, &tlv(0x03, &[&[0]])]);
        assert_eq!(certificate_subject(&cert), Some(("jane".into(), vec!["devs".into(), "ops".into()])));
        assert_eq!(certificate_subject(&cert[..cert.len() - 4]), None);
    }

    #[test]
    fn certificate_uid_follows_the_v133_oid() {
        let ca = ClientCa::derive([7u8; 32]).unwrap();
        let (cert_pem, _) = ca.issue_with_uid("jane", Some("devs"), Some("uid-1")).unwrap();
        let b64: String = cert_pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let der = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        assert_eq!(
            certificate_identity(&der).unwrap(),
            Some(CertificateIdentity { user: "jane".into(), groups: vec!["devs".into()], uid: "uid-1".into() })
        );
        let (plain, _) = ca.issue("jane", Some("devs")).unwrap();
        let b64: String = plain.lines().filter(|l| !l.starts_with("-----")).collect();
        let der = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        assert_eq!(
            certificate_identity(&der).unwrap(),
            Some(CertificateIdentity { user: "jane".into(), groups: vec!["devs".into()], uid: String::new() })
        );

        fn tlv(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
            let body = parts.concat();
            let mut out = vec![tag];
            if body.len() < 128 {
                out.push(body.len() as u8);
            } else {
                out.extend([0x81, body.len() as u8]);
            }
            out.extend(body);
            out
        }
        let uid_oid: &[u8] = &[0x2b, 0x06, 0x01, 0x04, 0x01, 0x83, 0xc2, 0x53, 0x02];
        let attr = |oid: &[u8], value: &[u8]| tlv(0x31, &[&tlv(0x30, &[&tlv(0x06, &[oid]), value])]);
        let utf8 = |v: &str| tlv(0x0c, &[v.as_bytes()]);
        let cn = attr(&[0x55, 0x04, 0x03], &utf8("jane"));
        let wrap = |subject: &[u8]| {
            let empty = tlv(0x30, &[]);
            let tbs = tlv(0x30, &[&tlv(0xa0, &[&tlv(0x02, &[&[2]])]), &tlv(0x02, &[&[1]]), &empty, &empty, &empty, subject]);
            tlv(0x30, &[&tbs, &empty, &tlv(0x03, &[&[0]])])
        };
        let subject = |parts: &[&[u8]]| tlv(0x30, parts);
        assert_eq!(
            certificate_identity(&wrap(&subject(&[&cn, &attr(uid_oid, &utf8(""))]))),
            Err("UID cannot be an empty string")
        );
        assert_eq!(
            certificate_identity(&wrap(&subject(&[&cn, &attr(uid_oid, &tlv(0x04, &[b"x"]))]))),
            Err("unable to parse UID into a string")
        );
        assert_eq!(
            certificate_identity(&wrap(&subject(&[&cn, &attr(uid_oid, &utf8("one")), &attr(uid_oid, &utf8("two"))]))),
            Err("expected 1 UID, but found multiple")
        );
        let (empty_pem, _) = ca.issue_with_uid("jane", None, Some("")).unwrap();
        let b64: String = empty_pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let der = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        assert_eq!(certificate_identity(&der), Err("UID cannot be an empty string"));
        // Latin-1 é (0xE9) is not UTF-8. Go accepts it as a T61String UID.
        let t61 = tlv(0x14, &[&[b'c', b'a', b'f', 0xe9]]);
        assert_eq!(
            certificate_identity(&wrap(&subject(&[&cn, &attr(uid_oid, &t61)]))).unwrap(),
            Some(CertificateIdentity { user: "jane".into(), groups: Vec::new(), uid: "café".into() })
        );
        assert_eq!(
            certificate_identity(&wrap(&subject(&[&cn, &attr(uid_oid, &tlv(0x0c, &[&[0xe9]]))]))),
            Err("unable to parse UID into a string")
        );
        // BMP trailing NUL is stripped before the empty check. A terminator
        // alone is an empty UID, not a one-character identity.
        let bmp = |units: &[u8]| tlv(0x1e, &[units]);
        assert_eq!(
            certificate_identity(&wrap(&subject(&[&cn, &attr(uid_oid, &bmp(&[0, 0]))]))),
            Err("UID cannot be an empty string")
        );
        assert_eq!(
            certificate_identity(&wrap(&subject(&[&cn, &attr(uid_oid, &bmp(&[0, b'a', 0, b'b', 0, 0]))])))
                .unwrap(),
            Some(CertificateIdentity { user: "jane".into(), groups: Vec::new(), uid: "ab".into() })
        );
        assert_eq!(
            certificate_identity(&wrap(&subject(&[&cn, &attr(uid_oid, &bmp(&[0xd8, 0x00]))]))),
            Err("unable to parse UID into a string")
        );
        assert_eq!(
            certificate_identity(&wrap(&subject(&[&cn, &attr(uid_oid, &bmp(&[0x00]))]))),
            Err("unable to parse UID into a string")
        );
        // Characters outside each string's repertoire are not UIDs.
        assert_eq!(
            certificate_identity(&wrap(&subject(&[&cn, &attr(uid_oid, &tlv(0x13, &[b"uid@1"]))]))),
            Err("unable to parse UID into a string")
        );
        assert_eq!(
            certificate_identity(&wrap(&subject(&[&cn, &attr(uid_oid, &tlv(0x12, &[b"12a"]))]))),
            Err("unable to parse UID into a string")
        );
        assert_eq!(
            certificate_identity(&wrap(&subject(&[&cn, &attr(uid_oid, &tlv(0x16, &[&[0x80]]))]))),
            Err("unable to parse UID into a string")
        );
        assert_eq!(
            certificate_identity(&wrap(&subject(&[&cn, &attr(uid_oid, &tlv(0x13, &[b"uid-1"]))]))).unwrap(),
            Some(CertificateIdentity { user: "jane".into(), groups: Vec::new(), uid: "uid-1".into() })
        );
        let printable = wrap(&subject(&[&cn, &attr(uid_oid, &tlv(0x13, &[b"uid-1"]))]));
        let conn = crate::kube::authn::Conn::from_certificates(Some(&[
            rustls::pki_types::CertificateDer::from(printable),
        ]));
        assert_eq!(conn.cert_user.unwrap().uid, "uid-1");
        assert!(conn.cert_error.is_none());
        let terminator = wrap(&subject(&[&cn, &attr(uid_oid, &bmp(&[0, 0]))]));
        let conn = crate::kube::authn::Conn::from_certificates(Some(&[
            rustls::pki_types::CertificateDer::from(terminator),
        ]));
        assert!(conn.cert_user.is_none());
        assert_eq!(conn.cert_error.as_deref(), Some("UID cannot be an empty string"));
    }

    #[test]
    fn serving_certificate_names_its_issuer_key() {
        let b64 = base64::engine::general_purpose::STANDARD;
        let stored = generate(&[]).unwrap();
        assert!(has_authority_key_identifier(&b64.decode(&stored.cert_der).unwrap()));
    }

    #[tokio::test]
    async fn releases_handshake_buffers_as_the_last_record_drains() -> io::Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let (writer, mut reader) = tokio::io::duplex(3);
        let mut wrapped = OneMessagePerRecord::new(writer);
        let bytes = [record(22, &message(2, 40)), record(20, &[1]), record(23, &[7])].concat();
        wrapped.write_all(&bytes).await?;
        assert_eq!(wrapped.partial.capacity(), 0);
        assert!(wrapped.out_pos > 0 && wrapped.out_pos < wrapped.out.len());
        let mut received = vec![0; bytes.len()];
        tokio::try_join!(wrapped.flush(), reader.read_exact(&mut received))?;
        assert_eq!(received, bytes);
        assert_eq!(wrapped.out.capacity(), 0);
        Ok(())
    }

    #[tokio::test]
    async fn splits_the_first_flight_and_passes_the_rest() {
        use tokio::io::AsyncWriteExt;
        let (hello, cert, done) = (message(2, 40), message(11, 300), message(14, 0));
        let flight = record(22, &[hello.clone(), cert.clone(), done.clone()].concat());
        let ccs = record(20, &[1]);
        // After ChangeCipherSpec, records are encrypted and must not be touched.
        let encrypted = record(22, &[hello.clone(), done.clone()].concat());
        let mut wrapped = OneMessagePerRecord::new(Vec::new());
        // Written in odd-sized pieces, as a TLS stack may.
        let all = [flight, ccs.clone(), encrypted.clone()].concat();
        for chunk in all.chunks(7) {
            wrapped.write_all(chunk).await.unwrap();
        }
        wrapped.flush().await.unwrap();
        let expected = [record(22, &hello), record(22, &cert), record(22, &done), ccs, encrypted].concat();
        assert_eq!(wrapped.inner, expected);
    }

    /// The key exchange group a client offering `groups` (in that order)
    /// ends up with against [`ServerTls::accept`].
    async fn negotiated_group(groups: Vec<&'static dyn rustls::crypto::SupportedKxGroup>) -> rustls::NamedGroup {
        use rustls::pki_types::pem::PemObject;
        let server = ServerTls::load_or_create(None, &super::super::sa_token::TokenSigner::load_or_create(None).unwrap()).unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from_pem_slice(server.ca_pem().as_bytes()).unwrap()).unwrap();
        let mut provider = rustls::crypto::aws_lc_rs::default_provider();
        provider.kx_groups = groups;
        let client = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let (a, b) = tokio::io::duplex(64 * 1024);
        let name = rustls::pki_types::ServerName::try_from("kubernetes.default.svc").unwrap();
        let connect = tokio_rustls::TlsConnector::from(Arc::new(client)).connect(name, a);
        let (client, server) = tokio::join!(connect, server.accept(b));
        server.unwrap();
        client.unwrap().get_ref().1.negotiated_key_exchange_group().unwrap().name()
    }

    #[tokio::test]
    async fn clients_that_list_the_post_quantum_hybrid_first_get_it() {
        use rustls::crypto::aws_lc_rs::kx_group::{SECP256R1, X25519, X25519MLKEM768};
        // Go 1.24+ (kubectl, client-go) and rustls's defaults.
        assert_eq!(negotiated_group(vec![X25519MLKEM768, X25519, SECP256R1]).await, rustls::NamedGroup::X25519MLKEM768);
        // busybox lists P-256 first but must get X25519 (see `accept`).
        assert_eq!(negotiated_group(vec![SECP256R1, X25519]).await, rustls::NamedGroup::X25519);
        assert_eq!(negotiated_group(vec![SECP256R1]).await, rustls::NamedGroup::secp256r1);
    }

    /// Whether a client trusting only `ca_pem` accepts `server` as `name`.
    async fn verifies_as(server: &ServerTls, ca_pem: &str, name: &str) -> bool {
        use rustls::pki_types::pem::PemObject;
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from_pem_slice(ca_pem.as_bytes()).unwrap()).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let (a, b) = tokio::io::duplex(64 * 1024);
        let name = rustls::pki_types::ServerName::try_from(name.to_string()).unwrap();
        let connect = tokio_rustls::TlsConnector::from(Arc::new(client)).connect(name, a);
        let (client, _) = tokio::join!(connect, server.accept(b));
        client.is_ok()
    }

    #[tokio::test]
    async fn tls_sans_change_the_serving_certificate_but_not_the_ca() {
        let dir = tempfile::tempdir().unwrap();
        let signer = super::super::sa_token::TokenSigner::load_or_create(None).unwrap();
        let first = ServerTls::load_or_create(Some(dir.path()), &signer).unwrap();
        let ca = first.ca_pem().to_string();
        assert!(verifies_as(&first, &ca, "kubernetes.default.svc").await);
        assert!(!verifies_as(&first, &ca, "k8s.example.com").await);

        let sans = vec!["K8S.example.com.".to_string(), "203.0.113.7".to_string(), "k8s.example.com".to_string()];
        let second = ServerTls::load_with_sans(Some(dir.path()), &signer, &sans, false).unwrap();
        assert_eq!(second.client_ca().cert_pem(), first.client_ca().cert_pem());
        assert_eq!(second.ca_pem(), ca, "joined nodes and kubeconfigs pin the CA");
        assert!(verifies_as(&second, &ca, "k8s.example.com").await);
        assert!(verifies_as(&second, &ca, "203.0.113.7").await);
        assert!(verifies_as(&second, &ca, "kubernetes.default.svc").await);
        let stored: Stored = serde_json::from_slice(&std::fs::read(dir.path().join("tls.json")).unwrap()).unwrap();
        assert_eq!(stored.extra_names, ["203.0.113.7", "k8s.example.com"]);

        // Same names: the stored certificate is kept as it is.
        let before = std::fs::read(dir.path().join("tls.json")).unwrap();
        ServerTls::load_with_sans(Some(dir.path()), &signer, &["203.0.113.7".into(), "k8s.example.com".into()], false).unwrap();
        assert_eq!(std::fs::read(dir.path().join("tls.json")).unwrap(), before);

        let third = ServerTls::load_with_sans(Some(dir.path()), &signer, &[], false).unwrap();
        assert_eq!(third.ca_pem(), ca);
        assert!(!verifies_as(&third, &ca, "k8s.example.com").await);
    }

    #[tokio::test]
    async fn frontend_sans_leave_the_shared_etcd_identity_unchanged() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let signer = super::super::sa_token::TokenSigner::load_or_create(None)?;
        let path = dir.path().join("tls.json");
        let identity = ServerTls::generate_identity()?;
        std::fs::write(&path, &identity)?;
        let shared = ServerTls::from_identity(&identity, &signer)?;
        let name = "frontend.example.com";
        let frontend = ServerTls::load_with_sans(Some(dir.path()), &signer, &[name.into()], true)?;
        assert!(verifies_as(&frontend, shared.ca_pem(), name).await);
        assert_eq!(frontend.client_ca().cert_pem(), shared.client_ca().cert_pem());
        assert_eq!(std::fs::read(path)?, identity);
        Ok(())
    }

    #[test]
    fn a_ca_without_its_key_keeps_its_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let signer = super::super::sa_token::TokenSigner::load_or_create(None).unwrap();
        let mut old = generate(&[]).unwrap();
        old.ca_key_der = None;
        let bytes = serde_json::to_vec(&old).unwrap();
        std::fs::write(dir.path().join("tls.json"), &bytes).unwrap();
        let server = ServerTls::load_with_sans(Some(dir.path()), &signer, &["k8s.example.com".into()], false).unwrap();
        assert_eq!(server.ca_pem(), old.ca_pem);
        assert_eq!(std::fs::read(dir.path().join("tls.json")).unwrap(), bytes);
    }

    #[test]
    fn san_values() {
        assert_eq!(parse_san(" API.Example.com. ").unwrap(), "api.example.com");
        assert_eq!(parse_san("*.example.com").unwrap(), "*.example.com");
        assert_eq!(parse_san("10.0.0.1").unwrap(), "10.0.0.1");
        assert_eq!(parse_san("2001:DB8::1").unwrap(), "2001:db8::1");
        assert_eq!(parse_san("vault").unwrap(), "vault");
        for bad in ["", "https://k8s.example.com", "k8s.example.com:6443", "a..b", "-a.example.com", "*.com", "a.*.com", "a_b.example.com"] {
            assert!(parse_san(bad).is_err(), "{bad:?}");
        }
    }
}
