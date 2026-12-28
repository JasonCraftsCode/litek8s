//! Only built-in Git plumbing is available. Never discover or clone an
//! existing repository, check out a tree or inherit the caller's Git config.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Permissions},
    io::{Read, Seek, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

pub(super) const MAIN: &str = "refs/heads/main";
pub(super) const EMPTY: &str = "0000000000000000000000000000000000000000";

pub(super) struct Git(TempDir);

impl Git {
    pub fn new(executable: &Path, pin: &str) -> Result<Self> {
        ensure!(
            executable.is_absolute() && executable.is_file() && pin.len() == 64,
            "git_pin_required"
        );
        let dir = tempfile::Builder::new()
            .prefix("actors-disposable-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        // Execute exactly the pinned bytes, even if a package upgrade replaces
        // the source executable between two operations in this trial.
        let binary = dir.path().join("git");
        let mut bytes = Vec::new();
        let limit = 128 * 1024 * 1024;
        File::open(executable)?
            .take(limit + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= limit && hex::encode(Sha256::digest(&bytes)) == pin,
            "git_pin_mismatch"
        );
        fs::write(&binary, bytes)?;
        fs::set_permissions(&binary, Permissions::from_mode(0o500))?;
        fs::create_dir(dir.path().join("remote.git"))?;
        let git = Self(dir);
        git.run(
            &[
                "init",
                "--bare",
                "--template=",
                "--initial-branch=main",
                "--object-format=sha1",
                ".",
            ],
            &[],
            None,
        )?;
        Ok(git)
    }

    pub fn root(&self) -> &Path {
        self.0.path()
    }

    pub fn run(&self, args: &[&str], input: &[u8], index: Option<&Path>) -> Result<String> {
        ensure!(input.len() <= 65536, "git_input_too_large");
        let mut stdin = tempfile::tempfile_in(self.root())?;
        stdin.write_all(input)?;
        stdin.rewind()?;
        let mut stdout = tempfile::tempfile_in(self.root())?;
        let mut command = Command::new(self.root().join("git"));
        command
            .current_dir(self.root().join("remote.git"))
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .env("GIT_AUTHOR_NAME", "Disposable pilot")
            .env("GIT_COMMITTER_NAME", "Disposable pilot")
            .env("GIT_AUTHOR_EMAIL", "pilot@example.invalid")
            .env("GIT_COMMITTER_EMAIL", "pilot@example.invalid")
            .env("GIT_AUTHOR_DATE", "2000-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2000-01-01T00:00:00Z")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "gc.auto=0",
            ])
            .args(args)
            .stdin(stdin)
            .stdout(stdout.try_clone()?)
            .stderr(Stdio::null());
        if let Some(path) = index {
            command.env("GIT_INDEX_FILE", path);
        }
        let mut child = command.spawn().context("start_pinned_git")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "git_operation_failed");
                break;
            }
            if Instant::now() >= deadline || stdout.metadata()?.len() > 65536 {
                let _ = child.kill();
                child.wait()?;
                anyhow::bail!("git_limit_exceeded")
            }
            thread::sleep(Duration::from_millis(2));
        }
        stdout.rewind()?;
        let mut bytes = Vec::new();
        stdout.take(65537).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 65536, "git_output_too_large");
        Ok(String::from_utf8(bytes)?)
    }

    pub fn oid(&self, args: &[&str], input: &[u8], index: Option<&Path>) -> Result<String> {
        let output = self.run(args, input, index)?;
        let oid = output.strip_suffix('\n').context("missing_oid")?;
        ensure!(
            oid.len() == 40 && oid.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid_oid"
        );
        Ok(oid.to_owned())
    }

    pub fn blob(&self, bytes: &[u8]) -> Result<String> {
        self.oid(
            &["hash-object", "-w", "--no-filters", "--stdin"],
            bytes,
            None,
        )
    }

    pub fn tip(&self, reference: &str) -> Result<String> {
        self.oid(&["rev-parse", "--verify", reference], &[], None)
    }

    pub fn file(&self, commit: &str, path: &str) -> Result<String> {
        let entry = self.run(&["ls-tree", "-z", commit, "--", path], &[], None)?;
        let oid = entry
            .strip_prefix("100644 blob ")
            .and_then(|rest| rest.strip_suffix(&format!("\t{path}\0")))
            .context("regular_blob_required")?;
        ensure!(
            oid.len() == 40 && oid.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid_blob"
        );
        self.run(&["cat-file", "blob", oid], &[], None)
    }

    pub fn commit<'a>(
        &self,
        parent: Option<&str>,
        files: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<String> {
        let tmp = tempfile::tempdir_in(self.root())?;
        let path = tmp.path().join("index");
        let index = Some(path.as_path());
        self.run(&["read-tree", parent.unwrap_or("--empty")], &[], index)?;
        for (name, content) in files {
            let oid = self.blob(content.as_bytes())?;
            self.run(
                &[
                    "update-index",
                    "--add",
                    "--cacheinfo",
                    &format!("100644,{oid},{name}"),
                ],
                &[],
                index,
            )?;
        }
        let tree = self.oid(&["write-tree"], &[], index)?;
        match parent {
            None => self.oid(
                &["commit-tree", &tree, "-m", "Approved snapshot"],
                &[],
                None,
            ),
            Some(base) => self.oid(
                &["commit-tree", &tree, "-p", base, "-m", "Proposed change"],
                &[],
                None,
            ),
        }
    }
}
