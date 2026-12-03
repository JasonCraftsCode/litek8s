//! A single writer for the local JSON Lines log and its size-based rotation.

use std::cmp::Reverse;
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, NaiveDateTime, Utc};

pub(super) const DEFAULT_MAX_SIZE_MIB: u64 = 100;
const BACKUP_TIMESTAMP: &str = "%Y-%m-%dT%H-%M-%S%.3f";

pub(super) struct LogFile {
    path: PathBuf,
    file: Option<File>,
    bytes: u64,
    max_bytes: u64,
    max_backups: usize,
    max_age: Option<Duration>,
    last_rotation: Option<DateTime<Utc>>,
    rotation_scan_pending: bool,
    /// Set when retention still has to succeed. A rotation sets it as soon
    /// as the previous file is renamed, including when the replacement file
    /// cannot be opened. Startup cleanup sets it when that first pass fails.
    pending_prune: bool,
}

impl LogFile {
    pub fn open(
        path: &Path,
        max_bytes: u64,
        max_backups: usize,
        max_age: Option<Duration>,
    ) -> io::Result<(Self, Option<io::Error>)> {
        Self::open_pruning(path, max_bytes, max_backups, max_age, Self::prune)
    }

    fn open_pruning(
        path: &Path,
        max_bytes: u64,
        max_backups: usize,
        max_age: Option<Duration>,
        prune: impl FnOnce(&Self) -> io::Result<()>,
    ) -> io::Result<(Self, Option<io::Error>)> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent(path))?;
        let (file, bytes) = open_append(path)?;
        let backup_scan = newest_backup(path);
        let mut log = Self {
            path: path.to_owned(),
            file: Some(file),
            bytes,
            max_bytes,
            max_backups,
            max_age,
            rotation_scan_pending: backup_scan.is_err(),
            last_rotation: backup_scan.unwrap_or_default(),
            pending_prune: false,
        };
        let prune_error = match prune(&log) {
            Ok(()) => None,
            Err(error) => {
                // The active file did not rotate, so a later append will not
                // discover this failure unless the pass stays pending.
                log.pending_prune = true;
                Some(error)
            }
        };
        Ok((log, prune_error))
    }

    pub fn write(&mut self, line: &[u8]) -> io::Result<Option<io::Error>> {
        self.write_with_prune(line, |file, line| file.write_all(line), Self::prune)
    }

    fn write_with_prune(
        &mut self,
        line: &[u8],
        write_line: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
        prune: impl FnOnce(&Self) -> io::Result<()>,
    ) -> io::Result<Option<io::Error>> {
        self.write_reopening(line, write_line, prune, open_append)
    }

    fn write_reopening(
        &mut self,
        line: &[u8],
        write_line: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
        prune: impl FnOnce(&Self) -> io::Result<()>,
        reopen: impl FnOnce(&Path) -> io::Result<(File, u64)>,
    ) -> io::Result<Option<io::Error>> {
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
            self.rotate_reopening(reopen)?;
        }
        let write_result = {
            let file = self.file.as_mut().expect("audit log is open");
            let result = write_line(file, line);
            if result.is_err() && file.set_len(self.bytes).is_err() {
                // Keep a short write that could not be undone isolated from
                // the next record.
                self.bytes = self.max_bytes;
            }
            result
        };
        if let Err(error) = write_result {
            // Rotation already renamed the previous file. Run retention even
            // though this append failed, and keep it pending if cleanup cannot
            // finish: the new file is empty, so the next append will not rotate.
            self.finish_pending_prune(prune);
            return Err(error);
        }
        self.bytes += len;
        Ok(self.finish_pending_prune(prune))
    }

    fn finish_pending_prune(&mut self, prune: impl FnOnce(&Self) -> io::Result<()>) -> Option<io::Error> {
        if !self.pending_prune {
            return None;
        }
        match prune(self) {
            Ok(()) => {
                self.pending_prune = false;
                None
            }
            Err(error) => Some(error),
        }
    }

    fn rotate_reopening(&mut self, reopen: impl FnOnce(&Path) -> io::Result<(File, u64)>) -> io::Result<()> {
        if self.rotation_scan_pending {
            self.last_rotation = newest_backup(&self.path)?;
            self.rotation_scan_pending = false;
        }
        let (prefix, suffix) = backup_parts(&self.path);
        // A short burst can rotate more than once within one millisecond.
        // Count pruning can free a lower timestamp before the next rename.
        let now = Utc::now();
        let mut stamp = self.last_rotation.map_or(now, |last| now.max(last + Duration::milliseconds(1)));
        loop {
            let mut name = prefix.clone();
            name.push(stamp.format(BACKUP_TIMESTAMP).to_string());
            name.push(&suffix);
            let backup = self.path.with_file_name(name);
            if !backup.try_exists()? {
                fs::rename(&self.path, backup)?;
                self.last_rotation = Some(stamp);
                break;
            }
            stamp += Duration::milliseconds(1);
        }
        // The previous file is already a backup. Retention has to run even
        // when the empty replacement cannot be opened: the next append finds
        // a small file and would not rotate again.
        self.file = None;
        self.pending_prune = true;
        let (file, bytes) = reopen(&self.path)?;
        self.file = Some(file);
        self.bytes = bytes;
        Ok(())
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
        let mut first_error = None;
        for (index, (stamp, path)) in backups.into_iter().enumerate() {
            let exceeds_count = self.max_backups != 0 && index >= self.max_backups;
            let too_old = self
                .max_age
                .is_some_and(|age| now.signed_duration_since(stamp) > age);
            if (exceeds_count || too_old)
                && let Err(error) = fs::remove_file(path)
                && error.kind() != io::ErrorKind::NotFound
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        Ok(())
    }
}

