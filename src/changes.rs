//! Coalesced filesystem invalidations. Subscribers always read authoritative
//! state after subscribing. No log bytes or ordered records travel here.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

pub(crate) static REGISTRY_SCANS: AtomicU64 = AtomicU64::new(0);
pub(crate) static HANDSHAKES: AtomicU64 = AtomicU64::new(0);
pub(crate) static AGGREGATION_LISTS: AtomicU64 = AtomicU64::new(0);
pub(crate) static WATCH_TICKS: AtomicU64 = AtomicU64::new(0);
static NOTIFICATIONS: AtomicU64 = AtomicU64::new(0);
static OVERFLOWS: AtomicU64 = AtomicU64::new(0);
static FALLBACK_MS: AtomicU64 = AtomicU64::new(0);
static POLLS: AtomicU64 = AtomicU64::new(0);
static RECOVERIES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn counters() -> [(&'static str, u64); 9] {
    [
        ("litek8s_registry_scans_total", REGISTRY_SCANS.load(Relaxed)),
        (
            "litek8s_registration_handshakes_total",
            HANDSHAKES.load(Relaxed),
        ),
        (
            "litek8s_aggregation_lists_total",
            AGGREGATION_LISTS.load(Relaxed),
        ),
        ("litek8s_watch_ticks_total", WATCH_TICKS.load(Relaxed)),
        (
            "litek8s_filesystem_notifications_total",
            NOTIFICATIONS.load(Relaxed),
        ),
        (
            "litek8s_filesystem_overflows_total",
            OVERFLOWS.load(Relaxed),
        ),
        (
            "litek8s_filesystem_fallback_polls_total",
            POLLS.load(Relaxed),
        ),
        (
            "litek8s_filesystem_fallback_milliseconds_total",
            FALLBACK_MS.load(Relaxed),
        ),
        (
            "litek8s_filesystem_recoveries_total",
            RECOVERIES.load(Relaxed),
        ),
    ]
}

#[derive(Default)]
pub(crate) struct Changes {
    paths: Vec<(PathBuf, bool)>,
    #[cfg(target_os = "linux")]
    subscription: Option<linux::Subscription>,
}

impl Changes {
    pub fn files<'a>(paths: impl Iterator<Item = &'a Path>) -> Self {
        let mut changes = Self::default();
        changes.paths = paths.map(|path| (path.to_owned(), false)).collect();
        if !changes.paths.is_empty() {
            changes.arm();
        }
        changes
    }

    pub fn file(path: &Path) -> Self {
        let mut changes = Self::default();
        changes.add_file(path);
        changes
    }
    pub fn add_file(&mut self, path: &Path) {
        self.paths.push((path.to_owned(), false));
        self.arm();
    }
    pub fn directory(path: &Path) -> Self {
        let mut changes = Self::default();
        changes.paths.push((path.to_owned(), true));
        changes.arm();
        changes
    }
    fn arm(&mut self) {
        #[cfg(target_os = "linux")]
        {
            let was_active = self.subscription.is_some();
            self.subscription = match linux::Subscription::new(&self.paths) {
                Ok(subscription) => Some(subscription),
                Err(error) => {
                    tracing::warn!(%error,"filesystem notifications unavailable, using polling");
                    None
                }
            };
            if was_active && self.subscription.is_none() {
                tracing::warn!("filesystem watch lost");
            }
        }
    }
    /// Re-arm before the caller reads. A missed event during re-arm is
    /// covered by that read, a later event leaves a permit for the next one.
    pub async fn wait(&mut self, fallback: Duration, safety: Duration) {
        if self.paths.is_empty() {
            tokio::time::sleep(safety).await;
            return;
        }
        #[cfg(target_os = "linux")]
        if let Some(subscription) = &self.subscription {
            let _ = tokio::time::timeout(safety, subscription.changed()).await;
            self.arm();
            return;
        }
        let start = tokio::time::Instant::now();
        tokio::time::sleep(fallback).await;
        POLLS.fetch_add(1, Relaxed);
        FALLBACK_MS.fetch_add(start.elapsed().as_millis() as u64, Relaxed);
        self.arm();
        #[cfg(target_os = "linux")]
        if self.subscription.is_some() {
            RECOVERIES.fetch_add(1, Relaxed);
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::{
        collections::HashMap,
        ffi::CString,
        io,
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::ffi::OsStrExt,
        },
        sync::{Arc, LazyLock, Mutex, Weak},
    };
    use tokio::{io::unix::AsyncFd, runtime, sync::Notify, task::AbortHandle};

    // AsyncFd and the reader task belong to the creating runtime. Sharing
    // across runtimes would strand other subscribers when that runtime exits.
    static HUBS: LazyLock<Mutex<HashMap<runtime::Id, Weak<Hub>>>> = LazyLock::new(Mutex::default);
    type Interests = HashMap<i32, Vec<(Option<Vec<u8>>, Arc<Notify>)>>;
    struct Hub {
        fd: Arc<AsyncFd<OwnedFd>>,
        interests: Mutex<Interests>,
        task: AbortHandle,
    }
    impl Drop for Hub {
        fn drop(&mut self) {
            self.task.abort();
        }
    }
    impl Hub {
        fn get() -> io::Result<Arc<Self>> {
            let id = runtime::Handle::current().id();
            let mut hubs = HUBS.lock().unwrap();
            if let Some(hub) = hubs
                .get(&id)
                .and_then(Weak::upgrade)
                .filter(|hub| !hub.task.is_finished())
            {
                return Ok(hub);
            }
            hubs.retain(|_, hub| hub.strong_count() != 0);
            // SAFETY: inotify_init1 returns a new exclusively owned descriptor.
            let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: OwnedFd owns this open descriptor exclusively and
            // keeps the same file description until AsyncFd drops it.
            let fd = Arc::new(unsafe { AsyncFd::register(OwnedFd::from_raw_fd(raw)) }?);
            let hub = Arc::new_cyclic(|weak| Self {
                task: tokio::spawn(read_events(fd.clone(), weak.clone())).abort_handle(),
                fd,
                interests: Mutex::default(),
            });
            hubs.insert(id, Arc::downgrade(&hub));
            Ok(hub)
        }
        fn dispatch(&self, wd: i32, mask: u32, name: &[u8]) {
            let mut interests = self.interests.lock().unwrap();
            if mask & libc::IN_Q_OVERFLOW != 0 {
                OVERFLOWS.fetch_add(1, Relaxed);
                tracing::warn!("inotify overflow, rebuilding all subscriptions");
                for (_, signal) in interests.values().flatten() {
                    signal.notify_one();
                }
                return;
            }
            NOTIFICATIONS.fetch_add(1, Relaxed);
            if let Some(entries) = interests.get(&wd) {
                for (filter, signal) in entries {
                    if name.is_empty() || filter.as_deref().is_none_or(|target| target == name) {
                        signal.notify_one();
                    }
                }
            }
            if mask & libc::IN_IGNORED != 0 {
                interests.remove(&wd);
            }
        }
    }
    async fn read_events(fd: Arc<AsyncFd<OwnedFd>>, hub: Weak<Hub>) {
        let mut buf = [0u8; 8192];
        while let Ok(mut ready) = fd.readable().await {
            let size = match ready.try_io(|fd| {
                // SAFETY: buf is writable for its entire length. Unaligned
                // event headers are copied out only after a bounds check.
                let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if n < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(n as usize)
                }
            }) {
                Err(_) => continue,
                Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => continue,
                Ok(Ok(n)) if n > 0 => n,
                _ => break,
            };
            let Some(hub) = hub.upgrade() else { return };
            let mut data = &buf[..size];
            let len = std::mem::size_of::<libc::inotify_event>();
            while data.len() >= len {
                let event = unsafe { data.as_ptr().cast::<libc::inotify_event>().read_unaligned() };
                let end = len + event.len as usize;
                if end > data.len() {
                    hub.dispatch(-1, libc::IN_Q_OVERFLOW, &[]);
                    break;
                }
                let name = data[len..end].split(|b| *b == 0).next().unwrap_or_default();
                hub.dispatch(event.wd, event.mask, name);
                data = &data[end..];
            }
        }
        if let Some(hub) = hub.upgrade() {
            hub.dispatch(-1, libc::IN_Q_OVERFLOW, &[]);
        }
    }
    pub(super) struct Subscription {
        hub: Arc<Hub>,
        keys: Vec<i32>,
        signal: Arc<Notify>,
    }
    impl Subscription {
        pub fn new(paths: &[(PathBuf, bool)]) -> io::Result<Self> {
            let mut sub = Self {
                hub: Hub::get()?,
                keys: vec![],
                signal: Arc::default(),
            };
            for (path, directory) in paths {
                let mut dir = if *directory {
                    path.as_path()
                } else {
                    path.parent().unwrap_or(path)
                };
                while !dir.is_dir() {
                    dir = dir.parent().ok_or(io::ErrorKind::NotFound)?;
                }
                let name = path
                    .strip_prefix(dir)
                    .ok()
                    .and_then(|p| p.iter().next())
                    .map(|s| s.as_bytes().to_vec());
                let dir = CString::new(dir.as_os_str().as_bytes())?;
                let mut interests = sub.hub.interests.lock().unwrap();
                let mask = libc::IN_ONLYDIR
                    | libc::IN_CLOSE_WRITE
                    | libc::IN_MODIFY
                    | libc::IN_ATTRIB
                    | libc::IN_CREATE
                    | libc::IN_DELETE
                    | libc::IN_MOVED_FROM
                    | libc::IN_MOVED_TO
                    | libc::IN_DELETE_SELF
                    | libc::IN_MOVE_SELF;
                // SAFETY: fd stays alive and dir is a nul-terminated string.
                let wd =
                    unsafe { libc::inotify_add_watch(sub.hub.fd.as_raw_fd(), dir.as_ptr(), mask) };
                if wd < 0 {
                    return Err(io::Error::last_os_error());
                }
                interests
                    .entry(wd)
                    .or_default()
                    .push((name, sub.signal.clone()));
                sub.keys.push(wd);
            }
            Ok(sub)
        }
        pub async fn changed(&self) {
            self.signal.notified().await;
        }
    }
    impl Drop for Subscription {
        fn drop(&mut self) {
            let mut interests = self.hub.interests.lock().unwrap();
            for wd in &self.keys {
                if let Some(entries) = interests.get_mut(wd) {
                    entries.retain(|(_, signal)| !Arc::ptr_eq(signal, &self.signal));
                    if entries.is_empty() {
                        interests.remove(wd);
                        unsafe {
                            libc::inotify_rm_watch(self.hub.fd.as_raw_fd(), *wd);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn one_runtime_shutting_down_cannot_strand_another_file_watcher() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("auth");
        let first = runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let second = runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let first_watch = first.block_on(async { Changes::file(&file) });
        let mut other = second.block_on(async { Changes::file(&file) });
        drop(first_watch);
        drop(first);
        std::fs::write(&file, "replace")?;
        second.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(2),
                other.wait(Duration::from_secs(5), Duration::from_secs(30)),
            )
            .await
            .unwrap();
        });
        Ok(())
    }

    #[tokio::test]
    async fn shared_missing_parent_replace_overflow_and_drop() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("missing");
        let file = dir.join("log");
        let mut one = Changes::file(&file);
        let hub = one.subscription.as_ref().unwrap().hub.clone();
        let wait = async |changes: &mut Changes| {
            tokio::time::timeout(
                Duration::from_secs(2),
                changes.wait(Duration::from_secs(5), Duration::from_secs(30)),
            )
            .await
            .unwrap();
        };
        std::fs::create_dir(&dir)?;
        wait(&mut one).await;
        let mut two = Changes::file(&file);
        assert_eq!(
            one.subscription.as_ref().unwrap().keys,
            two.subscription.as_ref().unwrap().keys
        );
        for i in 0..100 {
            let other = dir.join("tmp");
            std::fs::write(&other, i.to_string())?;
            std::fs::rename(other, &file)?;
            wait(&mut one).await;
        }
        wait(&mut two).await;
        hub.dispatch(-1, libc::IN_Q_OVERFLOW, &[]);
        wait(&mut two).await;
        wait(&mut one).await;
        let wd = one.subscription.as_ref().unwrap().keys[0];
        drop((one, two));
        assert!(!hub.interests.lock().unwrap().contains_key(&wd));
        Ok(())
    }
}
