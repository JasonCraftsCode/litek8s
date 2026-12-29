//! Controller for the separately built, operator-pinned Rig worker.
use super::{native, *};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Permissions},
    io::Read,
    os::unix::fs::PermissionsExt,
    path::Path,
};

pub fn trial(worker: &Path, worker_sha256: &str) -> Result<Value> {
    ensure!(cfg!(target_os = "macos"), "missing_macos_process_sandbox");
    ensure!(
        worker.is_absolute() && worker.is_file() && worker_sha256.len() == 64,
        "invalid_rig_pin"
    );
    let mut bytes = Vec::new();
    File::open(worker)?
        .take(128 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 128 * 1024 * 1024 && hex::encode(Sha256::digest(&bytes)) == worker_sha256,
        "rig_pin_mismatch"
    );
    let root = tempfile::Builder::new()
        .prefix("actors-rig-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()?;
    let binary = root.path().join("worker");
    let size = bytes.len();
    fs::write(&binary, bytes)?;
    fs::set_permissions(&binary, Permissions::from_mode(0o500))?;
    let results = native::trial(root.path(), native::Sdk::Rig)?;
    root.close()?;
    Ok(
        json!({"sdk":"rig-agent@0.47.2","workerSha256":worker_sha256,"liveModel":false,
        "siteQualified":false,"results":results["results"],"repeatReview":results["repeatReview"],"measurement":results["measurement"],
        "inventory":{"sdk":"0.47.2","stagedBytes":size,"files":1,"dependencyLockSha256":measurement::sha(include_bytes!("Cargo.lock"))},"cleanup":"confirmed"}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    model: String,
    turn: usize,
    history: Vec<Value>,
    prompt: Value,
    tools: Vec<Value>,
}

pub(crate) fn capture(bytes: &str, turn: usize) -> Result<Vec<u8>> {
    ensure!(
        bytes.len() <= 32768 && !bytes.contains("unapproved-project-instructions"),
        "invalid_rig_context"
    );
    let request: Request = serde_json::from_str(bytes)?;
    ensure!(
        request.model == "code-review"
            && request.turn == turn + 1
            && request.history.len() == turn * 2
            && request.prompt.is_object(),
        "invalid_rig_turn"
    );
    let mut tools = Vec::new();
    for tool in request.tools {
        let name = &tool["name"];
        let parameters = &tool["parameters"];
        ensure!(
            name.is_string()
                && tool == json!({"name":name,"description":name,"parameters":parameters}),
            "invalid_rig_tool"
        );
        tools.push(json!({"name":name,"parameters":parameters}));
    }
    Ok(serde_jcs::to_vec(
        &json!({"model":request.model,"tools":tools}),
    )?)
}
