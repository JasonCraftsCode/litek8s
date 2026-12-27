# Spec 16i · Workload identity, egress and DNS

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16c](16c-namespace-isolation.md)

A [trusted OCI Job](../agents.md) can request an approved restricted route. Its projected identity binds the run, attempt and Job UID. The proxy checks live ownership and namespace approval on every request.

## First route and identity

Use one ordinary server Pod and a mock upstream first. Bind a short-lived credential to the ServiceAccount, Pod UID, audience and, for agents, execution attempt. Derive identity from verified claims and active assignment. Distinguish the initiating principal from the workload. Reuse [Pod certificates](09-pod-certificates.md) where appropriate. Deny new grants when identity cannot be verified.

## Host enforcement and gateway

**Today.** [Restricted egress](../networking.md#restricted-egress-experiment) supports a fixed proxy or an operator-managed shared Agentgateway on the local bridge. [Trusted Jobs](../agents.md) use distinct token audiences for these modes. The [ARM64 tests](../spec16-core.md) exercise HTTP, MCP and chat, denial of direct access, stream cancellation and removal of the sandbox on revocation. An upstream disconnect cannot establish whether a provider completed an external action. Untrusted VM egress stays disabled.

**Proposed path.** Send authorized traffic directly from the Pod to a shared, independently deployed [Agentgateway](https://agentgateway.dev/docs/standalone/latest/). Use it for MCP tool calls, HTTP and gRPC APIs, and LLM requests. Keep the built-in proxy as a comparison fixture. Avoid a proxy per Pod and a second proxy hop through the API server.

The [current guard](../../src/kube/agent/netpol.rs) blocks selected destinations. It does not force all public traffic through a gateway. [NetworkPolicies are additive](https://kubernetes.io/docs/concepts/services-networking/network-policies/). A permissive policy must never widen the administrator's upper bound.

- At the host interface for each sandbox, allow new outbound connections only to authenticated gateway endpoints and a restricted resolver. Install rules before the first process starts. Bind source identity to the sandbox, check translated Service paths and invalidate existing flows on revocation. Reject unsupported network modes. Preserve policy across restarts and stop affected workloads if enforcement is lost. Scope this to selected workloads. Node image pulls, control traffic and the gateway's own upstream connections need separate rules.
- Give the SDK a gateway URL and short-lived audience-bound identity. Map verified namespace, ServiceAccount and run to allowed upstream, method, model or tool. Strip caller credentials and inject [backend authentication](https://agentgateway.dev/docs/standalone/latest/documentation/configuration/security/backend-authn/) only on the approved upstream connection. Check redirects and resolved destinations. Opaque TLS tunnels cannot support HTTP header injection or request inspection. Deny unsupported protocols by default.
- Apply request, token and concurrency limits at the gateway. [Local limits](https://agentgateway.dev/docs/standalone/latest/documentation/configuration/resiliency/rate-limits/) multiply across replicas. Use shared accounting for a hard fleet budget. Log identity, route, decision, latency, usage and request ID. Exclude bodies, credentials and sensitive query values by default. When [rollout checks](16m-app-observability.md) use gateway metrics, require trustworthy attribution to the serving revision.
- Keep [cluster DNS](../../src/kube/dns.rs) authoritative. It currently forwards external names. Give restricted Pods only a filtered view of allowed Pod and Service records, with no arbitrary recursive lookup. Have the gateway resolve upstream names. Bound positive and negative caches by size and TTL, key by policy scope and invalidate on changes. Test a DNS listener in the gateway process only if supported by the chosen implementation and cheaper than reusing the existing resolver.

Preserve independent cluster DNS during gateway outages. Qualify one protocol and upstream at a time, including ordinary server APIs. Before removing the gateway, stop or move every workload that depends on it. Keep host restrictions until the replacement passes the same checks.

**Acceptance test.** A mock upstream observes the injected credential. Neither the Job nor its logs contain it. A second identity is denied and budget exhaustion returns 429. Check direct IP, alternate DNS, IPv6, UDP, metadata, NodePort, cross-node traffic and permissive policy changes. Kill the gateway, rotate keys, revoke access during a stream and restart the agent. No direct fallback is allowed. Verify that an unrelated application and cluster DNS keep working. Compare litek8s CPU and memory with the same ordinary Job, accounting for the shared gateway separately under [16a](16a-capacity-benchmarks.md).

## Code and tests

[`src/kube/agent/podcert.rs`](../../src/kube/agent/podcert.rs) · [`src/kube/dns.rs`](../../src/kube/dns.rs) · [`src/kube/agent/netpol.rs`](../../src/kube/agent/netpol.rs)
