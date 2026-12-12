# Spec 05: Sandbox Isolation

> Historical proposal for the pre-0.2.0 orchestrator.
> See the [related implementation today](README.md#historical-proposals).

- Priority: P1
- Status: Draft
- Depends on: `01-security-baseline`
- Benefits from: `06-scheduler-cost-aware`

## Context

Today, `litek8s` only has Docker runtime. That’s enough to get it running, but it doesn’t allow for offering different levels of isolation based on the type of workload or the type of node.

## Problem

Without configurable isolation.

- All workloads share the same risk model.
- There’s no way to execute less-trustworthy code on cheap nodes or at the edge.
- The user cannot request “strong sandbox” without leaving the product.

## Objectives

- Introduce a runtime/sandbox abstraction.
- Allow for simple and easily readable profiles.
- Maintaining a route compatible with classic Docker.
- Prepare the groundwork for gVisor/Kata/MicroVM without implementing everything at once.

## Non-goals

- Do not implement Firecracker completely in the first phase.
- I can't handle all the different runtimes within this ecosystem.
- Do not hide the limitations of each node; they must be made visible.

## UX proposal

### Manifest

Add to `spec.template.spec`:

```yaml
sandboxClass: process
```

Suggested values:

- “`process`” – established, stable runtime.
- “`sandboxed`” – enhanced isolation, for example, with gVisor/Kata when supported.
- `microvm` — experimental, only on nodes with explicit capacity.

### Behavior

- If the node cannot support the requested class, the scheduler should not assign it there.
- “The ‘`describe deployment`’ and ‘`describe node`’ functions should display the requested class and the actual capacity.”

## Technical design

### Phase 1

- transform `src/runtime` into a real abstraction
- capability discovery by node
- `sandboxClass=process` alone, but with complete plumbing/setup.

### Phase 2

- Support for a runtime that is more isolated, if available on the host.
- compatibility checks and clear events

### Phase 3

- microVM experimental
- Compatibility/scheduling for the sandbox class.

## Expected technical changes

Possible files:

- `src/runtime/mod.rs`
- `src/runtime/docker.rs`
- `src/node.rs`
- `src/manifest.rs`
- `src/daemon.rs`

Changes:

- Common characteristic (of runtime)
- discovery of capabilities per node
- Mapping of the `sandboxClass` to achieve effective runtime.

## Integration with scheduler

This specification becomes much more useful if the nodes can announce:

- `supportsSandboxed=true`
- `supportsMicrovm=true`
- `virtType`, `arch`, `memoryClass`, `costTier`

## Risks

- The actual support for isolated runtimes varies significantly between Linux/macOS.
- High complexity arises when attempting to incorporate multiple runtimes too early.
- It can ruin the simplicity of the project if the scope isn’t clearly defined.

## Open decisions

- Should the name be `sandboxClass`, `runtimeClassName`, or something more aligned with Kubernetes?
- What will be the first alternative runtime that is truly supported?
- Will capability discovery be active or manual, based on node labels?

## Definition of Done

- There exists a runtime abstraction prepared for more than one backend.
- The manifest may request a sandbox class.
- The system indicates when a requested class is not available.
- The scheduler avoids incompatible nodes.

## Next recommended step

Design the runtime profile and the mechanism for capability discovery by node.