fn newest_backup(path: &Path) -> io::Result<Option<DateTime<Utc>>> {
    let (prefix, suffix) = backup_parts(path);
    let mut newest = None;
    for entry in fs::read_dir(parent(path))? {
        let entry = entry?;
        if let Some(stamp) = backup_timestamp(&entry.file_name(), &prefix, &suffix)
            && entry.file_type()?.is_file()
        {
            newest = newest.max(Some(stamp.and_utc()));
        }
    }
    Ok(newest)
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
        let (mut log, prune_error) = open()?;
        assert!(prune_error.is_none());
        assert!(!old.exists());
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        assert!(log.write(b"one\n")?.is_none());
        assert!(log.write(b"two\n")?.is_none());
        assert!(log.write(b"three\n")?.is_none());
        assert!(log.write(b"oversize\n").is_err());
        drop(log);
        assert_eq!(fs::read_to_string(&path)?, "three\n");
        let (mut log, prune_error) = open()?;
        assert!(prune_error.is_none());
        assert!(log.write(b"four\n")?.is_none());
        assert_eq!(fs::read_to_string(&path)?, "four\n");
        let mut contents = fs::read_dir(dir.path())?
            .map(|entry| fs::read_to_string(entry?.path()))
            .collect::<io::Result<Vec<_>>>()?;
        contents.sort();
        assert_eq!(contents, ["four\n", "three\n", "unrelated\n"]);
        Ok(())
    }

    #[test]
    fn rotation_after_reopen_keeps_order_when_the_wall_clock_is_behind() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("audit.jsonl");
        let later = Utc::now() + Duration::hours(1);
        let previous = dir.path().join(format!("audit-{}.jsonl", later.format(BACKUP_TIMESTAMP)));
        fs::write(&previous, "old\n")?;
        fs::write(&path, "rotate-me\n")?;

        let (mut log, _) = LogFile::open(&path, 10, 1, None)?;
        log.last_rotation = None;
        log.rotation_scan_pending = true;
        assert!(log.write(b"next\n")?.is_none());
        assert!(!previous.exists());
        let appends = fs::read_dir(dir.path())?
            .map(|entry| fs::read_to_string(entry?.path()))
            .collect::<io::Result<Vec<_>>>()?;
        assert!(appends.iter().any(|entry| entry == "rotate-me\n"));
        Ok(())
    }

    #[test]
    fn retention_housekeeping_error_does_not_drop_appended_event() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("audit.jsonl");
        let (mut log, prune_error) = LogFile::open(&path, 6, 1, None)?;
        assert!(prune_error.is_none());
        assert!(log.write(b"one\n")?.is_none());
        let prune_error = log.write_with_prune(
            b"two\n",
            |file, line| file.write_all(line),
            |_| Err(io::Error::new(io::ErrorKind::PermissionDenied, "prune failed")),
        )?;
        assert!(prune_error.is_some());
        assert_eq!(fs::read_to_string(&path)?, "two\n");
        Ok(())
    }

    #[test]
    fn failed_append_after_rotation_still_applies_retention() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("audit.jsonl");
        let old = dir.path().join("audit-2000-01-01T00-00-00.000.jsonl");
        fs::write(&old, "expired\n")?;
        let (mut log, prune_error) = LogFile::open(&path, 6, 1, None)?;
        assert!(prune_error.is_none());
        assert!(old.exists());
        assert!(log.write(b"one\n")?.is_none());
        let error = log.write_with_prune(
            b"two\n",
            |_file, _line| Err(io::Error::new(io::ErrorKind::WriteZero, "simulated append failure")),
            LogFile::prune,
        );
        assert!(error.is_err());
        assert!(!old.exists(), "eligible backup remains after the failed append");
        assert_eq!(fs::read_to_string(&path)?, "");
        assert!(log.write(b"two\n")?.is_none());
        assert_eq!(fs::read_to_string(&path)?, "two\n");
        Ok(())
    }

    #[test]
    fn failed_retention_stays_pending_until_a_later_append() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("audit.jsonl");
        let old = dir.path().join("audit-2000-01-01T00-00-00.000.jsonl");
        fs::write(&old, "expired\n")?;
        let (mut log, prune_error) = LogFile::open(&path, 6, 1, None)?;
        assert!(prune_error.is_none());
        assert!(log.write(b"one\n")?.is_none());
        let error = log.write_with_prune(
            b"two\n",
            |_file, _line| Err(io::Error::new(io::ErrorKind::WriteZero, "simulated append failure")),
            |_| Err(io::Error::new(io::ErrorKind::PermissionDenied, "simulated cleanup failure")),
        );
        assert!(error.is_err());
        assert!(old.exists());
        assert_eq!(fs::read_to_string(&path)?, "");
        // The active file is empty, so this append does not rotate. Retention
        // from the earlier rotation still has to run.
        let prune_error = log.write(b"two\n")?;
        assert!(prune_error.is_none());
        assert!(!old.exists());
        assert_eq!(fs::read_to_string(&path)?, "two\n");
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

    #[test]
    fn failed_reopen_after_rotation_still_prunes_on_the_next_append() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("audit.jsonl");
        let old = dir.path().join("audit-2000-01-01T00-00-00.000.jsonl");
        fs::write(&old, "expired\n")?;
        let (mut log, prune_error) = LogFile::open(&path, 6, 1, None)?;
        assert!(prune_error.is_none());
        assert!(log.write(b"one\n")?.is_none());
        let error = log.write_reopening(
            b"two\n",
            |file, line| file.write_all(line),
            LogFile::prune,
            |_path| Err(io::Error::new(io::ErrorKind::PermissionDenied, "reopen failed")),
        );
        assert!(error.is_err());
        assert!(old.exists(), "retention was skipped when the replacement file did not open");
        assert!(!path.exists());
        let prune_error = log.write(b"two\n")?;
        assert!(prune_error.is_none());
        assert!(!old.exists());
        assert_eq!(fs::read_to_string(&path)?, "two\n");
        Ok(())
    }

    #[test]
    fn failed_startup_prune_runs_on_the_next_append() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("audit.jsonl");
        let old = dir.path().join("audit-2000-01-01T00-00-00.000.jsonl");
        fs::write(&old, "expired\n")?;
        let (mut log, prune_error) = LogFile::open_pruning(&path, 64, 1, Duration::try_days(1), |_| {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "startup prune failed"))
        })?;
        assert!(prune_error.is_some());
        assert!(old.exists());
        let prune_error = log.write(b"one\n")?;
        assert!(prune_error.is_none());
        assert!(!old.exists());
        assert_eq!(fs::read_to_string(&path)?, "one\n");
        Ok(())
    }
}
