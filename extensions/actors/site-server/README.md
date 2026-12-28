# Native server for the combined actor site

[Español](README.es.md) · [Verifier setup](../deploy/verifier.md)

This optional Linux build hosts the Kubernetes API and the site verifier in one process. Only the server operator holds the verifier's keys, control socket and host access. The verifier shares the server's address space and fate. Include its threads, short-lived host probes and the server's memory in comparisons. The standard litek8s build has no dependency on this crate.

## Build and start

From the repository root, build a release for the bundled single-node IPv4 crun fixture.

```sh
dev/cargo build --release --locked --manifest-path extensions/actors/site-server/Cargo.toml \
  --bin litek8s --target-dir target/actor-site
```

Use `target/actor-site/$(dev/cargo --print-target)/release/litek8s` and its adjacent `litek8s-shim`. Supply the usual system directories in `PATH`, including `/usr/sbin` and `/sbin`. This executable supports `apiserver` and `--version`. Use the regular CLI for other commands.

1. Set `LITEK8S_EGRESS_CONFIG` to the reviewed bridge configuration and `LITEK8S_ACTOR_VERIFIER=/etc/litek8s-actors-verifier/verifier.json` in the server environment. Start the API server with the fixture's normal flags. Leaving the second variable unset disables embedded verification. Stop the previous standalone verifier before enabling this one. The `site-verifier` CLI now only sends operator control requests.
2. Follow the [verifier setup](../deploy/verifier.md) with the actual site server PID and SHA-256. Keep the configuration and its ancestors under operator control. Use a private, server-owned directory (0700) and files (0600). Install all dependencies, operator RBAC and the fail-closed webhook first. Publish `verifier.json` last by atomic rename in that directory. No server restart is required.
3. Check the control socket and verify fresh signed evidence for a real protected Job. A ready API server alone says nothing about the verifier. Absent or invalid enrollment blocks new proofs. An enrollment error is retried after five seconds and leaves ordinary Kubernetes operations available.

## Drain or rotate

Fence new work and drain existing Jobs before changing the enrollment. Remove `verifier.json` to withdraw it. On its next check the verifier clears admission permits, stops the loopback webhook and attempts to clear the proof feed. Leave the fail-closed webhook configured. Confirm that admission has stopped and wait for outstanding signed leases to expire (up to ten seconds from last issuance). Replace dependencies and publish a new private enrollment by atomic rename. Recheck the live assignment and denial tests before allowing new work.
