//! Standalone lifecycle adapter for the fixed private-pipe probe. Included
//! only by tests/standalone.rs. There is no runtime selector, configurable
//! executable, protected credential, proxy listener or Kubernetes client.
use anyhow::{Result, ensure};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use litek8s_actors::{
    contract::digest,
    domain::SUPPORT,
    runner::{Assignment, Phase, Queue},
    store::{Journal, Site},
};
use rusqlite::params;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use std::{
    fs,
    io::{self, Read, Write},
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tempfile::TempDir;

pub const CHILD: &str = "LITEK8S_STANDALONE_PROBE";
const TENANT: &str = "shop-8";
const RUN: &str = "r";
const TASK: &str = "private-heartbeat@1";
const AUTH: &str = "litek8s.actors/local-authorization/v1";
const OBSERVE: &str = "litek8s.actors/local-host/v1";
const LEASE: &str = "litek8s.actors/local-lease/v1";
const LIFE_MS: i64 = 1500;

pub fn millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .try_into()
        .unwrap()
}
pub fn key() -> Result<SigningKey> {
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(|_| anyhow::anyhow!("no entropy"))?;
    Ok(SigningKey::from_bytes(&seed))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed<T> {
    pub body: T,
    signature: String,
}
impl<T: Serialize> Signed<T> {
    fn new(body: T, domain: &str, key: &SigningKey) -> Result<Self> {
        let data = serde_jcs::to_vec(&(domain, &body))?;
        Ok(Self {
            body,
            signature: hex::encode(key.sign(&data).to_bytes()),
        })
    }
    fn check(&self, domain: &str, key: &VerifyingKey) -> Result<()> {
        ensure!(
            !key.is_weak() && self.signature.len() == 128,
            "invalid evidence"
        );
        let sig = Signature::from_slice(&hex::decode(&self.signature)?)?;
        key.verify_strict(&serde_jcs::to_vec(&(domain, &self.body))?, &sig)?;
        Ok(())
    }
}

fn image(path: &Path) -> Result<String> {
    let mut f = fs::File::open(path)?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut bytes = [0; 65536];
    loop {
        let n = f.read(&mut bytes)?;
        if n == 0 {
            break;
        }
        hash.update(&bytes[..n]);
    }
    Ok(hex::encode(hash.finish().as_ref()))
}

#[derive(Clone, Serialize)]
pub struct Scope {
    task: &'static str,
    tenant: String,
    attempt: String,
    run: String,
    generation: i64,
    site_generation: i64,
    assignment: String,
    owner: String,
    grant_revision: u64,
    authority: String,
    deadline_ms: i64,
    image: String,
    verifier: String,
    nonce: String,
}

fn current(s: &Site<'_>) -> Result<Assignment> {
    let a: Assignment = serde_json::from_value(Queue::get(s.db, TENANT, RUN)?)?;
    ensure!(
        a.tenant == TENANT
            && a.run == RUN
            && a.phase == Phase::Assigned
            && a.revision == 1
            && a.outcome.is_none()
            && a.job_uid.is_none()
            && a.pod_uid.is_none()
            && a.account_uid.is_none()
            && a.pod_name.is_none()
            && a.grant_revision.is_none()
            && a.valid_until == 0
            && a.observed_at <= s.now
            && s.now < a.deadline
            && Queue::ready(s.db, TENANT, &a.attempt, s.now).is_err(),
        "not a replayable assignment"
    );
    ensure!(
        !s.locked
            && !s.a.suspended
            && s.a.revision >= s.a.minimum
            && s.now < s.a.expires
            && s.a.accepted(SUPPORT)
            && s.a.can_invoke("user/ana")
            && s.a.revision_of_grants > 0
            && s.a
                .rights
                .get("user/ana")
                .is_some_and(|v| v.contains("mayInvoke"))
            && s.a
                .rights
                .get(SUPPORT)
                .is_some_and(|v| v.contains("agentMayPerform"))
            && s.a
                .graph
                .restrictive(SUPPORT)
                .iter()
                .all(|id| s.a.human(id) || s.a.accepted(id)),
        "inactive local authority"
    );
    Ok(a)
}

impl Scope {
    fn check(&self, s: &Site<'_>) -> Result<()> {
        let a = current(s)?;
        ensure!(
            self.task == TASK
                && self.tenant == a.tenant
                && self.run == a.run
                && self.attempt == a.attempt
                && self.generation == a.generation
                && self.site_generation == s.generation
                && self.assignment == digest(&a)?
                && self.authority == digest(&s.a)?
                && self.owner == s.a.owners[SUPPORT]
                && self.grant_revision == s.a.revision_of_grants
                && self.deadline_ms <= a.deadline.saturating_mul(1000)
                && millis() < self.deadline_ms,
            "stale approval"
        );
        Ok(())
    }
}

fn pin(image: &str, issuer: &VerifyingKey, host: &VerifyingKey) -> Result<String> {
    ensure!(
        !issuer.is_weak() && !host.is_weak() && issuer != host,
        "distinct keys required"
    );
    digest(&(
        TENANT,
        TASK,
        image,
        hex::encode(issuer.as_bytes()),
        hex::encode(host.as_bytes()),
    ))
}

/// Bootstrap once in a private trial journal. Neither the presented approval
/// nor the host observation can enroll new keys or change the worker.
pub fn enroll(journal: &mut Journal, issuer: &VerifyingKey, host: &VerifyingKey) -> Result<()> {
    let pin = pin(&image(&std::env::current_exe()?)?, issuer, host)?;
    journal.write(TENANT, millis() / 1000, |s| {
        current(s)?;
        s.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS local_enrollment(
                tenant TEXT PRIMARY KEY, pin TEXT NOT NULL) STRICT;
             CREATE TABLE IF NOT EXISTS local_probes(
                tenant TEXT NOT NULL,attempt TEXT NOT NULL,scope TEXT NOT NULL UNIQUE,
                sequence INTEGER NOT NULL,until_ms INTEGER NOT NULL,cleaned INTEGER NOT NULL,
                PRIMARY KEY(tenant,attempt)) STRICT;",
        )?;
        s.db.execute(
            "INSERT INTO local_enrollment VALUES(?,?)",
            params![TENANT, pin],
        )?;
        s.event(
            "localProbeEnrolled",
            json!({"pin":pin,"protectedDispatch":false}),
        )
    })
}

