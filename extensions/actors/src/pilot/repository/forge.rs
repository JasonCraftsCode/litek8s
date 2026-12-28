//! Local test forge. An independent peer authenticates a bounded command on
//! a private stream and atomically installs the effect and its lookup proof
//! in the disposable Git ref store. No configurable URL or push transport.
use super::{Disposable, MAIN, evidence::ephemeral};
use crate::{
    contract::digest,
    environment::offline::{Signed, is_hash},
};
use anyhow::{Context, Result, ensure};
use ed25519_dalek::{SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    thread,
    time::Duration,
};

const COMMAND: &str = "litek8s.actors/disposable-forge-command/v1";
const RECEIPT: &str = "litek8s.actors/disposable-forge-receipt/v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    CreateBranch,
    OpenPullRequest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Target {
    pub repository: String,
    pub base: String,
    pub head: String,
    pub candidate: String,
    pub branch: String,
    pub action: Action,
    pub branch_receipt: Option<String>,
}

impl Target {
    pub fn operation(&self) -> Result<String> {
        digest(&(
            COMMAND,
            &self.repository,
            &self.base,
            &self.head,
            self.action,
        ))
    }
    fn receipt_ref(&self) -> Result<String> {
        Ok(format!("refs/actors/receipts/{}", self.operation()?))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Receipt {
    pub target: Target,
    pub operation: String,
    pub approval: String,
    pub pull_request: Option<u32>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    /// Lookup has no write path, even when the receipt does not exist.
    lookup: bool,
    expected: Receipt,
}

pub(super) struct Forge {
    signer: SigningKey,
    client: VerifyingKey,
}

impl Forge {
    pub(super) fn new(client: VerifyingKey) -> Result<Self> {
        Ok(Self {
            signer: ephemeral()?,
            client,
        })
    }

    pub(super) fn verify_receipt(&self, proof: &Signed<Receipt>, expected: &Receipt) -> Result<()> {
        proof.verify(RECEIPT, &self.signer.verifying_key())?;
        ensure!(
            &proof.payload == expected && expected.operation == expected.target.operation()?,
            "receipt_mismatch"
        );
        Ok(())
    }

    fn read(&self, repo: &Disposable, target: &Target) -> Result<Signed<Receipt>> {
        let oid = repo.git.tip(&target.receipt_ref()?)?;
        let bytes = repo.git.run(&["cat-file", "blob", &oid], &[], None)?;
        let receipt: Signed<Receipt> = serde_json::from_str(&bytes)?;
        receipt.verify(RECEIPT, &self.signer.verifying_key())?;
        ensure!(
            &receipt.payload.target == target && receipt.payload.operation == target.operation()?,
            "receipt_mismatch"
        );
        Ok(receipt)
    }

    fn serve(&self, repo: &Disposable, mut stream: UnixStream) -> Result<()> {
        let request: Signed<Request> = serde_json::from_slice(&bounded(&mut stream)?)?;
        request.verify(COMMAND, &self.client)?;
        let expected = request.payload.expected;
        let t = &expected.target;
        ensure!(
            t.repository == repo.repository
                && t.base == repo.base
                && t.head.len() == 40
                && t.head.bytes().all(|v| v.is_ascii_hexdigit())
                && is_hash(&t.candidate)
                && t.branch == format!("refs/heads/agent/{}", t.candidate)
                && expected.operation == t.operation()?
                && is_hash(&expected.approval)
                && expected.pull_request
                    == match t.action {
                        Action::CreateBranch => None,
                        Action::OpenPullRequest => Some(1),
                    },
            "wrong_forge_target"
        );
        let response = if request.payload.lookup {
            self.read(repo, t)?
        } else {
            ensure!(
                repo.git.oid(
                    &["rev-parse", "--verify", &format!("{}^", t.head)],
                    &[],
                    None
                )? == t.base,
                "unexpected_parent"
            );
            let signed = Signed::issue(expected.clone(), RECEIPT, &self.signer)?;
            let oid = repo.git.blob(&serde_jcs::to_vec(&signed)?)?;
            let mut transaction = format!("start\nverify {MAIN} {}\n", t.base);
            match t.action {
                Action::CreateBranch => {
                    ensure!(t.branch_receipt.is_none(), "unexpected_branch_proof");
                    transaction.push_str(&format!("create {} {}\n", t.branch, t.head));
                }
                Action::OpenPullRequest => {
                    let branch = Target {
                        action: Action::CreateBranch,
                        branch_receipt: None,
                        ..t.clone()
                    };
                    let proof = self.read(repo, &branch)?;
                    ensure!(
                        t.branch_receipt.as_ref() == Some(&digest(&proof)?),
                        "invalid_branch_receipt"
                    );
                    // The head and both base and receipt refs must still match
                    // when the forge atomically opens its single review slot.
                    let branch_ref = branch.receipt_ref()?;
                    let proof_oid = repo.git.blob(&serde_jcs::to_vec(&proof)?)?;
                    transaction.push_str(&format!("verify {} {}\nverify {branch_ref} {proof_oid}\ncreate refs/actors/pull-requests/1 {oid}\n",t.branch,t.head));
                }
            }
            transaction.push_str(&format!(
                "create {} {oid}\nprepare\ncommit\n",
                t.receipt_ref()?
            ));
            repo.git
                .run(&["update-ref", "--stdin"], transaction.as_bytes(), None)?;
            signed
        };
        stream.write_all(&serde_jcs::to_vec(&response)?)?;
        Ok(())
    }

    /// Drop the reply only after the forge returns. The coordinator must
    /// retain an issued operation and query the independently signed receipt.
    pub(super) fn call(
        &self,
        repo: &Disposable,
        client: &SigningKey,
        expected: Receipt,
        lookup: bool,
        lose_reply: bool,
    ) -> Result<Signed<Receipt>> {
        let request = Signed::issue(
            Request {
                expected: expected.clone(),
                lookup,
            },
            COMMAND,
            client,
        )?;
        let (mut local, peer) = UnixStream::pair()?;
        for stream in [&local, &peer] {
            stream.set_read_timeout(Some(Duration::from_secs(15)))?;
            stream.set_write_timeout(Some(Duration::from_secs(15)))?;
        }
        let bytes = thread::scope(|scope| -> Result<Vec<u8>> {
            let server = scope.spawn(|| self.serve(repo, peer));
            local.write_all(&serde_jcs::to_vec(&request)?)?;
            local.shutdown(Shutdown::Write)?;
            let response = bounded(&mut local)?;
            server
                .join()
                .map_err(|_| anyhow::anyhow!("forge_peer_failed"))??;
            ensure!(!lose_reply, "response_lost");
            Ok(response)
        })?;
        let proof: Signed<Receipt> =
            serde_json::from_slice(&bytes).context("invalid_forge_response")?;
        self.verify_receipt(&proof, &expected)?;
        Ok(proof)
    }
}

fn bounded(stream: &mut UnixStream) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stream.take(8193).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 8192, "forge_frame_too_large");
    Ok(bytes)
}
