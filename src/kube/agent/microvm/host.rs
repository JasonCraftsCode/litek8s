use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use futures_util::stream;
use tokio::sync::{Mutex, broadcast};

use super::super::crun::{CrunPods, image};
use super::super::runtime::{
    BootCancellation, ByteStream, ContainerInfo, ContainerSpec, ExecSession, LABEL_POD_UID,
    LogOptions, RuntimeContainer, RuntimeContainerState, SandboxInfo, SandboxSpec,
};
use super::assets::Assets;
use super::client::Client;
use super::process::{Process, remove_directory_if_present};
use super::state::{Attempt, Journal, Launch, LaunchPlan, Phase, Sandbox, check_reserved_mounts, plan_launch, valid_id};
use super::storage;
use super::wire::{Network, Operation, Reply};

mod shared;

const RPC_TIMEOUT: Duration = Duration::from_secs(15);
const BOOT_TIMEOUT: Duration = Duration::from_secs(240);
const SANDBOX_TIMEOUT: Duration = Duration::from_secs(60);
const PREFIX: &str = "vm-";

pub(in crate::kube::agent) struct Ownership {
    journal: Journal,
    lock: File,
}

impl Ownership {
    pub(in crate::kube::agent) fn lock(node_dir: &Path) -> Result<Self> {
        let journal = Journal::open(node_dir)?;
        let lock = journal.lock()?;
        Ok(Self { journal, lock })
    }
}

fn discard_logs(path: &Path) -> Result<()> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("remove the retired microVM logs"),
    }
}

fn read_retained_logs(directory: &Path, options: LogOptions) -> Result<Vec<(u8, hyper::body::Bytes)>> {
    use std::fs::OpenOptions;
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    use super::super::crun::logs::{Filter, tail_offset};

    const READ_LIMIT: u64 = super::super::crun::log_policy::MAX_BYTES;
    let mut data = Vec::new();
    for path in super::super::crun::log_reader::paths(directory) {
        let file = match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).context("open retained microVM CRI log"),
        };
        ensure!(file.metadata()?.is_file(), "retained microVM log is not a regular file");
        file.take(READ_LIMIT.saturating_sub(data.len() as u64)).read_to_end(&mut data)?;
        let length = data.iter().rposition(|byte| *byte == b'\n').map_or(0, |i| i + 1);
        data.truncate(length);
    }
    let start = options.tail_lines.and_then(|lines| usize::try_from(lines).ok()).map_or(0, |lines| tail_offset(&data, lines));
    let filter = Filter {
        timestamps: options.timestamps,
        since: options.since_seconds.and_then(chrono::Duration::try_seconds)
            .and_then(|seconds| chrono::Utc::now().checked_sub_signed(seconds)),
    };
    let mut output = Vec::new();
    filter.render(&data[start..], &mut output);
    Ok(output.into_iter().map(|(channel, bytes)| (channel, bytes.into())).collect())
}

/// The node's CrunPods still owns images, volumes, Service rules and IPAM.
pub(in crate::kube::agent) struct Host {
    node_dir: PathBuf,
    crun: CrunPods,
    assets: Assets,
    journal: Journal,
    _lock: File,
    memory_budget: u64,
    cpu_budget: u64,
    operations: Mutex<()>,
    exits: broadcast::Sender<String>,
}

pub(in crate::kube::agent) fn owns_id(id: &str) -> bool {
    id.starts_with(PREFIX)
}

pub(in crate::kube::agent) fn image_ids(node_dir: &Path) -> Result<HashSet<String>> {
    if !node_dir.join("microvm").try_exists()? {
        return Ok(HashSet::new());
    }
    Ok(Journal::open(node_dir)?.list()?.into_iter().flat_map(|record| record.attempts.into_values())
        .filter_map(|attempt| attempt.launch?.image_id.split_once('@').map(|(_, digest)| digest.to_owned()))
        .collect())
}

pub(in crate::kube::agent) fn host_ports_at(node_dir: &Path) -> Result<Vec<(u16, String, String, u16, String)>> {
    if !node_dir.join("microvm").try_exists()? {
        return Ok(Vec::new());
    }
    let mut ports = Vec::new();
    for record in Journal::open(node_dir)?.list()?.into_iter().filter(|record| record.phase == Phase::Ready) {
        if let Some(ip) = record.address {
            for (i, (container_port, host_port, proto)) in record.host_ports.iter().enumerate() {
                let host_ip = record.host_port_ips.get(i).cloned().unwrap_or_default();
                ports.push((*host_port, proto.clone(), ip.to_string(), *container_port, host_ip));
            }
        }
    }
    Ok(ports)
}

fn sandbox_id(record: &Sandbox) -> String {
    format!("{PREFIX}{}", record.id)
}

fn container_id(sandbox: &str, id: &str) -> String {
    format!("{PREFIX}{sandbox}.{id}")
}

