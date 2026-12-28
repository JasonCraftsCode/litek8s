//! File and cgroup operations for the synchronous crun monitor.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{log_policy::Policy, log_writer as logs};

// stderr is /dev/null after detaching. Keep one bounded diagnostic per bundle.
pub fn report(bundle: &Path, operation: &str, error: &io::Error) {
    let _ = fs::write(bundle.join("shim.error"), format!("{} {operation}: {error}\n", logs::now()));
}

pub struct LogFile {
    pub dir: PathBuf,
    policy: Policy,
    file: File,
    size: u64,
    dirty: bool,
}

impl LogFile {
    pub fn open(dir: PathBuf, policy: Policy) -> io::Result<Self> {
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o640)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(dir.join("log"))?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(io::Error::other("expected regular log file"));
        }
        Ok(Self {
            dir,
            policy,
            file,
            size: meta.len(),
            dirty: false,
        })
    }

    fn reopen(&mut self) -> io::Result<()> {
        // Never drop the last writable descriptor on a failed reopen.
        let mut next = Self::open(self.dir.clone(), self.policy)?;
        next.dirty = self.dirty && self.file.metadata()?.ino() == next.file.metadata()?.ino();
        *self = next;
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        let current = self.dir.join("log");
        let numbered = |i| self.dir.join(format!("log.{i}"));
        // An external rotator may have already moved the active file.
        let old = self.file.metadata()?;
        match fs::symlink_metadata(&current) {
            Ok(m) if (m.dev(), m.ino()) == (old.dev(), old.ino()) => {}
            Ok(_) => return self.reopen(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return self.reopen(),
            Err(e) => return Err(e),
        }
        if self.policy.files == 1 {
            let tmp = self.dir.join("log.new");
            let _ = fs::remove_file(&tmp);
            let fresh = OpenOptions::new().create_new(true).append(true).mode(0o640).open(&tmp)?;
            if let Err(e) = fs::rename(&tmp, current) {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
            self.file = fresh;
            self.size = 0;
            self.dirty = false;
            return Ok(());
        }
        for i in (2..self.policy.files).rev() {
            match fs::rename(numbered(i - 1), numbered(i)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        fs::rename(current, numbered(1))?;
        self.reopen()
    }

    pub fn write(&mut self, mut data: &[u8]) -> io::Result<()> {
        // Batch short records but never split a CRI record across files.
        while !data.is_empty() {
            let room = self.policy.bytes.saturating_sub(self.size) as usize;
            let mut batch = if data.len() <= room {
                data.len()
            } else {
                data[..room].iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1)
            };
            if batch == 0 {
                if self.size != 0 {
                    self.rotate()?;
                    continue;
                }
                // A single record may exceed the configured file size.
                batch = data.iter().position(|b| *b == b'\n').map_or(data.len(), |i| i + 1);
            }
            self.dirty = true;
            if let Err(e) = self.file.write_all(&data[..batch]) {
                self.size = self.file.metadata()?.len();
                return Err(e);
            }
            self.size += batch as u64;
            data = &data[batch..];
        }
        Ok(())
    }

    pub fn sync(self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        // No thread or timer during normal operation. A stalled device must
        // not prevent publishing exit.json indefinitely.
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new().spawn(move || {
            let _ = tx.send(self.file.sync_data());
        })?;
        rx.recv_timeout(Duration::from_secs(5))
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "log sync deadline"))?
    }
}

/// A local connect requests reopening. Only the bundle owner may connect.
/// Bind via the directory fd because bundle paths can exceed sun_path.
pub struct Reopen {
    listener: UnixListener,
    path: PathBuf,
}

impl Reopen {
    pub fn bind(bundle: &Path) -> io::Result<Self> {
        let dir = File::open(bundle)?;
        let path = bundle.join("reopen.sock");
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(format!("/proc/self/fd/{}/reopen.sock", dir.as_raw_fd()))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        Ok(Self { listener, path })
    }

    pub fn fd(&self) -> RawFd {
        self.listener.as_raw_fd()
    }

    pub fn handle(&self, log: &mut LogFile) -> io::Result<()> {
        let (mut stream, _) = self.listener.accept()?;
        stream.set_nonblocking(true)?;
        match log.reopen() {
            Ok(()) => stream.write_all(b"ok\n"),
            Err(e) => {
                let _ = writeln!(stream, "error {e}");
                Err(e)
            }
        }
    }
}

impl Drop for Reopen {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Default)]
pub struct OomWatch {
    file: Option<File>,
    initial: (u64, u64),
    kills: u64,
    local: bool,
}

fn counters(file: &mut File) -> io::Result<(u64, u64)> {
    file.rewind()?;
    let mut input = String::new();
    file.read_to_string(&mut input)?;
    let read = |name| {
        input
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(' ')?;
                (key == name).then(|| value.parse::<u64>().ok()).flatten()
            })
            .ok_or_else(|| io::Error::other("incomplete memory.events"))
    };
    Ok((read("oom_kill")?, read("oom")?))
}

impl OomWatch {
    pub fn start(cgroup: Option<&Path>) -> Self {
        let Some(mut file) = cgroup.and_then(|dir| File::open(dir.join("memory.events")).ok()) else {
            return Self::default();
        };
        let Ok(initial) = counters(&mut file) else { return Self::default() };
        Self {
            file: Some(file),
            initial,
            ..Self::default()
        }
    }

    pub fn fd(&self) -> RawFd {
        self.file.as_ref().map_or(-1, AsRawFd::as_raw_fd)
    }

    pub fn sample(&mut self, bundle: &Path) {
        let Some(file) = self.file.as_mut() else { return };
        let Ok((kills, local)) = counters(file) else {
            // The cgroup may already be gone. Avoid polling a dead fd.
            self.file = None;
            return;
        };
        let delta = kills.saturating_sub(self.initial.0);
        if delta > self.kills {
            self.kills = delta;
            self.local |= local > self.initial.1;
            let event = serde_json::json!({"oomKills": delta, "oomLocal": self.local, "observedAt": logs::now()});
            let tmp = bundle.join("oom.json.tmp");
            if let Err(e) = fs::write(&tmp, event.to_string()).and_then(|_| fs::rename(tmp, bundle.join("oom.json"))) {
                report(bundle, "record OOM", &e);
            }
        }
    }

    pub fn result(&self) -> (bool, bool) {
        (self.kills > 0, self.local)
    }
}
