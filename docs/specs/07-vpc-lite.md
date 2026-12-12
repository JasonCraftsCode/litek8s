# Spec 07: Lite VPC

> Historical proposal for the pre-0.2.0 orchestrator.
> See the [related implementation today](README.md#historical-proposals).

- Priority: P2
- Status: Draft
- Depends on: `03-vpn-pack`

## Context

One of the common challenges with this type of infrastructure is the difficulty in creating a “simple VPC.” In reality, a useful VPC requires several layers: private connectivity, addressing, discovery, and policies. Therefore, this document relies on the `VPN pack` as a foundation.

## Problem

Even if a VPN exists between nodes, there would still be a need for a fully operational private network for the following services:

- Internal naming consistency.
- Internal exposure without a public `hostPort`.
- Simple access rules.
- Private network experience for small apps.

## Objectives

- Providing a simple private network layer between nodes and services.
- Maintaining a small scope and aligning with the minimalist approach of `litek8s`.
- Providing a usable path for startups or labs without requiring a complete, per-pod overlay.

## Non-goals

- Do not implement a full kube-proxy.
- Do not assign IP addresses to pods in the initial version.
- The following has not been fully resolved: neither the L7 ingress, nor the service mesh.

## Minimum viable scope

### Components

- addressing at a node level
- internal service discovery
- Listeners regarding service on a private IP.
- Simple access policies between node/service groups

### Expected result

A service can be presented as internal, announced using a basic DNS, and resolved through the private network of the cluster, even though it continues to use node-level forwarding underneath.

## UX proposal

### Internal service

```yaml
apiVersion: litek8s.dev/v1alpha1
kind: Service
metadata:
  name: payments
spec:
  selector:
    app: payments
  ports:
    - port: 8080
  exposure: internal
```

### Pending decision

- `payments.internal`
- `payments.service.internal`

The exact naming can be determined later, but it should be concise and easily predictable.

## Technical design

### Phase 1

- Internal services resolved at the node level.
- Minimum DNS or simple resolution table.
- Private exhibition, not open to the public by default.

### Phase 2

- Basic ACLs by tag or group
- Minimum exit policy

### Phase 3

- endpoint selection – multi-backend
- simple internal rocking

## Integration with the current state

The current `service` architecture already directs all traffic to a single deployment. `VPC-lite` should adopt this approach, but by implementing it within a private semantics of the cluster, rather than just using `127.0.0.1` within the local daemon.

## Expected technical changes

Possible files:

- `src/service.rs`
- `src/daemon.rs`
- `src/protocol.rs`
- `src/store.rs`
- `src/node.rs`

Changes:

- Exposure state: `internal/public`
- Resolution by private IP address of the node
- Internal naming and metadata for endpoints

## Risks

- It’s easy for this specification to become overly ambitious and end up trying to completely reinvent a comprehensive intelligence operation.
- If the internal DNS is poorly designed, the user experience will worsen, rather than improve.
- Internal access policy can be mixed too much with `security baseline` and `vpn pack` if responsibilities are not properly separated.

## Open decisions

- Will the internal DNS be implemented through a hosts file, or via optional external integration?
- Does the “`internal`” exhibit replace or coexist with the current local listener model?
- Do ACLs (Access Control Lists) apply through `Service` alone, through `Node` alone, or through both?

## Definition of Done

- A `Service` can be declared as internal.
- The backend is resolved and accessed through the private network of the cluster.
- The semantics do not require a public `hostPort` for the internal happy path.
- There’s a clear and concise internal naming history.

## Next recommended step

Closing the minimum viable scope to prevent this specification from becoming a complete redesign of the network.
