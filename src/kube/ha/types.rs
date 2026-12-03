//! The Raft type configuration of the replicated object store.

use openraft::{Entry, EntryPayload};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kube::store::{Mutation, StoreError};

/// Wire generations for commit-time checks.
pub const SINGLE_MUTATION_GUARD: u32 = 1;
pub const MULTI_MUTATION_GUARD: u32 = 2;

/// Generation of the separately advertised precondition/absence format.
pub(super) const EVENT_GUARD_GENERATION: u32 = 1;

pub fn mutation_generation(mutation: &Mutation) -> u32 {
    if !mutation.guards.is_empty() || mutation.term.is_some() {
        MULTI_MUTATION_GUARD
    } else if mutation.guard.is_some() {
        SINGLE_MUTATION_GUARD
    } else {
        0
    }
}

pub fn entry_generation(entry: &Entry<TypeConfig>) -> u32 {
    match &entry.payload {
        EntryPayload::Normal(command) => mutation_generation(&command.mutation),
        _ => 0,
    }
}

pub(super) fn event_guard_generation(mutation: &Mutation) -> u32 {
    if mutation.precondition.is_some() || mutation.absent.is_some() {
        EVENT_GUARD_GENERATION
    } else {
        0
    }
}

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
    /// The highest mutation generation this member can apply.
    /// Absent on a member started by an older binary.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub mutation: u32,
    /// A generation 1 joiner explicitly declared its own capability.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub single_guard_declared: bool,
    /// Supports the precondition and absence fields introduced separately
    /// from the Scale guard generations.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enforces_precondition: bool,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// Check all members, including learners, before proposing a guarded entry.
pub(super) fn every_member_applies<'a>(
    nodes: impl IntoIterator<Item = &'a ServerNode>, required: u32, needs_precondition: bool,
) -> bool {
    let mut nodes = nodes.into_iter().peekable();
    nodes.peek().is_some()
        && nodes.all(|node| node.guard_generation() >= required && (!needs_precondition || node.enforces_precondition))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::store::{MutationKind, ObjectKey, RevisionGuard};

    #[test]
    fn mutation_wire_generations_distinguish_single_and_extended_guards() {
        let key = ObjectKey::new("", "configmaps", "default", "test");
        let mut mutation = Mutation::new(MutationKind::Update, key.clone(), None, None).unwrap();
        assert_eq!(mutation_generation(&mutation), 0);
        let guard = RevisionGuard { key, rv: 1 };
        mutation.guard = Some(guard.clone());
        assert_eq!(mutation_generation(&mutation), SINGLE_MUTATION_GUARD);
        let single = ServerNode { mutation: SINGLE_MUTATION_GUARD, single_guard_declared: true, ..Default::default() };
        let stamped: ServerNode = serde_json::from_str(r#"{"name":"stamped","addr":"10.0.0.4:6443","mutation":1}"#).unwrap();
        let current = ServerNode { mutation: MULTI_MUTATION_GUARD, ..Default::default() };
        let old: ServerNode = serde_json::from_str(r#"{"name":"old","addr":"10.0.0.3:6443"}"#).unwrap();
        assert!(every_member_applies([&current, &single], mutation_generation(&mutation), false));
        assert!(!every_member_applies([&current, &stamped], mutation_generation(&mutation), false));
        assert!(!every_member_applies([&current, &old], mutation_generation(&mutation), false));
        mutation.term = Some(4);
        assert_eq!(mutation_generation(&mutation), MULTI_MUTATION_GUARD);
        assert!(!every_member_applies([&current, &single], mutation_generation(&mutation), false));
        assert!(every_member_applies([&current], mutation_generation(&mutation), false));
        mutation.term = None;
        mutation.guards.push(guard);
        assert_eq!(mutation_generation(&mutation), MULTI_MUTATION_GUARD);
        assert!(!every_member_applies(std::iter::empty(), mutation_generation(&mutation), false));
    }

    #[test]
    fn parent_capabilities_are_independent() {
        let event_only = ServerNode { enforces_precondition: true, ..Default::default() };
        let scale_only = ServerNode { mutation: MULTI_MUTATION_GUARD, ..Default::default() };
        let both = ServerNode { enforces_precondition: true, ..scale_only.clone() };
        assert!(!every_member_applies([], 0, true));
        assert!(every_member_applies([&event_only, &both], 0, true));
        assert!(!every_member_applies([&scale_only, &both], 0, true));
        assert!(!every_member_applies([&event_only, &both], MULTI_MUTATION_GUARD, true));
        assert!(every_member_applies([&both], MULTI_MUTATION_GUARD, true));
    }
}

impl ServerNode {
    pub fn guard_generation(&self) -> u32 {
        // Earlier leaders stamped generation 1 on every learner, even if
        // the joining binary never declared support. Generation 2 records
        // have always come from the member's own declaration.
        if self.mutation >= MULTI_MUTATION_GUARD || self.single_guard_declared {
            self.mutation
        } else {
            0
        }
    }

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