fn enrolled(s: &Site<'_>, image: &str, issuer: &VerifyingKey, host: &VerifyingKey) -> Result<()> {
    ensure!(
        s.db.prepare("SELECT 1 FROM local_enrollment WHERE tenant=? AND pin=?")?
            .exists(params![TENANT, pin(image, issuer, host)?])?,
        "unapproved issuer, verifier or executable"
    );
    Ok(())
}

/// Authorize just this executable and a single local heartbeat task. No
/// bridge address, route, caller-supplied arguments or shell reach the worker.
pub fn approve(
    journal: &mut Journal,
    issuer: &SigningKey,
    verifier: &VerifyingKey,
) -> Result<Signed<Scope>> {
    ensure!(
        issuer.verifying_key() != *verifier && !verifier.is_weak(),
        "separate verifier required"
    );
    let image = image(&std::env::current_exe()?)?;
    let nonce = hex::encode(key()?.verifying_key().as_bytes());
    journal.write(TENANT, millis() / 1000, |s| {
        let a = current(s)?;
        enrolled(s, &image, &issuer.verifying_key(), verifier)?;
        let body = Scope {
            task: TASK,
            owner: s.a.owners[SUPPORT].clone(),
            grant_revision: s.a.revision_of_grants,
            authority: digest(&s.a)?,
            assignment: digest(&a)?,
            tenant: a.tenant,
            run: a.run,
            attempt: a.attempt,
            generation: a.generation,
            site_generation: s.generation,
            deadline_ms: a.deadline.min(s.a.expires).saturating_mul(1000),
            image,
            verifier: hex::encode(verifier.as_bytes()),
            nonce,
        };
        Signed::new(body, AUTH, issuer)
    })
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    scope: String,
    pid: u32,
    sequence: i64,
    observed_ms: i64,
    valid_until: i64,
    destroyed: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pulse {
    task: String,
    scope: String,
    pid: u32,
    sequence: i64,
    issued_ms: i64,
    valid_until: i64,
}

fn send<T: Serialize>(stream: &mut UnixStream, value: &T) -> Result<()> {
    let data = serde_jcs::to_vec(value)?;
    ensure!(data.len() <= 2048, "large control message");
    stream.write_all(&(data.len() as u32).to_be_bytes())?;
    stream.write_all(&data)?;
    Ok(())
}
fn read<T: DeserializeOwned>(stream: &mut UnixStream) -> Result<T> {
    let mut size = [0; 4];
    stream.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    ensure!(size <= 2048, "large control message");
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// PID and image come from the host's unreaped Child, never the protocol.
#[cfg(target_os = "linux")]
fn executable(pid: u32) -> Result<PathBuf> {
    Ok(fs::read_link(format!("/proc/{pid}/exe"))?)
}
#[cfg(target_os = "macos")]
fn executable(pid: u32) -> Result<PathBuf> {
    use anyhow::Context;
    use std::os::unix::ffi::OsStrExt;
    let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: a writable buffer of the exact length supplied is live until
    // proc_pidpath returns. This PID belongs to an unreaped child.
    let n = unsafe {
        libc::proc_pidpath(
            i32::try_from(pid)?,
            buf.as_mut_ptr().cast(),
            buf.len() as u32,
        )
    };
    ensure!(
        n > 0 && (n as usize) < buf.len(),
        "missing executable identity"
    );
    let end = buf
        .iter()
        .position(|&b| b == 0)
        .context("unterminated path")?;
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..end])))
}

