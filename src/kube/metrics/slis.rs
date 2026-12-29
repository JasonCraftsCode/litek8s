//! Health probe observations for the separate Kubernetes SLI registry.
use std::{fmt::Write, sync::Mutex, time::SystemTime};

#[derive(Default)]
struct Probe {
    last: bool,
    success: u64,
    error: u64,
}

pub(super) struct Health {
    start: f64,
    // Only the fixed probe names below can create a series.
    checks: Mutex<[Probe; 4]>,
}

impl Default for Health {
    fn default() -> Self {
        let start = process_start().unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64()
        });
        Self {
            start,
            checks: Default::default(),
        }
    }
}

fn process_start() -> Option<f64> {
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
        // Field 22 is measured in ticks since boot. The command in field 2
        // can contain spaces and parentheses.
        let ticks = stat
            .rsplit_once(')')?
            .1
            .split_whitespace()
            .nth(19)?
            .parse::<u64>()
            .ok()?;
        let system = std::fs::read_to_string("/proc/stat").ok()?;
        let boot = system
            .lines()
            .find_map(|line| line.strip_prefix("btime "))?
            .parse::<u64>()
            .ok()?;
        // SAFETY: sysconf takes a constant and no pointers.
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        (hz > 0).then(|| boot as f64 + ticks as f64 / hz as f64)
    }
    #[cfg(not(target_os = "linux"))]
    None
}

const CHECKS: [(&str, &str); 4] = [
    ("ping", "healthz"),
    ("ping", "livez"),
    ("leader", "readyz"),
    ("storage", "readyz"),
];

impl super::Metrics {
    pub(crate) fn observe_health(&self, name: &str, kind: &str, success: bool) {
        let Some(index) = CHECKS.iter().position(|check| *check == (name, kind)) else {
            return;
        };
        let check = &mut self.health.checks.lock().unwrap()[index];
        check.last = success;
        let count = if success {
            &mut check.success
        } else {
            &mut check.error
        };
        *count = count.saturating_add(1);
    }

    pub(crate) fn render_slis(&self) -> String {
        let mut out = format!(
            "# TYPE process_start_time_seconds gauge\nprocess_start_time_seconds {}\n",
            self.health.start
        );
        let checks = self.health.checks.lock().unwrap();
        out.push_str("# TYPE kubernetes_healthcheck gauge\n");
        for ((name, kind), check) in CHECKS.iter().zip(checks.iter()) {
            if check.success != 0 || check.error != 0 {
                writeln!(
                    out,
                    "kubernetes_healthcheck{{name=\"{name}\",type=\"{kind}\"}} {}",
                    u8::from(check.last)
                )
                .unwrap();
            }
        }
        out.push_str("# TYPE kubernetes_healthchecks_total counter\n");
        for ((name, kind), check) in CHECKS.iter().zip(checks.iter()) {
            for (status, count) in [("success", check.success), ("error", check.error)] {
                if count > 0 {
                    writeln!(out, "kubernetes_healthchecks_total{{name=\"{name}\",type=\"{kind}\",status=\"{status}\"}} {count}").unwrap();
                }
            }
        }
        out
    }
}
