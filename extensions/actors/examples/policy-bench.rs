//! Native catalog microbenchmark. All inputs and expected decisions are local.
//! No external provider, coordinator, journal, network or stored credentials.
#[cfg(any(target_os = "linux", test))]
use anyhow::Context;
use anyhow::{Result, ensure};
use clap::Parser;
use litek8s_actors::{
    contract::{CASES, digest, verify_cases},
    domain::Authority,
    policy::{Catalog, CatalogSpec, Check, Engine, Evidence, Prepared, local_catalog},
    rehearsal::proposal,
};
use serde_json::{Value, json};
use std::{
    hint::black_box,
    thread,
    time::{Duration, Instant},
};

const RELOADS: usize = 30;
const ROUNDS: usize = 200;

#[derive(Parser)]
struct Args {
    /// Collect an idle memory sample every second with both catalogs resident.
    #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..=300))]
    idle_seconds: u64,
}

struct Probe {
    input: Value,
    expected: Value,
}

// Construct both outcomes from the permission contract, independently of
// either engine. A pair of equally wrong answers must fail the run.
fn probes(spec: &CatalogSpec) -> Result<Vec<Probe>> {
    let fixture = &verify_cases(CASES)?["fixture"];
    let authority = Authority::fixture(fixture, Engine::Cel)?;
    let p = proposal(fixture)?;
    ensure!(
        spec.assignments.len() == 19,
        "unexpected inventory coverage"
    );
    let mut cases = Vec::new();
    for assignment in &spec.assignments {
        let check = assignment.check;
        let kind = &assignment.subject_type;
        let id = match (kind.as_str(), check) {
            ("human", Check::MayReview) => "user/lee",
            ("human", Check::MaySponsor) => "user/pat",
            ("human", Check::MayAcceptOwnership) => "user/mira",
            ("human", _) => "user/ana",
            ("agent", _) => "agent/support",
            ("service", _) => "service/stock",
            _ => anyhow::bail!("unknown subject type"),
        };
        for allow in [true, false] {
            let (field, values, denial) = match check {
                Check::ParentWarehouseAccess => (
                    "warehouses",
                    if allow {
                        json!(["West"])
                    } else {
                        json!(["East"])
                    },
                    "missing_grant",
                ),
                Check::WarehouseRestriction => (
                    "rights",
                    if allow {
                        json!([])
                    } else {
                        json!(["prohibit"])
                    },
                    "prohibited",
                ),
                _ => (
                    "rights",
                    if allow { json!([check]) } else { json!([]) },
                    "missing_grant",
                ),
            };
            let principal = json!({"type":kind,"id":id,(field):values});
            cases.push(Probe {
                input: authority.policy_input(
                    &p,
                    "user/ana",
                    check.name(),
                    principal,
                    "policy-bench",
                ),
                expected: if allow {
                    json!({"decision":"allow","reason":"granted"})
                } else {
                    json!({"decision":"deny","reason":denial})
                },
            });
        }
    }
    Ok(cases)
}

struct Native {
    engine: Engine,
    bytes: Vec<u8>,
    catalog: Catalog,
    first_ns: u128,
}

fn load(bytes: &[u8]) -> Result<(Catalog, u128)> {
    let start = Instant::now();
    let catalog = Catalog::compile(local_catalog(black_box(bytes))?, &Default::default())?;
    Ok((catalog, start.elapsed().as_nanos()))
}

impl Native {
    fn new(engine: Engine, starter: &CatalogSpec) -> Result<Self> {
        let spec = CatalogSpec::starter(
            &starter.tenant,
            starter.revision,
            engine,
            starter.reviewers.clone(),
        );
        if engine == Engine::Cel {
            ensure!(
                digest(&spec)? == digest(starter)?,
                "starter YAML catalog changed"
            );
        }
        let bytes = serde_json::to_vec(&spec)?;
        let (catalog, first_ns) = load(&bytes)?;
        Ok(Self {
            engine,
            bytes,
            catalog,
            first_ns,
        })
    }

    fn check(&self, probe: &Probe) -> Result<u128> {
        let prepared = Prepared {
            catalog: &self.catalog,
            evidence: &Evidence::default(),
        };
        let revision = self.catalog.revision();
        let start = Instant::now();
        let record = prepared.record(black_box(&probe.input), revision, 0);
        let elapsed = start.elapsed().as_nanos();
        ensure!(
            record["result"] == probe.expected
                && record["check"] == probe.input["context"]["check"]
                && record["subject"] == probe.input["principal"]["id"]
                && record["authority"] == self.engine.authority()
                && record["format"] == self.engine.format()
                && record["mappingDigest"] == self.catalog.digest()
                && record["policyRevision"] == revision
                && record["mappingRevision"] == revision,
            "unexpected {:?} result for {}: {}",
            self.engine,
            probe.input,
            record
        );
        Ok(elapsed)
    }

    fn measure(&self, probes: &[Probe]) -> Result<Value> {
        let mut reload = Vec::new();
        for _ in 0..RELOADS {
            let (catalog, elapsed) = load(&self.bytes)?;
            ensure!(catalog.digest() == self.catalog.digest(), "catalog changed");
            reload.push(elapsed);
        }
        let mut allow = Vec::new();
        let mut deny = Vec::new();
        for _ in 0..ROUNDS {
            for probe in probes {
                let duration = self.check(probe)?;
                if probe.expected["decision"] == "allow" {
                    allow.push(duration);
                } else {
                    deny.push(duration);
                }
            }
        }
        let all = allow.iter().chain(&deny).copied().collect();
        Ok(
            json!({"authority":self.engine.authority(),"format":self.engine.format(),
            "catalogDigest":self.catalog.digest(),"revision":self.catalog.revision(),
            "compactJsonBytes":self.bytes.len(),"firstLoadNs":self.first_ns,"reloadNs":summary(reload),
            "evaluationNs":{"all":summary(all),"allow":summary(allow),"deny":summary(deny)}}),
        )
    }
}

