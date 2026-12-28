//! Each upstream identity has a distinct TLS client. No caller-provided URL,
//! browser state, system proxies, redirects, or transparent write retries.
use anyhow::{Context, Result, ensure};
use reqwest::{Certificate, Client, Identity, Url, header, redirect, retry, tls};
use rustls::pki_types::{CertificateDer, pem::PemObject};
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

const LIMIT: usize = 64 * 1024;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Endpoint {
    url: String,
    ca: PathBuf,
    identity: PathBuf,
}

pub(crate) struct Peer {
    origin: String,
    client: Client,
    leaf: CertificateDer<'static>,
}

fn origin(url: &str) -> Result<String> {
    let parsed = Url::parse(url).context("invalid actor service origin")?;
    let origin = parsed.origin().ascii_serialization();
    ensure!(
        parsed.scheme() == "https"
            && parsed.port() != Some(0)
            && (url == origin || url == format!("{origin}/")),
        "expected a canonical HTTPS origin"
    );
    Ok(origin)
}

impl Peer {
    pub fn open(base: &Path, endpoint: Endpoint) -> Result<Self> {
        Ok(Self::pinned(base, endpoint)?.0)
    }
    pub(crate) fn pinned(base: &Path, endpoint: Endpoint) -> Result<(Self, String)> {
        let origin = origin(&endpoint.url)?;
        let pem =
            std::fs::read(base.join(endpoint.identity)).context("read actor client identity")?;
        let leaf = CertificateDer::from_pem_slice(&pem).context("missing client leaf")?;
        let ca = std::fs::read(base.join(endpoint.ca)).context("read actor trust roots")?;
        let roots = Certificate::from_pem_bundle(&ca)?;
        let pin = crate::contract::digest(&(&origin, &ca, leaf.as_ref()))?;
        ensure!(!roots.is_empty(), "empty actor trust store");
        let client = Client::builder()
            .https_only(true)
            .http1_only()
            .tls_version_min(tls::Version::TLS_1_3)
            .tls_certs_only(roots)
            .identity(Identity::from_pem(&pem)?)
            .no_proxy()
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .pool_max_idle_per_host(4)
            .connect_timeout(Duration::from_millis(600))
            // At most four successive requests including recovery fit inside
            // the API handler deadline. This covers streaming the whole body.
            .timeout(Duration::from_millis(1400))
            .build()
            .context("configure actor mTLS client")?;
        Ok((
            Self {
                origin,
                client,
                leaf,
            },
            pin,
        ))
    }

    pub fn same_origin(&self, other: &Peer) -> bool {
        self.origin == other.origin
    }

    pub fn same_credential(&self, other: &Peer) -> bool {
        self.leaf == other.leaf
    }

    pub(crate) fn origin(&self) -> &str {
        &self.origin
    }

    pub(crate) async fn notify(&self, path: &str, body: &Value) -> Result<()> {
        let bytes = serde_json::to_vec(body)?;
        ensure!(bytes.len() <= LIMIT, "notification too large");
        let reply = self
            .client
            .post(format!("{}{path}", self.origin))
            .header(header::CONTENT_TYPE, "application/a2a+json")
            .header("A2A-Version", "1.0")
            .body(bytes)
            .send()
            .await?;
        ensure!(reply.status().is_success(), "unconfirmed notification");
        Ok(())
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<(u16, Value)> {
        let bytes = serde_json::to_vec(body)?;
        ensure!(bytes.len() <= LIMIT, "request too large");
        let reply = self
            .client
            .post(format!("{}{path}", self.origin))
            .header(header::CONTENT_TYPE, "application/json")
            .body(bytes)
            .send()
            .await
            .context("actor service unavailable")?;
        Self::response(reply, LIMIT).await
    }

    pub(crate) async fn events(&self, after: u64) -> Result<(u16, Value)> {
        let reply = self
            .client
            .get(format!("{}/v1alpha1/events?cursor={after}", self.origin))
            .send()
            .await
            .context("audit stream unavailable")?;
        Self::response(reply, 1024 * 1024).await
    }

    async fn response(mut reply: reqwest::Response, limit: usize) -> Result<(u16, Value)> {
        let status = reply.status();
        ensure!(
            !status.is_redirection()
                && reply.headers().get_all(header::CONTENT_TYPE).iter().count() == 1
                && reply.headers()[header::CONTENT_TYPE]
                    .to_str()?
                    .split(';')
                    .next()
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
                && !reply.headers().contains_key(header::CONTENT_ENCODING)
                && reply.content_length().is_none_or(|n| n <= limit as u64),
            "invalid actor service response"
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = reply.chunk().await? {
            ensure!(
                chunk.len() <= limit - bytes.len(),
                "actor service reply too large"
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok((status.as_u16(), crate::api::parse_object(&bytes)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_ambiguous_or_unprotected_origins() {
        assert_eq!(
            origin("https://inventory:8100/").unwrap(),
            "https://inventory:8100"
        );
        for bad in [
            "http://inventory",
            "https://user@inventory",
            "https://inventory/path",
            "https://inventory/..",
            "https://inventory?a",
            "https://inventory#part",
            "https://inventory:0",
            "https://inventory/\\foreign",
        ] {
            assert!(origin(bad).is_err(), "{bad}");
        }
    }
}
