//! A single writer for the local JSON Lines log and its size-based rotation.

use std::cmp::Reverse;
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use chrono::{Duration, NaiveDateTime, Utc};

pub(super) const DEFAULT_MAX_SIZE_MIB: u64 = 100;
const BACKUP_TIMESTAMP: &str = "%Y-%m-%dT%H-%M-%S%.3f";

pub(super) struct LogFile {
    path: PathBuf,
    file: Option<File>,
    bytes: u64,
    max_bytes: u64,
    max_backups: usize,
    max_age: Option<Duration>,
}

impl LogFile {
    pub fn open(
        path: &Path,
        max_bytes: u64,
        max_backups: usize,
        max_age: Option<Duration>,
    ) -> io::Result<Self> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent(path))?;
        let (file, bytes) = open_append(path)?;
        let log = Self {
            path: path.to_owned(),
            file: Some(file),
            bytes,
            max_bytes,
            max_backups,
            max_age,
        };
        log.prune()?;
        Ok(log)
    }

    pub fn write(&mut self, line: &[u8]) -> io::Result<()> {
        let len = line.len() as u64;
        if len > self.max_bytes {
            return Err(io::Error::other("audit event exceeds the log size limit"));
        }
        if self.file.is_none() {
            let (file, bytes) = open_append(&self.path)?;
            self.file = Some(file);
            self.bytes = bytes;
        }
        if self.bytes > self.max_bytes - len {
            self.rotate()?;
        }
        let file = self.file.as_mut().expect("audit log is open");
        if let Err(error) = file.write_all(line) {
            // Undo a short write so a subsequent record starts on a new line.
            if file.set_len(self.bytes).is_err() {
                // Keep the damaged backup isolated from the next write.
                self.bytes = self.max_bytes;
            }
            return Err(error);
        }
        self.bytes += len;
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        let (prefix, suffix) = backup_parts(&self.path);
        let mut stamp = Utc::now();
        loop {
            let mut name = prefix.clone();
            name.push(stamp.format(BACKUP_TIMESTAMP).to_string());
            name.push(&suffix);
            let backup = self.path.with_file_name(name);
            if !backup.try_exists()? {
                fs::rename(&self.path, backup)?;
                break;
            }
            stamp += Duration::milliseconds(1);
        }
        self.file = None;
        let (file, bytes) = open_append(&self.path)?;
        self.file = Some(file);
        self.bytes = bytes;
        self.prune()
    }

    fn prune(&self) -> io::Result<()> {
        if self.max_backups == 0 && self.max_age.is_none() {
            return Ok(());
        }
        let (prefix, suffix) = backup_parts(&self.path);
        let mut backups = Vec::new();
        for entry in fs::read_dir(parent(&self.path))? {
            let entry = entry?;
            if let Some(stamp) = backup_timestamp(&entry.file_name(), &prefix, &suffix)
                && entry.file_type()?.is_file()
            {
                backups.push((stamp.and_utc(), entry.path()));
            }
        }
        backups.sort_unstable_by_key(|(stamp, _)| Reverse(*stamp));
        let now = Utc::now();
        for (index, (stamp, path)) in backups.into_iter().enumerate() {
            let exceeds_count = self.max_backups != 0 && index >= self.max_backups;
            let too_old = self
                .max_age
                .is_some_and(|age| now.signed_duration_since(stamp) > age);
            if exceeds_count || too_old {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }
}

fn open_append(path: &Path) -> io::Result<(File, u64)> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("audit log path must name a regular file"));
    }
    Ok((file, meta.len()))
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn backup_parts(path: &Path) -> (OsString, OsString) {
    let mut prefix = path.file_stem().unwrap_or_default().to_os_string();
    prefix.push("-");
    let mut suffix = OsString::new();
    if let Some(extension) = path.extension() {
        suffix.push(".");
        suffix.push(extension);
    }
    (prefix, suffix)
}

fn backup_timestamp(name: &OsStr, prefix: &OsStr, suffix: &OsStr) -> Option<NaiveDateTime> {
    let stamp = name
        .as_encoded_bytes()
        .strip_prefix(prefix.as_encoded_bytes())?
        .strip_suffix(suffix.as_encoded_bytes())?;
    NaiveDateTime::parse_from_str(std::str::from_utf8(stamp).ok()?, BACKUP_TIMESTAMP).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn rotation_retention_and_restart_keep_complete_records() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("audit.jsonl");
        let old = dir.path().join("audit-2000-01-01T00-00-00.000.jsonl");
        fs::write(&old, "expired\n")?;
        let unrelated = dir.path().join("audit-something.jsonl");
        fs::write(&unrelated, "unrelated\n")?;
        let open = || LogFile::open(&path, 6, 1, Duration::try_days(1));
        let mut log = open()?;
        assert!(!old.exists());
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        log.write(b"one\n")?;
        log.write(b"two\n")?;
        log.write(b"three\n")?;
        assert!(log.write(b"oversize\n").is_err());
        drop(log);
        assert_eq!(fs::read_to_string(&path)?, "three\n");
        open()?.write(b"four\n")?;
        assert_eq!(fs::read_to_string(&path)?, "four\n");
        let mut contents = fs::read_dir(dir.path())?
            .map(|entry| fs::read_to_string(entry?.path()))
            .collect::<io::Result<Vec<_>>>()?;
        contents.sort();
        assert_eq!(contents, ["four\n", "three\n", "unrelated\n"]);
        Ok(())
    }

    #[test]
    fn retention_keeps_non_utf8_filenames_distinct() {
        let name = |name: &[u8]| OsString::from_vec(name.to_vec());
        let path = name(b"audit\xff.jsonl");
        let own = name(b"audit\xff-2000-01-01T00-00-00.000.jsonl");
        let other = name(b"audit\xfe-2000-01-01T00-00-00.000.jsonl");
        let (prefix, suffix) = backup_parts(Path::new(&path));
        assert!(backup_timestamp(&own, &prefix, &suffix).is_some());
        assert!(backup_timestamp(&other, &prefix, &suffix).is_none());
    }
}
