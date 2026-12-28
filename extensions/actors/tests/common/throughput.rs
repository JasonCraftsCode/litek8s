//! Open-loop gateway-to-receipt cost for independent, preapproved orders.
//! Each synthetic shop has exactly three units. Provision a new fixture
//! instead of refilling stock or resetting a previous operation or budget.
//! The listeners, authenticators, connection pools and attempt stay live.
use super::*;
use litek8s_actors::rehearsal::proposal;
#[cfg(not(target_os = "linux"))]
use std::process::Command;
use std::{collections::BTreeMap, path::Path};
use tokio::{
    sync::mpsc,
    time::{Instant, sleep_until},
};

const TENANT: &str = "shop-8";
const ACCOUNT: &str = "inventory/shop-8";
const INTERVAL: Duration = Duration::from_millis(100);
const PROVIDER: &str = "/v1alpha1/inventory/deliver";
type Pending = Arc<Mutex<BTreeMap<String, Arc<Sample>>>>;

struct Sample {
    journal: Mutex<Journal>,
    upstream: Inventory,
    control: Inventory,
    order: Value,
    request: Value,
}
impl Sample {
    fn prepare(root: &Path, f: &Value, id: &str) -> Result<Self> {
        let dir = root.join(id);
        fs::create_dir(&dir)?;
        let mut journal = Journal::open(&dir.join("journal.db"))?;
        journal.enroll(&Authority::fixture(f, Engine::Cel)?)?;
        let mut p = proposal(f)?;
        p.request_key = id.to_owned();
        let order = journal.write(TENANT, now(), |s| {
            let mut o = s.propose(id, "user/ana", p.clone(), "a")?;
            let pin = o.digest.clone();
            ensure!(
                s.decide(&mut o, "user/lee", 1, &pin, "approve", true)?,
                "review failed"
            );
            Ok(o.order())
        })?;
        let upstream = Inventory::open(&dir.join("inventory.db"))?;
        let control = Inventory::open(&dir.join("control.db"))?;
        for db in [&upstream, &control] {
            db.fence(TENANT, ACCOUNT, 1)?;
        }
        let request = json!({"attempt":"a","proposal":p,"operationId":id});
        Ok(Self {
            journal: Mutex::new(journal),
            upstream,
            control,
            order,
            request,
        })
    }

    fn verify(&self, receipt: &Value) -> Result<()> {
        let id = self.order["operationId"].as_str().context("id")?;
        for db in [&self.upstream, &self.control] {
            ensure!(
                db.counts(TENANT, ACCOUNT)? == (1, 0)
                    && db.lookup(&self.order)?.as_ref() == Some(receipt),
                "unmatched provider history"
            );
        }
        self.journal.lock().unwrap().write(TENANT, now(), |s| {
            ensure!(
                s.get(id)?.status == "completed"
                    && s.balance(id)?
                        == json!({
                "heldMicros":0,"spentMicros":42,"heldUnits":0,"settledUnits":3,"claims":1}),
                "unsettled or duplicate claim"
            );
            Ok(())
        })
    }
}

fn current(pending: &Pending, body: &Value) -> Result<Arc<Sample>> {
    let id = body["operationId"].as_str().context("operation id")?;
    pending
        .lock()
        .unwrap()
        .get(id)
        .cloned()
        .context("unprovisioned operation")
}

async fn listeners(site: &Site, bridge: &Bridge, pending: Pending) -> Result<(String, String)> {
    let addr = free_port()?;
    let tls = site.tls(
        "inventory",
        addr,
        json!([
            site.enroll("dispatch", "connector")?,
            site.enroll("reconciler", "connector")?,
            site.enroll("control", "connector")?
        ]),
    )?;
    let inventory = pending.clone();
    let url = wait_ready(
        addr,
        tokio::spawn(async move {
            api::serve(&tls, move |caller, method, path, body| {
                let sample = current(&inventory, &body)?;
                ensure!(
                    caller.tenant == TENANT
                        && caller.role == "connector"
                        && method == "POST"
                        && path == PROVIDER
                        && body == sample.order,
                    "wrong delivery"
                );
                let db = match caller.subject.as_str() {
                    "dispatch" => &sample.upstream,
                    "control" => &sample.control,
                    _ => anyhow::bail!("unexpected inventory caller"),
                };
                Ok((200, db.deliver(&body)?))
            })
            .await
        }),
    )
    .await?;
    let protected = site
        .protected(bridge, &url, move |path, body| {
            let sample = current(&pending, &body)?;
            let id = sample.order["operationId"].as_str().context("missing id")?;
            sample.journal.lock().unwrap().write(TENANT, now(), |s| {
                let mut op = s.get(id)?;
                if path == format!("{OP}/{id}/claim") {
                    ensure!(body == sample.request, "different request");
                    let p = serde_json::from_value(body["proposal"].clone())?;
                    ensure!(
                        s.claim(&mut op, &p, "a", Gate::Immediate)?,
                        "claim rejected"
                    );
                    Ok((200, json!({"issued":true,"order":op.order()})))
                } else {
                    ensure!(
                        path == format!("{OP}/{id}/receipts") && s.receipt(&mut op, &body)?,
                        "receipt rejected"
                    );
                    Ok((200, op.status()))
                }
            })
        })
        .await?;
    Ok((protected, format!("{url}{PROVIDER}")))
}

