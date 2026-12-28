//! Test-only issuer for the disposable repository command. Its ephemeral
//! supervisor cannot enroll a runtime or qualify an image at a site.
use super::*;
use crate::environment::{
    Limits,
    offline::{Assignment, REPORT_DOMAIN, Report, Signed, Staged},
};
use ed25519_dalek::SigningKey;

pub(super) fn ephemeral() -> Result<SigningKey> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("signing_entropy"))?;
    Ok(SigningKey::from_bytes(&bytes))
}

pub(super) fn simulated(
    candidate: &Candidate,
    review: &Review,
    now: i64,
) -> Result<(Assignment, SigningKey, Signed<Report>)> {
    let key = ephemeral()?;
    let lock = b"fixture lockfile";
    let vendor = b"fixture vendor bundle";
    let dependencies = Staged::verify(
        lock,
        vendor,
        &hex::encode(Sha256::digest(lock)),
        &hex::encode(Sha256::digest(vendor)),
    )?;
    let approved = Assignment {
        candidate: digest(&candidate)?,
        attempt: "build-9".into(),
        generation: review.binding.generation + 1,
        recipient: review.binding.owner.clone(),
        boot: hex::encode(ephemeral()?.verifying_key().to_bytes()),
        runtime_qualification: digest(&"simulated-only")?,
        image: digest(&"fixture-rust-image")?,
        inventory: digest(&"fixture-toolchain")?,
        architecture: std::env::consts::ARCH.into(),
        dependencies,
        limits: Limits {
            cpu: 1,
            memory_mib: 64,
            scratch_mib: 8,
            processes: 16,
            seconds: 60,
            output_bytes: 4096,
            maximum_micros: 20,
        },
        issued_at: now - 5,
        expires_at: now + 20,
    };
    let report = Report {
        assignment: approved.id()?,
        boot: approved.boot.clone(),
        started_at: now - 4,
        destroyed_at: now - 1,
        dedicated_microvm: true,
        read_only_inputs: true,
        private_scratch: true,
        host_lease_enforced: true,
        interfaces: 0,
        credentials: 0,
        outbound_bytes: 0,
        cancelled: false,
        destroyed: true,
        exit_code: 0,
        cpu_millis: 120,
        peak_memory_bytes: 8 * 1024 * 1024,
        peak_scratch_bytes: 4096,
        peak_processes: 3,
        output_bytes: 128,
        cost_micros: 8,
    };
    Ok((
        approved,
        key.clone(),
        Signed::issue(report, REPORT_DOMAIN, &key)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_host_evidence_is_bound_to_build_and_teardown() -> Result<()> {
        let (review, _, patch) = fixture();
        let candidate = Candidate {
            repository: "r".into(),
            base: "base".into(),
            head: "head".into(),
            grant: "authority".into(),
            patch,
            offset: 17,
            original_sha256: "old".into(),
            proposed_sha256: "new".into(),
        };
        let now = review.binding.expires_at - 60;
        let (assignment, host, report) = simulated(&candidate, &review, now)?;
        let bytes = serde_json::to_vec(&report)?;
        let key = host.verifying_key();
        assignment.verify(&bytes, &key, now)?;
        assert!(
            assignment
                .verify(&bytes, &key, assignment.expires_at)
                .is_err()
        );
        assert!(
            assignment
                .verify(&bytes, &ephemeral()?.verifying_key(), now)
                .is_err()
        );
        assert!(assignment.verify(&[], &key, now).is_err());
        assert!(assignment.verify(&[0; 8193], &key, now).is_err());
        assert!(Staged::verify(&[], b"missing", "x", "y").is_err());
        assert!(Staged::verify(b"lock", b"tampered", "x", "y").is_err());
        let mut changed = assignment.clone();
        changed.dependencies.vendor = digest(&"unapproved bundle")?;
        assert!(changed.verify(&bytes, &key, now).is_err());
        changed = assignment.clone();
        changed.recipient = "other user".into();
        assert!(changed.verify(&bytes, &key, now).is_err());
        let invalid: &[fn(&mut Report)] = &[
            |r| r.destroyed = false,
            |r| r.cancelled = true,
            |r| r.interfaces = 1,
            |r| r.credentials = 1,
            |r| r.boot = "previous boot".into(),
            |r| r.exit_code = 1,
            |r| r.peak_memory_bytes = u32::MAX as u64,
            |r| r.peak_processes = 100,
            |r| r.outbound_bytes = 1,
            |r| r.output_bytes = 9999,
            |r| r.host_lease_enforced = false,
            |r| r.dedicated_microvm = false,
            |r| r.cpu_millis = 60001,
            |r| r.peak_scratch_bytes = 10 * 1024 * 1024,
            |r| r.cost_micros = 21,
            |r| r.destroyed_at += 50,
        ];
        for edit in invalid {
            let mut payload = report.payload.clone();
            edit(&mut payload);
            let forged = Signed::issue(payload, REPORT_DOMAIN, &host)?;
            assert!(
                assignment
                    .verify(&serde_json::to_vec(&forged)?, &key, now)
                    .is_err()
            );
        }
        Ok(())
    }
}
