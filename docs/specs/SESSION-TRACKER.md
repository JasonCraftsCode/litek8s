# Session Tracker

See the [specification index](README.md) to find the plan or report of a particular piece. Proposals 01–08 and their priorities correspond to the orchestrator before 0.2.0.

## Status by spec

| Spec | Original priority | State | Reference |
|------|-----------|--------|--------------|
| [09 · Pod certificates](09-pod-certificates.md) | P1 | Implemented | [Substrate](../substrate.md) |
| [10 · BuildKit facade](10-buildkit-facade.md) | P1 | Draft | [Available builders](../docker.md#builds-two-builders) |
| [11 · Kubernetes Integrations](11-kubernetes-integrations.md) | To be defined | Implemented | [Tested profiles](../kubernetes-integrations.md#tested-combinations) |
| [`docs/specs/12-kubernetes-workflow-coverage.md`](12-kubernetes-workflow-coverage.md) | P1 | Completed in `main` (`5e3332f`) | The ARM64 validation passed the 419 conformance cases and 85 core cases. Measurements with and without PGO were retained. [Follow-up to Spec 12](12-workflow-status.md#handoff). [Part-by-piece status](12-workflow-status.md#piece-progress) · [Coverage and performance reference](12-workflow-baseline.md) |
| [13 · Conformance](13-kubernetes-1.37-conformance.md) | To be defined | 462/462 on Linux ARM64 with crun | [Results of v1.37.3](13-conformance-status.md#release-candidate-after-review) |
| [14 · Security](14-security-hardening.md) | Initial P0 | Implemented, with pending validation | [Part-by-piece status](14-security-status.md) |
| [`docs/specs/15-bundled-microvm-pods.md`](15-bundled-microvm-pods.md) | To be defined | Draft | Integrate internal runtime and release artifacts into Linux with KVM. Validate recovery, compatibility and memory consumption. |

## Historical record of proposals 01–08

| Spec | Priority | State | Next step |
|------|-----------|--------|--------------|
| `docs/specs/01-security-baseline.md` | P0 | Draft | Define `securityProfile` final shape and map to Docker HostConfig/Config |
| `docs/specs/02-secrets-and-config.md` | P0 | Draft | Define the encryption-at-rest model and initial `Secret` support |
| `docs/specs/03-vpn-pack.md` | P0 | Draft | Choose initial provider: native WireGuard or Tailscale/Headscale integration |
| `docs/specs/04-observability.md` | P0 | Draft | Agree on the Prometheus endpoint, metric format and event retention |
| `docs/specs/05-sandbox-isolation.md` | P1 | Draft | Design runtime abstraction and capability discovery by node |
| `docs/specs/06-scheduler-cost-aware.md` | P1 | Draft | Define `requests`, node capacity and initial scoring policy |
| `docs/specs/07-vpc-lite.md` | P2 | Draft | Delimit the minimum feasible scope of private service network |
| `docs/specs/08-ai-inference-mesh.md` | P3 | Deferred | Reopen after light multi-VM, scheduler by capacity and private connectivity |

### Open decisions in the original design

- Decide whether the manifest will use its own profile (`securityProfile`) or a Kubernetes-style subset of `securityContext`.
- Decide whether the VPN pack will be managed by `litek8s` or whether an external self-detection mesh will be supported first.
- Decide whether `Secret` and `ConfigMap` go out together or in phases.
- Decide the minimum node capacity model for several small VMs.
