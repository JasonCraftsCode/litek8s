# Spec 16i · Workload identity, egress and DNS

**Draft** · [Roadmap and shared checks](16-production-and-agents.md)

**Before integration** — [16c](16c-namespace-isolation.md)

## First route and identity

Use one ordinary server Pod and a mock upstream first. Bind a short-lived credential to the ServiceAccount, Pod UID, audience and, for agents, execution attempt. Derive identity from verified claims and active assignment. Distinguish the initiating principal from the workload. Reuse [Pod certificates](09-pod-certificates.md) where appropriate. Deny new grants when identity cannot be verified.

## Host enforcement and gateway

The [current guard](../../src/kube/agent/netpol.rs) blocks selected destinations. It does not force all public traffic through a gateway. [NetworkPolicies are additive](https://kubernetes.io/docs/concepts/services-networking/network-policies/). A permissive policy must never widen the administrator's upper bound.

- At the host interface for each sandbox, allow new outbound connections only to authenticated gateway endpoints and a restricted resolver. Install rules before the first process starts. Bind source identity to the sandbox, check translated Service paths and invalidate existing flows on revocation. Reject unsupported network modes. Preserve policy across restarts and stop affected workloads if enforcement is lost. Scope this to selected workloads. Node image pulls, control traffic and the gateway's own upstream connections need separate rules.
- Run one shared [standalone Agentgateway](https://agentgateway.dev/docs/standalone/latest/documentation/configuration/egress-proxy/) as the first experiment. Give the SDK a gateway URL and short-lived audience-bound identity. Map verified namespace, ServiceAccount and run to allowed upstream, method, model or tool. Strip caller credentials and inject [backend authentication](https://agentgateway.dev/docs/standalone/latest/documentation/configuration/security/backend-authn/) only on the approved upstream connection. Check redirects and resolved destinations. Opaque TLS tunnels cannot support HTTP header injection or request inspection. Deny unsupported protocols by default.
- Apply request, token and concurrency limits. [Local limits](https://agentgateway.dev/docs/standalone/latest/documentation/configuration/resiliency/rate-limits/) multiply across replicas. Use shared accounting for a hard fleet budget. Log identity, route, decision, latency, usage and request ID. Exclude bodies, credentials and sensitive query values by default. Compare against a fixed-route HTTP proxy for workloads needing only a small API allowlist.
- Keep [cluster DNS](../../src/kube/dns.rs) authoritative. It currently forwards external names. Give restricted Pods only a filtered view of allowed Pod and Service records, with no arbitrary recursive lookup. Have the gateway resolve upstream names. Bound positive and negative caches by size and TTL, key by policy scope and invalidate on changes. Test a DNS listener in the gateway process only if supported by the chosen implementation and cheaper than reusing the existing resolver.

Preserve independent cluster DNS during gateway outages. Qualify one protocol and upstream at a time, including ordinary server APIs. Before removing the gateway, stop or move every workload that depends on it. Keep host restrictions until the replacement passes the same checks.

**Acceptance test.** A mock upstream observes the injected credential. Neither the Job nor its logs contain it. A second identity is denied and budget exhaustion returns 429. Check direct IP, alternate DNS, IPv6, UDP, metadata, NodePort, cross-node traffic and permissive policy changes. Kill the gateway, rotate keys, revoke access during a stream and restart the agent. No direct fallback is allowed.

## Code and tests

[`src/kube/agent/podcert.rs`](../../src/kube/agent/podcert.rs) · [`src/kube/dns.rs`](../../src/kube/dns.rs) · [`src/kube/agent/netpol.rs`](../../src/kube/agent/netpol.rs)
