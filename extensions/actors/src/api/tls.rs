//! One authenticated request per TLS connection. Bound the handshake, HTTP
//! headers and total connection lifetime even when the peer stops reading.

use std::{path::Path, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use axum::{Extension, Router};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use rustls::{
    RootCertStore, ServerConfig,
    crypto::aws_lc_rs,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    server::WebPkiClientVerifier,
};
use tokio::{net::TcpListener, task::JoinSet, time::timeout};
use tokio_rustls::TlsAcceptor;

pub(super) const MAX_CONNECTIONS: usize = 64;
const HANDSHAKE: Duration = Duration::from_secs(3);
const HTTP_LIFETIME: Duration = Duration::from_secs(12);

pub(super) fn acceptor(ca: &Path, cert: &Path, key: &Path) -> Result<TlsAcceptor> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let mut roots = RootCertStore::empty();
    for root in CertificateDer::pem_file_iter(ca).context("read actor CA")? {
        roots.add(root?).context("invalid actor CA")?;
    }
    let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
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
            let Some(leaf) = stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|certs| certs.first())
            else {
                return;
            };
            let service =
                TowerToHyperService::new(router.layer(Extension(leaf.clone().into_owned())));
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
