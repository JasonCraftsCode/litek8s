//! One open-iscsi session per portal and IQN on the default TCP interface.
//! Only the node administrator creates node records. Never discover targets,
//! update global settings, adopt a pre-existing session or log out by IQN.
use super::*;
use anyhow::bail;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet, io::Write, net::SocketAddrV4, os::unix::fs::MetadataExt, process::Stdio,
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Endpoint {
    portal: SocketAddrV4,
    iqn: String,
}

impl From<&IscsiTarget> for Endpoint {
    fn from(t: &IscsiTarget) -> Self {
        Self {
            portal: t.target_portal,
            iqn: t.iqn.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Identity {
    pub sid: u32,
    boot: String,
    inode: u64,
}

#[derive(Serialize, Deserialize)]
struct Session {
    endpoint: Endpoint,
    identity: Identity,
    // A Pod can use multiple LUNs. Teardown detaches all its devices and
    // mounts before releasing its single reference to this session.
    users: BTreeSet<String>,
}

fn attr(dir: &Path, name: &str) -> Result<String> {
    Ok(fs::read_to_string(dir.join(name))?.trim().to_owned())
}

impl Endpoint {
    fn key(&self) -> String {
        hex::encode(Sha256::digest(format!("{} {}", self.portal, self.iqn)))
    }

    pub(super) fn current(&self, sys: &Path) -> Result<Option<Identity>> {
        self.lookup(sys, None)
    }

    fn lookup(&self, sys: &Path, retiring: Option<&Identity>) -> Result<Option<Identity>> {
        let mut found = None;
        for entry in sys
            .join("class/iscsi_session")
            .read_dir()
            .context("iSCSI initiator unavailable")?
        {
            let entry = entry?;
            let dir = entry.path();
            if attr(&dir, "targetname")? != self.iqn {
                continue;
            }
            let sid: u32 = entry
                .file_name()
                .to_str()
                .and_then(|s| s.strip_prefix("session"))
                .context("invalid iSCSI session")?
                .parse()?;
            let conn = sys.join(format!("class/iscsi_connection/connection{sid}:0"));
            let id = Identity {
                sid,
                boot: attr(Path::new("/proc/sys/kernel/random"), "boot_id")?,
                inode: dir.metadata()?.ino(),
            };
            // After target loss the live socket can disappear before the last
            // unmount. Only the journaled session may use its persistent
            // portal, and only for logout. Never publish a failed transport.
            let (address, port) = match attr(&dir, "state")?.as_str() {
                "LOGGED_IN" => ("address", "port"),
                "FAILED" | "FREE" if retiring == Some(&id) => {
                    ("persistent_address", "persistent_port")
                }
                _ => bail!("unavailable iSCSI transport"),
            };
            ensure!(
                found.is_none()
                    && attr(&dir, "ifacename")? == "default"
                    && attr(&conn, address)? == self.portal.ip().to_string()
                    && attr(&conn, port)? == self.portal.port().to_string(),
                "ambiguous or unavailable iSCSI transport"
            );
            found = Some(id);
        }
        Ok(found)
    }

    fn node(&self, operation: &[&str]) -> Result<Vec<u8>> {
        let portal = self.portal.to_string();
        let mut args = vec![
            "-m", "node", "-T", &self.iqn, "-p", &portal, "-I", "default",
        ];
        args.extend_from_slice(operation);
        admin(&args)
    }

    fn logout(&self, id: &Identity) -> Result<()> {
        if self.lookup(Path::new("/sys"), Some(id))?.as_ref() == Some(id) {
            admin(&["-m", "session", "-r", &id.sid.to_string(), "--logout"])?;
            ensure!(
                self.lookup(Path::new("/sys"), Some(id))?.as_ref() != Some(id),
                "iSCSI logout incomplete"
            );
        }
        Ok(())
    }

    fn login(&self) -> Result<Identity> {
        let config = self
            .node(&["-o", "show"])
            .context("dedicated open-iscsi node record required")?;
        ensure!(
            safe_node(std::str::from_utf8(&config)?),
            "expected one manual, unauthenticated TCP node with bounded retries"
        );
        self.node(&["--login"]).context("iSCSI login failed")?;
        self.current(Path::new("/sys"))?
            .context("login did not establish the requested session")
    }
}

// Validate only the policy fields. Never forward helper output to logs or events.
fn safe_node(config: &str) -> bool {
    let field = |key: &str| {
        let mut values = config
            .lines()
            .filter_map(|s| s.split_once(" = "))
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| v);
        values.next().filter(|_| values.next().is_none())
    };
    let bounded = |key, max| {
        field(key)
            .and_then(|v| v.parse::<u32>().ok())
            .is_some_and(|n| (1..=max).contains(&n))
    };
    field("node.startup") == Some("manual")
        && field("iface.transport_name") == Some("tcp")
        && field("iface.iscsi_ifacename") == Some("default")
        && field("node.session.auth.authmethod") == Some("None")
        && field("node.session.nr_sessions") == Some("1")
        && bounded("node.session.initial_login_retry_max", 2)
        && bounded("node.conn[0].timeo.login_timeout", 10)
        && bounded("node.session.timeo.replacement_timeout", 30)
}

// Called on a blocking worker. Allow an in-flight login to finish and
// journal the result even when Pod deletion cancels the waiting future.
fn admin(args: &[&str]) -> Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new("iscsiadm");
    cmd.args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let result = tokio::runtime::Handle::current()
        .block_on(async { tokio::time::timeout(Duration::from_secs(30), cmd.output()).await })
        .context("iscsiadm timeout")?
        .context("execute iscsiadm")?;
    ensure!(
        result.status.success(),
        "iscsiadm failed ({})",
        result.status
    );
    Ok(result.stdout)
}

fn save(dir: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&serde_json::to_vec(value)?)?;
    tmp.as_file().sync_all()?;
    tmp.persist(dir.join(name))?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

pub(super) struct Locked {
    _lock: File,
    dir: PathBuf,
    uid: String,
    endpoint: Endpoint,
    state: Option<Session>,
}

impl Locked {
    fn open(pod: &Path, endpoint: Endpoint) -> Result<Self> {
        let node = pod.ancestors().nth(2).context("missing node directory")?;
        let uid = pod
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| registered::component(s))
            .context("invalid Pod UID")?
            .to_owned();
        let dir = node.join("iscsi-sessions").join(endpoint.key());
        checked_dir(node, &dir)?;
        let lock = File::open(&dir)?;
        lock.try_lock().context("iSCSI session busy")?;
        let path = dir.join("state.json");
        let state = if path.try_exists()? {
            let state: Session = serde_json::from_slice(&fs::read(path)?)?;
            ensure!(
                state.endpoint == endpoint && !state.users.is_empty(),
                "invalid iSCSI session record"
            );
            Some(state)
        } else {
            None
        };
        Ok(Self {
            _lock: lock,
            dir,
            uid,
            endpoint,
            state,
        })
    }

