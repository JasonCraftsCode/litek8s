//! Offline, operator-pinned policies. Only the root file is provisioned over
//! a trusted channel. The policy, signature and archive may travel together.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviousHost {
    policy: PathBuf,
    pin: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Root {
    previous_host: Option<PreviousHost>,
    policy: PathBuf,
    pin: String,
    keys: BTreeSet<String>,
    #[serde(default)]
    revoked: BTreeSet<String>,
    scanner: Option<PathBuf>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    pub revision: String,
    pub expires: u64,
    pub signer: String,
    host: Option<Host>,
    #[serde(default)]
    pub grants: Vec<Grant>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grant {
    pub cluster: String,
    pub namespace_uid: String,
    pub service_account_uid: String,
    pub repository: String,
    pub digest: String,
    pub revision: String,
    pub expires: u64,
    #[serde(default)]
    pub preloaded: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Host {
    platform: String,
    version: String,
    bundle: String,
    provenance: String,
    sbom: String,
    files: BTreeMap<String, String>,
}

pub(crate) fn now() -> Result<u64> {
    Ok(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs())
}

fn hash(mut reader: impl Read) -> Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut reader, &mut hasher)?;
    Ok(format!("sha256:{}", hex::encode(hasher.finalize())))
}

pub(crate) struct Verified {
    root: Root,
    pub policy: Policy,
}

impl Verified {
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_for(path, None)
    }

    // Only the installed generation can select a transition pin. Its
    // receipt identifies the policy to try, never evidence of approval.
    // Installation and image grants always require the primary pin.
    fn load_for(path: &Path, release: Option<&Path>) -> Result<Self> {
        let mut root: Root =
            serde_json::from_slice(&fs::read(path).context("read trust root")?).context("invalid trust root")?;
        if let (Some(dir), Some(previous)) = (release, root.previous_host.take()) {
            let receipt: serde_json::Value = serde_json::from_slice(&fs::read(dir.join("trust.json"))?)?;
            if receipt["pin"] == previous.pin {
                root.policy = previous.policy;
                root.pin = previous.pin;
            }
        }
        let file = path.parent().context("missing root directory")?.join(&root.policy);
        let bytes = fs::read(&file).context("read signed policy")?;
        ensure!(hash(&bytes[..])? == root.pin && !root.revoked.contains(&root.pin), "policy pin mismatch or revoked");
        let policy: Policy = serde_json::from_slice(&bytes).context("invalid trust policy")?;
        ensure!(root.keys.contains(&policy.signer) && !root.revoked.contains(&policy.signer), "unknown or revoked signer");
        let key = hex::decode(&policy.signer)?;
        // A key has one spelling, including in the revocation list.
        ensure!(hex::encode(&key) == policy.signer, "noncanonical signing key");
        let signature = fs::read(file.with_extension("sig")).context("read policy signature")?;
        UnparsedPublicKey::new(&ED25519, key)
            .verify(&bytes, &signature)
            .map_err(|_| anyhow::anyhow!("invalid policy signature"))?;
        ensure!(!policy.revision.trim().is_empty() && now()? < policy.expires, "missing revision or expired trust policy");
        Ok(Self { root, policy })
    }

    pub fn allowed(&self, digest: &str) -> bool {
        !self.root.revoked.contains(digest)
    }

    fn host(&self) -> Result<&Host> {
        let host = self.policy.host.as_ref().context("no approved host release")?;
        let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => "darwin-arm64",
            ("linux", "aarch64") => "linux-aarch64",
            ("linux", "x86_64") => "linux-x86_64",
            _ => anyhow::bail!("unsupported host platform"),
        };
        ensure!(host.platform == platform, "wrong host platform");
        ensure!(
            !host.version.is_empty() && !host.provenance.trim().is_empty() && !host.sbom.trim().is_empty(),
            "missing release evidence"
        );
        ensure!(self.allowed(&host.bundle) && host.files.values().all(|d| self.allowed(d)), "revoked artifact");
        ensure!(host.files.contains_key("bin/litek8s"), "missing approved executable");
        for path in host.files.keys() {
            ensure!(
                matches!(path.as_str(), "bin/litek8s" | "bin/litek8s-ui" | "bin/litek8s-shim" | "bin/litek8s-microvm-vmm")
                    || (path.starts_with("share/litek8s/vm/") || path.starts_with("share/litek8s/microvm/"))
                        && path.split('/').count() == 4
                        && path.split('/').all(|p| !matches!(p, "" | "." | "..")),
                "unexpected artifact path"
            );
        }
        Ok(host)
    }

    fn verify_tree(&self, dir: &Path) -> Result<()> {
        let host = self.host()?;
        let mut directories = vec![dir.join("bin"), dir.join("share")];
        while let Some(path) = directories.pop() {
            if !path.try_exists()? {
                continue;
            }
            ensure!(path.symlink_metadata()?.is_dir(), "invalid release directory");
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    directories.push(entry.path());
                } else {
                    let path = entry.path();
                    let name = path.strip_prefix(dir)?.to_str().context("invalid release path")?;
                    ensure!(host.files.contains_key(name), "unapproved file in release");
                }
            }
        }
        for (name, digest) in &host.files {
            let path = dir.join(name);
            ensure!(
                path.symlink_metadata()?.is_file() && hash(File::open(&path)?)? == *digest,
                "artifact does not match policy: {name}"
            );
        }
        Ok(())
    }
}

