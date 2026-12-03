//! Rolling trust for built-in human client certificates. The API serving,
//! aggregation, kubelet and ServiceAccount authorities have separate keys.

use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use super::{ClientCa, Stored};
use crate::kube::{sa_token::TokenSigner, server::{read_private, write_private}};

const STATE_FILE: &str = "client-ca-state.json";

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct State {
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
    hex::encode(ring::digest::digest(&ring::digest::SHA256, cert))
}

impl State {
    fn original(stored: &Stored, signer: &TokenSigner) -> Self {
        Self {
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

    fn read(data: &Path) -> Result<Option<Self>> {
        let Some(bytes) = read_record(data)? else { return Ok(None) };
        Self::parse(&bytes).map(Some)
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        let state: Self = serde_json::from_slice(bytes).context("invalid human client CA state")?;
        let active = state.active()?;
        ensure!(state.overlap_certificate()?.as_ref() != Some(&active.cert_der), "human client CA overlap repeats the active certificate");
        Ok(state)
    }

    pub(super) fn load(data: Option<&Path>, stored: &Stored, signer: &TokenSigner) -> Result<Self> {
        Ok(match data.map(Self::read).transpose()?.flatten() {
            Some(state) => state,
            None => Self::original(stored, signer),
        })
    }
}

pub(crate) fn read_record(data: &Path) -> Result<Option<Vec<u8>>> {
    match read_private(&data.join(STATE_FILE)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn install_bootstrap(data: &Path, record: Option<&[u8]>) -> Result<()> {
    let _lock = lock(data)?;
    let incoming = record.map(State::parse).transpose()?;
    if let Some(current) = State::read(data)? {
        ensure!(incoming.as_ref() == Some(&current), "local human client CA state differs from the enrollment server; use matching state before resuming");
    } else if let Some(bytes) = record {
        save(data, bytes)?;
    }
    Ok(())
}

fn lock(data: &Path) -> Result<File> {
    let lock = OpenOptions::new()
        .create(true).read(true).write(true).mode(0o600).custom_flags(libc::O_NOFOLLOW)
        .open(data.join("client-ca-state.lock"))?;
    ensure!(lock.metadata()?.is_file(), "human client CA lock must be a regular file");
    lock.lock()?;
    Ok(lock)
}

fn save(data: &Path, bytes: &[u8]) -> Result<()> {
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
            return write_private(output, &serde_json::to_vec(&bundle)?);
        }
        Action::Stage(path) | Action::Activate(path) | Action::Retire(path) => path,
    };
    let bundle: Bundle = serde_json::from_slice(&read_private(input)?)?;
    ensure!(bundle.api_ca == api_ca, "rotation bundle belongs to a different API CA");
    let next = ca(&bundle.next_seed)?;
    let next_fingerprint = fingerprint(&next.cert_der);
    ensure!(bundle.previous != next_fingerprint, "rotation bundle repeats the previous issuer");
    let staged = Overlap::Staged(STANDARD.encode(&next.cert_der));
    match action {
        Action::Stage(_) => {
            ensure!(active_fingerprint == bundle.previous, "rotation bundle does not match the active issuer");
            ensure!(state.overlap.as_ref().is_none_or(|current| *current == staged), "a different rotation is already in progress");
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
    save(data, &serde_json::to_vec(&state)?)
}
