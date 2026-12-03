//! Local-policy TCP NodePorts reached from the bundled Pod bridge.
//!
//! Recognize the Pod before masquerade, while retaining the original
//! destination for the INPUT NetworkPolicy hook and the TCP reply.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::net::Ipv4Addr;

use super::super::crun::net::BRIDGE;
use super::kernel::RuleUpdate;

pub(super) const CHAIN: &str = "LITEK8S-PEER-NODEPORTS";
const MARK: &str = "0x40000000/0x40000000";
#[cfg(target_os = "linux")]
const TABLE: &str = "19531";
#[cfg(target_os = "linux")]
const RULE: &[&str] = &["iif", BRIDGE, "fwmark", MARK, "lookup", TABLE, "priority", "31990"];

pub(super) fn rules(cidr: &str, destinations: &BTreeSet<Ipv4Addr>, bound: &BTreeSet<u16>) -> String {
    let mut rules = format!("*mangle\n:{CHAIN} - [0:0]\n");
    for ip in destinations {
        for port in bound {
            let _ = writeln!(
                rules, "-A {CHAIN} -i {BRIDGE} -s {cidr} -d {ip}/32 -p tcp -m tcp --dport {port} -j TPROXY --tproxy-mark {MARK} --on-port {port}"
            );
        }
    }
    rules.push_str("COMMIT\n");
    rules
}

#[cfg(target_os = "linux")]
pub(super) fn enable(socket: &socket2::Socket) -> bool {
    use std::os::fd::AsRawFd;
    let on: libc::c_int = 1;
    // SAFETY: the socket and the integer option point to live objects.
    let result = unsafe {
        libc::setsockopt(socket.as_raw_fd(), libc::SOL_IP, libc::IP_TRANSPARENT, (&on as *const libc::c_int).cast(), size_of_val(&on) as libc::socklen_t)
    };
    if result < 0 {
        eprintln!("node-agent: cannot enable transparent peer NodePort listener: {}", std::io::Error::last_os_error());
    }
    result == 0
}

#[cfg(target_os = "linux")]
pub(in crate::kube::agent) async fn apply(update: RuleUpdate<'_>) -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use tokio::process::Command;

    let routed = update.rules.contains(" -j TPROXY ");
    let inspect = Command::new("iptables-save").args(["-t", "mangle"]).output().await?;
    ensure!(inspect.status.success(), "failed to inspect the mangle table");
    let installed = String::from_utf8_lossy(&inspect.stdout);
    let chain_present = installed.lines().any(|line| line.starts_with(&format!(":{CHAIN} ")));
    if !routed && !chain_present {
        return Ok(());
    }
    if routed {
        // A separate table limits this local route to packets marked on the
        // Pod bridge. Check for foreign routes before installing the rule.
        let table = Command::new("ip").args(["-j", "-4", "route", "show", "table", TABLE]).output().await?;
        let entries: Vec<serde_json::Value> = if table.status.success() {
            serde_json::from_slice(&table.stdout).context("decode peer NodePort route table")?
        } else {
            ensure!(
                String::from_utf8_lossy(&table.stderr).contains("FIB table does not exist"),
                "failed to read peer NodePort route table"
            );
            Vec::new()
        };
        match entries.as_slice() {
            [] => {
                let output = Command::new("ip").args(["-4", "route", "add", "local", "default", "dev", "lo", "table", TABLE]).output().await?;
                ensure!(output.status.success(), "failed to install peer NodePort route: {}", String::from_utf8_lossy(&output.stderr));
            }
            [entry] if entry["type"] == "local" && entry["dst"] == "default" && entry["dev"] == "lo" => {}
            _ => anyhow::bail!("route table {TABLE} is reserved for peer NodePorts"),
        }
        let present = Command::new("ip").args(["-4", "rule", "show"]).args(RULE).output().await?;
        ensure!(present.status.success(), "failed to read peer NodePort policy routing");
        if present.stdout.is_empty() {
            let status = Command::new("ip").args(["-4", "rule", "add"]).args(RULE).status().await?;
            ensure!(status.success(), "failed to set up peer NodePort policy routing");
        }
        let setup = format!(
            "iptables -w -t mangle -N {CHAIN} 2>/dev/null; \
             iptables -w -t mangle -C PREROUTING -i {BRIDGE} -j {CHAIN} 2>/dev/null || \
             iptables -w -t mangle -I PREROUTING 1 -i {BRIDGE} -j {CHAIN}"
        );
        let status = Command::new("sh").arg("-c").arg(setup).status().await?;
        ensure!(status.success(), "failed to set up the peer NodePort chain");
    }
    super::super::runtime::restore_rules(&update.restore_input(&installed)).await
}

#[cfg(not(target_os = "linux"))]
pub(in crate::kube::agent) async fn apply(_update: RuleUpdate<'_>) -> anyhow::Result<()> {
    anyhow::bail!("transparent peer NodePorts require Linux")
}

#[cfg(target_os = "linux")]
pub(crate) fn cleanup() {
    use std::process::Command;
    let deleted = Command::new("ip").args(["-4", "rule", "del"]).args(RULE).output();
    if deleted.is_ok_and(|result| result.status.success()) {
        let _ = Command::new("ip").args(["-4", "route", "del", "local", "default", "dev", "lo", "table", TABLE]).output();
    }
}