fn renew(bridge: &mut Bridge) -> Result<()> {
    let t = now();
    bridge.assignment = serde_json::from_value(Queue::observe(
        &bridge.db.lock().unwrap(),
        TENANT,
        "a",
        json!({"generation":1,"revision":bridge.assignment.revision,"observedAt":t,
            "event":{"type":"running","podUid":"p","podName":"agent-a-123","guardExpiry":t+10,
            "grantRevision":1,"access":"fullControl"}}),
        t,
    )?)?;
    Ok(())
}

fn samples(count: u32, dir: PathBuf) -> (mpsc::Receiver<(String, Sample)>, JoinHandle<Result<()>>) {
    let (tx, rx) = mpsc::channel(4);
    let job = tokio::task::spawn_blocking(move || {
        let f = &serde_json::from_str::<Value>(CASES)?["fixture"];
        for i in 0..count {
            let id = format!("load-{i}");
            let sample = Sample::prepare(&dir, f, &id)?;
            tx.blocking_send((id, sample))
                .map_err(|_| anyhow::anyhow!("load stopped"))?;
        }
        Ok(())
    });
    (rx, job)
}

async fn measured(req: reqwest::RequestBuilder) -> Result<(u64, Value)> {
    let start = Instant::now();
    let response = req.send().await?;
    let code = response.status();
    // A proxy may return a plain-text rejection. Report the status without
    // printing an untrusted body or ever replaying an ambiguous write.
    ensure!(code == 200, "unexpected HTTP {code}");
    let body: Value = response.json().await.context("invalid settlement JSON")?;
    let elapsed = u64::try_from(start.elapsed().as_micros())?;
    Ok((elapsed, body))
}

fn distribution(mut us: Vec<u64>) -> Value {
    us.sort_unstable();
    let p = |n: usize| us[(us.len() * n).div_ceil(100) - 1];
    json!({"p50":p(50),"p95":p(95),"p99":p(99),"max":us.last()})
}

// Include the separate proxy process and all load generation, preparation,
// database checks and control requests in the combined CPU measurement.
#[cfg(target_os = "linux")]
fn cpu_seconds(pid: u32) -> Result<f64> {
    // ps on musl can be BusyBox. Read the same aggregate counters directly
    // and retain clock-tick resolution for short-lived runs and idle tasks.
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let (_, remainder) = stat.rsplit_once(") ").context("invalid process stat")?;
    let mut fields = remainder.split_ascii_whitespace().skip(11);
    let user = fields.next().context("utime")?.parse::<u64>()?;
    let kernel = fields.next().context("stime")?.parse::<u64>()?;
    // SAFETY: sysconf takes only a constant selector and touches no caller memory.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    ensure!(ticks > 0, "missing kernel clock frequency");
    Ok(user.checked_add(kernel).context("CPU counter overflow")? as f64 / ticks as f64)
}

