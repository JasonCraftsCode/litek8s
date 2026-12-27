# Spec 16o · Cloud controllers and ingress

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16c](16c-namespace-isolation.md), [16k](16k-service-lifecycle.md)

The [private origin trial](../spec16-qualification.md) resolves a Service by cluster DNS, rolls two replicas under HTTP traffic, keeps a stream open, rejects an unapproved host and preserves a different LoadBalancer class's status. The renderer writes a cloudflared routing fragment. Public DNS and tunnel reconciliation remain external.

## Controller ownership

Use [existing ownership switches](../cloud-controller-manager.md) for node initialization, routes and classless LoadBalancers. Assign exactly one owner per resource and responsibility. Allow additional [LoadBalancer classes](https://kubernetes.io/docs/concepts/services-networking/service/) and GatewayClasses concurrently. For mixed clouds require disjoint node selection supported by each controller, or a dispatcher that is the sole writer. Refuse overlapping claims. Qualify a second provider alongside the Hetzner fixture, including leader leases, status, finalizers, provider outage and deletion.

First validate configuration against a provider inventory and display ownership by Node, route and Service UID. Reserve a distinct lease and finalizers per provider. Use provider resource IDs for idempotent reconciliation. Test takeover only after the previous owner has relinquished responsibility. Keep the existing classless default for unchanged installations.

## Cloudflare pilot

For simple HTTP ingress, translate approved host and path routes into [cloudflared ingress rules](https://developers.cloudflare.com/tunnel/features/locally-managed-tunnels/configuration-file/) targeting Service DNS, with a final 404. The tunnel client then handles routing in its own process. Keep DNS, tunnel and pool management credentials in a separate optional controller. Reject conflicting host claims and unsupported route semantics. Use a Gateway API implementation for richer policies.

Spread connectors across nodes, check real origin readiness and roll one at a time. Service readiness handles ordinary application rollouts. For weighted blue/green traffic or site failover use [separate tunnel IDs and Cloudflare pools](https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/routing-to-tunnel/public-load-balancers/). Replicas of one ID form one load-balancer endpoint. Verify rollback, active streams, route deletion and reconciliation after provider downtime.

**Exit test.** Roll two replicas under continuous HTTP and streaming traffic, then reject a bad route update. Require the last valid route to remain active. Verify a second provider retains its status and resources throughout. Remove only controller-owned records after traffic has moved. Publish provider-specific steps for manual cleanup if credentials have expired.

## Code and tests

[`src/integrations.rs`](../../src/integrations.rs) · [`src/kube/service.rs`](../../src/kube/service.rs) · [`compat/fixtures/spec12/hetzner-ccm/check-local.py`](../../compat/fixtures/spec12/hetzner-ccm/check-local.py)
