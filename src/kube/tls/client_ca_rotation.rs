//! Rolling trust for built-in human client certificates. The API serving,
//! aggregation, kubelet and ServiceAccount authorities have separate keys.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use aws_lc_rs::{hmac, rand::{SecureRandom, SystemRandom}};
use serde::{Deserialize, Serialize};

use super::{ClientCa, Stored};
use crate::kube::{sa_token::TokenSigner, server::{read_private, write_private}};

const STATE_FILE: &str = "client-ca-state.json";

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct State {
    generation: u64,
    prior_records: Vec<String>,
    active_seed: String,
    overlap: Option<Overlap>,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum Overlap {
    Staged(String),
    Retiring(String),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    state: State,
    authentication: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Bundle {
    api_ca: String,
    previous: String,
    next_seed: String,
}

#[derive(Clone, Copy)]
pub(crate) enum Action<'a> {
    Generate(&'a Path),
    Stage(&'a Path),
    Activate(&'a Path),
    Retire(&'a Path),
}

fn ca(seed: &str) -> Result<ClientCa> {
    ClientCa::derive(STANDARD.decode(seed)?.try_into().map_err(|_| anyhow::anyhow!("invalid human client CA seed"))?)
}

fn fingerprint(cert: &[u8]) -> String {
    hex::encode(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, cert))
}

impl State {
    fn original(stored: &Stored, signer: &TokenSigner) -> Self {
        Self {
            generation: 0,
            prior_records: Vec::new(),
            active_seed: stored.client_ca_seed.clone().unwrap_or_else(|| STANDARD.encode(signer.seed("client-ca"))),
            overlap: None,
        }
    }

    pub(super) fn active(&self) -> Result<ClientCa> {
        ca(&self.active_seed)
    }

    pub(super) fn overlap_certificate(&self) -> Result<Option<Vec<u8>>> {
        match &self.overlap {
            Some(Overlap::Staged(cert) | Overlap::Retiring(cert)) => {
                let cert = STANDARD.decode(cert)?;
                ensure!(super::client_ca_constraints(&cert).is_some(), "invalid client CA overlap certificate");
                Ok(Some(cert))
            }
            None => Ok(None),
        }
    }

    fn parse(bytes: &[u8], stored: &Stored, signer: &TokenSigner) -> Result<Self> {
        let record: Record = serde_json::from_slice(bytes).context("invalid human client CA state")?;
        let authentication = hex::decode(&record.authentication)?;
        let key = state_key(stored, signer);
        hmac::verify(&key, &serde_json::to_vec(&record.state)?, &authentication)
            .map_err(|_| anyhow::anyhow!("human client CA state belongs to a different cluster or was modified"))?;
        let state = record.state;
        let active = state.active()?;
        ensure!(
            matches!((state.generation % 3, &state.overlap), (0, None) | (1, Some(Overlap::Staged(_))) | (2, Some(Overlap::Retiring(_))))
                && u64::try_from(state.prior_records.len()) == Ok(state.generation)
                && state.generation != 0 && state.overlap_certificate()?.as_ref() != Some(&active.cert_der),
            "invalid human client CA rotation phase"
        );
        Ok(state)
    }

    pub(super) fn load(data: Option<&Path>, stored: &Stored, signer: &TokenSigner) -> Result<Self> {
        match data.map(read_record).transpose()?.flatten() {
            Some(bytes) => Self::parse(&bytes, stored, signer),
            None => Ok(Self::original(stored, signer)),
        }
    }

    fn record_hash(&self) -> Result<String> {
        Ok(fingerprint(&serde_json::to_vec(self)?))
    }

    fn descends_from(&self, previous: &Self) -> Result<bool> {
        let index = usize::try_from(previous.generation).context("invalid prior client CA generation")?;
        let hash = previous.record_hash()?;
        Ok(self.prior_records.get(index) == Some(&hash))
    }

    fn follows(&self, previous: &Self) -> Result<bool> {
        if previous.generation.checked_add(1) != Some(self.generation) || !self.descends_from(previous)? {
            return Ok(false);
        }
        Ok(match (&previous.overlap, &self.overlap) {
            (None, Some(Overlap::Staged(_))) | (Some(Overlap::Retiring(_)), None) => self.active_seed == previous.active_seed,
            (Some(Overlap::Staged(next)), Some(Overlap::Retiring(old))) => {
                STANDARD.decode(next)? == self.active()?.cert_der && STANDARD.decode(old)? == previous.active()?.cert_der
            }
            _ => false,
        })
    }
}

fn state_key(stored: &Stored, signer: &TokenSigner) -> hmac::Key {
    let domain = format!("human client CA rotation state {}", crate::kube::join::sha256_hex(&stored.ca_pem));
    hmac::Key::new(hmac::HMAC_SHA256, &signer.seed(&domain))
}

pub(crate) fn read_record(data: &Path) -> Result<Option<Vec<u8>>> {
    match read_private(&data.join(STATE_FILE)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn install_bootstrap(
    data: &Path, record: Option<&[u8]>, identity: &[u8], signer: &TokenSigner,
) -> Result<()> {
    let _lock = lock(data)?;
    let stored: Stored = serde_json::from_slice(identity)?;
    let local = State::load(Some(data), &stored, signer)?;
    if let Some(bytes) = record {
        let incoming = State::parse(bytes, &stored, signer)?;
        ensure!(
            local == incoming || incoming.descends_from(&local)?,
            "the enrollment server has older or conflicting human client CA state"
        );
        if local != incoming {
            save(data, bytes)?;
        }
    } else {
        ensure!(local.generation == 0, "the enrollment server has older human client CA state");
    }
    Ok(())
}

pub(crate) enum Reconcile {
    Unchanged,
    Receive,
    Publish,
}

pub(crate) fn reconcile(
    identity: &[u8], signer: &TokenSigner, local: Option<&[u8]>, shared: Option<&[u8]>,
) -> Result<Reconcile> {
    let stored: Stored = serde_json::from_slice(identity)?;
    let decode = |record: Option<&[u8]>| {
        record.map_or_else(|| Ok(State::original(&stored, signer)), |record| State::parse(record, &stored, signer))
    };
    let local = decode(local)?;
    let shared = decode(shared)?;
    if local == shared {
        Ok(Reconcile::Unchanged)
    } else if shared.descends_from(&local)? {
        Ok(Reconcile::Receive)
    } else if local.follows(&shared)? {
        Ok(Reconcile::Publish)
    } else {
        anyhow::bail!("local and shared human client CA state disagree; stage each phase on all frontends before advancing")
    }
}

/// Seed the canonical etcd identity with a rotation from its existing
/// standalone frontend. A fresh directory has no additional state to seed.
pub(crate) fn seed_shared(data: &Path, identity: &[u8], signer: &TokenSigner) -> Result<Option<Vec<u8>>> {
    let record = read_record(data)?;
    if let Some(bytes) = &record {
        let stored: Stored = serde_json::from_slice(identity)?;
        let state = State::parse(bytes, &stored, signer)?;
        ensure!(state.descends_from(&State::original(&stored, signer))?, "human client CA state does not match the original issuer");
    }
    Ok(record)
}

pub(crate) fn lock(data: &Path) -> Result<File> {
    let lock = OpenOptions::new()
        .create(true).read(true).write(true).mode(0o600).custom_flags(libc::O_NOFOLLOW)
        .open(data.join("client-ca-state.lock"))?;
    ensure!(lock.metadata()?.is_file(), "human client CA lock must be a regular file");
    lock.lock()?;
    Ok(lock)
}

pub(crate) fn save(data: &Path, bytes: &[u8]) -> Result<()> {
    write_private(&data.join(STATE_FILE), bytes)?;
    File::open(data)?.sync_all()?;
    Ok(())
}

pub(crate) fn rotate(data: &Path, action: Action<'_>) -> Result<()> {
    let _lock = lock(data)?;
    let stored: Stored = serde_json::from_slice(&read_private(&data.join("tls.json"))?)?;
    let signer = TokenSigner::from_key(&read_private(&data.join("sa.key"))?)?;
    let mut state = State::load(Some(data), &stored, &signer)?;
    let api_ca = crate::kube::join::sha256_hex(&stored.ca_pem);
    let active = state.active()?;
    let active_fingerprint = fingerprint(&active.cert_der);

    let input = match action {
        Action::Generate(output) => {
            ensure!(state.overlap.is_none(), "finish the existing client CA rotation first");
            let mut seed = [0; 32];
            SystemRandom::new().fill(&mut seed).map_err(|_| anyhow::anyhow!("generate human client CA key"))?;
            let bundle = Bundle { api_ca, previous: active_fingerprint, next_seed: STANDARD.encode(seed) };
            let parent = output.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
            let mut file = tempfile::NamedTempFile::new_in(parent)?;
            file.write_all(&serde_json::to_vec(&bundle)?)?;
            file.as_file().sync_all()?;
            file.persist_noclobber(output).context("create a new client CA rotation bundle; the output path must be unused")?;
            File::open(parent)?.sync_all()?;
            return Ok(());
        }
        Action::Stage(path) | Action::Activate(path) | Action::Retire(path) => path,
    };
    let bundle: Bundle = serde_json::from_slice(&read_private(input)?)?;
    ensure!(bundle.api_ca == api_ca, "rotation bundle belongs to a different API CA");
    let next = ca(&bundle.next_seed)?;
    let next_fingerprint = fingerprint(&next.cert_der);
    ensure!(bundle.previous != next_fingerprint, "rotation bundle repeats the previous issuer");
    let staged = Overlap::Staged(STANDARD.encode(&next.cert_der));
    let previous_record = state.record_hash()?;
    match action {
        Action::Stage(_) => {
            ensure!(active_fingerprint == bundle.previous, "rotation bundle does not match the active issuer");
            if state.overlap.as_ref() == Some(&staged) {
                return Ok(());
            }
            ensure!(state.overlap.is_none(), "a different rotation is already in progress");
            state.overlap = Some(staged);
        }
        Action::Activate(_) => {
            if active_fingerprint == next_fingerprint {
                return Ok(());
            }
            ensure!(active_fingerprint == bundle.previous && state.overlap == Some(staged), "stage this rotation bundle before activating it");
            state.active_seed = bundle.next_seed;
            state.overlap = Some(Overlap::Retiring(STANDARD.encode(active.cert_der)));
        }
        Action::Retire(_) => {
            ensure!(active_fingerprint == next_fingerprint, "activate this rotation bundle before retiring its previous issuer");
            match state.overlap_certificate()? {
                Some(previous) if matches!(state.overlap, Some(Overlap::Retiring(_))) && fingerprint(&previous) == bundle.previous => {}
                Some(_) => anyhow::bail!("rotation bundle does not match the overlap issuer"),
                None => return Ok(()),
            }
            state.overlap = None;
        }
        Action::Generate(_) => unreachable!(),
    }
    state.generation = state.generation.checked_add(1).context("human client CA rotation generation exhausted")?;
    state.prior_records.push(previous_record);
    let authentication = hex::encode(hmac::sign(&state_key(&stored, &signer), &serde_json::to_vec(&state)?).as_ref());
    save(data, &serde_json::to_vec(&Record { state, authentication })?)
}
