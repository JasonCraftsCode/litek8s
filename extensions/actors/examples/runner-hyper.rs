//! Standalone analogue of the UI's one-connection-per-request HTTPS path.
mod client_trial;

use anyhow::Result;
use client_trial::{Reply, reply};
use http::Request;
use http_body_util::Full;
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use std::net::SocketAddr;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

struct Client {
    address: SocketAddr,
    tls: TlsConnector,
}

impl Client {
    const NAME: &str = "hyper";

    fn new(address: SocketAddr, ca: Vec<u8>) -> Result<Self> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(ca.into())?;
        let config = rustls::ClientConfig::builder_with_provider(
            rustls::crypto::aws_lc_rs::default_provider().into(),
        )
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Self {
            address,
            tls: TlsConnector::from(std::sync::Arc::new(config)),
        })
    }

    async fn send(&self, mut req: Request<Vec<u8>>) -> Result<Reply> {
        let tcp = TcpStream::connect(self.address).await?;
        tcp.set_nodelay(true)?;
        let tls = self.tls.connect(self.address.ip().into(), tcp).await?;
        let (mut tx, driver) = hyper::client::conn::http1::handshake(TokioIo::new(tls)).await?;
        tokio::spawn(async move {
            let _ = driver.await;
        });
        req.headers_mut()
            .insert("host", self.address.to_string().parse()?);
        reply(
            tx.send_request(req.map(|body| Full::new(Bytes::from(body))))
                .await?,
        )
        .await
    }
}

fn main() -> Result<()> {
    client_trial::run()
}
