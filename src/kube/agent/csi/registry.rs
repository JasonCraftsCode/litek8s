//! kubelet pluginregistration v1 is shared by CSI and DRA. Identity includes
//! both sockets. Only a failed attempt or a new identity needs a handshake.
use super::super::{Agent, PodRuntime, dra};
use super::*;
use crate::changes::Changes;
use dra::SocketId;
use futures_util::{StreamExt, stream};
use tokio::time::Instant;

#[derive(Clone)]
enum Binding {
    Csi(Arc<Driver>),
    Dra(Arc<dra::Plugin>),
    Other,
}
#[derive(Clone)]
struct Entry {
    verified: Instant,
    socket: SocketId,
    info: wire::PluginInfo,
    endpoint: Option<SocketId>,
    binding: Binding,
}
impl Entry {
    fn current(&self, path: &Path) -> bool {
        SocketId::of(path).ok() == Some(self.socket)
            && self
                .endpoint
                .is_none_or(|id| SocketId::of(Path::new(&self.info.endpoint)).ok() == Some(id))
    }
}

type Inventory = BTreeMap<PathBuf, Entry>;
const HEALTH: Duration = Duration::from_secs(5);
const REPORT: Duration = Duration::from_secs(30);
const RESCAN: Duration = Duration::from_secs(300);

async fn register(
    path: &Path,
    id: SocketId,
    csi: Option<&NodeVolumes>,
    dra: Option<&dra::NodeResources>,
    cached: Option<Entry>,
) -> Result<Entry> {
    let registrar = GrpcClient::unix(path.to_owned());
    let refresh = cached.is_some();
    let info: wire::PluginInfo = match cached {
        Some(entry) => {
            ensure!(entry.current(path), "CSI sockets changed before refresh");
            // The node limit and topology can change without a new socket.
            // Reuse the connection for the common case. Revalidate identity
            // and capabilities on change and at least once per report period.
            if let Binding::Csi(driver) = &entry.binding
                && entry.verified.elapsed() < REPORT
            {
                let node: wire::NodeInfo =
                    rpc(&driver.client, "/csi.v1.Node/NodeGetInfo", wire::Empty {}).await?;
                let report = &driver.report;
                if node.id == report.node_id
                    && node.max_volumes == report.max_volumes
                    && node.topology.map(|t| t.segments).unwrap_or_default() == report.topology
                {
                    return Ok(entry);
                }
            }
            entry.info
        }
        None => {
            crate::changes::HANDSHAKES.fetch_add(1, Ordering::Relaxed);
            rpc(
                &registrar,
                "/pluginregistration.Registration/GetInfo",
                wire::Empty {},
            )
            .await?
        }
    };
    let kind = info.kind.as_str();
    if !(kind == "CSIPlugin" && csi.is_some() || kind == "DRAPlugin" && dra.is_some()) {
        return Ok(Entry {
            verified: Instant::now(),
            socket: id,
            info,
            endpoint: None,
            binding: Binding::Other,
        });
    }
    let endpoint = Path::new(&info.endpoint);
    let result: Result<_> = async {
        let endpoint_id = SocketId::of(endpoint)?;
        let binding = match (kind, csi, dra) {
            ("CSIPlugin", Some(csi), _) => Binding::Csi(Arc::new(csi.connect_driver(&info).await?)),
            ("DRAPlugin", _, Some(dra)) => Binding::Dra(Arc::new(dra.connect(
                info.name.clone(),
                info.endpoint.clone(),
                info.versions.clone(),
            )?)),
            _ => unreachable!(),
        };
        ensure!(
            SocketId::of(endpoint)? == endpoint_id,
            "plugin endpoint replaced during discovery"
        );
        Ok((binding, endpoint_id))
    }
    .await;
    ensure!(
        SocketId::of(path)? == id,
        "registrar replaced during discovery"
    );
    if !refresh {
        let _: wire::Empty = rpc(
            &registrar,
            "/pluginregistration.Registration/NotifyRegistrationStatus",
            wire::Registration {
                registered: result.is_ok(),
                error: result
                    .as_ref()
                    .err()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
            },
        )
        .await?;
    }
    let (binding, endpoint) = result?;
    Ok(Entry {
        verified: Instant::now(),
        socket: id,
        info,
        endpoint: Some(endpoint),
        binding,
    })
}

async fn publish(
    entries: &Inventory,
    csi: Option<&NodeVolumes>,
    dra: Option<&dra::NodeResources>,
) -> Vec<DriverReport> {
    if let Some(dra) = dra {
        let mut plugins = BTreeMap::new();
        let mut duplicates = HashSet::new();
        for entry in entries.values() {
            if let Binding::Dra(plugin) = &entry.binding {
                if plugins
                    .insert(plugin.name.clone(), plugin.clone())
                    .is_some()
                {
                    duplicates.insert(plugin.name.clone());
                }
            }
        }
        plugins.retain(|name, _| !duplicates.contains(name));
        *dra.registered.write().await = plugins;
    }
    let Some(csi) = csi else { return Vec::new() };
    let drivers = unique_drivers(
        entries
            .values()
            .filter_map(|e| match &e.binding {
                Binding::Csi(d) => Some(d.clone()),
                _ => None,
            })
            .collect(),
    );
    let reports = drivers.values().map(|d| d.report.clone()).collect();
    *csi.drivers.write().await = drivers;
    reports
}

