//! The trusted caller starts the paired Python supervisor. It approves the
//! fixed code inventory independently and passes only two verification keys
//! to this process. No path, project or command can come from the guest.
use super::*;
use crate::environment::{
    Limits,
    offline::{Assignment, Report, Signed, Staged, is_hash},
};
use anyhow::Context;
use ed25519_dalek::VerifyingKey;
use serde::Deserialize;
use std::io::{self, IsTerminal, Read, Write};

const SOURCE_DOMAIN: &str = "litek8s.actors/repository-release/v1";
const MAX_REPLY: u64 = 16_384;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stock {
    source: String,
    lock: String,
    manifest: String,
    vendor: BTreeMap<String, String>,
    fixture: String,
}

fn sha(data: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(data))
}

impl Stock {
    fn load() -> Result<Self> {
        Ok(serde_json::from_str(include_str!("stock.json"))?)
    }

    fn files(&self) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("src/lib.rs".into(), self.source.clone()),
            ("Cargo.lock".into(), self.lock.clone()),
            ("Cargo.toml".into(), self.manifest.clone()),
            ("private.txt".into(), "excluded\n".into()),
        ])
    }

    fn matches(&self, export: &handoff::Export) -> bool {
        export.files.get("src/lib.rs") == Some(&self.source)
            && export.files.get("Cargo.toml") == Some(&self.manifest)
    }

    fn verify_git_inputs(&self, repo: &Disposable, candidate: &Candidate) -> Result<Staged> {
        let blob = |name| repo.git.file(&candidate.head, name);
        let source = blob("src/lib.rs")?;
        let lock = blob("Cargo.lock")?;
        let manifest = blob("Cargo.toml")?;
        let vendor = serde_jcs::to_vec(&self.vendor)?;
        let mut files = self.vendor.clone();
        files.insert("src/lib.rs".into(), sha(&source));
        files.insert("Cargo.lock".into(), sha(&lock));
        files.insert("Cargo.toml".into(), sha(&manifest));
        let record = json!({"case":"pass","recipe":["cargo","test","--locked","--offline"],
            "source":candidate.original_sha256, "patch":digest(&[&candidate.patch.path,&candidate.patch.before,&candidate.patch.after])?,
            "reviewed":sha(&source),"lockfile":sha(&lock),"vendor":sha(&vendor),"files":files});
        ensure!(
            digest(&record)? == self.fixture && candidate.proposed_sha256 == sha(&source),
            "different_recipe_inputs"
        );
        Staged::verify(
            lock.as_bytes(),
            &vendor,
            &sha(&self.lock),
            &digest(&self.vendor)?,
        )
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Permission {
    challenge: String,
    fixture: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Reply {
    permission: Signed<Permission>,
    attempt: String,
    issued_at: i64,
    boot: String,
    image: String,
    inventory: String,
    runtime: String,
    machine_report: Signed<Report>,
    report: Signed<Report>,
}

fn clock() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

fn parse_key(pin: &str) -> Result<VerifyingKey> {
    ensure!(is_hash(pin), "invalid_issuer_pin");
    let mut bytes = [0u8; 32];
    hex::decode_to_slice(pin, &mut bytes)?;
    let key = VerifyingKey::from_bytes(&bytes)?;
    ensure!(!key.is_weak(), "invalid_issuer");
    Ok(key)
}

fn verify(
    challenge: &Value,
    dependencies: Staged,
    reply: &Reply,
    source: &VerifyingKey,
    host: &VerifyingKey,
    now: i64,
) -> Result<Assignment> {
    ensure!(
        source != host && !source.is_weak() && !host.is_weak(),
        "separate_issuers_required"
    );
    reply.permission.verify(SOURCE_DOMAIN, source)?;
    let permit = &reply.permission.payload;
    ensure!(
        permit.challenge == digest(challenge)?
            && permit.fixture == challenge["fixture"]
            && reply.issued_at >= challenge["issuedAt"].as_i64().context("missing_issue")?
            && reply.issued_at <= now
            && reply.attempt.len() == 32
            && reply.attempt.bytes().all(|b| b.is_ascii_hexdigit()),
        "wrong_build_release"
    );
    let mut build = Assignment {
        candidate: permit.fixture.clone(),
        attempt: reply.attempt.clone(),
        generation: 1,
        recipient: "user/disposable".into(),
        boot: reply.boot.clone(),
        runtime_qualification: reply.runtime.clone(),
        image: reply.image.clone(),
        inventory: reply.inventory.clone(),
        architecture: "x86_64".into(),
        dependencies,
        limits: Limits {
            cpu: 2,
            memory_mib: 3072,
            scratch_mib: 128,
            processes: 48,
            seconds: 90,
            output_bytes: 32768,
            maximum_micros: 1,
        },
        issued_at: reply.issued_at,
        expires_at: reply.issued_at.checked_add(90).context("lease_overflow")?,
    };
    // Check the actual machine's original signed record, then the same
    // supervisor's separate binding to this repository, grant and revision.
    build.verify(&serde_json::to_vec(&reply.machine_report)?, host, now)?;
    build.candidate = challenge["candidateId"]
        .as_str()
        .context("missing_candidate")?
        .into();
    build.generation = challenge["generation"]
        .as_u64()
        .context("missing_generation")?;
    build.runtime_qualification = challenge["approved"]
        .as_str()
        .context("missing_manifest")?
        .into();
    build.verify(&serde_json::to_vec(&reply.report)?, host, now)?;
    let mut machine = reply.machine_report.payload.clone();
    machine.assignment = build.id()?;
    ensure!(
        digest(&machine)? == digest(&reply.report.payload)?
            && machine.peak_memory_bytes > 0
            && machine.output_bytes > 0,
        "changed_host_observation"
    );
    Ok(build)
}

/// Read the same two allowed files through Git that the isolated build
/// connector will verify. No repository path or ref can be supplied.
pub fn snapshot(git: &Path, git_pin: &str) -> Result<Value> {
    let mut review = fixture().0;
    review.binding.owner = "user/disposable".into();
    review.binding.expires_at = clock() + 60;
    review.readable = BTreeSet::from(["src/lib.rs".into(), "Cargo.toml".into()]);
    review.editable.clear();
    let repo = Disposable::create(git, git_pin, Stock::load()?.files(), &review)?;
    let visible = repo.snapshot(&review, clock())?;
    let snapshot: crate::harness::connected::Snapshot = serde_json::from_value(json!({
        "files":{"src/lib.rs":visible.read("src/lib.rs")?,"Cargo.toml":visible.read("Cargo.toml")?},
        "editable":"src/lib.rs"
    }))?;
    ensure!(
        repo.base == STOCK_BASE && snapshot.digest()? == STOCK_SNAPSHOT,
        "stock_snapshot_changed"
    );
    Ok(json!({"snapshot":snapshot,"repository":stock_repository()}))
}

/// The two visible inputs of the paired fixture must yield exactly the
/// same base and proposed commit IDs at inspection and build release.
pub(super) fn inspection_files(export: &handoff::Export) -> Result<BTreeMap<String, String>> {
    let stock = Stock::load()?;
    Ok(if stock.matches(export) {
        stock.files()
    } else {
        export.files.clone()
    })
}

fn exercise(
    git: &Path,
    git_pin: &str,
    approved: &str,
    source: VerifyingKey,
    host: VerifyingKey,
    export: Option<(&Path, &str)>,
    exchange: impl FnOnce(&Value) -> Result<Vec<u8>>,
) -> Result<Value> {
    ensure!(is_hash(approved) && source != host, "invalid_kvm_pins");
    let stock = Stock::load()?;
    let (mut review, _, mut patch) = fixture();
    if let Some((path, pin)) = export {
        // A worker may propose an edit. This host is only qualified for
        // the pinned synthetic recipe and two exact input blobs. The lock
        // and dependency inventory always come from the supervisor.
        let data = handoff::Export::load(path, pin)?;
        ensure!(
            data.requested && stock.matches(&data),
            "unsupported_offline_inputs"
        );
        patch = data.patch;
        review.binding.run = pin.to_owned();
    }
    let issued = clock();
    review.binding.owner = "user/disposable".into();
    review.binding.expires_at = issued + 180;
    review.readable = BTreeSet::from([
        "src/lib.rs".into(),
        "Cargo.toml".into(),
        "Cargo.lock".into(),
    ]);
    let repo = Disposable::create(git, git_pin, stock.files(), &review)?;
    ensure!(repo.base == STOCK_BASE, "repository_base_changed");
    let snapshot = repo.snapshot(&review, clock())?;
    ensure!(snapshot.read("private.txt").is_err(), "unapproved_read");
    let candidate = repo.stage(&review, clock(), patch)?;
    let staged = stock.verify_git_inputs(&repo, &candidate)?;
    let mut challenge = json!({"approved":approved,"candidate":candidate,"candidateId":digest(&candidate)?,
        "fixture":stock.fixture,"generation":review.binding.generation+1,
        "issuedAt":issued,"recipient":review.binding.owner,
        "reviewExpiresAt":review.binding.expires_at});
    if let Some((_, pin)) = export {
        challenge["reviewSha256"] = json!(pin);
    }
    let bytes = exchange(&challenge)?;
    ensure!(bytes.len() <= MAX_REPLY as usize, "excessive_kvm_reply");
    let reply: Reply = serde_json::from_slice(&bytes)?;
    let build = verify(&challenge, staged, &reply, &source, &host, clock())?;
    let publication = publication::simulate_lost_responses(
        &repo,
        &review,
        &candidate,
        &build,
        &serde_json::to_vec(&reply.report)?,
        host,
        clock,
    )?;
    Ok(
        json!({"mode":"disposable-kvm","challenge":challenge,"assignment":build,"evidence":reply,
        "review":review,"publication":publication,"livePublication":false,"siteQualified":false,
        "projectCodeExecuted":false,"syntheticRecipeExecuted":true}),
    )
}

/// One JSON challenge followed by one bounded response on inherited private
/// pipes. The wrapper owns the subprocess deadline. No endpoint is opened.
pub fn paired(
    git: &Path,
    git_pin: &str,
    approved: &str,
    source_key: &str,
    supervisor_key: &str,
    export: Option<(&Path, &str)>,
) -> Result<Value> {
    ensure!(
        !io::stdin().is_terminal() && !io::stdout().is_terminal(),
        "private_pipes_required"
    );
    exercise(
        git,
        git_pin,
        approved,
        parse_key(source_key)?,
        parse_key(supervisor_key)?,
        export,
        |challenge| {
            let mut out = io::stdout().lock();
            writeln!(out, "{challenge}")?;
            out.flush()?;
            let mut bytes = vec![];
            io::stdin()
                .lock()
                .take(MAX_REPLY + 1)
                .read_to_end(&mut bytes)?;
            Ok(bytes)
        },
    )
}
