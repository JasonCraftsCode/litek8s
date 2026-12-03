//! The Raft type configuration of the replicated object store.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kube::store::{Mutation, StoreError};

/// Generation for `Mutation::precondition` and `Mutation::absent`. Other
/// mutation formats must declare the generation their own apply logic needs.
pub(super) const EVENT_GUARD_GENERATION: u32 = 1;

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
    /// This member applies `Mutation::precondition` and `Mutation::absent`.
    /// Baseline `9957e58` leaves the flag unset and ignores both fields.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enforces_precondition: bool,
}

/// True when every member has published that it enforces two-object mutation
/// guards. An empty membership is not proof.
pub fn members_enforce_mutation_guards(nodes: &[ServerNode]) -> bool {
    !nodes.is_empty() && nodes.iter().all(|node| node.enforces_precondition)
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

pub(super) fn required_guard_generation(mutation: &Mutation) -> u32 {
    if mutation.precondition.is_some() || mutation.absent.is_some() {
        EVENT_GUARD_GENERATION
    } else {
        0
    }
}

/// What applying an entry gave: `None` for blank and membership entries.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Applied(pub Option<Result<Value, StoreError>>);

#[cfg(test)]
mod tests {
    use super::*;

    fn node(enforces: bool) -> ServerNode {
        ServerNode {
            name: "a".into(),
            addr: "127.0.0.1:1".into(),
            raft: String::new(),
            enforces_precondition: enforces,
        }
    }

    #[test]
    fn mutation_guards_require_every_member() {
        assert!(!members_enforce_mutation_guards(&[]));
        assert!(!members_enforce_mutation_guards(&[node(false)]));
        assert!(!members_enforce_mutation_guards(&[node(true), node(false)]));
        assert!(members_enforce_mutation_guards(&[node(true), node(true)]));
    }
}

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