#[cfg(not(target_os = "linux"))]
fn cpu_seconds(pid: u32) -> Result<f64> {
    let out = Command::new("/bin/ps")
        .env_clear()
        .env("LC_ALL", "C")
        .args(["-p", &pid.to_string(), "-o", "time="])
        .output()?;
    ensure!(out.status.success(), "CPU counter unavailable");
    let value = std::str::from_utf8(&out.stdout)?.trim();
    value
        .split(':')
        .try_fold(0.0, |total, field| Ok(total * 60. + field.parse::<f64>()?))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn protected_write_and_direct_inventory() -> Result<()> {
    ensure!(
        cfg!(all(actors_optimized_release, not(debug_assertions))),
        "measurements require an optimized --release build"
    );
    let _guard = agentgateway::SITES.lock().await;
    let count = match std::env::var_os("ACTORS_LOAD") {
        None => 25,
        Some(v) if v == "five-minutes" => 3000,
        _ => anyhow::bail!("expected ACTORS_LOAD=five-minutes"),
    };
    let site = Site::new()?;
    let dir = site.dir.path();
    let mut bridge = Bridge::new()?;
    agentgateway::configure_signing(&site, &mut bridge)?;
    let pending = Pending::default();
    let (connector, direct) = listeners(&site, &bridge, pending.clone()).await?;
    let proxy = free_port()?;
    let signer = free_port()?;
    let stop = agentgateway::start_signer(&site, &bridge, &connector, signer).await?;
    let keys = agentgateway::listener_directory(dir)?;
    let (ingress, listener) = match std::env::var_os("ACTORS_LOAD_LISTENER") {
        None => (
            "agentgateway-1.8.1",
            agentgateway::launch(&keys, proxy, signer, false).await?,
        ),
        Some(v) if v == "direct-rust-test" => (
            "direct-rust-test",
            agentgateway::launch_direct(&keys, proxy, signer, false).await?,
        ),
        _ => anyhow::bail!("unknown comparison listener"),
    };
    let gateway = format!("https://{proxy}{OP}");
    let client = site.client("ready")?;
    let control = site.client("control")?;
    let (mut rx, prepare) = samples(count, dir.to_owned());
    let mut tasks = tokio::task::JoinSet::<Result<(u64, u64, u64)>>::new();
    let (mut costs, mut baseline_costs, mut lag) = (vec![], vec![], vec![]);
    let listener_cpu = cpu_seconds(listener.0.id())?;
    let before = cpu_seconds(std::process::id())?;
    let start = Instant::now() + INTERVAL;
    for i in 0..count {
        // Notice a failed pair promptly. Keep only measurements for completed
        // tasks instead of retaining every task allocation until minute five.
        while let Some(result) = tasks.try_join_next() {
            let (a, b, c) = result??;
            costs.push(a);
            baseline_costs.push(b);
            lag.push(c);
        }
        let Some((id, sample)) = rx.recv().await else {
            prepare.await??;
            anyhow::bail!("missing preapproved request");
        };
        let due = start + INTERVAL * i;
        let test = client
            .post(&gateway)
            .bearer_auth(&bridge.projection)
            .json(&sample.request);
        let baseline = control.post(&direct).json(&sample.order);
        let active = pending.clone();
        ensure!(
            active
                .lock()
                .unwrap()
                .insert(id.clone(), Arc::new(sample))
                .is_none(),
            "duplicate id"
        );
        sleep_until(due).await;
        if i % 20 == 0 {
            renew(&mut bridge)?;
        }
        tasks.spawn(async move {
            let lag = u64::try_from(due.elapsed().as_micros())?;
            let a = async {
                measured(test)
                    .await
                    .with_context(|| format!("protected sample {i}"))
            };
            let b = async {
                sleep_until(due + INTERVAL / 2).await;
                measured(baseline)
                    .await
                    .with_context(|| format!("control sample {i}"))
            };
            let ((governed, result), (raw, receipt)) = tokio::try_join!(a, b)?;
            let sample = active
                .lock()
                .unwrap()
                .remove(&id)
                .context("missing fixture")?;
            ensure!(
                result["operationId"] == id
                    && result["digest"] == sample.order["digest"]
                    && result["status"] == "completed",
                "not settled: {}",
                result["status"]
            );
            sample.verify(&receipt)?;
            anyhow::Ok((governed, raw, lag))
        });
    }
    prepare.await??;
    while let Some(result) = tasks.join_next().await {
        let (a, b, c) = result??;
        costs.push(a);
        baseline_costs.push(b);
        lag.push(c);
    }
    sleep_until(start + INTERVAL * count).await;
    let seconds = start.elapsed().as_secs_f64();
    let ingress_cpu = cpu_seconds(listener.0.id())? - listener_cpu;
    let cpu_seconds = cpu_seconds(std::process::id())? - before + ingress_cpu;
    stop.abort();
    ensure!(
        costs.len() == count as usize && pending.lock().unwrap().is_empty() && cpu_seconds >= 0.,
        "incomplete trial"
    );
    let report = json!({"ingress":ingress,"requests":count,"seconds":seconds,"rate":count as f64/seconds,
        "failures":0,"claims":count,"settledMicros":count*42,"settledUnits":count*3,
        "lateByOneInterval":lag.iter().filter(|&&v|v>=100_000).count(),
        "gatewayToSettlementUs":distribution(costs),"directInventoryUs":distribution(baseline_costs),
        "scheduleLagUs":distribution(lag),"combinedCpuSeconds":cpu_seconds,"ingressCpuSeconds":ingress_cpu,
        "combinedCpuUsPerPair":cpu_seconds*1e6/count as f64});
    println!("ACTORS_LOAD_RESULT {report}");
    Ok(())
}