pub struct Local {
    grant: Signed<Scope>,
    issuer: VerifyingKey,
    verifier: VerifyingKey,
    process: Child,
    pipe: UnixStream,
    work: Option<TempDir>,
    scratch_path: PathBuf,
    sequence: i64,
}

impl Local {
    pub fn launch(
        journal: &mut Journal,
        grant: Signed<Scope>,
        issuer: VerifyingKey,
        verifier: VerifyingKey,
    ) -> Result<Self> {
        grant.check(AUTH, &issuer)?;
        let plan = &grant.body;
        let binary = std::env::current_exe()?;
        ensure!(
            issuer != verifier
                && !verifier.is_weak()
                && plan.verifier == hex::encode(verifier.as_bytes())
                && image(&binary)? == plan.image,
            "different host or worker"
        );
        let work = tempfile::tempdir()?;
        let (pipe, socket) = UnixStream::pair()?;
        pipe.set_read_timeout(Some(Duration::from_secs(3)))?;
        pipe.set_write_timeout(Some(Duration::from_secs(1)))?;
        let scope = digest(&grant)?;
        // The replay journal is private to this trial. Registration is a
        // single-use reservation before spawn, never a Kubernetes activation.
        journal.write(TENANT, millis() / 1000, |s| {
            plan.check(s)?;
            enrolled(s, &plan.image, &issuer, &verifier)?;
            s.db.execute(
                "INSERT INTO local_probes VALUES(?,?,?,0,0,0)",
                params![TENANT, plan.attempt, scope],
            )?;
            s.event(
                "localProbeRegistered",
                json!({"scope":scope,"protectedDispatch":false,"actor":SUPPORT,
                    "owner":plan.owner,"generation":plan.generation,"attempt":plan.attempt,
                    "assignment":plan.assignment,"workerDigest":plan.image}),
            )
        })?;
        let process = Command::new(binary)
            .args(["--exact", "standalone_lifecycle", "--test-threads=1"])
            .current_dir(work.path())
            .env_clear()
            .env(CHILD, hex::encode(issuer.as_bytes()))
            .stdin(Stdio::from(OwnedFd::from(socket)))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            grant,
            issuer,
            verifier,
            process,
            pipe,
            scratch_path: work.path().to_owned(),
            work: Some(work),
            sequence: 0,
        })
    }

    pub fn scratch(&self) -> &Path {
        self.work.as_ref().unwrap().path()
    }

    pub fn observe(&mut self, witness: &SigningKey) -> Result<Signed<Observation>> {
        let pid = self.process.id();
        ensure!(
            self.process.try_wait()?.is_none()
                && image(&executable(pid)?)? == self.grant.body.image
                && self.process.try_wait()?.is_none(),
            "unverified process"
        );
        self.proof(witness, false)
    }
    fn proof(&self, witness: &SigningKey, destroyed: bool) -> Result<Signed<Observation>> {
        let observed_ms = millis();
        Signed::new(
            Observation {
                scope: digest(&self.grant)?,
                pid: self.process.id(),
                sequence: self.sequence + 1,
                observed_ms,
                valid_until: observed_ms + LIFE_MS,
                destroyed,
            },
            OBSERVE,
            witness,
        )
    }

    fn evidence(&self, proof: &Signed<Observation>, destroyed: bool) -> Result<()> {
        proof.check(OBSERVE, &self.verifier)?;
        let o = &proof.body;
        let now = millis();
        ensure!(
            o.destroyed == destroyed
                && o.scope == digest(&self.grant)?
                && o.pid == self.process.id()
                && o.sequence == self.sequence + 1
                && o.observed_ms <= now
                && now < o.valid_until
                && o.valid_until <= o.observed_ms.saturating_add(LIFE_MS),
            "wrong or stale host observation"
        );
        Ok(())
    }

    pub fn pulse(
        &mut self,
        journal: &mut Journal,
        issuer: &SigningKey,
        proof: &Signed<Observation>,
    ) -> Result<i64> {
        self.evidence(proof, false)?;
        ensure!(
            issuer.verifying_key() == self.issuer && self.process.try_wait()?.is_none(),
            "wrong issuer or stopped"
        );
        let o = &proof.body;
        let grant = &self.grant.body;
        let token = journal.write(TENANT, millis() / 1000, |s| {
            grant.check(s)?;
            enrolled(s, &grant.image, &self.issuer, &self.verifier)?;
            let at = millis();
            let end = o.valid_until.min(grant.deadline_ms);
            ensure!(at < end, "expired evidence");
            let n = s.db.execute(
                "UPDATE local_probes SET sequence=?,until_ms=?
                WHERE scope=? AND sequence=? AND cleaned=0 AND (sequence=0 OR until_ms>?)",
                params![o.sequence, end, o.scope, self.sequence, at],
            )?;
            ensure!(n == 1, "stale local lease");
            s.event(
                "localProbeIssued",
                json!({"scope":o.scope,"sequence":o.sequence,"until":end,
                    "evidence":digest(proof)?,"pid":o.pid}),
            )?;
            Signed::new(
                Pulse {
                    task: TASK.into(),
                    scope: o.scope.clone(),
                    pid: o.pid,
                    sequence: o.sequence,
                    issued_ms: at,
                    valid_until: end,
                },
                LEASE,
                issuer,
            )
        })?;
        self.sequence = o.sequence;
        send(&mut self.pipe, &token)?;
        let ack: String = read(&mut self.pipe)?;
        ensure!(
            ack == digest(&token)? && millis() < token.body.valid_until,
            "stale worker acknowledgment"
        );
        Ok(token.body.valid_until)
    }

    pub fn cancel(&self, journal: &mut Journal) -> Result<()> {
        journal.write(TENANT, millis() / 1000, |s| {
            self.same_attempt(s)?;
            Queue::cancel(s.db, TENANT, RUN)?;
            s.event(
                "localProbeStopping",
                json!({"scope":digest(&self.grant)?,"termination":"unconfirmed"}),
            )
        })
    }

    fn same_attempt(&self, s: &Site<'_>) -> Result<Assignment> {
        let a: Assignment = serde_json::from_value(Queue::get(s.db, TENANT, RUN)?)?;
        let grant = &self.grant.body;
        ensure!(
            s.generation == grant.site_generation
                && a.attempt == grant.attempt
                && a.generation == grant.generation,
            "wrong attempt"
        );
        Ok(a)
    }

    /// Eject only on confirmed OS termination and removal of the private
    /// working directory. A lost or expired proof can be freshly observed.
    pub fn reap(
        &mut self,
        witness: &SigningKey,
        wait_for_expiry: bool,
    ) -> Result<Signed<Observation>> {
        if wait_for_expiry {
            let start = Instant::now();
            while self.process.try_wait()?.is_none() {
                ensure!(
                    start.elapsed() < Duration::from_secs(4),
                    "worker failed local expiry"
                );
                std::thread::sleep(Duration::from_millis(15));
            }
            ensure!(
                self.process.wait()?.success(),
                "worker failed before expiry"
            );
        } else if self.process.try_wait()?.is_none() {
            self.process.kill()?;
            self.process.wait()?;
        }
        if let Some(dir) = self.work.take() {
            dir.close()?;
        }
        ensure!(
            !self.scratch_path.try_exists()?,
            "unconfirmed scratch cleanup"
        );
        self.proof(witness, true)
    }

    pub fn cleanup(&self, journal: &mut Journal, proof: &Signed<Observation>) -> Result<()> {
        self.evidence(proof, true)?;
        journal.write(TENANT, millis() / 1000, |s| {
            let mut a = self.same_attempt(s)?;
            let transition = |a: &Assignment, name: &str| -> Result<Assignment> {
                Ok(serde_json::from_value(Queue::observe(
                    s.db,
                    TENANT,
                    &a.attempt,
                    json!({"generation":a.generation,"revision":a.revision,"observedAt":s.now,
                        "event":{"type":name}}),
                    s.now,
                )?)?)
            };
            if a.phase == Phase::Assigned {
                a = transition(&a, "fence")?;
            }
            ensure!(
                a.phase == Phase::Stopping
                    && a.job_uid.is_none()
                    && a.pod_uid.is_none()
                    && self.work.is_none()
                    && !self.scratch_path.try_exists()?,
                "unconfirmed cleanup"
            );
            transition(&a, "cleaned")?;
            ensure!(
                s.db.execute(
                    "UPDATE local_probes SET cleaned=1,until_ms=0 WHERE scope=? AND cleaned=0",
                    [&proof.body.scope]
                )? == 1,
                "already cleaned"
            );
            s.event(
                "localProbeCleaned",
                json!({"scope":proof.body.scope,"proof":digest(proof)?}),
            )
        })
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        if self.process.try_wait().ok().flatten().is_none() {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
        // Never mark a missing cleanup proof successful on drop.
    }
}

