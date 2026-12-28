//! An unmarked Service stream can update known ports while the kernel
//! still contains rules from an earlier agent process.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::fmt::Write as _;

use super::{CHAIN, LOCAL_EXTERNAL_CHAIN, LOCAL_LB_CHAIN};

#[derive(PartialEq, Eq, Hash)]
struct PortMatch {
    chain: String,
    destination: String,
    protocol: String,
    port: u16,
}

fn field<'a>(rule: &'a str, flag: &str) -> &'a str {
    let mut words = rule.split_ascii_whitespace();
    words
        .find(|word| *word == flag)
        .and_then(|_| words.next())
        .unwrap_or_default()
}

fn port_match(rule: &str) -> Option<PortMatch> {
    let chain = rule.strip_prefix("-A ")?.split_ascii_whitespace().next()?;
    if !matches!(
        chain,
        CHAIN | LOCAL_EXTERNAL_CHAIN | LOCAL_LB_CHAIN | super::transparent::CHAIN
    ) {
        return None;
    }
    let port = field(rule, "--dport").parse().ok()?;
    let destination = field(rule, "-d");
    Some(PortMatch {
        chain: chain.to_string(),
        destination: destination
            .strip_suffix("/32")
            .unwrap_or(destination)
            .to_string(),
        protocol: field(rule, "-p").to_string(),
        port,
    })
}

// Global jumps and Pod source exemptions can still be needed by retained
// Services. Ensure the current ones exist and leave their removal to a snapshot.
fn shared_match(rule: &str) -> Option<&str> {
    match (rule.split_ascii_whitespace().nth(1)?, field(rule, "-j")) {
        (CHAIN, LOCAL_EXTERNAL_CHAIN) => Some(LOCAL_EXTERNAL_CHAIN),
        (LOCAL_EXTERNAL_CHAIN, "RETURN") => {
            let source = field(rule, "-s");
            Some(source.strip_suffix("/32").unwrap_or(source))
        }
        _ => None,
    }
}

fn table<'a>(rules: &'a str, name: &str) -> impl Iterator<Item = &'a str> {
    rules
        .lines()
        .skip_while(move |line| line.strip_prefix('*') != Some(name))
        .skip(1)
        .take_while(|line| *line != "COMMIT")
}

/// A Service proxy reconciliation. Chain declarations in a full snapshot
/// replace those chains. Legacy updates edit matching ports in place.
#[derive(Clone, Copy)]
pub struct RuleUpdate<'a> {
    pub rules: &'a str,
    // Include the last installed rules and any attempted rules after a
    // failure. iptables-restore can commit one table before another fails.
    previous: Option<&'a HashSet<PortMatch>>,
    claimed_node_ports: &'a BTreeSet<u16>,
}

impl RuleUpdate<'_> {
    pub fn needs_installed_rules(&self) -> bool {
        self.previous.is_some()
    }

    pub fn restore_input(&self, installed: &str) -> Cow<'_, str> {
        let Some(previous) = self.previous else {
            return Cow::Borrowed(self.rules);
        };
        let ports: HashSet<_> = self.rules.lines().filter_map(port_match).collect();
        let mut out = String::new();
        for name in self.rules.lines().filter_map(|line| line.strip_prefix('*')) {
            let _ = writeln!(out, "*{name}");
            let installed: Vec<_> = table(installed, name)
                .filter(|line| line.starts_with("-A "))
                .collect();
            for rule in &installed {
                if port_match(rule).is_some_and(|port| {
                    ports.contains(&port) || previous.contains(&port)
                        || (port.chain != CHAIN && port.protocol == "tcp" && self.claimed_node_ports.contains(&port.port))
                }) {
                    let _ = writeln!(out, "-D {}", &rule[3..]);
                }
            }
            let shared: HashSet<_> = installed
                .iter()
                .filter_map(|rule| shared_match(rule))
                .collect();
            let wanted: Vec<_> = table(self.rules, name)
                .filter(|line| line.starts_with("-A "))
                .collect();
            let cluster_rule = |rule: &str| {
                rule.split_ascii_whitespace().nth(1) == Some(CHAIN) && shared_match(rule).is_none()
            };
            // ClusterIP DNAT (including the API redirect) precedes the
            // shared jump to external Service ports.
            for rule in wanted.iter().rev().filter(|rule| cluster_rule(rule)) {
                let _ = writeln!(out, "-I {}", &rule[3..]);
            }
            for rule in wanted.into_iter().filter(|rule| !cluster_rule(rule)) {
                match shared_match(rule) {
                    Some(key) if shared.contains(key) => {}
                    // Exemptions must precede the retained external DNAT rules.
                    Some(key) if key != LOCAL_EXTERNAL_CHAIN => {
                        let _ = writeln!(out, "-I {}", &rule[3..]);
                    }
                    _ => {
                        let _ = writeln!(out, "{rule}");
                    }
                }
            }
            out.push_str("COMMIT\n");
        }
        Cow::Owned(out)
    }
}

#[derive(Default)]
pub(super) struct RuleSync {
    applied: Option<(String, bool, BTreeSet<u16>)>,
    previous: HashSet<PortMatch>,
}

impl RuleSync {
    pub(super) fn update<'a>(
        &'a self,
        rules: &'a str,
        authoritative: bool,
        claimed_node_ports: &'a BTreeSet<u16>,
    ) -> Option<RuleUpdate<'a>> {
        if self
            .applied
            .as_ref()
            .is_some_and(|(old, full, claims)| old == rules && *full == authoritative && claims == claimed_node_ports)
        {
            return None;
        }
        Some(RuleUpdate {
            rules,
            previous: (!authoritative).then_some(&self.previous),
            claimed_node_ports,
        })
    }

    pub(super) fn finish(&mut self, rules: String, authoritative: bool, claimed_node_ports: &BTreeSet<u16>, applied: bool) {
        if applied {
            self.previous.clear();
        }
        if !authoritative {
            self.previous.extend(rules.lines().filter_map(port_match));
        }
        // A failed update can commit some tables. Reapply even if the
        // desired state returns to its last successful value.
        self.applied = applied.then(|| (rules, authoritative, claimed_node_ports.clone()));
    }
}
