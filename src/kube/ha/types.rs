//! The Raft type configuration of the replicated object store.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kube::store::{Mutation, StoreError};

/// Members at this generation apply `Mutation.guard`. An older member
/// ignores that field and can commit a different object at the same index.
pub const MUTATION_GUARD: u32 = 1;

/// A member of the control plane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerNode {
    /// Its name (the hostname or `--node-name`), for `litek8s server list`.
    pub name: String,
    /// `host:port` of its API: forwarded requests go there.
    pub addr: String,
    /// `host:port` of its Raft listener (default: the API port + 1).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub raft: String,
    /// [`MUTATION_GUARD`] on a process that applies guarded mutations.
    /// Absent on a member started by an older binary.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub mutation: u32,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// True when every member that will apply the log understands guards.
/// An empty membership does not: there is nobody to agree with.
pub fn every_member_applies_guards<'a>(nodes: impl IntoIterator<Item = &'a ServerNode>) -> bool {
    let mut saw = false;
    for node in nodes {
        saw = true;
        if node.mutation < MUTATION_GUARD {
            return false;
        }
    }
    saw
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_old_member_disables_replicated_guards() {
        let current = ServerNode { name: "a".into(), mutation: MUTATION_GUARD, ..ServerNode::default() };
        let upgraded = ServerNode { name: "b".into(), mutation: MUTATION_GUARD, ..ServerNode::default() };
        assert!(every_member_applies_guards([&current, &upgraded]));
        let old = ServerNode { name: "c".into(), ..ServerNode::default() };
        assert!(!every_member_applies_guards([&current, &old]));
        assert!(!every_member_applies_guards(std::iter::empty()));
        let decoded: ServerNode = serde_json::from_str(r#"{"name":"c","addr":"10.0.0.3:6443"}"#).unwrap();
        assert_eq!(decoded.mutation, 0);
    }
}

impl ServerNode {
    pub fn raft_addr(&self) -> String {
        if !self.raft.is_empty() {
            return self.raft.clone();
        }
        match self.addr.rsplit_once(':').and_then(|(h, p)| Some((h, p.parse::<u16>().ok()?))) {
            Some((host, port)) => format!("{host}:{}", port.wrapping_add(1)),
            None => self.addr.clone(),
        }
    }
}

/// One log entry's payload: a store mutation, tagged so a retried
/// proposal is applied once.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Command {
    /// The proposing process (random per start).
    pub session: u64,
    pub seq: u64,
    /// Every seq of this session below this one has been answered: the
    /// state machine forgets their outcomes.
    pub acked: u64,
    pub mutation: Mutation,
}

/// What applying an entry gave: `None` for blank and membership entries.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Applied(pub Option<Result<Value, StoreError>>);

openraft::declare_raft_types!(
    pub TypeConfig:
        D            = Command,
        R            = Applied,
        NodeId       = u64,
        Node         = ServerNode,
        Entry        = openraft::Entry<TypeConfig>,
        SnapshotData = tokio::fs::File,
        Responder    = openraft::impls::OneshotResponder<TypeConfig>,
        AsyncRuntime = openraft::TokioRuntime,
);