pub(crate) fn verify_shim(root: &Path, path: &Path) -> Result<()> {
    let dir = path.parent().and_then(Path::parent).context("missing shim release directory")?;
    let approved = Verified::load_for(root, Some(dir))?;
    let digest = approved.host()?.files.get("bin/litek8s-shim").context("no approved monitor")?;
    ensure!(path.symlink_metadata()?.is_file() && hash(File::open(path)?)? == *digest, "unapproved monitor");
    Ok(())
}

/// Verify the exact release containing this process, including the running
/// inode on Linux. Callers requiring trust must fail when no root is set.
pub fn verify_host() -> Result<String> {
    let root = std::env::var_os("LITEK8S_HOST_TRUST").context("host trust is not configured")?;
    let exe = std::env::current_exe()?.canonicalize()?;
    let dir = crate::install::package_prefix(&exe).context("expected a release layout")?;
    ensure!(exe == dir.join("bin/litek8s"), "unexpected host executable");
    let verified = Verified::load_for(Path::new(&root), Some(dir))?;
    verified.verify_tree(dir)?;
    #[cfg(target_os = "linux")]
    ensure!(hash(File::open("/proc/self/exe")?)? == verified.host()?.files["bin/litek8s"], "running executable mismatch");
    Ok(verified.policy.revision)
}

#[derive(Debug, clap::Args)]
pub(crate) struct Install {
    #[arg(long)]
    root: PathBuf,
    #[arg(long)]
    archive: PathBuf,
    #[arg(long)]
    bin_dir: PathBuf,
    #[arg(long)]
    version: String,
}

const CURRENT: &str = ".litek8s-current";

pub(crate) fn managed(bin: &Path) -> bool {
    bin.join(CURRENT).symlink_metadata().is_ok()
}

