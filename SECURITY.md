# Security policy

## Reporting a vulnerability

Please do **not** open a public issue for security problems. Report them
privately to:

- **Email:** jairof@ideascol.com
- or GitHub's private vulnerability reporting: the repository's
  **Security** tab → **Report a vulnerability** (once enabled in the
  repository settings).

Include what you found, how to reproduce it, and the litek8s version
(`litek8s --version`) and platform. You should get an answer within a
week. litek8s is maintained by one person in their spare time, so please
allow reasonable time for a fix before disclosing.

## Supported versions

Only the latest release gets fixes while litek8s is 0.x.

## Verifying releases

Release archives carry signed GitHub artifact attestations (SLSA build
provenance and a CycloneDX SBOM) from v0.2.23 on:
`gh attestation verify <archive> --repo jairoFernandez/litek8s`, or
`LITEK8S_VERIFY=1` with install.sh. See
[docs/install.md](docs/install.md#verify-a-release).

## Operating a cluster

- Servers and new dev clusters use verified HTTPS and enforce RBAC by default.
  Use the generated kubeconfig. Plaintext HTTP requires `--allow-http` on the
  API server or `litek8s dev up --security-profile local-compat` for a dev
  cluster. The compatibility profile also enables permissive authorization.
  API warnings appear in the Kubernetes TUI and in `kube-system` Events.
- Generated routine administrator credentials expire after seven days and
  can be renewed using local access to a server's data directory. Restrict
  access to the kubeconfig and the server identity files. Rotate the built-in
  client CA through overlapping trust and retire the previous issuer after
  clients have switched.
- A scoped worker receives its own revocable credential. Upgraded workers
  renew it automatically and recover interrupted renewals from their private
  node directory.
- Read the effective transport, authorization, audit and Secret write policy
  from `/litek8s/v1/security`. Limit access to the
  `litek8s:security-viewer` ClusterRole to operators who need it.
- Fresh systemd installs enforce Pod Security Baseline in ordinary
  namespaces without an explicit enforcement label. Existing clusters keep
  their policy when they upgrade. The status API reports the effective
  default through `podSecurityDefault`.
- Anyone who can connect to the Docker API socket has control over its
  containers and host mounts. Access to an explicitly configured socket is
  owner-only unless a trusted group is configured.

See [Authentication and RBAC](docs/auth.md),
[Dev cluster API security](docs/dev.md#api-security), and the
[Spec 14 implementation status](docs/specs/14-security-status.md) for
upgrade instructions and qualification evidence.

## Known security limitations

- Kubernetes HTTP Node authorization covers assigned objects, Pod
  collections scoped to an exact Node, and selected updates. Its
  admission rules cover a subset of upstream NodeRestriction. A kubelet
  cannot add arbitrary custom labels to its own Node.
- Embedded Raft supports a staged switch to membership-bound mutual TLS
  for peer RPCs and forwarded requests. The required mode also retires
  the shared join credentials for general Kubernetes API access. External
  etcd frontends and embedded Raft's compatibility mode still use shared
  peer credentials. Use a scoped invitation for worker enrollment.
- Existing clusters retain their legacy client CA until the operator rotates
  it. Built-in and external human client CAs support overlapping trust
  during a rolling restart. Leaf revocation takes effect on the next
  authenticated request. Already accepted watches and upgraded sessions
  generally continue until they close. Scoped kubelet watches recheck the
  Node incarnation and node password credential while they deliver changes.
- Untrusted workloads require the built-in IPv4 guard on crun. External
  runtime and CNI profiles and dual-stack have no qualified untrusted
  workload provider. In the [bundled NodePort test](docs/networking.md#untrusted-namespaces),
  traffic through the endpoint node remained reachable even when ingress
  through another node was blocked. Check both paths before exposing a Pod.
- Developer ID signing and notarization depend on the publisher configuring
  credentials in the release environment.
