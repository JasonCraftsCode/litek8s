//! One authenticated request per TLS connection. Bound the handshake, HTTP
//! headers and total connection lifetime even when the peer stops reading.

use std::{path::Path, sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use axum::{Extension, Router};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use rustls::{
    ClientConfig, NamedGroup, RootCertStore, ServerConfig,
    client::Resumption,
    crypto::{CryptoProvider, aws_lc_rs},
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    server::WebPkiClientVerifier,
};
use serde::{Deserialize, Serialize};
use tokio::{net::TcpListener, task::JoinSet, time::timeout};
use tokio_rustls::TlsAcceptor;

pub(super) const MAX_CONNECTIONS: usize = 64;
const HANDSHAKE: Duration = Duration::from_secs(3);
const HTTP_LIFETIME: Duration = Duration::from_secs(12);

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Profile {
    #[default]
    Standard,
    HybridOnly,
}

#[derive(Clone, Copy)]
pub(super) struct Negotiated(pub &'static str);

fn provider(profile: Profile) -> Result<Arc<CryptoProvider>> {
    let mut provider = aws_lc_rs::default_provider();
    if profile == Profile::HybridOnly {
        // Scope the restriction to this endpoint. Do not change the process
        // provider used by unrelated clients or retry on a classical group.
        provider
            .kx_groups
            .retain(|g| g.name() == NamedGroup::X25519MLKEM768);
        ensure!(
            provider.kx_groups.len() == 1,
            "hybrid TLS group unavailable"
        );
    }
    Ok(Arc::new(provider))
}

pub(super) fn roots(ca: &Path) -> Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    for root in CertificateDer::pem_file_iter(ca).context("read actor CA")? {
        roots.add(root?).context("invalid actor CA")?;
    }
    ensure!(!roots.is_empty(), "empty actor CA");
    Ok(roots)
}

/// Build a TLS 1.3 client for a direct actor hop that requires hybrid key
/// exchange even if the peer's configuration changes. Only the supplied
/// roots are trusted. The caller must restrict the destination separately.
pub fn hybrid_client_config(ca: &Path, cert: &Path, key: &Path) -> Result<ClientConfig> {
    let mut config = ClientConfig::builder_with_provider(provider(Profile::HybridOnly)?)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_root_certificates(roots(ca)?)
        .with_client_auth_cert(
            CertificateDer::pem_file_iter(cert)?.collect::<Result<Vec<_>, _>>()?,
            PrivateKeyDer::from_pem_file(key).context("read actor client TLS key")?,
        )
        .context("configure actor client certificate")?;
    config.resumption = Resumption::disabled();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

pub(super) fn acceptor(
    ca: &Path,
    cert: &Path,
    key: &Path,
    profile: Profile,
) -> Result<TlsAcceptor> {
    let provider = provider(profile)?;
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots(ca)?), provider.clone())
            .build()
            .context("configure mandatory actor client certificates")?;
    let chain = CertificateDer::pem_file_iter(cert)?.collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_file(key).context("read actor TLS key")?;
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(verifier)
        .with_single_cert(chain, key)
        .context("configure actor server certificate")?;
    config.send_tls13_tickets = 0;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

pub(super) async fn listen(listener: TcpListener, tls: TlsAcceptor, router: Router) -> Result<()> {
    let mut connections = JoinSet::new();
    loop {
        let (stream, _) = listener.accept().await.context("accept actor connection")?;
        while connections.try_join_next().is_some() {}
        if connections.len() >= MAX_CONNECTIONS {
            continue;
        }
        let (tls, router) = (tls.clone(), router.clone());
        connections.spawn(async move {
            let Ok(Ok(stream)) = timeout(HANDSHAKE, tls.accept(stream)).await else {
                return;
            };
            let Some(group) = stream.get_ref().1.negotiated_key_exchange_group() else {
                return;
            };
            if !tls
                .config()
                .crypto_provider()
                .kx_groups
                .iter()
                .any(|g| g.name() == group.name())
            {
                return;
            }
            let Some(name) = group.name().as_str() else {
                return;
            };
            let Some(leaf) = stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|certs| certs.first())
            else {
                return;
            };
            let service = TowerToHyperService::new(
                router
                    .layer(Extension(leaf.clone().into_owned()))
                    .layer(Extension(Negotiated(name))),
            );
            let mut builder = http1::Builder::new();
            builder
                .keep_alive(false)
                .max_headers(48)
                .max_buf_size(16 * 1024)
                .timer(TokioTimer::new())
                .header_read_timeout(HANDSHAKE);
            let connection = builder.serve_connection(TokioIo::new(stream), service);
            let _ = timeout(HTTP_LIFETIME, connection).await;
        });
    }
}
