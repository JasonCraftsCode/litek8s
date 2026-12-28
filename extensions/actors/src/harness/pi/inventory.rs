//! Deterministic inventory of operator-installed code. Never resolve package
//! symlinks, discover projects, download dependencies, or use an ambient PATH.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Permissions},
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

pub(super) struct Installation {
    pub root: TempDir,
    pub node: String,
    pub sdk: String,
    pub bytes: usize,
    pub files: usize,
}

fn read(path: &Path, remaining: &mut usize) -> Result<Vec<u8>> {
    ensure!(path.symlink_metadata()?.is_file(), "non_regular_input");
    let mut content = Vec::new();
    File::open(path)?
        .take((*remaining as u64) + 1)
        .read_to_end(&mut content)?;
    *remaining = remaining
        .checked_sub(content.len())
        .context("inventory_too_large")?;
    Ok(content)
}

fn collect(root: &Path, relative: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    ensure!(relative.components().count() <= 24, "inventory_too_deep");
    for item in fs::read_dir(root.join(relative))? {
        let item = item?;
        // Package-manager command shims are excluded from the execution
        // snapshot. Libraries and resources must be real local files.
        if item.file_name() == ".bin" {
            continue;
        }
        let path = relative.join(item.file_name());
        if item.file_type()?.is_dir() {
            collect(root, &path, files)?;
        } else {
            ensure!(
                item.file_type()?.is_file() && files.len() < 50_000,
                "invalid_sdk_entry"
            );
            files.push(path);
        }
    }
    Ok(())
}

impl Installation {
    pub(super) fn stage(node: &Path, sdk: &Path) -> Result<Self> {
        ensure!(
            node.is_absolute() && sdk.is_absolute(),
            "absolute_paths_required"
        );
        let node = node.canonicalize()?;
        let sdk = sdk.canonicalize()?;
        let root = tempfile::Builder::new()
            .prefix("actors-pi-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        let manifest: serde_json::Value =
            serde_json::from_slice(&read(&sdk.join("package.json"), &mut 65536)?)?;
        ensure!(
            manifest["name"] == "@earendil-works/pi-coding-agent"
                && manifest["version"] == "1.12.0",
            "unsupported_pi_version"
        );
        let mut remaining = 512 * 1024 * 1024;
        let bytes = read(&node, &mut remaining)?;
        let binary = root.path().join("node");
        fs::write(&binary, &bytes)?;
        let node = hex::encode(Sha256::digest(bytes));
        fs::set_permissions(&binary, Permissions::from_mode(0o500))?;
        let mut files = Vec::new();
        collect(&sdk, Path::new(""), &mut files)?;
        files.sort();
        let count = files.len();
        let mut hash = Sha256::new();
        let dest = root.path().join("sdk");
        for relative in files {
            let bytes = read(&sdk.join(&relative), &mut remaining)?;
            let name = relative.as_os_str().as_encoded_bytes();
            hash.update((name.len() as u64).to_be_bytes());
            hash.update(name);
            hash.update(Sha256::digest(&bytes));
            let to = dest.join(relative);
            fs::create_dir_all(to.parent().context("missing_parent")?)?;
            fs::write(to, bytes)?;
        }
        Ok(Self {
            root,
            node,
            sdk: hex::encode(hash.finalize()),
            bytes: 512 * 1024 * 1024 - remaining + include_bytes!("worker.mjs").len(),
            files: count + 2,
        })
    }
}
