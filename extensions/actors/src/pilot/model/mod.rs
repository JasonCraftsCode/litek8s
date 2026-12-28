//! Optional model domain. A trusted coordinator enrolls immutable sessions and
//! owns the charge journal. Only the connector receives provider credentials.
//! Nothing in this module installs a route or grants an actor model access.
mod journal;
mod stream;
use super::usage::{Amount, Tokens};
use crate::{
    contract::digest,
    environment::{
        Binding,
        offline::{Signed, is_hash},
    },
};
use anyhow::{Context, Result, ensure};
use ed25519_dalek::VerifyingKey;
pub use journal::Coordinator;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};
pub use stream::{Connector, Guard, Observation};

pub const INVOICE_DOMAIN: &str = "litek8s.actors/model-invoice/v1";

fn now() -> Result<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
    )?)
}

fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
}

/// The operator pins integer micros per token for five disjoint buckets.
/// The upstream contract must cap the combined input and output dimensions,
/// including cache activity and reasoning, before sending even one request.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Price {
    pub revision: String,
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Route {
    pub alias: String,
    pub origin: String,
    pub model: String,
    pub region: String,
    pub provider_account: String,
    pub data_policy: String,
    pub price: Price,
    pub ca_sha256: String,
    pub invoice_key: String,
    pub enforced_limits_evidence: String,
    pub verified_until: i64,
    pub max_input_tokens: u64,
    pub max_output_tokens: u64,
    pub max_output_bytes: u64,
    pub cache_in_input: bool,
    pub reasoning_in_output: bool,
}

impl Route {
    fn key(&self) -> Result<VerifyingKey> {
        let raw: [u8; 32] = hex::decode(&self.invoice_key)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid_invoice_key"))?;
        let key = VerifyingKey::from_bytes(&raw)?;
        ensure!(!key.is_weak(), "invalid_invoice_key");
        Ok(key)
    }

    fn validate(&self) -> Result<()> {
        let url = reqwest::Url::parse(&self.origin)?;
        ensure!(
            url.scheme() == "https"
                && url.port() != Some(0)
                && url.origin().ascii_serialization() == self.origin,
            "noncanonical_model_origin"
        );
        ensure!(
            [
                &self.alias,
                &self.model,
                &self.provider_account,
                &self.region,
                &self.data_policy,
                &self.price.revision
            ]
            .into_iter()
            .all(|v| label(v))
                && is_hash(&self.ca_sha256)
                && is_hash(&self.enforced_limits_evidence)
                && self.verified_until > now()?
                && (1..=1_000_000).contains(&self.max_input_tokens)
                && (1..=65536).contains(&self.max_output_tokens)
                && (1..=65536).contains(&self.max_output_bytes),
            "unqualified_model_route"
        );
        self.key()?;
        Ok(())
    }

    fn maximum(&self, bytes: u64) -> Result<Amount> {
        let p = &self.price;
        let micros = self
            .max_input_tokens
            .checked_mul(p.input.max(p.cache_read).max(p.cache_write))
            .and_then(|n| {
                self.max_output_tokens
                    .checked_mul(p.output.max(p.reasoning))?
                    .checked_add(n)
            })
            .context("price_overflow")?;
        ensure!(micros > 0 && micros <= i64::MAX as u64, "unbounded_price");
        Ok(Amount::call(
            micros,
            self.max_input_tokens + self.max_output_tokens,
            bytes,
        ))
    }

    pub fn charge(&self, native: Tokens, bytes: u64) -> Result<Amount> {
        ensure!(
            native.cache_in_input == self.cache_in_input
                && native.reasoning_in_output == self.reasoning_in_output,
            "counter_semantics_changed"
        );
        let tokens = native.total()?.context("incomplete_usage")?;
        let read = native.cache_read.context("missing_cache")?;
        let write = native.cache_write.context("missing_cache")?;
        let reasoning = native.reasoning.context("missing_reasoning")?;
        // total() checked all sums and inclusion relationships.
        let input = native.input.context("missing_input")?
            - if native.cache_in_input {
                read + write
            } else {
                0
            };
        let output = native.output.context("missing_output")?
            - if native.reasoning_in_output {
                reasoning
            } else {
                0
            };
        ensure!(
            input + read + write <= self.max_input_tokens
                && output + reasoning <= self.max_output_tokens,
            "provider_exceeded_contract"
        );
        let p = &self.price;
        let micros = [
            (input, p.input),
            (output, p.output),
            (reasoning, p.reasoning),
            (read, p.cache_read),
            (write, p.cache_write),
        ]
        .into_iter()
        .try_fold(0u64, |sum, (count, rate)| {
            sum.checked_add(count.checked_mul(rate)?)
        })
        .context("price_overflow")?;
        Ok(Amount::call(micros, tokens, bytes))
    }
}

/// The trusted enrollment service supplies every field. Caller-controlled
/// input is limited to one new user message and its idempotency key.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub binding: Binding,
    pub subject: String,
    pub rights_sha256: String,
    pub session: String,
    pub route: Route,
}

impl Session {
    pub fn scope(&self) -> Result<String> {
        digest(&("model-session@1", self))
    }

    pub fn operation(&self, key: &str) -> Result<String> {
        ensure!(label(key), "invalid_request_key");
        digest(&(
            "model-request@1",
            &self.binding.tenant,
            &self.binding.run,
            key,
        ))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Budget {
    pub parent: Option<String>,
    pub ceiling: Amount,
    pub requests_per_minute: u32,
    pub concurrent: u32,
}

/// Non-cloneable, in-process proof of a committed claim. No prompt bytes or
/// provider key are written to the journal. Dropping it retains the hold.
pub struct Permit {
    operation: String,
    scope: String,
    route: String,
    request: String,
    body: Vec<u8>,
}

impl Permit {
    pub fn operation(&self) -> &str {
        &self.operation
    }
    pub fn request_sha256(&self) -> &str {
        &self.request
    }
}

/// An independent provider countersigns the exact quantity and account.
/// Missing counters cannot turn a quantity observation into a final bill.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Invoice {
    pub operation: String,
    pub request_sha256: String,
    pub provider_account: String,
    pub model: String,
    pub price_revision: String,
    pub provider_request: String,
    pub receipt: String,
    pub native: Tokens,
    pub charged_micros: u64,
}

#[cfg(test)]
mod tests;