fn summary(mut values: Vec<u128>) -> Value {
    values.sort_unstable();
    let n = values.len();
    let rank = |q: usize| values[(q * n).div_ceil(100) - 1];
    json!({"count":n,"p50":rank(50),"p95":rank(95),"p99":rank(99),"max":rank(100)})
}

#[cfg(any(target_os = "linux", test))]
fn memory_kib(data: &str, key: &str) -> Result<u128> {
    let mut rows = data.lines().filter_map(|line| line.strip_prefix(key));
    let row = rows.next().context("missing smaps_rollup metric")?;
    ensure!(rows.next().is_none(), "duplicate memory metric");
    Ok(row
        .trim()
        .strip_suffix(" kB")
        .context("unknown memory unit")?
        .parse()?)
}

#[cfg(target_os = "linux")]
fn memory() -> Result<(u128, Option<u128>)> {
    let raw = std::fs::read_to_string("/proc/self/smaps_rollup")?;
    Ok((memory_kib(&raw, "Rss:")?, Some(memory_kib(&raw, "Pss:")?)))
}

#[cfg(target_os = "macos")]
fn memory() -> Result<(u128, Option<u128>)> {
    let out = std::process::Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .env_clear()
        .output()?;
    ensure!(out.status.success(), "process sampling failed");
    Ok((std::str::from_utf8(&out.stdout)?.trim().parse()?, None))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn memory() -> Result<(u128, Option<u128>)> {
    anyhow::bail!("run this benchmark on Linux or macOS")
}

fn idle(seconds: u64) -> Result<Value> {
    let mut rss = Vec::new();
    let mut pss = Vec::new();
    let start = Instant::now();
    for second in 1..=seconds {
        thread::sleep(Duration::from_secs(second).saturating_sub(start.elapsed()));
        let (resident, proportional) = memory()?;
        ensure!(resident > 0, "empty memory sample");
        rss.push(resident);
        if let Some(value) = proportional {
            ensure!(value > 0 && value <= resident, "invalid PSS");
            pss.push(value);
        }
    }
    Ok(json!({"seconds":seconds,"rssKiB":summary(rss),
        "pssKiB":(!pss.is_empty()).then(||summary(pss))}))
}

fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(
        cfg!(all(actors_optimized_release, not(debug_assertions))),
        "measurements require an optimized --release build"
    );
    // Match the coordinator and shadow trial. Cedar checks the available
    // stack, which can be too small on the initial thread of a musl process.
    thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || run(args))?
        .join()
        .map_err(|_| anyhow::anyhow!("policy measurement interrupted"))?
}

fn run(args: Args) -> Result<()> {
    let starter = local_catalog(include_bytes!("../policies/starter.json"))?;
    let probes = probes(&starter)?;
    let cel = Native::new(Engine::Cel, &starter)?;
    let cedar = Native::new(Engine::Cedar, &starter)?;
    for native in [&cel, &cedar] {
        for probe in &probes {
            native.check(probe)?;
        }
    }
    let both = idle(args.idle_seconds)?;
    let measurements = [cel.measure(&probes)?, cedar.measure(&probes)?];
    let report = json!({"benchmark":"native-inventory-v1","os":std::env::consts::OS,
        "arch":std::env::consts::ARCH,"profile":"release","assignments":starter.assignments.len(),
        "warmupPerCatalog":probes.len(),"rounds":ROUNDS,"bothLoadedIdle":both,"catalogs":measurements});
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_catalog_has_both_outcomes_for_every_assignment() -> Result<()> {
        let spec = local_catalog(include_bytes!("../policies/starter.json"))?;
        let mut cases = probes(&spec)?;
        ensure!(cases.len() == 38);
        for engine in [Engine::Cel, Engine::Cedar] {
            let catalog = Native::new(engine, &spec)?;
            for pair in cases.chunks_exact(2) {
                assert_eq!(pair[0].expected["decision"], "allow");
                assert_eq!(pair[1].expected["decision"], "deny");
                catalog.check(&pair[0])?;
                catalog.check(&pair[1])?;
            }
            cases[0].input["context"]["tenant"] = json!("other");
            assert!(catalog.check(&cases[0]).is_err());
            cases[0].input["context"]["tenant"] = json!(spec.tenant);
            let mut wrong = Probe {
                input: cases[0].input.clone(),
                expected: cases[1].expected.clone(),
            };
            assert!(catalog.check(&wrong).is_err());
            wrong.input["principal"]["warehouses"] = Value::Null;
            assert!(
                catalog.check(&wrong).is_err(),
                "unavailable cannot count as denial"
            );
        }
        Ok(())
    }

    #[test]
    fn nearest_rank_and_linux_pss_require_real_samples() -> Result<()> {
        assert_eq!(summary((1..=20).rev().collect())["p95"], 19);
        assert_eq!(
            memory_kib("Rss: 120 kB\nPss:    80 kB\nPss_Anon: 40 kB", "Pss:")?,
            80
        );
        for bad in [
            "Rss: 50 kB",
            "Pss: 3 MB",
            "Pss: 1 kB\nPss: 2 kB",
            "Pss: <missing> kB",
        ] {
            assert!(memory_kib(bad, "Pss:").is_err());
        }
        Ok(())
    }
}
