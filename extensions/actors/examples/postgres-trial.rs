//! Driven only by tests/site/postgres_trial.py against its disposable cluster.
use anyhow::{Context, Result, bail, ensure};
use litek8s_actors::{
    contract::{CASES, verify_cases},
    domain::Authority,
    policy::Engine,
    rehearsal::proposal,
    store::{Gate, Journal, Site, postgres::Config},
};
use std::{
    io::{self, Write},
    sync::Barrier,
    thread,
};
fn attempt(s: &Site<'_>, id: &str) -> Result<bool> {
    let mut op = s.get(id)?;
    let p = op.proposal.clone();
    s.claim(&mut op, &p, "job", Gate::Immediate)
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let [_, file, cmd, tenant] = args.as_slice() else {
        bail!("need config, command, tenant")
    };
    let pg: Config = serde_json::from_slice(&std::fs::read(file)?)?;
    let mut db = Journal::open_postgres(&pg)?;
    match cmd.as_str() {
        "new" => {
            let f = &verify_cases(CASES)?["fixture"];
            let mut a = Authority::fixture(f, Engine::Cel)?;
            a.tenant = tenant.to_owned();
            a.account = format!("inventory/{tenant}");
            a.units = 6;
            Journal::provision_postgres(&pg, &a)?;
        }
        "prepare" => db.write(tenant, 100, |s| {
            let f = &verify_cases(CASES)?["fixture"];
            for id in ["first", "second"] {
                let mut p = proposal(f)?;
                p.request_key = id.into();
                let mut op = s.propose(id, "user/ana", p, "job")?;
                let digest = op.digest.clone();
                ensure!(
                    s.decide(&mut op, "user/lee", 1, &digest, "approve", true)?,
                    "approval failed"
                );
            }
            Ok(())
        })?,
        "same" | "different" => {
            let mut other = Journal::open_postgres(&pg)?;
            let barrier = Barrier::new(2);
            let race = |j: &mut Journal, id: &str| {
                j.write(tenant, 100, |s| {
                    let win = attempt(s, id);
                    barrier.wait();
                    win
                })
            };
            let (a, b) = thread::scope(|scope| {
                let one = scope.spawn(|| race(&mut db, "first"));
                let two = race(&mut other, if cmd == "same" { "first" } else { "second" });
                (one.join().expect("writer"), two)
            });
            let (ok, error) = if a.is_ok() { (a, b) } else { (b, a) };
            ensure!(
                ok? && error.unwrap_err().to_string().contains("writer fenced"),
                "concurrent issue"
            );
        }
        "issue" => db.write(tenant, 100, |s| {
            ensure!(attempt(s, "first")?, "expected first issue");
            Ok(())
        })?,
        "pause" => db.write(tenant, 100, |s| {
            ensure!(attempt(s, "first")?, "not eligible before cutover");
            println!("prepared");
            io::stdout().flush()?;
            let mut reply = String::new();
            io::stdin().read_line(&mut reply)?;
            ensure!(reply.trim() == "publish", "trial interrupted");
            Ok(())
        })?,
        "revoke" => db.write(tenant, 100, |s| {
            s.a.suspended = true;
            Ok(())
        })?,
        "one" | "zero" => db.write(tenant, 100, |s| {
            let mut claims = 0;
            let mut held = 0;
            for id in ["first", "second"] {
                ensure!(!attempt(s, id)?, "second issue or revived authorization");
                let b = s.balance(id)?;
                claims += b["claims"].as_u64().context("claims")?;
                held += b["heldMicros"].as_u64().context("held")?;
            }
            let expected = u64::from(cmd == "one");
            ensure!(
                claims == expected && held == 100 * expected,
                "lost claim or duplicate hold"
            );
            Ok(())
        })?,
        _ => bail!("unknown test case"),
    }
    Ok(())
}
