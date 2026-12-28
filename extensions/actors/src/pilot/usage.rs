//! Rehearsal ledger shared by model turns, child builds, tools and publishing.
//! A dropped response leaves the reservation intact. Provider evidence can be
//! reconciled after revocation and is independent of worker progress events.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Tokens {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub reasoning: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    pub reasoning_in_output: bool,
    pub cache_in_input: bool,
}

impl Tokens {
    /// Missing counters are unknown, never implicitly zero.
    pub fn total(&self) -> Result<Option<u64>> {
        let (Some(input), Some(output), Some(reasoning), Some(read), Some(write)) = (
            self.input,
            self.output,
            self.reasoning,
            self.cache_read,
            self.cache_write,
        ) else {
            return Ok(None);
        };
        let cache = read.checked_add(write).context("usage_overflow")?;
        ensure!(
            !self.reasoning_in_output || reasoning <= output,
            "invalid_reasoning_total"
        );
        ensure!(
            !self.cache_in_input || cache <= input,
            "invalid_cache_total"
        );
        let billed = [
            input,
            output,
            if self.reasoning_in_output {
                0
            } else {
                reasoning
            },
            if self.cache_in_input { 0 } else { cache },
        ];
        Ok(Some(billed.into_iter().try_fold(0u64, |n, part| {
            n.checked_add(part).context("usage_overflow")
        })?))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Amount {
    pub micros: u64,
    pub tokens: u64,
    pub outbound_bytes: u64,
    pub requests: u64,
}

impl Amount {
    pub fn call(micros: u64, tokens: u64, outbound_bytes: u64) -> Self {
        Self {
            micros,
            tokens,
            outbound_bytes,
            requests: 1,
        }
    }
    pub(super) fn add(self, other: Self) -> Result<Self> {
        Ok(Self {
            micros: self
                .micros
                .checked_add(other.micros)
                .context("usage_overflow")?,
            tokens: self
                .tokens
                .checked_add(other.tokens)
                .context("usage_overflow")?,
            outbound_bytes: self
                .outbound_bytes
                .checked_add(other.outbound_bytes)
                .context("usage_overflow")?,
            requests: self
                .requests
                .checked_add(other.requests)
                .context("usage_overflow")?,
        })
    }
    pub(super) fn covers(&self, used: &Self) -> bool {
        self.micros >= used.micros
            && self.tokens >= used.tokens
            && self.outbound_bytes >= used.outbound_bytes
            && self.requests >= used.requests
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    pub receipt: String,
    pub usage: Amount,
    pub native_tokens: Option<Tokens>,
}

#[derive(Serialize)]
pub struct Ledger {
    limit: Amount,
    held: BTreeMap<String, Amount>,
    settled: BTreeMap<String, Evidence>,
    spent: Amount,
}

impl Ledger {
    pub fn new(limit: Amount) -> Self {
        Self {
            limit,
            held: BTreeMap::new(),
            settled: BTreeMap::new(),
            spent: Amount::default(),
        }
    }
    pub fn reserve(&mut self, operation: &str, ceiling: Amount) -> Result<()> {
        ensure!(
            !operation.is_empty()
                && ceiling.requests == 1
                && !self.held.contains_key(operation)
                && !self.settled.contains_key(operation),
            "already_issued"
        );
        let total = self
            .held
            .values()
            .copied()
            .try_fold(self.spent, Amount::add)?
            .add(ceiling)?;
        ensure!(self.limit.covers(&total), "shared_budget_exhausted");
        self.held.insert(operation.to_owned(), ceiling);
        Ok(())
    }
    pub fn settle(&mut self, operation: &str, evidence: Evidence) -> Result<bool> {
        if let Some(old) = self.settled.get(operation) {
            ensure!(old == &evidence, "conflicting_receipt");
            return Ok(false);
        }
        ensure!(
            !evidence.receipt.is_empty()
                && self.settled.values().all(|e| e.receipt != evidence.receipt),
            "receipt_reused"
        );
        let ceiling = self.held.get(operation).context("unknown_operation")?;
        ensure!(
            evidence.usage.requests == 1 && ceiling.covers(&evidence.usage),
            "invalid_usage"
        );
        if ceiling.tokens > 0 {
            ensure!(
                evidence.native_tokens.context("missing_usage")?.total()?
                    == Some(evidence.usage.tokens),
                "incomplete_usage"
            );
        }
        self.spent = self.spent.add(evidence.usage)?;
        self.held.remove(operation);
        self.settled.insert(operation.into(), evidence);
        Ok(true)
    }
    pub fn receipt(&self, operation: &str) -> Option<&str> {
        self.settled.get(operation).map(|e| e.receipt.as_str())
    }
    pub fn reserved(&self, operation: &str) -> bool {
        self.held.contains_key(operation)
    }
    pub fn spent(&self) -> Amount {
        self.spent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_usage_never_frees_childs_hold() -> Result<()> {
        let mut ledger = Ledger::new(Amount {
            micros: 5,
            tokens: 64,
            outbound_bytes: 500,
            requests: 3,
        });
        ledger.reserve("child", Amount::call(5, 40, 100))?;
        let mut native = Tokens {
            input: Some(10),
            output: Some(8),
            reasoning: Some(2),
            cache_read: Some(4),
            cache_write: None,
            reasoning_in_output: true,
            cache_in_input: false,
        };
        let mut evidence = Evidence {
            receipt: "invoice".into(),
            usage: Amount::call(2, 23, 25),
            native_tokens: Some(native),
        };
        assert!(ledger.settle("child", evidence.clone()).is_err());
        assert!(ledger.reserve("parent", Amount::call(1, 1, 5)).is_err());
        assert!(ledger.reserve("child", Amount::call(0, 0, 0)).is_err());
        native.cache_write = Some(1);
        assert_eq!(native.total()?, Some(23));
        evidence.native_tokens = Some(native);
        assert!(ledger.settle("child", evidence.clone())?);
        assert!(!ledger.settle("child", evidence.clone())?);
        ledger.reserve("parent", Amount::call(3, 41, 475))?;
        assert!(ledger.settle("parent", evidence).is_err());
        native.reasoning_in_output = false;
        native.cache_in_input = true;
        assert_eq!(native.total()?, Some(20));
        native.cache_write = Some(8);
        assert!(native.total().is_err());
        Ok(())
    }
}