impl Install {
    pub fn run(self) -> Result<()> {
        let approved = Verified::load(&self.root)?;
        let host = approved.host()?;
        ensure!(host.version == self.version, "release version mismatch");
        let mut archive = File::open(&self.archive)?;
        ensure!(hash(&archive)? == host.bundle, "unapproved release bundle");
        std::io::Seek::rewind(&mut archive)?;
        fs::create_dir_all(&self.bin_dir)?;
        let bin = self.bin_dir.canonicalize()?;
        let stage = tempfile::Builder::new().prefix(".litek8s-release-").tempdir_in(&bin)?;
        let prefix = format!("litek8s-{}-{}", host.version, host.platform);
        let mut directories = BTreeSet::new();
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
        for entry in tar.entries()? {
            let mut entry = entry?;
            if entry.header().entry_type().is_dir() {
                continue;
            }
            let path = entry.path()?.into_owned();
            // macOS bsdtar emits AppleDouble metadata even for the top-level
            // directory. It is covered by the bundle hash, never installed.
            if entry.header().entry_type().is_file()
                && path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(b"._"))
            {
                continue;
            }
            let name = path
                .strip_prefix(&prefix)
                .context("wrong release archive prefix")?
                .to_str()
                .context("invalid artifact path")?;
            if matches!(name, "LICENSE" | "NOTICE" | "THIRD-PARTY.md" | "README.md" | "COMPATIBILITY.md") {
                continue;
            }
            ensure!(host.files.contains_key(name) && entry.header().entry_type().is_file(), "unexpected bundle member");
            let target = stage.path().join(name);
            let parent = target.parent().unwrap();
            fs::create_dir_all(parent)?;
            for dir in parent.ancestors().take_while(|dir| *dir != stage.path()) {
                if directories.insert(dir.to_path_buf()) {
                    fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
                }
            }
            let mut file = File::create_new(&target)?;
            io::copy(&mut entry, &mut file)?;
            file.set_permissions(fs::Permissions::from_mode(if name.starts_with("bin/") { 0o755 } else { 0o644 }))?;
            file.sync_all()?;
        }
        approved.verify_tree(stage.path())?;
        let mut findings = BTreeMap::new();
        if let Some(scanner) = &approved.root.scanner {
            ensure!(scanner.is_absolute(), "expected an absolute scanner path");
            for (name, digest) in &host.files {
                let output = Command::new(scanner)
                    .env_clear()
                    .arg(stage.path().join(name))
                    .arg(digest)
                    .output()
                    .context("run artifact scanner")?;
                ensure!(output.status.success(), "scanner rejected {name}");
                findings.insert(
                    digest,
                    serde_json::from_slice::<serde_json::Value>(&output.stdout).context("invalid scanner report")?,
                );
            }
        }
        approved.verify_tree(stage.path())?;
        for (name, expected) in [("bin/litek8s", "litek8s"), ("bin/litek8s-shim", "litek8s-shim")] {
            if !host.files.contains_key(name) {
                continue;
            }
            let probe = Command::new(stage.path().join(name))
                .arg("--version")
                .env_clear()
                .output()
                .context("probe staged executable")?;
            let version = format!("{expected} {}", self.version.trim_start_matches('v'));
            ensure!(
                probe.status.success() && probe.stdout.trim_ascii() == version.as_bytes(),
                "wrong staged executable version"
            );
        }
        let receipt = serde_json::json!({"revision": approved.policy.revision, "signer": approved.policy.signer,
            "pin": approved.root.pin, "host": host, "findings": findings});
        let receipt_file = File::create_new(stage.path().join("trust.json"))?;
        serde_json::to_writer_pretty(&receipt_file, &receipt)?;
        receipt_file.sync_all()?;
        for dir in directories.iter().rev() {
            File::open(dir)?.sync_all()?;
        }
        fs::set_permissions(stage.path(), fs::Permissions::from_mode(0o755))?;
        File::open(stage.path())?.sync_all()?;
        ensure!(hash(File::open(&self.archive)?)? == host.bundle, "bundle changed during staging");
        approved.verify_tree(stage.path())?;
        let fresh = Verified::load(&self.root)?;
        ensure!(
            fresh.root.pin == approved.root.pin && fresh.root.scanner == approved.root.scanner,
            "trust policy changed during staging"
        );
        fresh.host()?;
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if managed(&bin)
            && (host.files.contains_key("bin/litek8s-microvm-vmm")
                || bin.join(CURRENT).join("bin/litek8s-microvm-vmm").try_exists()?)
        {
            crate::kube::agent::microvm::assets::require_drained(Path::new("/sys/fs/cgroup/litek8s/microvms"))?;
        }
        let pointer = stage.path().join(".activate");
        symlink(stage.path(), &pointer)?;
        // Validate all stable launcher paths before publishing any. A
        // failed switch may remove only links created by this transaction.
        let directory = File::open(&bin)?;
        directory.try_lock().context("another release switch is in progress")?;
        let mut missing = Vec::new();
        for name in host.files.keys().filter_map(|name| name.strip_prefix("bin/")) {
            let link = bin.join(name);
            let target = Path::new(CURRENT).join("bin").join(name);
            if link.symlink_metadata().is_ok() {
                ensure!(fs::read_link(&link).ok().as_ref() == Some(&target), "unmanaged executable at {}", link.display());
            } else {
                missing.push((link, target));
            }
        }
        let mut created = Vec::new();
        let result = (|| -> Result<()> {
            for (link, target) in &missing {
                symlink(target, link)?;
                created.push((link, target));
            }
            directory.sync_all()?;
            fs::rename(pointer, bin.join(CURRENT)).context("activate verified release")
        })();
        if result.is_err() {
            for (link, target) in created {
                if fs::read_link(link).ok().as_ref() == Some(target) {
                    let _ = fs::remove_file(link);
                }
            }
        }
        result?;
        let _ = stage.keep();
        directory.sync_all().context("sync release switch")?;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::{Value, json};

    pub(crate) fn signed(dir: &Path, mut policy: Value) -> Result<PathBuf> {
        let rng = aws_lc_rs::rand::SystemRandom::new();
        let bytes = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let key = Ed25519KeyPair::from_pkcs8(bytes.as_ref()).unwrap();
        let signer = hex::encode(key.public_key().as_ref());
        policy["signer"] = json!(signer);
        let bytes = serde_json::to_vec(&policy)?;
        fs::write(dir.join("policy.json"), &bytes)?;
        fs::write(dir.join("policy.sig"), key.sign(&bytes).as_ref())?;
        let root = dir.join("root.json");
        fs::write(&root, json!({"keys":[signer],"policy":"policy.json","pin":hash(&bytes[..])?}).to_string())?;
        Ok(root)
    }

