# Spec 02: Secrets and Configuration

> Historical proposal for the pre-0.2.0 orchestrator.
> See the [related implementation today](README.md#historical-proposals).

- Priority: P0
- Status: Draft
- Depends on: `01-security-baseline`
- Blocks: Real deployments with credentials, tokens, and keys.

## Context

`litek8s` today supports `env` with `name/value` pairs, but does not have `Secret`, does not encrypt sensitive data at rest and does not distinguish between regular configuration and secret material.

## Problem

Without a layer of secrets:

- Credentials end in YAML, shell history, or persistent state saved in plain text.
- There’s no turnover or references by name.
- The future `VPN pack` and any secure integration will require keys that shouldn’t be handled as plain strings.

## Objectives

- Introduce a “`Secret`” resource that can be used from “`Deployment`.”
- Avoid dwelling on explicit secrets within the overall operational framework.
- Allow injection via environment variables in the initial phase.
- Design the foundation for mounts and rotations, without requiring all of it in version 1.

## Non-goals

- Do not integrate external KMS in the first phase.
- Do not resolve secrets from internal investigations (CSI) or from native cloud providers.
- Do not implement a complex template system.

## UX proposal

### `Secret` resource

```yaml
apiVersion: litek8s.dev/v1alpha1
kind: Secret
metadata:
  name: demo-secrets
type: Opaque
stringData:
  API_KEY: super-secret
  DB_URL: postgres://...
```

### Reference from `Deployment`

```yaml
env:
  - name: API_KEY
    valueFrom:
      secretKeyRef:
        name: demo-secrets
        key: API_KEY
```

### Future CLI

- `litek8s get secrets`
- `litek8s describe secret demo-secrets`
- `litek8s delete secret demo-secrets`

In the first phase, `describe secret` should not print values; only metadata and keys.

## Persistence design

### Requirements

- The secrets shouldn’t be mixed in plainly within `state.json`.
- The control plane must be able to replicate the necessary metadata without inadvertently exposing content in views or events.

### Initial proposal

- Maintaining secrets in a separate storage area, for example, `secrets.json.enc`.
- Encrypted envelope with a local key from the cluster, stored on disk with restricted permissions.
- The main state now only retains references, checksums, and non-sensitive metadata.

### Following phase

- Support for `age`, `sops`, or external KMS
- key encryption key rotation

## Changes to the daemon and manifests

### Phase 1

- `kind: Secret`
- `type: Opaque`
- `stringData`
- `env[].valueFrom.secretKeyRef`

### Phase 2

- carries a multitude of secrets within temporary files.
- `optional: true`
- `envFrom`

### Phase 3

- `ConfigMap` as a supplementary resource
- Reload or restart triggered when a secret changes.

## Expected technical changes

Possible files:

- `src/manifest.rs`
- `src/store.rs`
- `src/protocol.rs`
- `src/daemon.rs`
- `src/runtime/docker.rs`

Changes:

- To parse the word "`Secret`".
- persist the metadata and encrypted material
- Resolve references before creating a container.
- Avoid log leaks, errors, and the use of `describe`.

## Integration with security

- Secrets stored in environment variables remain visible to processes with sufficient privileges on the host. Therefore, this specification depends on the security baseline.
- The secrets should be stored in `tmpfs` when available.

## Risks

- Poor user experience if the encryption while at rest is too complex to operate.
- There’s a risk of leaking sensitive information in error messages or events if they aren’t properly secured.
- The control replication process requires a clear decision regarding whether to replicate the ciphertext itself or only the metadata.

## Open decisions

- Is the encryption done on a per-node basis or on a per-cluster basis?
- Does the encrypted material belong to the replicated state, or does it go through a separate storage area?
- Should the `ConfigMap` be deployed alongside the `Secret`, or in a separate phase?

## Definition of Done

- There exists a `kind: Secret` with parsing and validation.
- A “`Deployment`” can reference a `secretKeyRef` within the “`env`”.
- The values of secrets are not displayed in `describe`, `events`, or common errors.
- There is encrypted persistence in a resting state for the secret material.
- There is at least one end-to-end injection test performed in a container.

## Next recommended step

Solve the encrypted storage model and the minimum `secretKeyRef` form to boot through phase 1.
