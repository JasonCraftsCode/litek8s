//! Open-loop, local SQLite benchmark. This does not include transport,
//! gateway validation, an external witness or a worker. One separate direct
//! inventory request runs halfway between each pair of governed arrivals.
use anyhow::{Context, Result, ensure};
use litek8s_actors::{
    contract::{CASES, verify_cases},
    domain::Authority,
    inventory::Inventory,
    policy::Engine,
    rehearsal::proposal,
    store::{Gate, Journal},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

const OP: &str = "op41";
const START: i64 = 100;
const INTERVAL: Duration = Duration::from_millis(100);
const COUNT: usize = 3000;

// POSIX clock() measures process CPU, not latency or elapsed sleep time.
// On macOS and Linux the mandated CLOCKS_PER_SEC is one million.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn cpu() -> Result<u64> {
    unsafe extern "C" {
        fn clock() -> std::ffi::c_long;
    }
    // SAFETY: clock() takes no arguments, pointers or ownership.
    u64::try_from(unsafe { clock() }).context("missing process CPU clock")
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn cpu() -> Result<u64> {
    anyhow::bail!("run this benchmark on macOS or Linux")
}

fn prepare(db: &mut Journal, f: &Value, tenant: &str) -> Result<Value> {
    let mut auth = Authority::fixture(f, Engine::Cel)?;
    auth.tenant = tenant.into();
    auth.account = format!("inventory/{tenant}");
    db.enroll(&auth)?;
    db.write(tenant, START, |s| {
        let mut op = s.propose(OP, "user/ana", proposal(f)?, "job")?;
        let digest = op.digest.clone();
        ensure!(
            s.decide(&mut op, "user/lee", 1, &digest, "approve", true)?,
            "approval failed"
        );
        Ok(op.order())
    })
}

fn issue(db: &mut Journal, tenant: &str, now: i64) -> Result<Option<Value>> {
    db.write(tenant, now, |s| {
        let mut op = s.get(OP)?;
        let proposal = op.proposal.clone();
        let claimed = s.claim(&mut op, &proposal, "job", Gate::Immediate)?;
        Ok(claimed.then(|| op.order()))
    })
}

#[derive(Default)]
struct Times {
    us: Vec<u128>,
    cpu_us: u64,
    errors: usize,
    late: usize,
}
impl Times {
    fn measure<T>(&mut self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let before = cpu()?;
        let start = Instant::now();
        let result = f();
        let elapsed = start.elapsed();
        self.cpu_us += cpu()?
            .checked_sub(before)
            .context("process clock regressed")?;
        if result.is_ok() {
            self.us.push(elapsed.as_micros());
        } else {
            self.errors += 1;
        }
        result
    }
    fn summary(&mut self) -> Value {
        self.us.sort_unstable();
        let n = self.us.len();
        let p = |q: usize| {
            self.us
                .get((n * q).div_ceil(100).saturating_sub(1))
                .copied()
        };
        json!({"successes":n,"failures":self.errors,"p50Us":p(50),"p95Us":p(95),"p99Us":p(99),"maxUs":self.us.last(),
            "cpuUs":self.cpu_us,"cpuUsPerSuccess":self.cpu_us.checked_div(n as u64)})
    }
}

fn size(root: &Path, name: &str) -> Result<u64> {
    let mut bytes = 0;
    for suffix in ["", "-wal", "-shm"] {
        let path = root.join(format!("{name}{suffix}"));
        if suffix.is_empty() || path.try_exists()? {
            bytes += fs::metadata(path)?.len();
        }
    }
    Ok(bytes)
}
fn sizes(root: &Path) -> Result<[u64; 3]> {
    Ok([
        size(root, "journal")?,
        size(root, "inventory")?,
        size(root, "direct")?,
    ])
}
fn wait(deadline: Instant) {
    thread::sleep(deadline.saturating_duration_since(Instant::now()));
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    ensure!(
        cfg!(all(actors_optimized_release, not(debug_assertions))),
        "measurements require an optimized --release build"
    );
    let n = match args.as_slice() {
        [] => COUNT,
        [flag] if flag == "--smoke" => 10,
        _ => anyhow::bail!("expected no options or --smoke"),
    };
    let root = tempfile::tempdir()?;
    let dir = root.path();
    let mut db = Journal::open(&dir.join("journal"))?;
    let inventory = Inventory::open(&dir.join("inventory"))?;
    let direct = Inventory::open(&dir.join("direct"))?;
    let empty = sizes(dir)?;
    let f = &verify_cases(CASES)?["fixture"];
    let mut inputs = Vec::with_capacity(n);
    for i in 0..n {
        let tenant = format!("shop-{i:04}");
        let order = prepare(&mut db, f, &tenant)?;
        ensure!(
            order["tenant"] == tenant && order["quantity"] == 3,
            "unexpected trial order"
        );
        inputs.push((tenant, order));
    }
    let initial = sizes(dir)?;
    let (mut claim, mut settled, mut baseline) =
        (Times::default(), Times::default(), Times::default());
    let (mut wake, mut direct_wake) = (Vec::new(), Vec::new());
    let before = cpu()?;
    let start = Instant::now();
    for (i, (tenant, order)) in inputs.iter().enumerate() {
        let due = start + INTERVAL * (i as u32);
        wait(due);
        wake.push(due.elapsed().as_micros());
        let now = START + i64::try_from(start.elapsed().as_secs())?;
        let managed = settled.measure(|| {
            let approved =
                claim.measure(|| issue(&mut db, tenant, now)?.context("claim refused"))?;
            ensure!(approved == *order, "approval binding changed");
            let receipt = inventory.deliver(&approved)?;
            db.write(tenant, now, |s| {
                ensure!(s.receipt(&mut s.get(OP)?, &receipt)?, "receipt rejected");
                Ok(())
            })?;
            Ok(receipt)
        });
        if due.elapsed() >= INTERVAL {
            settled.late += 1;
        }
        let next = due + INTERVAL / 2;
        wait(next);
        direct_wake.push(next.elapsed().as_micros());
        let control = baseline.measure(|| direct.deliver(order));
        if next.elapsed() >= INTERVAL {
            baseline.late += 1;
        }
        if let (Ok(receipt), Ok(reference)) = (&managed, &control) {
            ensure!(receipt == reference, "receipt mismatch");
        } else if i == 0 {
            managed?;
            control?;
        }
    }
    wait(start + INTERVAL * (n as u32));
    let elapsed = start.elapsed().as_secs_f64();
    let process = cpu()?.checked_sub(before).context("invalid process CPU")?;
    let final_sizes = sizes(dir)?;
    let mut verified = 0;
    for (tenant, _) in &inputs {
        let account = format!("inventory/{tenant}");
        let done=db.write(tenant,START+301,|s|{
            Ok(s.get(OP)?.status=="completed" &&
                s.balance(OP)?==json!({"claims":1,"heldMicros":0,"spentMicros":42,"settledUnits":3,"heldUnits":0}))
        })?;
        if done
            && inventory.counts(tenant, &account)? == (1, 0)
            && direct.counts(tenant, &account)? == (1, 0)
        {
            verified += 1;
        }
    }
    // A fresh preapproved operation is essential: duplicate dispatch alone
    // would fail even if revocation stopped working.
    let revoked = "shop-revoked";
    prepare(&mut db, f, revoked)?;
    db.write(revoked, START + 1, |s| {
        s.a.suspended = true;
        s.a.revision_of_grants += 1;
        Ok(())
    })?;
    drop(db);
    let mut db = Journal::open(&dir.join("journal"))?;
    let revoked_at = Instant::now();
    for _ in 0..10 {
        ensure!(
            issue(&mut db, revoked, START + 2)?.is_none(),
            "claim won after revocation"
        );
    }
    let refusal = revoked_at.elapsed().as_micros();
    db.write(revoked, START + 3, |s| {
        ensure!(
            s.get(OP)?.status == "suspended" && s.balance(OP)?["claims"] == 0,
            "revoked operation was issued"
        );
        Ok(())
    })?;
    ensure!(
        inventory.counts(revoked, "inventory/shop-revoked")? == (0, 0),
        "revoked effect"
    );
    let growth: Vec<i128> = final_sizes
        .iter()
        .zip(initial)
        .map(|(end, begin)| i128::from(*end) - i128::from(begin))
        .collect();
    let report = json!({
        "scope":"local SQLite claim and settlement, no gateway, HTTP, runner or external witness",
        "release":!cfg!(debug_assertions),"arch":std::env::consts::ARCH,"os":std::env::consts::OS,
        "sqlite":rusqlite::version(),"journalMode":"WAL","synchronous":"FULL",
        "clock":"monotonic arrivals, fixture approvals at t=100, claim policy clock advances with elapsed seconds",
        "tenants":n,"windowSeconds":elapsed,"periodMs":100,"directOffsetMs":50,
        "engine":"cel","gate":"immediate","verifiedSettlements":verified,
        "claimIncludingCommit":claim.summary(),"claimThroughSettlement":settled.summary(),
        "directInventory":baseline.summary(),
        "managedDeadlineMisses":settled.late,"directDeadlineMisses":baseline.late,
        "maxManagedStartDelayUs":wake.iter().max(),"maxDirectStartDelayUs":direct_wake.iter().max(),
        "settlementsPerSecond":verified as f64 / elapsed, "combinedProcessCpuUs":process,
        "fileOrder":["journal","inventory","directInventory"],"fileMethod":"open database + WAL + SHM",
        "emptyBytes":empty,"approvedBytes":initial,"afterBytes":final_sizes,"growthBytes":growth,
        "revocation":{"committedBeforeRestart":true,"attempts":10,"claims":0,"effects":0,"totalUs":refusal},
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    ensure!(
        verified == n && claim.errors + settled.errors + baseline.errors == 0,
        "benchmark incomplete"
    );
    Ok(())
}
