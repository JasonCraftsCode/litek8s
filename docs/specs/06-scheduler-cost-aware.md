# Spec 06: Scheduler Cost-Aware

> Historical proposal for the pre-0.2.0 orchestrator.
> See the [related implementation today](README.md#historical-proposals).

- Priority: P1
- Status: Draft
- Depends on: nothing strictly, but it benefits from `04-observability`.
- Benefits from: `05-sandbox-isolation`

## Context

The current scheduler chooses nodes in a very simple way: it respects `nodeName`, `nodeSelector`, and cordoned-off nodes, and then selects a schedulable option. This is sufficient for demos, but not for effectively utilizing a fleet of inexpensive and heterogeneous machines.

## Problem

Without capacity and cost as indicators for scheduling.

- There’s no way to effectively extract value from small, or inexpensive, resources in a controlled manner.
- There is no concept of “requests” or “allocatable.”
- The system doesn’t differentiate between sensitive workloads and batch or edge tasks.

## Objectives

- Introduce the declared/discovered capacity of a node.
- Introduce the `requests` library in addition to `limits`.
- Add a straightforward and easily understandable scoring policy.
- Allow decisions based on cost, spread, or binpack.

## Non-goals

- Do not implement a multi-constraint scheduler at the Kubernetes level in v1.
- Don’t start with overly complex preemptive measures.
- Do not perform autoscaling of nodes in this phase.

## UX proposal

### Node

Extend node metadata with:

- `capacity.cpu`
- `capacity.memory`
- `arch`
- `costTier`
- `storageClass`
- `supportsSandboxed`

### Deployment

Add:

```yaml
resources:
  requests:
    cpu: "250m"
    memory: "128Mi"
  limits:
    cpu: "500m"
    memory: "256Mi"

placementPolicy: cheapest-first
```

Initial values for `placementPolicy`:

- `balanced`
- `binpack`
- `spread`
- `cheapest-first`

## Initial scoring design

### Minimum requirements

- Respect `nodeName`, `nodeSelector`, cordon, and required capabilities.
- Filter nodes that do not have sufficient capacity for `requests`.
- Then, score using a small and auditable function.

### Suggested score

- Remaining capacity after requests
- weight by `costTier`
- affinity for `arch` or special abilities
- Penalty for degraded nodes

## Expected technical changes

Possible files:

- `src/node.rs`
- `src/manifest.rs`
- `src/store.rs`
- `src/daemon.rs`
- `src/reconciler.rs`

Changes:

- To parse the `requests` library.
- persist in the capacity/cost of the node
- Rewrite a simple selection using a “`filter + score`” pipeline.

## Suggested phases

### Phase 1

- requests within the manifest
- manual capacity per node
- scheduler “`balanced`”

### Phase 2

- `placementPolicy`
- score based on cost and consumption

### Phase 3

- Automatically discovered capacity
- reservation/allocation and improved reporting

## Risks

- If we rely solely on manual labels, the actual condition of the host can change very quickly.
- If capacity accounting is implemented carelessly, restarts and runtime drift can misalign the accounting.
- Small, intermittent hardware usage can lead to poor results when scoring is overly strict.

## Open decisions

- What will be the method for determining the node’s capacity – manual, automatically discovered, or a hybrid approach?
- Will `costTier` be a free-text label or a structured field?
- Does the `placementPolicy` reside within the `Deployment`, or is it a global default for the daemon?

## Definition of Done

- The manifest supports `requests`.
- The nodes expose useful capacity for scheduling.
- The scheduler filters based on capacity and assigns scores using an initial policy.
- `describe node` shows an approximate capacity and load.

## Next recommended step

Define the minimum capacity model per node and the initial subset of `requests`.