fn owner_ids(id: &str) -> Result<(&str, Option<&str>)> {
    let own = id.strip_prefix(PREFIX).context("ID does not belong to the microVM runtime")?;
    let (sandbox, attempt) = own.split_once('.').map_or((own, None), |(s, c)| (s, Some(c)));
    ensure!(valid_id(sandbox) && attempt.is_none_or(valid_id), "invalid microVM object ID");
    Ok((sandbox, attempt))
}

impl Host {
    pub(in crate::kube::agent) fn health(&self) -> Result<()> {
        self.assets.health()
    }

    pub(in crate::kube::agent) async fn volume_reclaim_guard(&self, name: &str) -> Result<tokio::sync::MutexGuard<'_, ()>> {
        let guard = self.operations.lock().await;
        self.journal.check_volume_unused(name)?;
        Ok(guard)
    }

    pub(in crate::kube::agent) fn cgroups(&self) -> Vec<(String, PathBuf)> {
        let dedicated = self.journal.list().unwrap_or_default().into_iter().filter(|record| record.shared.is_none()).map(|record| record.id);
        let shared = self.journal.groups().unwrap_or_default().into_iter().map(|group| group.generation);
        dedicated.chain(shared).filter_map(|generation| {
            let process = Process::new(&generation).ok()?;
            process.populated().ok()?.then(|| (generation, process.cgroup().to_owned()))
        }).collect()
    }

    pub(in crate::kube::agent) async fn open(
        node_dir: &Path, crun: CrunPods, assets: Assets, ownership: Ownership, memory_budget: u64, cpu_budget: u64,
    ) -> Result<Arc<Self>> {
        let (exits, _) = broadcast::channel(128);
        let host = Arc::new(Self {
            node_dir: node_dir.to_owned(), crun, assets, journal: ownership.journal, _lock: ownership.lock,
            memory_budget, cpu_budget, operations: Mutex::new(()), exits,
        });
        let records = host.journal.recovery_records()?;
        // A manual replacement can bypass installer checks. Never issue
        // incompatible RPCs or retire an older, still populated generation.
        let check_generation = |id: &str, fingerprint: &str, release: &str| -> Result<bool> {
            let live = Process::new(id)?.populated()?;
            ensure!(!live || (fingerprint == host.assets.identity.fingerprint && release == host.assets.identity.release),
                "live microVM {id} requires its original release assets; restore them and drain before upgrading");
            Ok(live)
        };
        for group in host.journal.groups()? {
            check_generation(&group.generation, &group.fingerprint, &group.release)?;
        }
        for record in records.iter().filter(|record| record.phase != Phase::Stopped) {
            if check_generation(record.generation(), &record.asset_fingerprint, &record.release)? && record.phase == Phase::Ready {
                record.owned_address(host.crun.vm_reservation(&record.lease())?)?;
            }
        }
        for mut record in records {
            if matches!(record.phase, Phase::Preparing | Phase::Deleting) {
                host.cleanup(&mut record).await.context("recover microVM sandbox teardown")?;
            }
        }
        let weak = Arc::downgrade(&host);
        // Queue for the operation lock independently of exit observation.
        // A stream of launches must not starve recovery of a lost group.
        let sweeper = weak.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(750)).await;
                let Some(host) = sweeper.upgrade() else { break };
                let _held = host.operations.lock().await;
                if let Err(error) = host.sweep_groups().await {
                    eprintln!("node-agent: shared microVM cleanup: {error:#}");
                }
            }
        });
        tokio::spawn(async move {
            let mut watchers = tokio::task::JoinSet::new();
            let mut active = HashSet::new();
            loop {
                tokio::time::sleep(Duration::from_millis(750)).await;
                let Some(host) = weak.upgrade() else { break };
                while let Some(Ok(id)) = watchers.try_join_next() {
                    active.remove(&id);
                }
                let Ok(records) = host.journal.list() else { continue };
                for record in records.into_iter().filter(|record| record.phase == Phase::Ready) {
                    let generation = record.generation().to_owned();
                    if !active.insert(generation.clone()) {
                        continue;
                    }
                    let journal = host.journal.clone();
                    let exits = host.exits.clone();
                    watchers.spawn(async move {
                        let _ = Self::watch_exits(&journal, &record, &exits).await;
                        if let Ok(records) = journal.list() {
                            Self::reconcile_exits(records.into_iter().filter(|record| record.generation() == generation).collect(), &exits).await;
                        }
                        generation
                    });
                }
            }
        });
        Ok(host)
    }

    async fn watch_exits(journal: &Journal, record: &Sandbox, exits: &broadcast::Sender<String>) -> Result<()> {
        use futures_util::TryStreamExt;

        Self::verify_guest(record).await?;
        let mut output = Self::client(record)?.output(Operation::WatchExits).await?;
        let belongs = |member: &Sandbox| member.generation() == record.generation() && member.phase == Phase::Ready;
        Self::reconcile_exits(journal.list()?.into_iter().filter(belongs).collect(), exits).await;
        while let Some((_, bytes)) = tokio::time::timeout(Duration::from_secs(12), output.try_next()).await?? {
            let mut members = journal.list()?.into_iter().filter(belongs).peekable();
            if members.peek().is_none() {
                return Ok(());
            }
            if bytes.is_empty() {
                continue;
            }
            let attempt = std::str::from_utf8(&bytes).context("invalid microVM exit ID")?;
            if let Some(member) = members.find(|member| member.attempts.contains_key(attempt)) {
                let _ = exits.send(container_id(&member.id, attempt));
            }
        }
        Ok(())
    }

    async fn reconcile_exits(records: Vec<Sandbox>, exits: &broadcast::Sender<String>) {
        if let Ok(snapshot) = Self::snapshot_generation(records).await {
            for object in snapshot.into_iter().filter(|object| object.state == RuntimeContainerState::Exited) {
                let _ = exits.send(object.id);
            }
        }
    }

    fn client(record: &Sandbox) -> Result<Client> {
        let boot_id = record.boot_id.as_deref().filter(|id| !id.is_empty()).context("missing microVM guest boot identity")?;
        Ok(Client::new(&Process::new(record.generation())?.socket(), Some(boot_id)))
    }

    fn sandbox_scratch(&self, sandbox: &str) -> PathBuf {
        self.node_dir.join("microvm").join("scratch").join(sandbox)
    }

    pub(in crate::kube::agent) fn oom_record(&self, id: &str) -> Option<PathBuf> {
        let (sandbox, attempt) = owner_ids(id).ok()?;
        Some(self.retained_logs(sandbox).join(attempt?).join("oom.json"))
    }

    fn retained_logs(&self, sandbox: &str) -> PathBuf {
        self.node_dir.join("microvm").join("logs").join(sandbox)
    }

    fn lookup(&self, id: &str) -> Result<Option<(Sandbox, Option<String>)>> {
        let (sandbox, attempt) = owner_ids(id)?;
        Ok(self.journal.read(sandbox)?.and_then(|record| {
            attempt.is_none_or(|attempt| record.attempts.contains_key(attempt))
                .then(|| (record, attempt.map(str::to_owned)))
        }))
    }

    fn require(&self, id: &str) -> Result<(Sandbox, Option<String>)> {
        self.lookup(id)?.context("microVM object is absent")
    }

    async fn verify_guest(record: &Sandbox) -> Result<()> {
        let reply = Self::client(record)?.call(Operation::Hello, Duration::from_secs(2)).await?;
        ensure!(matches!(reply, Reply::Ready { version: super::wire::VERSION, boot_id, release }
            if Some(&boot_id) == record.boot_id.as_ref() && release == record.release),
            "microVM guest identity changed");
        Ok(())
    }

    pub(in crate::kube::agent) async fn run_sandbox(&self, spec: &SandboxSpec) -> Result<SandboxInfo> {
        self.health().context("microVM node preflight is no longer valid")?;
        ensure!(!spec.host_network && !spec.host_pid && !spec.host_ipc && !spec.privileged,
            "microVM Pods cannot use hostNetwork, hostPID, hostIPC or privileged containers");
        ensure!(spec.sysctls.is_empty(), "microVM Pods do not support custom sysctls");
        let pod_uid = spec.labels.get(LABEL_POD_UID).filter(|uid| !uid.is_empty()).context("microVM sandbox must have a Pod UID")?;
        let _held = spec.boot_cancel.wait(self.operations.lock()).await?;
        for mut record in self.journal.list()?.into_iter().filter(|record| &record.pod_uid == pod_uid) {
            if record.phase == Phase::Ready && Process::new(record.generation())?.populated()? {
                ensure!(record.shared.as_ref().map(|member| member.group.clone()) == spec.shared_vm.as_ref().map(super::state::GroupVm::identity),
                    "existing microVM sandbox belongs to a different runtime group");
                record.owned_address(self.crun.vm_reservation(&record.lease())?)?;
                Self::verify_guest(&record).await?;
                match Self::guest_sandbox_state(&record).await? {
                    RuntimeContainerState::Running => return Ok(SandboxInfo {
                        id: sandbox_id(&record), ip: record.address.map(|ip| ip.to_string()), ip_v6: None,
                    }),
                    RuntimeContainerState::Exited => {}
                    _ => bail!("microVM sandbox state is inconclusive"),
                }
            }
            self.cleanup(&mut record).await?;
            if record.attempts.is_empty() {
                self.journal.forget(&record.id)?;
            }
        }
        let budget = spec.vm_budget.context("microVM sandbox has no resource budget")?;
        if let Some(group) = spec.filesystem_group {
            let runtime = self.crun.clone();
            let mounts = spec.mounts.clone();
            tokio::task::spawn_blocking(move || storage::apply_filesystem_group(&runtime, &mounts, group)).await??;
        }
        let member = if let Some(config) = &spec.shared_vm {
            let requests = spec.shared_vm_requests.context("missing shared guest workload requests")?;
            Some(self.reserve_group(config, requests, &spec.boot_cancel).await?)
        } else {
            self.check_host_budget(budget)?;
            None
        };
        let id = image::random_hex(16);
        let mut record = Sandbox::pending(id.clone(), pod_uid.clone(), spec,
            self.assets.identity.fingerprint.clone(), self.assets.identity.release.clone(), budget);
        record.shared = member;
        self.journal.save(&record)?;
        let result = self.boot(&mut record, spec).await;
        if result.is_err() {
            if let Err(cleanup) = self.cleanup(&mut record).await {
                eprintln!("node-agent: recovering failed microVM {id}: {cleanup:#}");
            }
        }
        result
    }

    async fn boot(&self, record: &mut Sandbox, spec: &SandboxSpec) -> Result<SandboxInfo> {
        let process = Process::new(record.generation())?;
        let subnet = self.crun.vm_subnet()?;
        let address = self.crun.vm_reserve_ip(&record.lease())?;
        record.address = Some(address);
        self.journal.save(record)?;
        let (boot_id, pool) = if let Some(member) = &record.shared {
            let group = self.journal.group(&member.group)?.context("shared microVM allocation disappeared")?;
            ensure!(group.phase == Phase::Ready && group.generation == member.generation, "shared microVM allocation changed");
            let pool = super::pool::WorkloadPool::from(&group.config);
            (group.boot_id.context("shared microVM guest boot identity is missing")?, Some(pool))
        } else {
            (self.start_guest(&process, record.budget, &record.release, false, &spec.boot_cancel).await?, None)
        };
        record.boot_id = Some(boot_id);
        self.journal.save(record)?;
        Self::verify_guest(record).await.context("verify microVM boot before Pod sandbox setup")?;
        let client = Self::client(record)?;
        let mut guest_spec = spec.clone();
        guest_spec.mounts.clear();
        guest_spec.host_ports.clear();
        guest_spec.host_port_ips.clear();
        guest_spec.vm_budget = None;
        guest_spec.filesystem_group = None;
        guest_spec.shared_vm = None;
        guest_spec.shared_vm_requests = None;
        ensure!(!spec.boot_cancel.cancelled(), "microVM startup cancelled during Pod teardown");
        let reply = client.call(Operation::RunSandbox {
            id: record.id.clone(), spec: Box::new(guest_spec), pool,
            network: Network { iface: "eth0".into(), address, prefix_len: subnet.prefix, gateway: subnet.gateway(), mtu: self.crun.vm_mtu(), shared: record.shared.is_some() },
        }, SANDBOX_TIMEOUT).await.context("configure the Pod sandbox inside the microVM")?;
        let Reply::Sandbox { sandbox } = reply else { bail!("invalid microVM sandbox reply") };
        ensure!(!spec.boot_cancel.cancelled(), "microVM startup cancelled during Pod teardown");
        ensure!(sandbox.id == record.id && sandbox.ip.as_deref() == Some(address.to_string().as_str()) && sandbox.ip_v6.is_none(),
            "microVM guest returned unexpected sandbox ownership");
        if record.shared.is_none() {
            // The worker can start containers as soon as the sandbox is Ready.
            process.set_cpu_limit(record.budget.host_cpu_milli)?;
        }
        record.phase = Phase::Ready;
        self.journal.save(record)?;
        if let Some(member) = &record.shared
            && let Some(mut group) = self.journal.group(&member.group)? {
            group.idle_since = None;
            self.journal.save_group(&group)?;
        }
        Ok(SandboxInfo { id: sandbox_id(record), ip: sandbox.ip, ip_v6: None })
    }

    async fn start_guest(
        &self, process: &Process, budget: super::super::runtime::VmBudget, release: &str, shared: bool, cancel: &BootCancellation,
    ) -> Result<String> {
        process.prepare_export()?;
        process.prepare_network(self.crun.vm_mtu(), shared).await?;
        // Bootstrap is serialized. Dedicated guests keep the bootstrap quota
        // through sandbox preparation, before they can start any workload.
        let bootstrap_cpu = budget.host_cpu_milli.max(self.cpu_budget.min(1000));
        let start = process.start(&self.assets, budget.memory_mib, budget.vcpus, budget.host_memory_bytes, bootstrap_cpu);
        let client = Client::new(&process.socket(), None);
        // Start the timeout only after the VMM launch has settled.
        let handshake = async {
            let boot_id = loop {
                match client.call(Operation::Hello, Duration::from_secs(2)).await {
                    Ok(Reply::Ready { version: super::wire::VERSION, boot_id, release: guest_release }) => {
                        ensure!(!boot_id.is_empty() && guest_release == release, "unexpected microVM guest release or boot ID");
                        break boot_id;
                    }
                    Ok(_) => bail!("invalid microVM guest boot reply"),
                    Err(error) => {
                        if !process.populated()? {
                            return Err(error).context(process.diagnostics().map_or_else(
                                || "VMM exited while booting the guest".into(),
                                |diagnostics| format!("VMM exited while booting the guest\n{diagnostics}"),
                            ));
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            };
            // Hello can succeed before virtiofs and the guest's crun service
            // are ready. Initialize the service while bootstrap capacity lasts.
            let inventory = Client::new(&process.socket(), Some(&boot_id)).call(Operation::Inventory, SANDBOX_TIMEOUT).await
                .context("initialize the microVM filesystem export and guest runtime")?;
            ensure!(matches!(inventory, Reply::Inventory { containers } if containers.is_empty()),
                "new microVM guest returned a nonempty or invalid inventory");
            Ok::<_, anyhow::Error>(boot_id)
        };
        let result = cancel.launch(start, async { tokio::time::timeout(BOOT_TIMEOUT, handshake).await })
            .await?.with_context(|| process.diagnostics().map_or_else(
            || "microVM guest failed to boot in time".into(),
            |diagnostics| format!("microVM guest failed to boot in time\n{diagnostics}"),
        ))??;
        if shared {
            process.set_cpu_limit(budget.host_cpu_milli)?;
        }
        Ok(result)
    }

    async fn cleanup(&self, record: &mut Sandbox) -> Result<()> {
        if record.phase == Phase::Stopped {
            return Ok(());
        }
        record.phase = Phase::Deleting;
        self.journal.save(record)?;
        let process = Process::new(record.generation())?;
        if record.shared.is_some() {
            if record.boot_id.is_some() && process.populated()?
                && let Err(error) = Self::remove_guest_sandbox(record).await {
                ensure!(!process.populated()?, "shared microVM sandbox teardown failed: {error:#}");
            }
            self.release_attempt_storage(record, &process)?;
            if record.address.is_some()
                && let Some(address) = record.owned_address(self.crun.vm_reservation(&record.lease())?)? {
                process.remove_member_endpoint(address).await?;
            }
            self.crun.sync_hostports().await?;
            self.crun.vm_release_ip(&record.lease())?;
            record.phase = Phase::Stopped;
            return self.journal.save(record);
        }
        if record.boot_id.is_some() && process.alive().await.unwrap_or(false) {
            match Self::remove_guest_sandbox(record).await {
                Ok(()) => {
                    #[cfg(litek8s_pgo_training)]
                    if let (Some(directory), Some(boot_id)) = (std::env::var_os("LITEK8S_MICROVM_PROFILE_DIR"), &record.boot_id)
                        && let Err(error) = Self::collect_training_profile(record, boot_id, Path::new(&directory)).await {
                        eprintln!("node-agent: guest PGO profile for {boot_id}: {error:#}");
                    }
                }
                Err(error) => eprintln!("node-agent: guest teardown for {}: {error:#}", record.id),
            }
        }
        process.stop().await?;
        process.remove_network().await?;
        self.release_attempt_storage(record, &process)?;
        process.cleanup_run()?;
        self.crun.sync_hostports().await?;
        self.crun.vm_release_ip(&record.lease())?;
        record.phase = Phase::Stopped;
        self.journal.save(record)
    }

    fn release_attempt_storage(&self, record: &Sandbox, process: &Process) -> Result<()> {
        let stage = process.staging_dir().join(&record.id);
        for id in record.attempts.keys() {
            storage::forget_attempt(&stage.join(id), &self.sandbox_scratch(&record.id).join(id))?;
        }
        remove_directory_if_present(&stage).context("retire scoped microVM sandbox exports")?;
        // Leave unrelated or still-mounted children intact for reconciliation.
        remove_directory_if_present(&self.sandbox_scratch(&record.id)).context("retire microVM sandbox scratch")
    }

    async fn remove_guest_sandbox(record: &Sandbox) -> Result<()> {
        Self::verify_guest(record).await?;
        let client = Self::client(record)?;
        let reply = client.call(Operation::Stop { id: record.id.clone(), grace_millis: 1000 }, RPC_TIMEOUT).await?;
        ensure!(matches!(reply, Reply::Ok), "invalid microVM sandbox stop reply");
        let reply = client.call(Operation::Remove { id: record.id.clone() }, RPC_TIMEOUT).await?;
        ensure!(matches!(reply, Reply::Ok), "invalid microVM sandbox remove reply");
        Ok(())
    }

    #[cfg(litek8s_pgo_training)]
    async fn collect_training_profile(record: &Sandbox, boot_id: &str, directory: &Path) -> Result<()> {
        use futures_util::TryStreamExt;
        use std::io::Write;

        ensure!(boot_id.len() == 36 && boot_id.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-'),
            "invalid guest boot ID");
        let path = directory.join(format!("{boot_id}.profraw"));
        if path.try_exists()? {
            return Ok(());
        }
        tokio::time::timeout(Duration::from_secs(30), async {
            let mut output = Self::client(record)?.output(Operation::TrainingProfile { boot_id: boot_id.to_owned() }).await?;
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            let mut size = 0;
            while let Some((channel, bytes)) = output.try_next().await? {
                size += bytes.len();
                ensure!(channel == 1 && size <= super::training::MAX_PROFILE_BYTES, "invalid guest profile stream");
                file.write_all(&bytes)?;
            }
            ensure!(size > 0, "guest profile is empty");
            file.as_file().sync_all()?;
            file.persist_noclobber(&path)?;
            Ok(())
        }).await.context("timed out collecting guest training profile")?
    }

    pub(in crate::kube::agent) async fn sandbox_ip(&self, id: &str) -> Result<Option<String>> {
        let Some((record, None)) = self.lookup(id)? else { return Ok(None) };
        if record.phase != Phase::Ready || !Process::new(record.generation())?.alive().await? {
            return Ok(None);
        }
        Self::verify_guest(&record).await?;
        Ok(record.owned_address(self.crun.vm_reservation(&record.lease())?)?.map(|ip| ip.to_string()))
    }

    pub(in crate::kube::agent) fn sandbox_netdev(&self, id: &str) -> Option<String> {
        let (record, None) = self.lookup(id).ok()?? else { return None };
        (record.phase == Phase::Ready && record.shared.is_none()).then(|| record.tap())
    }

    pub(in crate::kube::agent) async fn prepare_sandbox_dirs(&self, sandbox: &str, writable: Vec<(String, String)>, subdirs: Vec<String>) -> Result<()> {
        use super::super::crun::beneath;
        let (record, attempt) = self.require(sandbox)?;
        ensure!(attempt.is_none() && record.phase == Phase::Ready, "microVM sandbox is not ready");
        ensure!(subdirs.is_empty(), "microVM subPaths are prepared during container launch");
        if record.filesystem_group.is_some() {
            return Ok(());
        }
        for (target, name) in writable {
            ensure!(record.volumes.get(&target) == Some(&name), "microVM volume initialization must name the owned volume root");
            let root = self.crun.vm_volume_path(&name)?;
            beneath::chmod_world_writable(&beneath::open_scoped(&root, "", None, None)?)?;
        }
        Ok(())
    }

    pub(in crate::kube::agent) async fn run_container(&self, sandbox: &str, spec: &ContainerSpec) -> Result<String> {
        let _held = self.operations.lock().await;
        let (mut record, existing) = self.require(sandbox)?;
        ensure!(existing.is_none() && record.phase == Phase::Ready, "microVM sandbox is not ready");
        ensure!(spec.labels.get(LABEL_POD_UID) == Some(&record.pod_uid), "container does not belong to the microVM sandbox");
        check_reserved_mounts(&record.volumes, &spec.mounts)?;
        Self::verify_guest(&record).await?;
        // Resolve once for both adoption and mount setup. A tag can move
        // without any change to the Pod spec or the attempt labels.
        let image_guard = self.crun.vm_image_guard().await;
        let resolved = self.crun.image_store().get(&spec.image).context("image is no longer in the local store")?;
        let id = loop {
            match plan_launch(&record.attempts, &spec.labels, &resolved.id)? {
                LaunchPlan::Retire(id) => self.remove_attempt(&mut record, &id).await?,
                LaunchPlan::Replay(id) => break id,
                // Guest Remove permanently tombstones IDs. A rollback to a
                // previously removed image must get a fresh ID as well.
                LaunchPlan::New => break image::random_hex(16),
            }
        };
        if record.attempts.get(&id).is_none_or(|attempt| attempt.launch.is_none()) {
            record.attempts.insert(id.clone(), Attempt { labels: spec.labels.clone(), launch: None, retiring: false });
            self.journal.save(&record)?;
            let process = Process::new(record.generation())?;
            let export = process.staging_dir().join(&record.id).join(&id);
            let scratch = self.sandbox_scratch(&record.id).join(&id);
            storage::forget_attempt(&export, &scratch)?;
            let (spec, image, image_id) = storage::prepare(
                &self.crun, &self.node_dir.join("pods").join(&record.pod_uid), &export, &scratch,
                &self.retained_logs(&record.id).join(&id), record.filesystem_group, spec, resolved,
            )?;
            record.attempts.get_mut(&id).unwrap().launch = Some(Launch { spec, image, image_id });
            // A retry sends the published attempt without remounting storage.
            self.journal.save(&record)?;
        }
        drop(image_guard);
        let launch = record.attempts.get(&id).and_then(|attempt| attempt.launch.as_ref()).unwrap();
        let reply = Self::client(&record)?.call(Operation::RunContainer {
            sandbox: record.id.clone(), id: id.clone(), spec: Box::new(launch.spec.clone()),
            image: launch.image.clone(), image_id: launch.image_id.clone(),
            policy: Some(super::super::crun::log_policy::Policy::node().map_err(anyhow::Error::msg)?.encode()),
        }, RPC_TIMEOUT).await?;
        ensure!(matches!(reply, Reply::Container { id: actual } if actual == id),
            "guest returned an unexpected microVM container ID");
        Ok(container_id(&record.id, &id))
    }

    // A healthy VM may have lost one member's namespace holder. Treat
    // transport errors as inconclusive and require an explicit inspection.
    async fn guest_sandbox_state(record: &Sandbox) -> Result<RuntimeContainerState> {
        let operation = Operation::Inspect { id: record.id.clone() };
        let Reply::Inspection { info } = Self::client(record)?.call(operation, Duration::from_secs(2)).await?
            else { bail!("invalid microVM sandbox inspection reply") };
        Ok(info.map_or(RuntimeContainerState::Exited, |info| info.state))
    }

    pub(in crate::kube::agent) async fn inspect(&self, id: &str) -> Result<Option<ContainerInfo>> {
        let Some((record, attempt)) = self.lookup(id)? else { return Ok(None) };
        // A missing control socket alone is inconclusive. Only an empty
        // generation cgroup or a retired record confirms sandbox loss.
        let live = record.phase == Phase::Ready && Process::new(record.generation())?.populated()?;
        if let Some(attempt) = attempt {
            let image_id = record.attempts.get(&attempt).and_then(|attempt| attempt.launch.as_ref())
                .map(|launch| launch.image_id.clone()).unwrap_or_default();
            if live {
                let Reply::Inspection { mut info } = Self::client(&record)?.call(Operation::Inspect { id: attempt }, RPC_TIMEOUT).await?
                    else { bail!("invalid microVM inspection reply") };
                if let Some(info) = info.as_mut() {
                    info.image_id = image_id;
                }
                return Ok(info);
            }
            return Ok(Some(ContainerInfo {
                state: RuntimeContainerState::Exited, image_id,
                error: Some("microVM sandbox lost".into()),
                ..Default::default()
            }));
        }
        Ok(Some(ContainerInfo {
            state: if live { Self::guest_sandbox_state(&record).await? } else { RuntimeContainerState::Exited },
            ..Default::default()
        }))
    }

    pub(in crate::kube::agent) async fn list(&self) -> Result<Vec<RuntimeContainer>> {
        use futures_util::{StreamExt, TryStreamExt};

        let mut generations: HashMap<String, Vec<Sandbox>> = HashMap::new();
        for record in self.journal.list()? {
            generations.entry(record.generation().to_owned()).or_default().push(record);
        }
        let snapshots: Vec<_> = stream::iter(generations.into_values()).map(Self::snapshot_generation)
            .buffer_unordered(8).try_collect().await?;
        Ok(snapshots.into_iter().flatten().collect())
    }

    async fn snapshot_generation(records: Vec<Sandbox>) -> Result<Vec<RuntimeContainer>> {
        let mut live = false;
        let mut states = HashMap::new();
        if let Some(ready) = records.iter().find(|record| record.phase == Phase::Ready) {
            let process = Process::new(ready.generation())?;
            live = process.populated().unwrap_or(true);
            if live && process.alive().await.unwrap_or(false) && Self::verify_guest(ready).await.is_ok()
                && let Ok(Reply::Inventory { containers }) = Self::client(ready)?.call(Operation::Inventory, Duration::from_secs(2)).await {
                states.extend(containers.into_iter().map(|item| (item.id, item.state)));
                for record in records.iter().filter(|record| record.phase == Phase::Ready) {
                    if !states.contains_key(&record.id)
                        && let Ok(state) = Self::guest_sandbox_state(record).await {
                        states.insert(record.id.clone(), state);
                    }
                }
            }
        }
        let mut objects = Vec::new();
        for record in records {
            let state = |id: &str| if live && record.phase == Phase::Ready {
                states.get(id).copied().unwrap_or(RuntimeContainerState::Unknown)
            } else {
                RuntimeContainerState::Exited
            };
            objects.push(RuntimeContainer { id: sandbox_id(&record), state: state(&record.id), labels: record.labels });
            objects.extend(record.attempts.into_iter().map(|(id, attempt)| RuntimeContainer {
                id: container_id(&record.id, &id), labels: attempt.labels, state: state(&id),
            }));
        }
        Ok(objects)
    }

    pub(in crate::kube::agent) async fn stop(&self, id: &str, grace: Duration) -> Result<()> {
        let _held = self.operations.lock().await;
        let Some((mut record, attempt)) = self.lookup(id)? else { return Ok(()) };
        if let Some(attempt) = attempt {
            if record.phase == Phase::Ready && Process::new(record.generation())?.populated()? {
                // A lost helper socket is inconclusive while the cgroup is
                // populated. Require a guest acknowledgement before success.
                let timeout = grace.saturating_add(RPC_TIMEOUT);
                // The client is bound to this generation and the immutable
                // attempt ID. No journal mutation follows the reply.
                let client = Self::client(&record)?;
                drop(_held);
                let reply = client.call(Operation::Stop { id: attempt, grace_millis: u64::try_from(grace.as_millis())? }, timeout).await?;
                ensure!(matches!(reply, Reply::Ok), "invalid microVM stop reply");
            }
            return Ok(());
        }
        self.cleanup(&mut record).await
    }

    async fn remove_attempt(&self, record: &mut Sandbox, id: &str) -> Result<()> {
        let process = Process::new(record.generation())?;
        if record.phase != Phase::Stopped && process.populated()? {
            // Remove serializes with RunContainer in the guest, fences late
            // requests and waits for all processes in this cgroup to stop.
            record.attempts.get_mut(id).context("missing microVM attempt")?.retiring = true;
            self.journal.save(record)?;
            let reply = Self::client(record)?.call(Operation::Remove { id: id.to_owned() }, RPC_TIMEOUT).await?;
            ensure!(matches!(reply, Reply::Ok), "invalid microVM remove reply");
        }
        storage::forget_attempt(&process.staging_dir().join(&record.id).join(id), &self.sandbox_scratch(&record.id).join(id))?;
        discard_logs(&self.retained_logs(&record.id).join(id))?;
        record.attempts.remove(id);
        self.journal.save(record)
    }

    pub(in crate::kube::agent) async fn remove(&self, id: &str) -> Result<()> {
        let _held = self.operations.lock().await;
        let Some((mut record, attempt)) = self.lookup(id)? else { return Ok(()) };
        if let Some(attempt) = attempt {
            return self.remove_attempt(&mut record, &attempt).await;
        }
        self.cleanup(&mut record).await?;
        discard_logs(&self.retained_logs(&record.id))?;
        self.journal.forget(&record.id)
    }

    fn running_attempt(&self, id: &str) -> Result<(Sandbox, String)> {
        let (record, attempt) = self.require(id)?;
        ensure!(record.phase == Phase::Ready, "microVM guest is not running");
        Ok((record, attempt.context("operation requires a microVM container ID")?))
    }

    pub(in crate::kube::agent) async fn exec(&self, id: &str, command: Vec<String>, tty: bool, stdin: bool) -> Result<ExecSession> {
        let (record, attempt) = self.running_attempt(id)?;
        let mut session = Self::client(&record)?.open(Operation::Exec { id: attempt, command, tty, stdin }).await?;
        ensure!(!session.id.is_empty() && !session.id.contains(':'), "invalid guest exec ID");
        session.id = format!("{id}:{}", session.id);
        Ok(session)
    }

    fn exec_client(&self, id: &str) -> Result<(Client, String)> {
        let (container, exec) = id.split_once(':').context("invalid microVM exec ID")?;
        let (record, _) = self.running_attempt(container)?;
        ensure!(!exec.is_empty() && !exec.contains(':'), "invalid microVM exec ID");
        Ok((Self::client(&record)?, exec.to_owned()))
    }

    pub(in crate::kube::agent) async fn exec_exit_code(&self, id: &str) -> Result<Option<i64>> {
        let (client, id) = self.exec_client(id)?;
        let Reply::ExecResult { code } = client.call(Operation::ExecResult { id }, RPC_TIMEOUT).await?
            else { bail!("invalid microVM exec status reply") };
        Ok(code)
    }

    pub(in crate::kube::agent) async fn resize_exec(&self, id: &str, width: u16, height: u16) -> Result<()> {
        let (client, id) = self.exec_client(id)?;
        let result = client.call(Operation::ResizeExec { id, width, height }, RPC_TIMEOUT).await?;
        ensure!(matches!(result, Reply::Ok), "invalid microVM exec resize reply");
        Ok(())
    }

    pub(in crate::kube::agent) async fn forward(&self, id: &str, port: u16) -> Result<Option<ExecSession>> {
        let (record, attempt) = self.require(id)?;
        ensure!(attempt.is_none() && record.phase == Phase::Ready, "microVM sandbox is not running");
        let session = Self::client(&record)?.open(Operation::Forward { sandbox: record.id, port }).await?;
        Ok(Some(session))
    }

    pub(in crate::kube::agent) fn logs(&self, id: &str, options: LogOptions) -> ByteStream {
        use futures_util::TryStreamExt;
        let target = self.require(id).and_then(|(record, attempt)| {
            let attempt = attempt.context("logs require a microVM container ID")?;
            let directory = self.retained_logs(&record.id).join(&attempt);
            let client = (record.phase == Phase::Ready).then(|| Self::client(&record)).transpose()?;
            Ok((client, attempt, directory))
        });
        Box::pin(stream::once(async move {
            let (client, attempt, directory) = target?;
            if let Some(client) = client
                && let Ok(output) = client.output(Operation::Logs { id: attempt, options: options.clone() }).await {
                return Ok(output);
            }
            let records = tokio::task::spawn_blocking(move || read_retained_logs(&directory, options)).await??;
            Ok::<ByteStream, anyhow::Error>(Box::pin(stream::iter(records.into_iter().map(Ok))))
        }).try_flatten())
    }

    pub(in crate::kube::agent) async fn stats(&self, id: &str) -> Result<Option<(u64, u64)>> {
        let Some((record, attempt)) = self.lookup(id)? else { return Ok(None) };
        let Some(attempt) = attempt.filter(|_| record.phase == Phase::Ready) else { return Ok(None) };
        let Reply::Stats { values } = Self::client(&record)?.call(Operation::Stats { id: attempt }, RPC_TIMEOUT).await?
            else { bail!("invalid microVM statistics reply") };
        Ok(values)
    }

    pub(in crate::kube::agent) fn exits(&self) -> futures_util::stream::BoxStream<'static, String> {
        Box::pin(stream::unfold(self.exits.subscribe(), |mut receiver| async move {
            loop {
                match receiver.recv().await {
                    Ok(id) => return Some((id, receiver)),
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        }))
    }
}
