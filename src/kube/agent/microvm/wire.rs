use std::net::Ipv4Addr;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::kube::agent::crun::spec::ImageConfig;
use crate::kube::agent::runtime::{ContainerInfo, ContainerSpec, LogOptions, RuntimeContainer, SandboxInfo, SandboxSpec};

pub(super) const VERSION: u32 = 2;
pub(super) const MAX_CONTROL_FRAME: usize = 4 * 1024 * 1024;
pub(super) const STREAM: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Network {
    pub iface: String,
    pub address: Ipv4Addr,
    pub prefix_len: u8,
    pub gateway: Ipv4Addr,
    pub mtu: u32,
    /// Leave the uplink in the guest root namespace and attach one VEPA macvlan per Pod.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Request {
    pub version: u32,
    // Every operation opens a new vsock connection. The previous Hello
    // cannot guarantee that this connection still reaches the same boot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_boot_id: Option<String>,
    #[serde(flatten)]
    pub operation: Operation,
}

impl Request {
    pub(super) fn check_boot(&self, boot_id: &str) -> Result<()> {
        match self.expected_boot_id.as_deref() {
            Some(expected) if !expected.is_empty() && expected == boot_id => Ok(()),
            None if matches!(self.operation, Operation::Hello | Operation::GuestStats) => Ok(()),
            _ => bail!("microVM request does not match the current guest boot"),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Operation {
    Hello,
    GuestStats,
    TrainingProfile { boot_id: String },
    RunSandbox {
        id: String,
        spec: Box<SandboxSpec>,
        network: Network,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pool: Option<super::pool::WorkloadPool>,
    },
    RunContainer { sandbox: String, id: String, spec: Box<ContainerSpec>, image: ImageConfig, image_id: String, #[serde(default)] policy: Option<[u64; 4]> },
    Inventory,
    WatchExits,
    Inspect { id: String },
    Stop { id: String, grace_millis: u64 },
    Remove { id: String },
    Stats { id: String },
    Logs { id: String, options: LogOptions },
    Exec { id: String, command: Vec<String>, tty: bool, stdin: bool },
    ExecResult { id: String },
    ResizeExec { id: String, width: u16, height: u16 },
    Forward { sandbox: String, port: u16 },
}

impl Operation {
    /// Keep command arguments, credentials and Pod data out of transport errors.
    #[cfg(any(target_os = "linux", test))]
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Hello => "hello",
            Self::GuestStats => "guest_stats",
            Self::TrainingProfile { .. } => "training_profile",
            Self::RunSandbox { .. } => "run_sandbox",
            Self::RunContainer { .. } => "run_container",
            Self::Inventory => "inventory",
            Self::WatchExits => "watch_exits",
            Self::Inspect { .. } => "inspect",
            Self::Stop { .. } => "stop",
            Self::Remove { .. } => "remove",
            Self::Stats { .. } => "stats",
            Self::Logs { .. } => "logs",
            Self::Exec { .. } => "exec",
            Self::ExecResult { .. } => "exec_result",
            Self::ResizeExec { .. } => "resize_exec",
            Self::Forward { .. } => "forward",
        }
    }

    pub(super) fn is_streaming(&self) -> bool {
        matches!(self, Self::TrainingProfile { .. } | Self::WatchExits | Self::Logs { .. } | Self::Exec { .. } | Self::Forward { .. })
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum Reply {
    Ready { version: u32, boot_id: String, release: String },
    #[cfg(any(target_os = "linux", test))]
    GuestStats { #[serde(flatten)] memory: super::training::GuestMemory },
    UnsupportedVersion { version: u32 },
    Sandbox { sandbox: SandboxInfo },
    Container { id: String },
    Inventory { containers: Vec<RuntimeContainer> },
    Inspection { info: Option<ContainerInfo> },
    Stats { values: Option<(u64, u64)> },
    ExecResult { code: Option<i64> },
    Stream { id: String },
    Ok,
    Error { message: String },
}

impl Reply {
    pub(super) fn check(self) -> Result<Self> {
        match self {
            Self::Error { message } => bail!("microVM guest: {message}"),
            Self::UnsupportedVersion { version } => bail!("microVM guest protocol {version}, expected {VERSION}"),
            reply => Ok(reply),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microvm_guest_fences_lifecycle_and_stream_requests_by_boot() -> Result<()> {
        for operation in [Operation::Inventory, Operation::WatchExits,
            Operation::Remove { id: "sandbox".into() }, Operation::Forward { sandbox: "sandbox".into(), port: 80 }] {
            let mut request = Request { version: VERSION, expected_boot_id: None, operation };
            assert!(request.check_boot("boot").is_err());
            request.expected_boot_id = Some("boot".into());
            let request: Request = serde_json::from_slice(&serde_json::to_vec(&request)?)?;
            assert!(request.check_boot("replacement").is_err());
            request.check_boot("boot")?;
        }
        for operation in [Operation::Hello, Operation::GuestStats] {
            Request { version: VERSION, expected_boot_id: None, operation }.check_boot("boot")?;
        }
        Ok(())
    }

    #[test]
    fn operation_name_excludes_request_data() {
        let op = Operation::Exec {
            id: "private-id".into(), command: vec!["private-argument".into()], tty: false, stdin: false,
        };
        assert_eq!(op.name(), "exec");
        assert_eq!(serde_json::to_value(&op).unwrap()["type"], op.name());
    }
}
