//! Offline Rust report verifier. The trusted site supplies the enrolled
//! supervisor key, runtime qualification and fresh lease out of band. No
//! worker-supplied key, stdout, Pod status or self-reported usage is trusted.
use super::Limits;
use crate::contract::digest;
use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const REPORT_DOMAIN: &str = "litek8s.actors/offline-rust/v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed<T> {
    pub payload: T,
    pub signature: String,
}

impl<T: Serialize> Signed<T> {
    pub(crate) fn issue(payload: T, domain: &str, key: &SigningKey) -> Result<Self> {
        let bytes = serde_jcs::to_vec(&(domain, &payload))?;
        Ok(Self {
            payload,
            signature: hex::encode(key.sign(&bytes).to_bytes()),
        })
    }
    pub(crate) fn verify(&self, domain: &str, key: &VerifyingKey) -> Result<()> {
        ensure!(
            !key.is_weak() && self.signature.len() == 128,
            "invalid_signer"
        );
        let bytes = serde_jcs::to_vec(&(domain, &self.payload))?;
        let signature = Signature::from_slice(&hex::decode(&self.signature)?)?;
        key.verify_strict(&bytes, &signature)
            .context("invalid_evidence_signature")
    }
}

/// Pin raw bytes in the separate staging connector. No archive is unpacked
/// and no build process or dependency resolver runs here.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Staged {
    pub(crate) lockfile: String,
    pub(crate) vendor: String,
}

impl Staged {
    pub fn verify(
        lockfile: &[u8],
        vendor: &[u8],
        lock_pin: &str,
        vendor_pin: &str,
    ) -> Result<Self> {
        ensure!(
            !lockfile.is_empty()
                && lockfile.len() <= 4 * 1024 * 1024
                && !vendor.is_empty()
                && vendor.len() <= 256 * 1024 * 1024,
            "missing_or_oversize_dependency"
        );
        let lockfile = hex::encode(Sha256::digest(lockfile));
        let vendor = hex::encode(Sha256::digest(vendor));
        ensure!(
            lockfile == lock_pin && vendor == vendor_pin,
            "dependency_digest_mismatch"
        );
        Ok(Self { lockfile, vendor })
    }
}

/// Trusted assignment, independent of the report. Candidate is the digest
/// of the full repository, base, reviewed edit, proposed commit and grant.
/// The boot and attempt must be freshly allocated by the host and coordinator.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Assignment {
    pub candidate: String,
    pub attempt: String,
    pub generation: u64,
    pub recipient: String,
    pub boot: String,
    pub runtime_qualification: String,
    pub image: String,
    pub inventory: String,
    pub architecture: String,
    pub dependencies: Staged,
    pub limits: Limits,
    pub issued_at: i64,
    pub expires_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Report {
    pub assignment: String,
    pub boot: String,
    pub started_at: i64,
    pub destroyed_at: i64,
    pub dedicated_microvm: bool,
    pub read_only_inputs: bool,
    pub private_scratch: bool,
    pub host_lease_enforced: bool,
    pub interfaces: u32,
    pub credentials: u32,
    pub outbound_bytes: u64,
    pub cancelled: bool,
    pub destroyed: bool,
    pub exit_code: i32,
    pub cpu_millis: u64,
    pub peak_memory_bytes: u64,
    pub peak_scratch_bytes: u64,
    pub peak_processes: u32,
    pub output_bytes: u32,
    pub cost_micros: u64,
}

pub(crate) fn is_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Assignment {
    pub fn id(&self) -> Result<String> {
        ensure!(
            [
                &self.candidate,
                &self.runtime_qualification,
                &self.image,
                &self.inventory,
                &self.dependencies.lockfile,
                &self.dependencies.vendor
            ]
            .iter()
            .all(|v| is_hash(v))
                && matches!(self.architecture.as_str(), "aarch64" | "x86_64")
                && !self.attempt.is_empty()
                && self.generation > 0
                && !self.recipient.is_empty()
                && !self.boot.is_empty()
                && self.issued_at > 0
                && self.issued_at < self.expires_at
                && self.expires_at - self.issued_at <= i64::from(self.limits.seconds)
                && self.limits.seconds <= 3600
                && self.limits.output_bytes <= 65536
                && self.limits.cpu > 0
                && self.limits.processes > 0
                && self.limits.memory_mib > 0
                && self.limits.scratch_mib > 0
                && self.limits.maximum_micros > 0,
            "invalid_build_assignment"
        );
        digest(&(
            REPORT_DOMAIN,
            ["cargo", "test", "--locked", "--offline"],
            self,
        ))
    }

    /// Check the host-signed destruction record before releasing a result.
    /// Failed or missing evidence cannot authorize a later operation.
    pub fn verify(
        &self,
        bytes: &[u8],
        supervisor: &VerifyingKey,
        now: i64,
    ) -> Result<Signed<Report>> {
        ensure!(bytes.len() <= 8192, "oversize_evidence");
        let signed: Signed<Report> = serde_json::from_slice(bytes)?;
        signed.verify(REPORT_DOMAIN, supervisor)?;
        let r = &signed.payload;
        ensure!(
            r.assignment == self.id()?
                && r.boot == self.boot
                && self.issued_at <= r.started_at
                && r.started_at <= r.destroyed_at
                && r.destroyed_at <= now
                && now < self.expires_at
                && r.destroyed
                && !r.cancelled
                && r.exit_code == 0,
            "build_unverified"
        );
        ensure!(
            r.dedicated_microvm
                && r.read_only_inputs
                && r.private_scratch
                && r.host_lease_enforced
                && r.interfaces == 0
                && r.credentials == 0
                && r.outbound_bytes == 0,
            "isolation_unverified"
        );
        let l = &self.limits;
        ensure!(
            r.cpu_millis <= u64::from(l.cpu) * 1000 * u64::from(l.seconds)
                && r.peak_memory_bytes <= u64::from(l.memory_mib) * 1024 * 1024
                && r.peak_scratch_bytes <= u64::from(l.scratch_mib) * 1024 * 1024
                && r.peak_processes > 0
                && r.peak_processes <= l.processes
                && r.output_bytes <= l.output_bytes
                && r.cost_micros <= l.maximum_micros,
            "build_limit_exceeded"
        );
        Ok(signed)
    }
}
