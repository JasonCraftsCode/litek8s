# Review and qualification notes

Antigravity Gemini 4 Neon reviewed the working changes in three groups.
The implementation commits include the resulting corrections. No external
pull request or review thread was created on the Git host.

| Area | Resolution |
| --- | --- |
| 16d | Defer migration intent until validation passes. A failed Raft listener bind now leaves the plaintext rollback check usable. The loopback drill builds 0.2.28 from source, uses its agent protocol client, exercises a mixed three-voter cluster and checks a Secret across rollback and separate restore. The client exercises join and heartbeat only. |
| 16e | Lock stopped WALs even when the companion lock file is missing. Publish and purge an indexed snapshot before admitting peers to a restored seed. Test interrupted bootstrap and a real joined voter reading the recovered Secret. Add an authenticated snapshot request for quiet clusters. Validate committed coverage before permitting tail repair. |
| 16f | Drain in-flight proposals before fixing the transfer barrier, confirm target catch-up, poll after transition and check the uploaded version and hash before privileged install. Ignore null eviction preconditions. The revised loopback mTLS trial lost zero acknowledged writes, saw one failed request and a 1.21 s maximum write gap. It did not measure duplicate controller effects or guarantee stream continuity. |
| 15 and 16g | Refuse attempt replay when the resolved image differs. Separate launches in progress from orphan recovery, clean up failed starts, serialize removal against finalization and deduplicate adopted exit watchers. Verify the standalone monitor through two replacements and a return to the initial pair. |
| 16h | Support an explicitly pinned, revocable previous host policy for running processes. Verify before publishing launchers, clean up failed switches, sync the install directory and set private staging tree permissions explicitly. Check verified cache aliases and revocation of both OCI index and selected manifest. |
| 16i | Refuse agent attempts on the crun-only route and test via full Pod admission. Bound and offload policy reads. Probe netfilter support, isolate translated packets, prune orphan rules against runtime inventory and release guards after teardown. The restart fixture also exposed a bridge MAC race, fixed at bridge creation. |
| 16j | Hold Jobs for signed grants to the fresh account. Keep concurrency occupied until cleanup, reconcile lost replies, fence finalizer removal by UID, tolerate deletion races, reject unsupported budgets and match permissions to each operation. Require explicit registry hosts, allow ports and document local journal updates via read-only MCP. |

## Decisions on other feedback

- Retain dedicated microVM admission for agent attempts. Allowing the crun
  gateway to bypass it would weaken the boundary. Live untrusted provider
  access remains disabled until TAP filtering and execution fencing qualify.
- Keep per-attempt accounts. A suspended Job allows an operator to sign the
  new account UID before launch. A shared account would lose that isolation.
- Continue to reject uncounted legacy Raft snapshots as recovery sets.
  The [legacy transition procedure](../../../docs/recovery.md) uses an isolated
  copy of the old quorum. Existing dedicated server-only hosts require
  separate maintenance because the plan binds a Node UID.
- The reported duplicate-model ambiguity did not reproduce. Serde rejects
  repeated fields on the typed request. A regression test covers it and
  the gateway serializes the validated request before forwarding.
- Keep the standalone monitor selected. No alternative monitor, public
  release pair, fleet budget or production support window was qualified.

## Live fixtures

The Linux tests used fresh ARM64 guests. The final functional pair
(`latest` in the profile metadata) preceded only a change to Raft startup
error ordering. The resource measurements use the complete implementation.

- [Restricted egress](../../node/egress.py) checked the native firewall,
  identity and second-account denial, injection, rotation, HTTP 429, both
  DNS transports, direct destination denials, broad and narrowing policies,
  stale rules, forced restart and cleanup. A listener in the NodePort range
  and a metadata stub do not qualify actual cross-node translation.
  Standalone Agentgateway was tested separately.
- [Trusted Job](../../node/agent_runs.py) verified the executable and helper
  against a temporary signed policy, observed rejection without a grant,
  granted the pinned image for the new identity, ran BusyBox and verified
  export and cleanup.
- [Monitor lifecycle](../../node/oci_monitors.py) used the pinned preloaded
  BusyBox cache in place of the public tag. One run recopied the training
  pair. A second used three development builds (`probe`, `pre-mac`,
  `latest`) followed by `probe`. Both passed rotation, current and previous
  logs, attach, resize, reaping, adoption, exit code, OOM, monitor death
  and cleanup checks. In the second run, combined median PSS of two monitors
  and the shared PID helper stayed at 703 KiB at all four stages. Replacements
  retained one old 572,952-byte helper inode.
- No live KVM, CSI driver disaster recovery, external etcd restore, remote
  SSH rollout, physical reboot or production provider was exercised.

A further loopback drill exported, verified and restored encrypted recovery
sets for both WAL and Raft. It requested two successive snapshots on a
quiet leader, started the restored server and joined two new voters. All
three read the original Secret UID and payload. On a fresh HA cluster the
first write immediately after readiness returned HTTP 403 while RBAC was
initializing. A subsequent write succeeded. Treat a successful
application-level operation as a separate rollout check.
