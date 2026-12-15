//! Follow a CRI file across rename, replacement and truncation.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::log_policy::MAX_FILES;

/// Oldest first. Keep the live path last even before the first write.
pub(crate) fn paths(dir: &Path) -> Vec<PathBuf> {
    let mut names = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if let Some(index) = name
                .to_str()
                .and_then(|n| n.strip_prefix("log."))
                .and_then(|n| n.parse::<usize>().ok())
                && (1..MAX_FILES).contains(&index)
                && name == format!("log.{index}").as_str()
            {
                names.push(index);
            }
        }
    }
    names.sort_unstable_by(|a, b| b.cmp(a));
    let mut files: Vec<_> = names.into_iter().map(|i| dir.join(format!("log.{i}"))).collect();
    files.push(dir.join("log"));
    files
}

#[derive(Default)]
pub(crate) struct Cursor {
    file: Option<File>,
    offset: u64,
}

fn same(a: &File, b: &File) -> bool {
    match (a.metadata(), b.metadata()) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

impl Cursor {
    pub fn at_end(path: &Path) -> Self {
        let file = File::open(path).ok();
        let offset = file.as_ref().and_then(|f| f.metadata().ok()).map_or(0, |m| m.len());
        Self { file, offset }
    }

    fn drain(&mut self, data: &mut Vec<u8>) {
        let Some(f) = &mut self.file else { return };
        let Ok(meta) = f.metadata() else { return };
        if meta.len() < self.offset {
            self.offset = 0;
        }
        let len = meta.len() - self.offset;
        if len == 0 || f.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let start = data.len();
        if f.take(len).read_to_end(data).is_err() {
            data.truncate(start);
            return;
        }
        let complete = data[start..].iter().rposition(|b| *b == b'\n').map_or(0, |p| p + 1);
        data.truncate(start + complete);
        self.offset += complete as u64;
    }

    pub fn read(&mut self, path: &Path) -> Vec<u8> {
        let mut data = Vec::new();
        let current = File::open(path).ok();
        // Keep the old descriptor through the rename gap. A new file may
        // already be larger than the old offset by the time we see it.
        self.drain(&mut data);
        if let Some(old) = &self.file
            && current.as_ref().is_none_or(|f| same(old, f))
        {
            return data;
        }
        if path.file_name().is_some_and(|n| n == "log")
            && let Some(dir) = path.parent()
        {
            let mut history = paths(dir);
            history.pop();
            let files: Vec<_> = history.into_iter().filter_map(|p| File::open(p).ok()).collect();
            let skip = self
                .file
                .as_ref()
                .and_then(|old| files.iter().position(|f| same(f, old)))
                .map_or(0, |i| i + 1);
            for file in files.into_iter().skip(skip) {
                if current.as_ref().is_some_and(|f| same(f, &file)) {
                    continue;
                }
                self.file = Some(file);
                self.offset = 0;
                self.drain(&mut data);
            }
        }
        if let Some(file) = current {
            self.file = Some(file);
            self.offset = 0;
            self.drain(&mut data);
        }
        data
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::agent::crun::{log_policy::Policy, shim_io::{LogFile, OomWatch}};
    use std::fs;
    use std::io::Write;

    #[test]
    fn follower_drains_renamed_file_and_larger_replacement() -> std::io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let path = dir.join("log");
        fs::write(&path, "old\n")?;
        let mut cursor = Cursor::at_end(&path);
        fs::rename(&path, dir.join("log.2"))?;
        assert_eq!(cursor.read(&path), b"");
        fs::OpenOptions::new().append(true).open(dir.join("log.2"))?.write_all(b"last\n")?;
        fs::write(dir.join("log.1"), "middle\n")?;
        fs::write(&path, "first in replacement\nincomplete")?;
        assert_eq!(cursor.read(&path), b"last\nmiddle\nfirst in replacement\n");
        assert_eq!(cursor.read(&path), b"");
        fs::OpenOptions::new().append(true).open(&path)?.write_all(b"\n")?;
        assert_eq!(cursor.read(&path), b"incomplete\n");
        fs::write(&path, "next\n")?;
        assert_eq!(cursor.read(&path), b"next\n");
        Ok(())
    }

    #[test]
    fn retention_includes_active_and_preserves_records() -> std::io::Result<()> {
        for files in [1, 2, 4] {
            let tmp = tempfile::tempdir()?;
            let path = tmp.path().join("log");
            let policy = Policy::decode([65536, files, 500, 0]).unwrap();
            let mut writer = LogFile::open(tmp.path().into(), policy)?;
            let mut reader = Cursor::default();
            let mut history = Vec::new();
            for n in 0..6 {
                let record = format!("T stdout F {n}{}\n", "x".repeat(15000));
                let batch = record.repeat(4).into_bytes();
                writer.write(&batch)?;
                assert_eq!(reader.read(&path), batch);
                history.push(batch);
            }
            writer.sync()?;
            assert_eq!(paths(tmp.path()).len(), files as usize);
            assert_eq!(Cursor::default().read(&path), history[6 - files as usize..].concat());
        }
        Ok(())
    }

    #[test]
    fn live_oom_counter_ignores_old_kills_and_survives_removal() -> std::io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("memory.events");
        fs::write(&path, "oom 5\noom_kill 3\n")?;
        let mut watch = OomWatch::start(Some(tmp.path()));
        watch.sample(tmp.path());
        assert_eq!(watch.result(), (false, false));
        fs::write(&path, "oom 6\noom_kill 3\n")?;
        watch.sample(tmp.path());
        assert!(!tmp.path().join("oom.json").exists());
        fs::write(&path, "oom 7\noom_kill 5\n")?;
        watch.sample(tmp.path());
        fs::write(&path, "")?;
        watch.sample(tmp.path());
        assert_eq!(watch.fd(), -1);
        assert_eq!(watch.result(), (true, true));
        let record: serde_json::Value = serde_json::from_slice(&fs::read(tmp.path().join("oom.json"))?)?;
        assert_eq!(record["oomKills"], 2);
        Ok(())
    }
}
