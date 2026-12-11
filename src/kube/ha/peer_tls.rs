//! TLS identities for control-plane traffic. The peer CA is provisioned
//! separately from the Kubernetes client CA and the replicated signing keys.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject};
use serde::Deserialize;

pub(crate) const ALPN: &[u8] = b"litek8s-peer";
const SUBJECT_PREFIX: &str = "system:litek8s:peer:";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    // Accept both protocols; keep legacy outbound traffic while upgrading listeners.
    Prepare,
    Prefer,
    Required,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    mode: Mode,
    ca_file: PathBuf,
    certificate_file: PathBuf,
    key_file: PathBuf,
}

pub(crate) struct PeerTls {
    pub(crate) mode: Mode,
    pub(crate) client: Arc<rustls::ClientConfig>,
    pub(crate) server: Arc<rustls::ServerConfig>,
    verifier: Arc<dyn ServerCertVerifier>,
    local: Identity,
}

/// Only created for the peer ALPN with mandatory client certificate verification.
#[derive(Clone, Debug)]
pub(crate) struct Identity {
    pub(crate) name: String,
    pub(super) expiry: i64,
    chain: Vec<CertificateDer<'static>>,
}

impl Identity {
    pub(crate) fn from_verified_chain(certs: &[CertificateDer<'_>]) -> Result<Self> {
        let leaf = certs.first().context("missing peer certificate")?;
        let subject = crate::kube::tls::certificate_identity(leaf.as_ref())
            .map_err(anyhow::Error::msg)?.context("peer certificate has no subject name")?;
        let name = subject.user.strip_prefix(SUBJECT_PREFIX).filter(|name| !name.is_empty())
            .context("peer certificate needs a system:litek8s:peer:<server-name> common name")?;
        ensure!(crate::kube::join::valid_node_name(name), "invalid server name in peer certificate");
        let expiry = crate::kube::tls::certificate_expiry(leaf.as_ref()).context("invalid peer certificate expiry")?;
        Ok(Self { name: name.to_owned(), expiry, chain: certs.iter().map(|cert| cert.clone().into_owned()).collect() })
    }

    pub(crate) fn valid_now(&self) -> bool {
        self.expiry > chrono::Utc::now().timestamp()
    }

    pub(super) fn fingerprint(&self) -> String {
        hex::encode(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, self.chain[0].as_ref()))
    }
}

impl PeerTls {
    pub(crate) fn load(file: &Path, name: &str) -> Result<Self> {
        let config: Config = serde_yaml::from_slice(&std::fs::read(file)?)
            .with_context(|| format!("parse peer TLS configuration {}", file.display()))?;
        let relative = |path: &Path| file.parent().unwrap_or(Path::new(".")).join(path);
        let roots = Arc::new(crate::kube::tls::ServerTls::read_client_trust(&relative(&config.ca_file))?);
        let chain: Vec<_> = CertificateDer::pem_file_iter(relative(&config.certificate_file))?
            .collect::<Result<_, _>>()?;
        let local = Identity::from_verified_chain(&chain)?;
        ensure!(local.name == name, "peer certificate does not name the local server {name}");
        let key_path = relative(&config.key_file);
        let key = PrivateKeyDer::from_pem_slice(&crate::kube::server::read_private(&key_path)
            .with_context(|| format!("read peer private key {}", key_path.display()))?)?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let clients = rustls::server::WebPkiClientVerifier::builder_with_provider(roots.clone(), provider.clone()).build()?;
        clients.verify_client_cert(&chain[0], &chain[1..], UnixTime::now())
            .context("verify the local peer certificate as a client")?;
        let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(roots.clone(), provider.clone()).build()?;
        let mut server = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()?.with_client_cert_verifier(clients)
            .with_single_cert(chain.clone(), key.clone_key())?;
        server.alpn_protocols = vec![ALPN.to_vec()];
        server.send_tls13_tickets = 0;
        server.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        let mut client = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?.with_root_certificates(roots).with_client_auth_cert(chain, key)?;
        client.alpn_protocols = vec![ALPN.to_vec()];
        client.resumption = rustls::client::Resumption::disabled();
        Ok(Self { mode: config.mode, client: Arc::new(client), server: Arc::new(server), verifier, local })
    }

    pub(super) fn local_identity(&self) -> &Identity {
        &self.local
    }

    /// Peer enrollment cannot advertise an address outside the verified certificate.
    pub(crate) fn verify_address(&self, identity: &Identity, authority: &str) -> Result<()> {
        self.verifier.verify_server_cert(&identity.chain[0], &identity.chain[1..],
            &server_name(authority)?, &[], UnixTime::now())?;
        Ok(())
    }

    pub(super) fn verify_local_addresses(&self, api: &str, raft: &str) -> Result<()> {
        self.verify_address(&self.local, api).with_context(|| format!("peer certificate does not cover API address {api}"))?;
        self.verify_address(&self.local, raft).with_context(|| format!("peer certificate does not cover Raft address {raft}"))
    }
}

pub(crate) fn server_name(address: &str) -> Result<ServerName<'static>> {
    let authority = address.parse::<hyper::http::uri::Authority>()?;
    ensure!(authority.port_u16().is_some() && !authority.as_str().contains('@'), "invalid peer authority");
    let host = authority.host().trim_start_matches('[').trim_end_matches(']');
    Ok(ServerName::try_from(host.to_owned())?)
}
