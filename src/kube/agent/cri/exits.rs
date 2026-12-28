//! A CRI event is a hint, not proof of an exit. For running containerd
//! attempts Linux can also wake us on process death, independently of the
//! event stream. Keep the short relist if either source is unavailable.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::{task::JoinSet, time::Instant};

const FALLBACK: Duration = Duration::from_secs(3);
const AUDIT: Duration = Duration::from_secs(30);

struct Process {
    armed: Arc<AtomicBool>,
    task: tokio::task::AbortHandle,
}

impl Drop for Process {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
struct Watches {
    processes: HashMap<String, Process>,
    tasks: JoinSet<Option<String>>,
}

impl Watches {
    fn covered(&self, known: &HashMap<String, KnownContainer>) -> bool {
        known.iter().all(|(id, item)| {
            !item.awaiting_exit
                || self
                    .processes
                    .get(id)
                    .is_some_and(|p| p.armed.load(Ordering::Acquire) && !p.task.is_finished())
        })
    }

    #[cfg(target_os = "linux")]
    fn sync(
        &mut self,
        rt: &CriPods,
        items: &[RuntimeContainer],
        slots: &Arc<tokio::sync::Semaphore>,
    ) {
        let running = items
            .iter()
            .filter(|item| item.state == RuntimeContainerState::Running)
            .map(|item| item.id.as_str())
            .collect::<HashSet<_>>();
        self.processes.retain(|id, _| running.contains(id.as_str()));
        for id in running {
            if self.processes.contains_key(id) {
                continue;
            }
            let Some(sandbox) = rt.known_role(id) else {
                continue;
            };
            let slots = slots.clone();
            let rt = rt.clone();
            let armed = Arc::new(AtomicBool::new(false));
            let ready = armed.clone();
            let key = id.to_owned();
            let task = self.tasks.spawn(async move {
                let permit = slots.acquire().await.ok()?;
                let pid = rt.live_pid(&key, sandbox).await?;
                let fd = sys::watch_pid(pid).ok()?;
                // The runtime may have stopped or replaced the attempt
                // between fetching the PID and opening the descriptor.
                if rt.live_pid(&key, sandbox).await != Some(pid) {
                    return None;
                }
                drop(permit);
                ready.store(true, Ordering::Release);
                let _ = fd.readable().await;
                ready.store(false, Ordering::Release);
                Some(key)
            });
            self.processes
                .insert(id.to_owned(), Process { armed, task });
        }
    }
}

impl CriPods {
    /// Containerd's verbose CRI status includes the host PID in info.info.
    /// No PID, malformed data or uncertain ownership means normal polling.
    #[cfg(target_os = "linux")]
    async fn live_pid(&self, id: &str, sandbox: bool) -> Option<i32> {
        let info = if sandbox {
            let response: api::PodSandboxStatusResponse = self
                .runtime(
                    "PodSandboxStatus",
                    api::PodSandboxStatusRequest {
                        pod_sandbox_id: id.into(),
                        verbose: true,
                    },
                    RPC_TIMEOUT,
                )
                .await
                .ok()?;
            let status = response.status?;
            if status.id != id
                || !self.owns(&status.labels)
                || status.state != api::PodSandboxState::SandboxReady as i32
            {
                return None;
            }
            response.info
        } else {
            let response: api::ContainerStatusResponse = self
                .runtime(
                    "ContainerStatus",
                    api::ContainerStatusRequest {
                        container_id: id.into(),
                        verbose: true,
                    },
                    RPC_TIMEOUT,
                )
                .await
                .ok()?;
            let status = response.status?;
            if status.id != id
                || !self.owns(&status.labels)
                || container_state(status.state) != RuntimeContainerState::Running
            {
                return None;
            }
            response.info
        };
        #[derive(serde::Deserialize)]
        struct Info {
            pid: i32,
        }
        let pid = serde_json::from_str::<Info>(info.get("info")?).ok()?.pid;
        (pid > 1).then_some(pid)
    }

