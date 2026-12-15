//! Encrypted, resumable recovery sets on a locally mounted backup target.
//! The manifest is the commit record. Chunk names are keyed so that an
//! observer of the target cannot test guesses for the contents of a Secret.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use aws_lc_rs::aead::{AES_256_GCM, Aad, Nonce, RandomizedNonceKey};
use aws_lc_rs::hmac;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::Manifest;

const CHUNK: usize = 4 << 20;
const MAX_MANIFEST: usize = 64 << 20;
const MANIFEST: &str = "manifest.v1";

#[derive(Serialize, Deserialize)]
pub(super) struct Content {
    pub bytes: u64,
    pub sha256: String,
    chunks: Vec<String>,
}

pub(super) struct Set<'a> {
    dir: &'a Path,
    cipher: RandomizedNonceKey,
    names: hmac::Key,
    pub key_id: String,
}

fn regular(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "expected a regular file at {}",
        path.display()
    );
    Ok(file)
}

impl<'a> Set<'a> {
    pub fn open(dir: &'a Path, key_file: &Path) -> Result<Self> {
        let mut key = regular(key_file)?;
        let metadata = key.metadata()?;
        ensure!(
            metadata.permissions().mode() & 0o077 == 0 && metadata.len() == 32,
            "recovery key must be 32 random bytes in an owner-only file"
        );
        ensure!(
            !key_file.canonicalize()?.starts_with(dir.canonicalize()?),
            "store the recovery key outside the set"
        );
        let mut secret = [0; 32];
        key.read_exact(&mut secret)?;
        let derive = |label: &[u8]| hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &secret), label);
        Ok(Self {
            dir,
            cipher: RandomizedNonceKey::new(&AES_256_GCM, derive(b"litek8s recovery v1 data").as_ref())
                .map_err(|_| anyhow::anyhow!("initialize recovery cipher"))?,
            names: hmac::Key::new(hmac::HMAC_SHA256, derive(b"litek8s recovery v1 names").as_ref()),
            key_id: hex::encode(derive(b"litek8s recovery v1 id")),
        })
    }

    fn read(&self, name: &str, max: usize) -> Result<Vec<u8>> {
        let mut file = regular(&self.dir.join(name))?;
        let mut nonce = [0; 12];
        file.read_exact(&mut nonce)?;
        let mut data = Vec::new();
        file.take((max + 17) as u64).read_to_end(&mut data)?;
        ensure!(data.len() <= max + 16, "oversize recovery record");
        let len = self
            .cipher
            .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(name), &mut data)
            .map_err(|_| anyhow::anyhow!("recovery authentication failed for {name}"))?
            .len();
        data.truncate(len);
        Ok(data)
    }

    fn write(&self, name: &str, mut data: Vec<u8>) -> Result<()> {
        let nonce = self
            .cipher
            .seal_in_place_append_tag(Aad::from(name), &mut data)
            .map_err(|_| anyhow::anyhow!("encrypt recovery record"))?;
        let mut tmp = tempfile::NamedTempFile::new_in(self.dir)?;
        tmp.write_all(nonce.as_ref())?;
        tmp.write_all(&data)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(self.dir.join(name))?;
        Ok(())
    }

    pub fn put(&self, mut input: impl Read) -> Result<Content> {
        let mut chunks = vec![];
        let mut digest = Sha256::new();
        let mut bytes = 0;
        loop {
            let mut chunk = Vec::with_capacity(CHUNK);
            input.by_ref().take(CHUNK as u64).read_to_end(&mut chunk)?;
            if chunk.is_empty() {
                break;
            }
            let name = hex::encode(hmac::sign(&self.names, &chunk));
            digest.update(&chunk);
            bytes += chunk.len() as u64;
            if self.dir.join(&name).try_exists()? {
                ensure!(self.read(&name, CHUNK)? == chunk, "corrupt partial upload");
            } else {
                self.write(&name, chunk)?;
            }
            chunks.push(name);
        }
        ensure!(bytes > 0, "empty recovery component");
        Ok(Content {
            bytes,
            sha256: hex::encode(digest.finalize()),
            chunks,
        })
    }

    pub fn upload(&self, path: &Path) -> Result<Content> {
        let file = regular(path)?;
        let before = file.metadata()?;
        let content = self.put(&file)?;
        ensure!(
            before.len() == content.bytes && before.modified()? == file.metadata()?.modified()?,
            "{} changed during export",
            path.display()
        );
        Ok(content)
    }

    pub fn copy(&self, content: &Content, mut writer: impl Write) -> Result<()> {
        let mut digest = Sha256::new();
        let mut bytes = 0;
        for name in &content.chunks {
            ensure!(
                name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid recovery chunk name"
            );
            let data = self.read(name, CHUNK)?;
            writer.write_all(&data)?;
            bytes += data.len() as u64;
            digest.update(&data);
        }
        ensure!(
            bytes > 0 && bytes == content.bytes && hex::encode(digest.finalize()) == content.sha256,
            "recovery checksum mismatch"
        );
        Ok(())
    }

    pub fn publish(&self, manifest: &Manifest) -> Result<()> {
        let data = serde_json::to_vec(manifest)?;
        ensure!(data.len() <= MAX_MANIFEST, "recovery manifest too large");
        let dir = File::open(self.dir)?;
        dir.sync_all()?;
        self.write(MANIFEST, data)?;
        dir.sync_all()?;
        Ok(())
    }

    pub fn manifest(&self) -> Result<Manifest> {
        let manifest: Manifest = serde_json::from_slice(&self.read(MANIFEST, MAX_MANIFEST)?)?;
        ensure!(manifest.key_id == self.key_id, "recovery key mismatch");
        Ok(manifest)
    }

    pub fn lock_upload(&self) -> Result<File> {
        let file = File::open(self.dir)?;
        file.try_lock().context("another export is writing this set")?;
        ensure!(
            !self.dir.join(MANIFEST).try_exists()?,
            "completed recovery set already exists"
        );
        Ok(file)
    }
}