/// The only allowed worker action is an acknowledgment on the inherited
/// pipe. The timer runs locally even if the controller never writes again.
pub fn worker(pin: &str) -> Result<()> {
    let mut key = [0; 32];
    hex::decode_to_slice(pin, &mut key)?;
    let key = VerifyingKey::from_bytes(&key)?;
    let mut pipe = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut sequence = 0;
    let mut scope = None;
    let mut until = Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() && sequence > 0 {
            return Ok(());
        }
        pipe.set_read_timeout(Some(remaining))?;
        let token: Signed<Pulse> = match read(&mut pipe) {
            Ok(v) => v,
            Err(e)
                if sequence > 0
                    && e.downcast_ref::<io::Error>().is_some_and(|i| {
                        matches!(
                            i.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        )
                    }) =>
            {
                if Instant::now() >= until {
                    return Ok(());
                }
                continue;
            }
            Err(e) => return Err(e),
        };
        token.check(LEASE, &key)?;
        let p = &token.body;
        let now = millis();
        ensure!(
            Instant::now() < until
                && p.task == TASK
                && p.pid == std::process::id()
                && p.sequence == sequence + 1
                && p.issued_ms <= now
                && now < p.valid_until
                && p.valid_until <= p.issued_ms.saturating_add(LIFE_MS)
                && scope.as_ref().is_none_or(|s| s == &p.scope),
            "wrong local lease"
        );
        scope = Some(p.scope.clone());
        sequence = p.sequence;
        until = Instant::now() + Duration::from_millis((p.valid_until - now) as u64);
        send(&mut pipe, &digest(&token)?)?;
    }
}