    #[test]
    fn offline_pin_signature_rotation_and_revocation() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let policy = json!({"revision":"one","expires":now()?+600});
        let root = signed(dir, policy.clone())?;
        let old = Verified::load(&root)?.policy.signer;
        let mut data: Value = serde_json::from_slice(&fs::read(&root)?)?;
        data["revoked"] = json!([old]);
        fs::write(&root, data.to_string())?;
        assert!(Verified::load(&root).is_err());
        signed(dir, policy)?;
        assert_ne!(Verified::load(&root)?.policy.signer, old);
        fs::write(dir.join("policy.sig"), [1; 64])?;
        assert!(Verified::load(&root).is_err());
        signed(dir, json!({"revision":"two","expires":now()?}))?;
        assert!(Verified::load(&root).is_err());
        fs::write(dir.join("policy.json"), "{}")?;
        assert!(Verified::load(&root).err().unwrap().to_string().contains("pin"));
        Ok(())
    }

    #[test]
    fn modified_bundle_or_staged_file_preserves_running_release() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let bin = dir.join("bin");
        let platform = if cfg!(target_os = "macos") {
            "darwin-arm64"
        } else if cfg!(target_arch = "aarch64") {
            "linux-aarch64"
        } else {
            "linux-x86_64"
        };
        let archive = dir.join("bundle.tar.gz");
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(File::create(&archive)?, flate2::Compression::fast()));
        let mut metadata = tar::Header::new_gnu();
        metadata.set_size(1);
        metadata.set_cksum();
        tar.append_data(&mut metadata, format!("._litek8s-v1-{platform}"), &b"x"[..])?;
        let mut files = BTreeMap::new();
        for (name, content) in [
            ("bin/litek8s", "#!/bin/sh\necho litek8s 1\n"),
            ("bin/litek8s-shim", "#!/bin/sh\necho litek8s-shim 1\n"),
            ("share/litek8s/vm/root.img", "root"),
            ("share/litek8s/vm/Image", "kernel"),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_cksum();
            tar.append_data(&mut header, format!("litek8s-v1-{platform}/{name}"), content.as_bytes())?;
            files.insert(name, hash(content.as_bytes())?);
        }
        tar.into_inner()?.finish()?;
        let policy = json!({"revision":"one","expires":now()?+600,"host":{
            "platform":platform,"version":"v1","bundle":hash(File::open(&archive)?)?,
            "provenance":"attestation/1","sbom":"sbom/1","files":files}});
        let root = signed(dir, policy)?;
        let install =
            || Install { root: root.clone(), archive: archive.clone(), bin_dir: bin.clone(), version: "v1".into() }.run();
        let scanner = dir.join("scanner");
        fs::write(&scanner, "#!/bin/sh\necho '{\"passed\":true}'\n")?;
        fs::set_permissions(&scanner, fs::Permissions::from_mode(0o755))?;
        let mut data: Value = serde_json::from_slice(&fs::read(&root)?)?;
        data["scanner"] = json!(scanner);
        fs::write(&root, data.to_string())?;
        // A conflict on the last launcher must not leave the first dangling.
        fs::create_dir_all(&bin)?;
        fs::write(bin.join("litek8s-shim"), b"unmanaged")?;
        assert!(install().is_err());
        assert!(bin.join("litek8s").symlink_metadata().is_err());
        fs::remove_file(bin.join("litek8s-shim"))?;
        install()?;
        let active = bin.join(CURRENT).canonicalize()?;
        let receipt: Value = serde_json::from_slice(&fs::read(active.join("trust.json"))?)?;
        assert_eq!(receipt["findings"][&files["share/litek8s/vm/root.img"]]["passed"], true);
        fs::write(&scanner, "#!/bin/sh\necho changed > \"$1\"\necho '{}'\n")?;
        assert!(install().is_err());
        assert_eq!(bin.join(CURRENT).canonicalize()?, active);
        fs::write(&archive, "modified")?;
        assert!(install().unwrap_err().to_string().contains("bundle"));
        assert_eq!(bin.join(CURRENT).canonicalize()?, active);
        Verified::load(&root)?.verify_tree(&active)?;
        for relative in ["bin", "share", "share/litek8s", "share/litek8s/vm"] {
            assert_eq!(fs::metadata(active.join(relative))?.permissions().mode() & 0o777, 0o755);
        }
        // A rejected new bundle must leave running processes able to
        // launch their approved helper. Revocation still applies immediately.
        data["previous_host"] = json!({"policy":"policy.json","pin":data["pin"]});
        data["policy"] = json!("candidate.json");
        data["pin"] = json!("sha256:invalid");
        fs::write(&root, data.to_string())?;
        assert!(install().is_err());
        assert!(Verified::load(&root).is_err());
        Verified::load_for(&root, Some(&active))?.verify_tree(&active)?;
        let shim = active.join("bin/litek8s-shim");
        verify_shim(&root, &shim)?;
        data["revoked"] = json!([files["bin/litek8s-shim"]]);
        fs::write(&root, data.to_string())?;
        assert!(verify_shim(&root, &shim).is_err());
        Ok(())
    }
}