    // Return false on uncertainty so the caller immediately reconciles.
    async fn confirm_hint(&self, id: &str, pending: &mut VecDeque<String>) -> bool {
        let Some(sandbox) = self.known_role(id) else {
            return true;
        };
        if !self
            .inner
            .known
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|i| i.awaiting_exit)
        {
            return true;
        }
        let absent = if sandbox {
            match self.sandbox_status(id).await {
                Ok(Some(s)) if s.id == id => {
                    if s.state != api::PodSandboxState::SandboxNotready as i32 {
                        return true;
                    }
                    false
                }
                Ok(None) => true,
                _ => return false,
            }
        } else {
            match self.container_status(id).await {
                Ok(Some(s)) if s.id == id => {
                    if container_state(s.state).is_active() {
                        return true;
                    }
                    false
                }
                Ok(None) => true,
                _ => return false,
            }
        };
        let mut known = self.inner.known.lock().unwrap();
        if let Some(item) = known.get_mut(id)
            && item.confirm_exit()
        {
            if absent {
                known.remove(id);
            }
            pending.push_back(id.to_owned());
        }
        true
    }

    pub(super) fn exit_stream(&self) -> BoxStream<'static, String> {
        let (tx, rx) = mpsc::channel(128);
        let (online, connected) = tokio::sync::watch::channel(false);
        let events = self.clone();
        self.inner.reconcile_exits.notify_one();
        tokio::spawn(async move { events.watch_exits(tx, online).await });
        let state = Tracker {
            rt: self.clone(),
            pending: VecDeque::new(),
            rx,
            connected,
            watches: Watches::default(),
            checked: Instant::now(),
            #[cfg(target_os = "linux")]
            slots: Arc::new(tokio::sync::Semaphore::new(8)),
        };
        stream::unfold(state, |mut tracker| async move {
            let id = tracker.next().await;
            Some((id, tracker))
        })
        .boxed()
    }
}

struct Tracker {
    rt: CriPods,
    pending: VecDeque<String>,
    rx: mpsc::Receiver<String>,
    connected: tokio::sync::watch::Receiver<bool>,
    watches: Watches,
    checked: Instant,
    #[cfg(target_os = "linux")]
    slots: Arc<tokio::sync::Semaphore>,
}

impl Tracker {
    async fn next(&mut self) -> String {
        loop {
            if let Some(id) = self.pending.pop_front() {
                self.watches.processes.remove(&id);
                return id;
            }
            let (tracking, covered) = {
                let known = self.rt.inner.known.lock().unwrap();
                self.watches
                    .processes
                    .retain(|id, _| known.get(id).is_some_and(|item| item.awaiting_exit));
                (
                    known.values().any(|item| item.awaiting_exit),
                    self.watches.covered(&known),
                )
            };
            let delay = if covered { AUDIT } else { FALLBACK };
            let hint = tokio::select! {
                _ = tokio::time::sleep_until(self.checked + delay), if tracking => {
                    // The PID lookups can finish while waiting on the short
                    // deadline. Once covered, wait for the longer audit.
                    if !covered && self.watches.covered(&self.rt.inner.known.lock().unwrap()) { continue; }
                    None
                }
                _ = self.rt.inner.reconcile_exits.notified() => None,
                Some(id) = self.rx.recv() => Some(id),
                Some(result) = self.watches.tasks.join_next(), if !self.watches.tasks.is_empty() => {
                    match result {
                        Ok(Some(id)) => Some(id),
                        Ok(None) => continue, // no pidfd, keep the short fallback
                        Err(e) if e.is_cancelled() => continue,
                        Err(_) => None,
                    }
                }
            };
            if let Some(id) = hint
                && self.rt.confirm_hint(&id, &mut self.pending).await
            {
                continue;
            }
            let before = self
                .rt
                .inner
                .known
                .lock()
                .unwrap()
                .keys()
                .cloned()
                .collect::<HashSet<_>>();
            self.checked = Instant::now();
            if !*self.connected.borrow() {
                self.watches = Watches::default();
            }
            let Ok(items) = self.rt.list().await else {
                self.watches = Watches::default();
                self.checked = Instant::now();
                continue;
            };
            self.pending.extend(reconcile_polled_exits(
                &mut self.rt.inner.known.lock().unwrap(),
                &before,
                &items,
            ));
            #[cfg(target_os = "linux")]
            if *self.connected.borrow() {
                self.watches.sync(&self.rt, &items, &self.slots);
            }
        }
    }
}
