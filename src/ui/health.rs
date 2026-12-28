/// How a pod, container or object is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Health {
    #[default]
    Ok,
    /// On its way (pending, rolling out, not all ready).
    Warn,
    Bad,
    /// Done or idle (Completed, Succeeded, exited 0): fine, but not lively.
    Done,
}

impl Health {
    pub fn glyph(self) -> &'static str {
        match self {
            Health::Ok => "●",
            Health::Warn => "◐",
            Health::Bad => "✕",
            Health::Done => "○",
        }
    }

    /// A pod's STATUS as kubectl prints it.
    pub fn of_pod(status: &str, ready: &str) -> Health {
        match status {
            "Completed" | "Succeeded" => Health::Done,
            "Running" => match ready.split_once('/').and_then(|(a, b)| Some((a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?))) {
                Some((a, b)) if a < b => Health::Warn,
                _ => Health::Ok,
            },
            "Pending" | "ContainerCreating" | "PodInitializing" | "Terminating" | "" => Health::Warn,
            s if s.starts_with("Init:") && !s.contains("Err") && !s.contains("Crash") => Health::Warn,
            _ => Health::Bad,
        }
    }

    /// A Docker container's state (`running`, `exited`, …) and status
    /// (`Exited (1) 2 minutes ago`).
    pub fn of_container(state: &str, status: &str) -> Health {
        match state {
            "running" => {
                if status.contains("unhealthy") {
                    Health::Bad
                } else if status.contains("health: starting") {
                    Health::Warn
                } else {
                    Health::Ok
                }
            }
            "restarting" | "created" | "paused" | "removing" => Health::Warn,
            "dead" => Health::Bad,
            "exited" if status.contains("Exited (0)") || status.is_empty() => Health::Done,
            "exited" => Health::Bad,
            _ => Health::Done,
        }
    }
}