fn scan(registry: &Path, entries: &Inventory) -> Result<BTreeMap<PathBuf, SocketId>> {
    ensure!(
        std::fs::symlink_metadata(registry)?.is_dir(),
        "plugin registry replaced"
    );
    crate::changes::REGISTRY_SCANS.fetch_add(1, Ordering::Relaxed);
    let mut sockets = BTreeMap::new();
    // Retain known drivers first when the directory is saturated.
    for (path, entry) in entries {
        if !matches!(entry.binding, Binding::Other) && entry.current(path) {
            sockets.insert(path.clone(), entry.socket);
        }
    }
    for entry in std::fs::read_dir(registry)? {
        let entry = entry?;
        if sockets.len() >= MAX_DRIVERS + dra::MAX_SOCKETS {
            break;
        }
        if entry.file_type()?.is_socket() {
            let path = entry.path();
            let id = SocketId::of(&path)?;
            sockets.insert(path, id);
        }
    }
    Ok(sockets)
}

pub(in crate::kube::agent) async fn run<R: PodRuntime>(agent: Arc<Agent<R>>) {
    let registry = follow_registry(
        agent.subscribe_link(),
        agent.csi.as_ref(),
        agent.dra.as_ref(),
        Path::new("/var/lib/kubelet/plugins_registry"),
    );
    if let Some(csi) = &agent.csi {
        tokio::select! {
            _ = registry => {}
            _ = csi.poll_usage() => {}
        }
    } else {
        registry.await;
    }
}