    pub(super) fn acquire(pod: &Path, target: &IscsiTarget) -> Result<(Self, Identity)> {
        let mut locked = Self::open(pod, Endpoint::from(target))?;
        let ep = &locked.endpoint;
        save(&pod.join(MARKERS), &ep.key(), ep)?;
        let current = ep.current(Path::new("/sys"))?;
        let id = locked.attach(current, Endpoint::login, Endpoint::logout)?;
        Ok((locked, id))
    }

    fn attach(
        &mut self,
        current: Option<Identity>,
        login: impl FnOnce(&Endpoint) -> Result<Identity>,
        rollback: impl FnOnce(&Endpoint, &Identity) -> Result<()>,
    ) -> Result<Identity> {
        let fresh = self.state.is_none();
        let state = match (&mut self.state, current) {
            (Some(state), Some(id)) if state.identity == id => state,
            (None, None) => self.state.insert(Session {
                endpoint: self.endpoint.clone(),
                identity: login(&self.endpoint)?,
                users: BTreeSet::new(),
            }),
            (Some(_), None) => bail!("owned iSCSI session lost, detach stale consumers first"),
            _ => bail!("refusing to adopt an unrelated iSCSI session"),
        };
        if state.users.insert(self.uid.clone())
            && let Err(err) = save(&self.dir, "state.json", state)
        {
            // The Pod cannot publish until this reference is durable. A
            // failed first write must not strand a newly opened session.
            // A shared session still belongs to its previous consumers.
            if fresh {
                rollback(&self.endpoint, &state.identity).with_context(|| {
                    format!("iSCSI journal failed ({err:#}) and login rollback failed")
                })?;
            }
            return Err(err.context("persist iSCSI session"));
        }
        Ok(state.identity.clone())
    }

    fn release(&mut self, logout: impl FnOnce(&Endpoint, &Identity) -> Result<()>) -> Result<()> {
        let Some(state) = &mut self.state else {
            return Ok(());
        };
        if !state.users.remove(&self.uid) {
            return Ok(());
        }
        if !state.users.is_empty() {
            return save(&self.dir, "state.json", state);
        }
        logout(&self.endpoint, &state.identity)?;
        fs::remove_file(self.dir.join("state.json"))?;
        self._lock.sync_all()?;
        Ok(())
    }
}

pub(super) fn unpublish(pod: &Path) -> Result<()> {
    let markers = pod.join(MARKERS);
    for entry in markers.read_dir()? {
        let entry = entry?;
        ensure!(entry.file_type()?.is_file(), "invalid iSCSI reference");
        // A failed atomic rename can leave a temporary file, never an owner.
        if entry.file_name().as_encoded_bytes().starts_with(b".tmp") {
            continue;
        }
        let ep: Endpoint = serde_json::from_slice(&fs::read(entry.path())?)?;
        ensure!(
            entry.file_name() == ep.key().as_str(),
            "invalid iSCSI session key"
        );
        Locked::open(pod, ep)?.release(Endpoint::logout)?;
        fs::remove_file(entry.path())?;
    }
    Ok(())
}

pub(super) fn verify(target: &IscsiTarget, id: &Identity) -> Result<()> {
    ensure!(
        Endpoint::from(target).current(Path::new("/sys"))?.as_ref() == Some(id),
        "iSCSI session changed"
    );
    Ok(())
}

#[cfg(test)]
mod tests;
