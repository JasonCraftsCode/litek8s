# Spec 01: Security Baseline

> Historical proposal for the pre-0.2.0 orchestrator.
> See the [related implementation today](README.md#historical-proposals).

- Priority: P0
- Status: Draft
- Depends on: nothing.
- Blocks: `02-secrets-and-config`, `05-sandbox-isolation`

## Context

Today, `litek8s` creates Docker containers with a fairly minimal configuration: image, `entrypoint`, `cmd`, `env`, ports, and CPU/memory limits. It lacks secure defaults for execution on small hosts, hybrid environments, and remote nodes that aren't “enterprise” grade.

## Problem

Without a baseline of security:

- Each workload inherits insecure defaults from the runtime.
- Future secrets would be more exposed.
- Nodes on the edge, or those that are less secure, carry a higher risk if a container escapes or abuses its privileges.
- There isn't a declarative way to request more isolation or stricter measures.

## Objectives

- Implement secure default settings for all new deployments.
- Present simple security presets, without creating an overwhelming or complex manifest.
- Allow overrides—explicit and auditable—when a workload genuinely requires more privileges.
- Making the security posture visible in `describe`, `events`, and eventually `top/tree`.

## Non-goals

- Strong sandboxing and multi-runtime implementation will not be addressed in this phase.
- Do not implement comprehensive multi-tenant policies, such as PodSecurity Admission.
- It’s not possible to implement SELinux/AppArmor perfectly for every distribution in version 1.

## UX proposal

### Manifest

Add to `spec.template.spec`:

```yaml
securityProfile: standard
```

Initial values:

- `standard` — safe and compatible default.
- “`isolated`” – used for stricter settings, intended for exposed services or untrusted workloads.
- `privileged` — explicit and noisy opt-in; only for exceptional cases.

Adding an optional subset of advanced overrides.

```yaml
security:
  runAsNonRoot: true
  readOnlyRootFilesystem: true
  allowPrivilegeEscalation: false
  dropCapabilities: ["ALL"]
  addCapabilities: []
  noNewPrivileges: true
  pidsLimit: 256
  tmpfs:
    - /tmp
```

### CLI

- “`describe deployment`” should display the effective profile and any applied overrides.
- `events` should record when a workload asks for `privileged` or breaks safe defaults.

## Profile semantics

### `standard`

- `runAsNonRoot=true` if the image supports it.
- `allowPrivilegeEscalation=false`
- `noNewPrivileges=true`
- `dropCapabilities=["ALL"]`
- `readOnlyRootFilesystem=false`
- `pidsLimit=512`

### `isolated`

- Everything related to “`standard`”.
- `readOnlyRootFilesystem=true`
- `tmpfs=["/tmp"]`
- `pidsLimit=256`
- The `network egress` remains unchanged during this phase.

### `privileged`

- Without aggressive hardness.
- It requires explicit, declarative confirmation.
- It should generate a `Warning` event by default.

## Expected technical changes

### Manifest

Possible files:

- `src/manifest.rs`

Changes:

- add parsing/validation of `securityProfile`
- add the `SecurityOverrides` structure.
- To define stable defaults.

### Docker runtime

Possible files:

- `src/runtime/docker.rs`

Changes:

- Map profiles to `HostConfig` and `Config`.
- configure `cap_drop`, `cap_add`, `readonly_rootfs`, `security_opt`, `tmpfs`, `pids_limit`
- Document what happens if the host doesn’t support a particular option.

### State and description

Possible files:

- `src/protocol.rs`
- `src/daemon.rs`

Changes:

- To present an effective profile in descriptions and views.
- to create readable conditions or warnings

## Suggested phases

### Phase 1

- `securityProfile` with presets
- `standard` as default
- `describe` and `events`

### Phase 2

- Controlled overrides
- validation of incompatible combinations

### Phase 3

- capability discovery by node
- If a node cannot support a requested adjustment.

## Risks

- Some official images fail when we force “non-root” without further context.
- `readOnlyRootFilesystem` can cause applications that write to `/tmp` or working directories to malfunction.
- The specific options support available in Docker can vary depending on whether you are using Linux, Docker Desktop, or OrbStack.

## Open decisions

- Should the manifest adopt its own specific style (`securityProfile`) or align more closely with the `securityContext` of Kubernetes?
- “`standard` should enforce non-root, or only recommend it when the image allows?”
- Whether “`privileged`” access will be permitted on any node, or only on nodes that are explicitly labeled?

## Definition of Done

- There is a `securityProfile` defined in the manifest.
- All deployments without explicit configuration receive a secure baseline.
- “`describe deployment`” displays the effective profile.
- Clear events are generated when `privileged` is used.
- There are unit and integration tests for parsing and mapping to Docker.

## Next recommended step

Define the precise format of the manifest and close the discussion regarding the distinction between `securityProfile` and `securityContext` subsets.
