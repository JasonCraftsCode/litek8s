//! Host samples from the isolated ingress process. A short pass through the
//! synthetic write path cannot establish capacity or whole-site idle PSS.
use super::*;

pub(super) struct Sample {
    rss_kib: u64,
    pss_kib: Option<u64>,
    cpu_centis: u64,
}

#[cfg(target_os = "linux")]
pub(super) fn sample(pid: u32) -> Result<Sample> {
    let read_kib = |file: &str, prefix: &str| -> Result<u64> {
        let text = fs::read_to_string(format!("/proc/{pid}/{file}"))?;
        let row = text
            .lines()
            .find_map(|l| l.strip_prefix(prefix))
            .context("missing listener memory counter")?;
        ensure!(row.ends_with(" kB"), "unknown memory unit");
        Ok(row
            .split_whitespace()
            .next()
            .context("missing counter")?
            .parse()?)
    };
    // Linux ps time drops subsecond usage. The process stat file includes
    // all worker threads. Convert clock ticks using the host's own value.
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let mut fields = stat
        .rsplit_once(") ")
        .context("missing stat fields")?
        .1
        .split_whitespace()
        .skip(11);
    let user: u64 = fields.next().context("missing utime")?.parse()?;
    let kernel: u64 = fields.next().context("missing stime")?.parse()?;
    let output = Command::new("/usr/bin/getconf")
        .arg("CLK_TCK")
        .env_clear()
        .output()?;
    let hz: u64 = std::str::from_utf8(&output.stdout)?.trim().parse()?;
    ensure!(output.status.success() && hz > 0, "missing clock tick rate");
    Ok(Sample {
        rss_kib: read_kib("status", "VmRSS:")?,
        pss_kib: Some(read_kib("smaps_rollup", "Pss:")?),
        cpu_centis: (user + kernel) * 100 / hz,
    })
}

#[cfg(not(target_os = "linux"))]
pub(super) fn sample(pid: u32) -> Result<Sample> {
    let output = Command::new("/bin/ps")
        .env_clear()
        .env("LC_ALL", "C")
        .args(["-o", "rss=", "-o", "time=", "-p", &pid.to_string()])
        .output()?;
    ensure!(output.status.success(), "listener sampling failed");
    let text = std::str::from_utf8(&output.stdout)?;
    let mut fields = text.split_whitespace();
    let rss_kib = fields.next().context("missing RSS")?.parse()?;
    let time = fields.next().context("missing CPU duration")?;
    let mut parts = time.rsplit(':');
    let seconds: f64 = parts.next().context("missing seconds")?.parse()?;
    let min: u64 = parts.next().context("missing minutes")?.parse()?;
    let hours: u64 = parts.next().unwrap_or("0").parse()?;
    ensure!(
        rss_kib > 0 && seconds.is_finite() && fields.next().is_none(),
        "invalid sample"
    );
    Ok(Sample {
        rss_kib,
        pss_kib: None,
        cpu_centis: (hours * 3600 + min * 60) * 100 + (seconds * 100.).round() as u64,
    })
}

pub(super) fn record(
    mode: Mode,
    before: Sample,
    after: Sample,
    times: [Duration; 4],
) -> Result<Value> {
    let mode = match mode {
        Mode::Direct => "direct-rust-test",
        Mode::Agentgateway => "agentgateway-1.8.1",
    };
    let [startup, readiness, pending, settled] = times.map(|d| d.as_micros());
    Ok(
        json!({"mode":mode,"startupMicros":startup,"readinessMicros":readiness,
        "pendingHttpMicros":pending,"settledMcpMicros":settled,
        "beforeRssKiB":before.rss_kib,"afterRssKiB":after.rss_kib,
        "beforePssKiB":before.pss_kib,"afterPssKiB":after.pss_kib,
        "cpuCentiseconds":after.cpu_centis.checked_sub(before.cpu_centis).context("CPU counter regressed")?,
        "claims":1,"settledUnits":3,"spentMicros":42}),
    )
}

pub(super) fn report(records: Vec<Value>) -> Result<Value> {
    let mut medians = json!({});
    for mode in ["agentgateway-1.8.1", "direct-rust-test"] {
        let runs = records
            .iter()
            .filter(|r| r["mode"] == mode)
            .collect::<Vec<_>>();
        ensure!(runs.len() == 3, "three complete trials required");
        for field in [
            "startupMicros",
            "readinessMicros",
            "pendingHttpMicros",
            "settledMcpMicros",
            "beforeRssKiB",
            "afterRssKiB",
            "beforePssKiB",
            "afterPssKiB",
            "cpuCentiseconds",
        ] {
            let mut values = runs
                .iter()
                .filter_map(|v| v[field].as_u64())
                .collect::<Vec<_>>();
            ensure!(
                values.len() == 3
                    || (!cfg!(target_os = "linux") && field.contains("Pss") && values.is_empty()),
                "missing measurement"
            );
            values.sort_unstable();
            medians[mode][field] = json!(values.get(1));
        }
    }
    Ok(
        json!({"os":std::env::consts::OS,"arch":std::env::consts::ARCH,
        "debugAssertions":cfg!(debug_assertions),"profile":"isolated-ingress-smoke",
        "scope":"listener-child","siteQualified":false,"withdrawalChecks":2,
        "medians":medians,"trials":records}),
    )
}