async fn follow_registry(
    mut link_changes: tokio::sync::watch::Receiver<Option<Arc<super::super::Link>>>,
    volumes: Option<&NodeVolumes>,
    resources: Option<&dra::NodeResources>,
    registry: &Path,
) {
    let mut entries = Inventory::new();
    let mut dra_report = None;
    let mut mode = (false, false);
    let mut reports = Vec::new();
    let mut report_due = true;
    let mut next_report = None;
    let mut watch = Changes::default();
    let mut endpoints = Changes::default();
    let mut rescan = true;
    let mut retry = None;
    let mut delay = Duration::from_millis(100);
    let mut refresh = Instant::now() + HEALTH;
    let mut checked = Instant::now();
    'serve: loop {
        let link = link_changes.borrow_and_update().clone();
        let csi = volumes.filter(|v| link.is_some() && v.enabled_by_server.load(Ordering::Acquire));
        let dra = resources.filter(|v| v.enabled.load(Ordering::Acquire));
        let next = (csi.is_some(), dra.is_some());
        if next != mode {
            entries.retain(|_, entry| match entry.binding {
                Binding::Csi(_) => next.0,
                Binding::Dra(_) => next.1,
                Binding::Other => false,
            });
            mode = next;
            rescan = true;
        }
        if !mode.0 && !mode.1 {
            watch = Changes::default();
            endpoints = Changes::default();
            link_changes.changed().await.unwrap();
            continue;
        }
        let health = Instant::now() >= refresh;
        let scanning = rescan || retry.is_some_and(|at| Instant::now() >= at);
        let mut work = Vec::new();
        if scanning {
            watch = Changes::directory(registry);
            let sockets = match scan(registry, &entries) {
                Ok(s) => s,
                Err(error) => {
                    tracing::warn!(%error,"registry scan failed");
                    tokio::select! {
                        _=watch.wait(delay,delay)=>{},
                        _=link_changes.changed()=>{report_due=true;}
                    }
                    delay = (delay * 2).min(Duration::from_secs(3));
                    rescan = true;
                    continue;
                }
            };
            checked = Instant::now();
            retry = None;
            rescan = false;
            entries.retain(|path, e| sockets.get(path) == Some(&e.socket) && e.current(path));
            for (path, id) in sockets {
                if !entries.contains_key(&path) {
                    work.push((path, id, None));
                }
            }
        }
        if health {
            refresh = Instant::now() + HEALTH;
            for (path, e) in &entries {
                if matches!(e.binding, Binding::Csi(_)) {
                    work.push((path.clone(), e.socket, Some(e.clone())));
                }
            }
        }
        let mut pending = stream::iter(work)
            .map(|(path, id, info)| async move {
                let result =
                    tokio::time::timeout(TIMEOUT, register(&path, id, csi, dra, info)).await;
                (path, result)
            })
            .buffer_unordered(8);
        let mut dirty = scanning;
        loop {
            if dirty {
                endpoints = Changes::files(
                    entries
                        .values()
                        .filter(|e| e.endpoint.is_some())
                        .map(|e| Path::new(&e.info.endpoint)),
                );
                entries.retain(|path, e| {
                    let current = e.current(path);
                    rescan |= !current;
                    current
                });
                let updated = publish(&entries, csi, dra).await;
                if reports != updated {
                    report_due = true;
                    reports = updated;
                }
            }
            if mode.0
                && let Some(link) = &link
                && (report_due || next_report.is_some_and(|at| Instant::now() >= at))
            {
                report_due = false;
                if link
                    .send(Message::CsiNode {
                        drivers: reports.clone(),
                    })
                    .await
                {
                    next_report = (!reports.is_empty()
                        || !link.csi_empty_repair.load(Ordering::Acquire))
                    .then(|| Instant::now() + REPORT);
                } else {
                    next_report = Some(Instant::now() + HEALTH);
                }
            }
            let result = tokio::select! {
                biased;
                _=link_changes.changed()=>{rescan=true;report_due=true;continue 'serve;}
                result=pending.next()=>result
            };
            let Some((path, result)) = result else { break };
            dirty = false;
            match result {
                Ok(Ok(e)) if e.current(&path) => {
                    if let Binding::Csi(driver) = &e.binding
                        && let Some(Entry {
                            binding: Binding::Csi(old),
                            ..
                        }) = entries.get(&path)
                        && Arc::ptr_eq(old, driver)
                    {
                        continue;
                    }
                    let limit = match e.binding {
                        Binding::Csi(_) => MAX_DRIVERS,
                        Binding::Dra(_) => dra::MAX_SOCKETS,
                        Binding::Other => usize::MAX,
                    };
                    if entries.contains_key(&path)
                        || entries
                            .values()
                            .filter(|old| old.info.kind == e.info.kind)
                            .count()
                            < limit
                    {
                        entries.insert(path, e);
                    }
                }
                _ => {
                    entries.remove(&path);
                    tracing::debug!(?path, "plugin registration failed or socket replaced");
                    retry = Some(Instant::now() + delay);
                }
            }
            dirty = true;
        }
        if rescan {
            continue;
        }
        // Publish only after all handshakes finish. A duplicate registration
        // can block new prepares but is not evidence of driver removal.
        if mode.1 && let Some(link) = &link
            && link.dra_driver_reports.load(Ordering::Acquire)
        {
            let drivers = entries.values().filter_map(|entry| match &entry.binding {
                Binding::Dra(plugin) => Some(plugin.name.clone()),
                _ => None,
            }).collect::<std::collections::BTreeSet<_>>();
            let snapshot = (Arc::downgrade(link), drivers);
            if dra_report.as_ref().is_none_or(|(last, names)| {
                !std::sync::Weak::ptr_eq(last, &snapshot.0) || names != &snapshot.1
            }) && link.send(Message::DraDrivers { drivers: snapshot.1.iter().cloned().collect() }).await {
                dra_report = Some(snapshot);
            }
        }
        if retry.is_some() {
            delay = (delay * 2).min(Duration::from_secs(3));
        } else {
            delay = Duration::from_millis(100);
        }
        let mut deadline = checked + RESCAN;
        if let Some(at) = retry {
            deadline = deadline.min(at);
        }
        if mode.0 {
            if let Some(at) = next_report {
                deadline = deadline.min(at);
            }
            if !reports.is_empty() {
                deadline = deadline.min(refresh);
            }
        }
        tokio::select! {
            _=link_changes.changed()=>{rescan=true;report_due=true;}
            // Coalesce exhaustion reports and refresh through normal socket
            // verification and full inventory publication.
            _=async { csi.unwrap().refresh_limits.notified().await }, if csi.is_some()=>{refresh=Instant::now();}
            _=watch.wait(Duration::from_secs(3),RESCAN)=>{rescan=true;}
            _=endpoints.wait(Duration::from_secs(3),RESCAN)=>{rescan=true;}
            _=tokio::time::sleep_until(deadline)=>{rescan=Instant::now()>=checked+RESCAN;}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn endpoint_only_replacement_and_registrar_reuse_invalidate_cached_results() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let reg = tmp.path().join("registrar");
        let driver = tmp.path().join("driver");
        let _reg = UnixListener::bind(&reg)?;
        let _driver = UnixListener::bind(&driver)?;
        let mut entry = Entry {
            verified: Instant::now(),
            socket: SocketId::of(&reg)?,
            info: wire::PluginInfo {
                endpoint: driver.to_string_lossy().into_owned(),
                ..Default::default()
            },
            endpoint: Some(SocketId::of(&driver)?),
            binding: Binding::Other,
        };
        std::fs::write(tmp.path().join("unrelated"), "test")?;
        assert!(entry.current(&reg));
        std::fs::remove_file(&driver)?;
        let _replacement = UnixListener::bind(&driver)?;
        assert!(!entry.current(&reg));
        entry.endpoint = Some(SocketId::of(&driver)?);
        assert!(entry.current(&reg));
        std::fs::remove_file(&reg)?;
        let _new = UnixListener::bind(&reg)?;
        assert!(!entry.current(&reg));
        Ok(())
    }
}

#[cfg(test)]
mod quiet;
