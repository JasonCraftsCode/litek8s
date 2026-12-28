//! The private v1alpha1 policy adapter. Construct and call on a bounded
//! blocking worker outside any transaction. There is no caller-token input.
use std::collections::BTreeSet;
use std::io::Read;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use reqwest::{Certificate, Identity, Url, blocking::Client};
use rustls::pki_types::{CertificateDer, pem::PemObject};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{Check, Provider, ProviderError, ProviderReply, ProviderRequest};
use crate::contract::VERSION;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Capabilities {
    version: String,
    evaluator_version: String,
    tenant: String,
    action: String,
    checks: BTreeSet<Check>,
}

pub struct HttpProvider {
    name: String,
    endpoint: Url,
    binding: String,
    client: Client,
    capabilities: Capabilities,
    permits: tokio::sync::Semaphore,
}

fn request<T: serde::de::DeserializeOwned>(
    builder: reqwest::blocking::RequestBuilder,
) -> Result<T, ProviderError> {
    let response = builder.send().map_err(|e| {
        if e.is_timeout() {
            ProviderError::Timeout
        } else {
            ProviderError::Unavailable
        }
    })?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(ProviderError::Unavailable);
    }
    const MAX: usize = 16 * 1024;
    let mut bytes = Vec::new();
    response
        .take(MAX as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::TimedOut {
                ProviderError::Timeout
            } else {
                ProviderError::Unavailable
            }
        })?;
    if bytes.len() > MAX {
        return Err(ProviderError::InvalidResult);
    }
    let value = crate::api::parse_object(&bytes).map_err(|_| ProviderError::InvalidResult)?;
    serde_json::from_value(value).map_err(|_| ProviderError::InvalidResult)
}

impl HttpProvider {
    /// This identifier commits to the endpoint, trust roots and client leaf.
    /// Neither the secret key nor a digest of it enters policy evidence.
    pub fn binding_digest(&self) -> &str {
        &self.binding
    }

    pub fn supports(&self, check: Check) -> bool {
        self.capabilities.checks.contains(&check)
    }

    /// Each instance has an operator-pinned tenant, HTTPS origin, CA roots,
    /// client key and version. Discovery can only narrow the catalog checks.
    pub fn connect(
        name: &str,
        origin: &str,
        tenant: &str,
        evaluator_version: &str,
        ca_pem: &[u8],
        client_pem: &[u8],
    ) -> Result<Self> {
        let base = Url::parse(origin).context("invalid policy service origin")?;
        ensure!(
            base.scheme() == "https"
                && base.path() == "/"
                && base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none()
                && !tenant.is_empty()
                && !name.is_empty(),
            "expected a pinned HTTPS policy origin"
        );
        let roots = Certificate::from_pem_bundle(ca_pem)?;
        ensure!(!roots.is_empty(), "policy root missing");
        let certificate = CertificateDer::from_pem_slice(client_pem)?;
        let binding = crate::contract::digest(&(
            name,
            base.as_str(),
            tenant,
            evaluator_version,
            hex::encode(Sha256::digest(ca_pem)),
            hex::encode(Sha256::digest(certificate.as_ref())),
        ))?;
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .min_tls_version(reqwest::tls::Version::TLS_1_3)
            .tls_certs_only(roots)
            .identity(Identity::from_pem(client_pem)?)
            .pool_max_idle_per_host(4)
            .timeout(Duration::from_secs(2))
            .build()?;
        let capabilities: Capabilities = request(client.get(base.join("capabilities")?))
            .map_err(|e| anyhow::anyhow!("policy discovery failed: {e:?}"))?;
        ensure!(
            capabilities.version == VERSION
                && capabilities.tenant == tenant
                && capabilities.evaluator_version == evaluator_version
                && capabilities.action == "inventory.reserve@1"
                && !capabilities.checks.is_empty(),
            "incompatible policy service"
        );
        Ok(Self {
            name: name.into(),
            client,
            endpoint: base.join("evaluate")?,
            binding,
            capabilities,
            permits: tokio::sync::Semaphore::new(4),
        })
    }
}

impl Provider for HttpProvider {
    fn evaluate(
        &self,
        config_ref: &str,
        req: &ProviderRequest<'_>,
    ) -> Result<ProviderReply, ProviderError> {
        let _slot = self
            .permits
            .try_acquire()
            .map_err(|_| ProviderError::Unavailable)?;
        let check = serde_json::from_value::<Check>(req.input["context"]["check"].clone())
            .map_err(|_| ProviderError::InvalidResult)?;
        if config_ref != self.name
            || req.evaluator_version != self.capabilities.evaluator_version
            || req.version != VERSION
            || !self.capabilities.checks.contains(&check)
            || req.input["context"]["tenant"] != self.capabilities.tenant
            || req.input["action"] != self.capabilities.action
            || super::input::validate(req.input, check).is_err()
        {
            return Err(ProviderError::Unavailable);
        }
        request(self.client.post(self.endpoint.clone()).json(req))
    }
}
