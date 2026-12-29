//! Import a worker's proposal as untrusted data. An export digest
//! identifies one file. A local inspection only creates an unreferenced
//! commit in a fresh disposable repository. A build has a separate release.
use super::*;
use crate::{
    environment::{digest as pin, offline::is_hash},
    harness::{Catalog, connected::Snapshot},
};
use anyhow::Context;
use std::{fs::File, io::Read};

pub(super) struct Export {
    pub files: BTreeMap<String, String>,
    pub patch: Patch,
    pub requested: bool,
    pinned: bool,
    summary: Value,
}

fn tool(name: &str, arguments: &Value) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}})
}

impl Export {
    pub(super) fn load(path: &Path, sha256: &str) -> Result<Self> {
        ensure!(path.is_file() && is_hash(sha256), "invalid_review_export");
        let mut bytes = vec![];
        File::open(path)?.take(65537).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= 65536 && hex::encode(Sha256::digest(&bytes)) == sha256,
            "review_export_changed"
        );
        let document = crate::api::parse_object(&bytes)?;
        let intent = &document["intent"];
        let run = &intent["run"];
        let artifacts = &document["artifacts"];
        let binding: Binding = serde_json::from_value(intent["binding"].clone())?;
        let catalog: Catalog = serde_json::from_value(intent["catalog"].clone())?;
        let snapshot: Snapshot = serde_json::from_value(artifacts["snapshot"].clone())?;
        ensure!(
            document["status"] == "approved"
                && document["assignment"]["attempt"] == binding.attempt
                && document["assignment"]["phase"] == "cleaned"
                && document["assignment"]["outcome"] == "succeeded"
                && document["unresolved"] == false
                && document["result"]["output"]
                    .as_str()
                    .is_some_and(|text| (1..=4096).contains(&text.len()))
                && document["result"] == json!({"output":artifacts["output"]})
                && document["digest"] == digest(intent)?
                && document["runId"] == binding.run
                && run["run"] == binding.run
                && run["attempt"] == binding.attempt
                && run["generation"] == binding.generation
                && run["deadline"] == binding.expires_at
                && !binding.run.is_empty()
                && !binding.attempt.is_empty()
                && binding.generation > 0
                && intent["snapshotDigest"] == snapshot.digest()?
                && intent["catalogDigest"] == pin(&catalog)?,
            "inconsistent_review_export"
        );
        let skills = snapshot.skill_pins()?;
        ensure!(
            if skills.is_empty() {
                intent.get("skills").is_none()
            } else {
                intent["skills"] == json!(skills)
            },
            "skill_pin_changed"
        );
        let patch = &artifacts["patch"];
        let proposal = snapshot.mcp(&binding, &catalog, None, &tool("propose_patch", patch))?;
        let request = artifacts.get("testRequest");
        if let Some(test) = request {
            let call = tool("request_test", &json!({"recipe":"rust-test@3"}));
            let pending = snapshot.mcp(&binding, &catalog, Some(patch), &call)?;
            ensure!(pending["testRequest"] == *test, "changed_test_request");
        }
        let mut summary = json!({
            "sha256":sha256, "intentDigest":document["digest"], "run":binding.run,
            "attempt":binding.attempt, "generation":binding.generation,
            "snapshotDigest":intent["snapshotDigest"], "catalogDigest":intent["catalogDigest"],
            "patchDigest":proposal["response"]["result"]["content"][0]["text"],
            "testRequest":request, "authorityImported":false
        });
        let repository = intent.get("repository");
        if let Some(pin) = repository {
            ensure!(
                *pin == stock_repository()
                    && snapshot.clone().repository_snapshot().digest()? == STOCK_SNAPSHOT,
                "repository_pin_changed"
            );
            if request.is_some() || intent.get("testScope").is_some() {
                ensure!(
                    intent["testScope"] == stock_test_scope(),
                    "test_scope_changed"
                );
            }
            summary["repository"] = pin.clone();
        }
        Ok(Self {
            pinned: repository.is_some(),
            files: snapshot.into_files(),
            patch: serde_json::from_value(patch.clone())?,
            requested: request.is_some(),
            summary,
        })
    }
}

pub fn stage(git: &Path, git_pin: &str, path: &Path, sha256: &str) -> Result<Value> {
    let export = Export::load(path, sha256)?;
    let clock = || time::OffsetDateTime::now_utc().unix_timestamp();
    // Use a fresh, local scope. No identity, lease, actor rights, spending
    // authority or reviewer decision from the export is reusable here.
    let mut review = fixture().0;
    review.binding.owner = "user/disposable".into();
    review.binding.run = sha256.into();
    review.binding.expires_at = clock() + 60;
    review.readable = export.files.keys().cloned().collect();
    review.editable = BTreeSet::from([export.patch.path.clone()]);
    let repo = Disposable::create(git, git_pin, kvm::inspection_files(&export)?, &review)?;
    let snapshot = repo.snapshot(&review, clock())?;
    ensure!(
        snapshot.base() == pin(&export.files)? && (!export.pinned || repo.base == STOCK_BASE),
        "repository_base_changed"
    );
    let candidate = repo.stage(&review, clock(), export.patch)?;
    let expected = export
        .files
        .get(&candidate.patch.path)
        .context("missing_base_blob")?
        .replacen(&candidate.patch.before, &candidate.patch.after, 1);
    ensure!(
        repo.git.file(&candidate.head, &candidate.patch.path)? == expected
            && repo.git.tip(MAIN)? == candidate.base,
        "candidate_changed"
    );
    Ok(
        json!({"mode":"disposable-inspection","reviewExport":export.summary,
        "candidate":candidate,"projectCodeExecuted":false,"testStarted":false,
        "publicationAuthorized":false,"livePublication":false}),
    )
}
