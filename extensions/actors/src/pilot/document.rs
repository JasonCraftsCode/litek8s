//! Clean, operator-only documentation import. The job cannot supply a URL,
//! headers or a query. A separate approval pins the request and the expected
//! bytes before the fetcher resolves any name.
use crate::{api::parse_object, environment::offline::is_hash, harness::workspace::validate_path};
use anyhow::{Context, Result, ensure};
use http::{Request, StatusCode, header};
use http_body_util::{BodyExt, Empty};
use hyper::{body::Bytes, client::conn::http1};
use hyper_util::rt::TokioIo;
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, ServerName, pem::PemObject},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::{TcpStream, lookup_host},
    time::timeout,
};
use tokio_rustls::TlsConnector;

const TARGET: &str = "docs/reference.txt";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Document {
    origin: String,
    path: String,
    addresses: Vec<Ipv4Addr>,
    ca_pem: String,
    max_bytes: usize,
    sha256: String,
}

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

// The narrow trial accepts only public unicast IPv4. Exclude even the
// individually routable exceptions within special-use blocks.
fn public(address: Ipv4Addr) -> bool {
    !matches!(
        address.octets(),
        [0 | 10 | 127 | 224..=255, ..]
            | [100, 64..=127, ..]
            | [168, 63, 129, 16]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 168, ..]
            | [192, 0, 0 | 2, _]
            | [192, 31, 196, _]
            | [192, 52, 193, _]
            | [192, 88, 99, _]
            | [192, 175, 48, _]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _]
    )
}

impl Document {
    fn host(&self) -> Result<&str> {
        let host = self
            .origin
            .strip_prefix("https://")
            .context("https_required")?;
        ensure!(
            host.len() <= 253
                && host.contains('.')
                && !matches!(
                    host.rsplit('.').next(),
                    Some("localhost" | "local" | "internal" | "arpa" | "onion")
                )
                && reqwest::Url::parse(&self.origin)?.domain() == Some(host)
                && host.split('.').all(|s| (1..=63).contains(&s.len())
                    && !s.starts_with('-')
                    && !s.ends_with('-')
                    && s.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
                && (1..=8).contains(&self.addresses.len())
                && self.addresses.iter().copied().all(public)
                && (1..=4094).contains(&self.max_bytes)
                && is_hash(&self.sha256),
            "invalid_document_policy"
        );
        validate_path(
            self.path
                .strip_prefix('/')
                .context("absolute_path_required")?,
        )?;
        Ok(host)
    }

    fn destination(&self, answers: impl Iterator<Item = SocketAddr>) -> Result<SocketAddr> {
        let mut selected = None;
        for addr in answers {
            ensure!(
                matches!(addr, SocketAddr::V4(v)
                    if v.port() == 443 && public(*v.ip()) && self.addresses.contains(v.ip())),
                "document_address_denied"
            );
            selected.get_or_insert(addr);
        }
        selected.context("missing_document_address")
    }

    async fn get(&self, host: &str, address: SocketAddr, approved: &str) -> Result<Value> {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from_pem_slice(self.ca_pem.as_bytes())?)?;
        let tls = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_root_certificates(roots)
        .with_no_client_auth();
        // Dial the verified numeric answer directly. No second resolver,
        // ambient proxy, cookie store, redirect handler or automatic replay.
        let socket = TcpStream::connect(address).await?;
        ensure!(socket.peer_addr()? == address, "unexpected_document_peer");
        let stream = TlsConnector::from(Arc::new(tls))
            .connect(ServerName::try_from(host.to_owned())?, socket)
            .await?;
        let (mut sender, connection) = http1::Builder::new()
            .max_headers(32)
            .max_buf_size(8192)
            .handshake(TokioIo::new(stream))
            .await?;
        let request = Request::get(&self.path)
            .header(header::HOST, host)
            .header(header::ACCEPT, "text/plain")
            .header(header::CONNECTION, "close")
            .body(Empty::<Bytes>::new())?;
        let receive = async {
            let response = sender.send_request(request).await?;
            let headers = response.headers();
            ensure!(
                response.status() == StatusCode::OK
                    && headers.get_all(header::CONTENT_TYPE).iter().count() == 1
                    && matches!(
                        headers[header::CONTENT_TYPE]
                            .to_str()?
                            .to_ascii_lowercase()
                            .as_str(),
                        "text/plain" | "text/plain; charset=utf-8"
                    )
                    && !headers.contains_key(header::CONTENT_ENCODING)
                    && !headers.contains_key(header::TRANSFER_ENCODING)
                    && !headers.contains_key(header::CONTENT_RANGE)
                    && headers.get_all(header::CONTENT_LENGTH).iter().count() == 1,
                "unexpected_document_response"
            );
            let length = headers[header::CONTENT_LENGTH].to_str()?.parse::<usize>()?;
            ensure!(
                (1..=self.max_bytes).contains(&length),
                "invalid_document_length"
            );
            let mut bytes = Vec::with_capacity(length);
            let mut body = response.into_body();
            while let Some(frame) = body.frame().await {
                let chunk = frame?
                    .into_data()
                    .map_err(|_| anyhow::anyhow!("unexpected_trailers"))?;
                ensure!(chunk.len() <= length - bytes.len(), "oversized_document");
                bytes.extend_from_slice(&chunk);
            }
            ensure!(
                bytes.len() == length && hash(&bytes) == self.sha256,
                "document_changed"
            );
            let text = String::from_utf8(bytes)?;
            ensure!(
                text.chars()
                    .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
                    && serde_json::to_vec(&text)?.len() <= 4096,
                "invalid_document_text"
            );
            Ok::<_, anyhow::Error>(text)
        };
        let (text, _) = tokio::try_join!(receive, async {
            connection.await.map_err(anyhow::Error::from)
        })?;
        Ok(
            json!({"files":{(TARGET):text},"source":{"origin":self.origin,"path":self.path,
            "sha256":self.sha256,"approvalSha256":approved,"address":address.ip()}}),
        )
    }
}

pub async fn stage(config: &Path, approved: &str) -> Result<Value> {
    ensure!(
        is_hash(approved) && config.is_file(),
        "document_approval_required"
    );
    let mut bytes = Vec::new();
    File::open(config)?.take(32769).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 32768 && hash(&bytes) == approved,
        "document_approval_changed"
    );
    let doc: Document = serde_json::from_value(parse_object(&bytes)?)?;
    let host = doc.host()?;
    timeout(Duration::from_secs(8), async {
        let address = doc.destination(lookup_host(format!("{host}.:443")).await?)?;
        doc.get(host, address, approved).await
    })
    .await
    .context("document_timeout")?
}

#[cfg(test)]
mod tests;
