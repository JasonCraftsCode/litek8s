# Authentication and RBAC

Servers and newly created dev clusters serve the Kubernetes API over HTTPS
and enforce RBAC by default. Use the generated kubeconfig to verify the
server and authenticate. Dev clusters also support an explicit local
compatibility profile. [Dev cluster API security](dev.md#api-security)

## Modes

`--authorization-mode` on `litek8s apiserver` (and `install server`, and the
`serverArgs` of a cluster file):

| Mode | Unauthenticated / denied requests | Use it for |
|---|---|---|
| `RBAC` (default on servers) | 401 / 403 | normal operation |
| `RBAC-audit` | allowed, logged as `RBAC-audit: would reject ...` / `RBAC-audit: DENY ...` | finding the RBAC a cluster's charts lack before enforcing |
| `AlwaysAllow` | allowed without RBAC enforcement | local compatibility |

For policy-controlled Kubernetes audit events, use the
[API request audit log](audit.md). It works with each authorization mode.

## Opt into Kubernetes v1.33 token behavior

Servers use litek8s's existing authentication behavior by default. Add
`--kubernetes-authentication` to `litek8s apiserver` or
`litek8s install server` to enable the Kubernetes v1.33 bearer authentication
and token API behavior at startup. For a cluster file, add the flag to
`serverArgs` and apply the file. Use the same setting on all HA servers.

```yaml
serverArgs: [--kubernetes-authentication]
```

With the flag, the API and `TokenReview` share a bearer authenticator.
Reviews that omit `spec.audiences` use the API audiences
(`https://kubernetes.default.svc.cluster.local` and `k3s`). Extensions
reviewing a token for their own audience must request it explicitly and
check `status.audiences`. `TokenRequest` also checks the requested lifetime
and object binding. Validation checks the UID and lifetime of the bound
Pod, Secret, or Node. Client certificates take precedence when the client
sends both a certificate and a bearer token.

With the default settings, `TokenReview` checks service account tokens
only and uses their own audiences when `spec.audiences` is omitted.
Both settings use the configured `--authorization-mode`.

## Who is who

- **You (kubectl, Helm, `litek8s ui`)**: a client certificate signed by the
  cluster's client CA. `CN` is the user, each `O` a group. The kubeconfig a
  server writes (`/etc/litek8s/kubeconfig.yaml`) and the context `install
  --ssh` and `cluster apply` add hold `system:admin` in the RBAC-bound
  `system:litek8s:administrators` group, valid for seven days.
- **Pods**: their service account token. The API checks its signature,
  audience, service account, and bound Pod. The Kubernetes option also
  validates Secret and Node bindings. On crun and containerd, if every
  container has the same effective `runAsUser`, projected tokens belong to
  that UID with mode `0600`. A Pod `fsGroup` grants group read access
  (`0640`), even without a common UID. Otherwise the projection uses its
  configured default mode.
- **Nodes**: a scoped worker enrollment token joins a named worker. The
  worker then uses its per-node password over TLS. The legacy shared agent
  token (`<data-dir>/agent-token`, `K10<CA hash>::node:<secret>`) remains
  available for rolling upgrades. The API authenticates enrolled workers
  as `system:node:<name>` in `system:nodes`. The Node authorizer scopes that
  identity to its own Node and Lease, assigned Pods and their required
  objects, and delegated reviews.
- **HA peers** use a shared join token (`<data-dir>/join-token`) in
  compatibility mode. This token also grants `system:masters` on the
  Kubernetes API unless `--disable-join-token-auth` is set. Embedded Raft
  [required mTLS mode](ha.md#embedded-raft-peer-credentials) disables that
  access and uses certificate-bound invitations for new servers.
- **Your users, from elsewhere** (kube-apiserver's flags; RBAC binds them
  like any other user or group):
  - `--token-auth-file tokens.csv`: static bearer tokens, one
    `token,user,uid,"group1,group2"` per line, read at start.
  - `--oidc-issuer-url https://... --oidc-client-id ID`: ID tokens of an
    OpenID Connect provider (Dex, Keycloak, Google, Entra ID, ...). The
    issuer's discovery document and keys are fetched over HTTPS when first
    needed and again when a token names a key not seen yet; signature
    (`--oidc-signing-algs`, default RS256; RS/PS 256-512, ES256, ES384 and
    EdDSA), issuer, audience (the client ID), `exp` and `nbf` are checked.
    The user is `--oidc-username-claim` (default `sub`) behind
    `--oidc-username-prefix` (default `<issuer>#`, none for `email`, whose
    `email_verified` must not be false; `-` for no prefix); groups come from
    `--oidc-groups-claim` behind `--oidc-groups-prefix`;
    `--oidc-required-claim key=value` (repeatable) and `--oidc-ca-file`.
    Usernames starting with `system:` are refused. kubectl gets the tokens
    from a credential plugin such as
    [kubelogin](https://github.com/int128/kubelogin).
  - `--authentication-token-webhook-config-file webhook.yaml`: a kubeconfig
    whose cluster is a service that authenticates other bearer tokens. It
    gets a `TokenReview` (`authentication.k8s.io/v1`) for bearer tokens that
    reach it. Approvals are cached for
    `--authentication-token-webhook-cache-ttl` (default 2m), rejections for
    10 s. With `--kubernetes-authentication`, the review includes the requested
    audiences and the cache keys on token and audiences. The kubeconfig's
    user supplies the client certificate, `token`, or `tokenFile` used by the
    server to authenticate to the webhook.
- **Impersonation**: `Impersonate-User` / `-Group` headers, allowed with the
  `impersonate` verb (`kubectl --as`).
- **Anonymous**: only `/healthz`, `/livez`, `/readyz`, `/version`, `/cacerts`
  and the OIDC discovery documents; everything else is 401.

Default ClusterRoles (cluster-admin, admin/edit/view with aggregation,
system:discovery, system:basic-user, system:public-info-viewer,
system:auth-delegator, system:monitoring, …) and their bindings are created on
new and existing clusters. `kubectl auth can-i` and `kubectl auth whoami`
answer for real.

## HTTPS migration and credentials

For an upgrade with existing plaintext clients, preconfigure
`--allow-http` on each affected API server. This keeps HTTP and HTTPS
available on its API listener with the same RBAC policy. Plaintext
responses include a Kubernetes Warning header. Switch each client to the
server's kubeconfig and verified HTTPS before removing the override. Agent
enrollment and peer traffic require verified TLS throughout.

To renew a routine admin kubeconfig, run on a server with access to the
persisted identity. Use the public API endpoint the client will reach.

```bash
sudo litek8s server credentials --data-dir /var/lib/litek8s/apiserver \
  --server https://api.example.com:6443 --output /etc/litek8s/kubeconfig.yaml
```

Use `--recovery` to issue a one-hour `system:masters` certificate when
ordinary administrator RBAC needs repair. The output is replaced
atomically and is readable only by the owner. Refresh any copies or merged
contexts used on other machines before expiry. Already-issued legacy
credentials continue to follow their original lifetimes and trust.

### Rotate the built-in client CA

Generate one owner-only bundle on a current frontend. It contains the next
CA's private key. Transfer it to each frontend over a protected channel and
restrict access to the people who manage cluster credentials.

```bash
sudo litek8s server client-ca --data-dir /var/lib/litek8s/apiserver generate \
  --output /root/client-ca-rotation.json
```

1. On every frontend, run `server client-ca --data-dir DIR stage --bundle FILE`
   and restart the API servers one at a time. Check API access after each
   restart. All frontends should trust both issuers before activation.
2. Run `server client-ca --data-dir DIR activate --bundle FILE` and roll the
   restarts again. Renew routine operator kubeconfigs and issue any new
   recovery credentials using `server credentials`. Check that old and new
   credentials work on every frontend during the overlap.
3. When clients have switched, run `server client-ca --data-dir DIR retire
   --bundle FILE` and restart each API server. Verify that the old
   certificates no longer authenticate, then remove copies of the private
   rotation bundle from staging locations.

Run the rotation on frontends that support all three phases. A new embedded
Raft frontend receives the managed CA state through scoped peer enrollment.
A multi-server external-etcd frontend loads the established rotation phase
from its shared etcd state on startup. Keep the private
`client-ca-state.json` file with the identity backup for each frontend. The API
serving CA, service account signer, kubelet serving CA and aggregation proxy
CA stay in service across this rotation.

### Rotate an external client CA

To rotate an external client CA, set `--additional-client-ca-file FILE` on
each API frontend. During a rolling restart, supply a PEM bundle containing
both issuers. Distribute credentials from the new CA, then restart each
frontend with a bundle containing only the new issuer. This affects client
certificates on the Kubernetes API listener. The built-in administrator
and recovery CA, aggregation proxy CA and ServiceAccount signer have their
own trust and issuance paths.

### Revoke a client certificate

To revoke a client certificate, add its lowercase SHA-256 fingerprint of
the DER-encoded leaf as a key in the `data` of the ConfigMap
`kube-system/litek8s-revoked-client-certificates`. Set its value to `revoked`.
Grant writes to this ConfigMap only to credential administrators. The
shared object store distributes changes to every upgraded API frontend.
Revocation takes effect on the next authenticated request, including over
an existing TLS connection. TLS checks expiry and issuer trust at handshake.
Already accepted watches and upgraded streams continue until they close.

## Viewing security status

Grant the `litek8s:security-viewer` ClusterRole to readers who need
`GET /litek8s/v1/security`. The response includes active warnings and the
Secret write policy. The TUI shows the selected cluster's warning count and
details. Embedded Raft reports all known members. Multi-server etcd
frontends publish their effective status every 10 seconds, become unavailable
after 30 seconds without a report, and are omitted after 24 hours. For
Headlamp and other Kubernetes clients, the
`litek8s:security-events` Role in `kube-system` allows reading the standard
Events in that namespace. Add RoleBindings for the specific readers who
need those permissions.

## Scoped worker enrollment

After all API frontends have been upgraded, issue an enrollment token for
a named worker from a server with access to the local identity files.

```bash
sudo litek8s server worker-enrollment --data-dir /var/lib/litek8s/apiserver \
  --node worker-a --expires-in 15m --output /etc/litek8s/worker-a.token
```

Provide the file's contents as the worker's join token. Set
`--node-name worker-a` when starting or installing the agent. The token pins
the cluster CA and can enroll that name once during its lifetime.
After a successful enrollment, the worker uses its own password on verified
TLS connections. Upgraded agents renew that password after 24 hours and
reconnect with the replacement. A worker can finish an interrupted renewal
using the pending credential saved in its node directory. Keep that
directory private and persistent. Deleting the Node or its password Secret
invalidates the identity and closes existing sessions. Remove the old Node
before provisioning a fresh token and node directory for a replacement.
Issue a new token if enrollment was interrupted before the server committed
the worker credential.

During a rolling upgrade, keep existing workers on their original join
credentials and retain their node directories. Upgrade the API frontends
first, then restart workers with the new binary one at a time. Check Node
readiness and a workload using projected credentials on each worker before
moving on. Enable scoped enrollment after all frontends support it. A
rollback to a release without scoped enrollment requires restoring the
previous worker configuration and its compatible credentials or
re-enrolling the worker on that release.

## Structured JWT authentication

Use `--authentication-config FILE` for a Kubernetes
`apiserver.config.k8s.io/v1beta1` `AuthenticationConfiguration`. The file
supports multiple HTTPS issuers with per-issuer audiences, optional custom
certificate authorities, and CEL claim and identity rules. A valid change
takes effect after the next reload. Invalid changes keep the last valid
configuration active and surface a warning. Select the file or the legacy
`--oidc-*` flags. Direct username and group claim mappings require an explicit
prefix, which can be empty for the chosen issuer. Identity mappings that
can read an email claim require `email_verified: true` when the claim is
present.

On Linux, filesystem notifications trigger a reload. For a valid file at a
direct absolute path on a supported local filesystem, a missed notification
can delay detection by up to 30 seconds. Symlinks, multiple hard links,
unknown filesystems, failed reloads and unavailable notifications keep a
five-second check. Use atomic replacement when updating the file.

## Upgrading a cluster made with an earlier litek8s

A server upgraded to this release starts in `RBAC` mode. Two things can
break:

### 1. Your kubeconfig gets 401 (`You must be logged in to the server`)

The contexts earlier releases added carry a placeholder token, which is now
refused. Check:

```bash
kubectl --context <name> auth whoami
```

Fix it with any of these:

- **Re-run the tool that made the context, with this release's CLI** — it
  puts the admin client certificate in place of the token:

  ```bash
  litek8s cluster apply -f cluster.yaml        # clusters from a cluster file (lkcloud too)
  litek8s install server --ssh root@host ...   # a server installed over SSH
  ```

  An older `litek8s` CLI writes the placeholder token again, so upgrade the
  CLI on your machine (`brew upgrade litek8s`, or the install script) before
  re-running it. lkcloud calls the `litek8s` on your `PATH` (or
  `LITEK8S_BIN`), so the same applies to `lkcloud up`.

- **Renew the credentials** on the server and update the local copy.
  See [HTTPS migration and credentials](#https-migration-and-credentials)
  for the command and how to select the API address.

### 2. Workloads that relied on being admin get 403

Charts, operators and jobs that call the API without shipping their own
Role/ClusterRole worked only because everyone was admin. Typical cases: a pod
using the namespace's `default` service account (ad-hoc `kubectl` Jobs, Helm
hooks, n8n or CI workflows calling the API), CI runners creating Jobs or
exec'ing into pods, workflow engines writing their own CRs.

1. Run the server in audit mode for a while (a day covers most CronJobs):

   ```yaml
   # cluster file (litek8s cluster apply), or lkcloud's `litek8s.serverArgs`
   serverArgs: [--authorization-mode, RBAC-audit]
   ```

2. Read what would be denied, one line per user and kind of access:

   ```bash
   ssh root@<server> 'journalctl -u litek8s-server --since -24h | grep "RBAC-audit: DENY"'
   ```

   `RBAC-audit: would reject ...` lines are clients without valid credentials
   (an old kubeconfig, a token for another audience).

3. Give each of those service accounts a Role/RoleBinding (or
   ClusterRole/ClusterRoleBinding) for exactly what it did, in the chart or
   your GitOps repository, and check:

   ```bash
   kubectl auth can-i create jobs -n ci --as=system:serviceaccount:ci:runner
   ```

4. Switch to `RBAC` (`serverArgs: [--authorization-mode, RBAC]`, then
   `litek8s cluster apply`). Denials are still logged, once per user and
   kind of access:

   ```bash
   ssh root@<server> 'journalctl -u litek8s-server | grep -E "RBAC: forbidden|authentication failed"'
   ```

Workloads that already ship RBAC (cert-manager, external-secrets, ingress-nginx,
Vault's chart with `system:auth-delegator`, Argo CD or litecd's install) work
unchanged. ClusterRoleBindings to `admin` or `edit` at cluster scope, harmless
before, now grant exactly that: reading Secrets in every namespace. Narrow
them to RoleBindings in the namespaces that need them.

## Your own users

Sign certificates with the client CA, on the server (an Ed25519 CA, OpenSSL 3):

```bash
cd /var/lib/litek8s/apiserver            # the server's --data-dir
openssl genpkey -algorithm ed25519 -out jane.key
openssl req -new -key jane.key -subj "/CN=jane/O=dev-team" -out jane.csr
openssl x509 -req -in jane.csr -CA client-ca.crt -CAkey client-ca.key -CAcreateserial \
  -days 365 -extfile <(printf "extendedKeyUsage=clientAuth") -out jane.crt
```

Then bind `jane` (or the group `dev-team`) to a role, for example
`kubectl create rolebinding jane-edit -n team --clusterrole=edit --user=jane`.
Use the [leaf revocation procedure](#revoke-a-client-certificate) for a
certificate that should no longer authenticate.

## Aggregated APIs

An APIService with verified backend TLS receives the authenticated user,
groups, and extras over a dedicated front-proxy client certificate. Extension
servers can read the proxy CA and header configuration in the
`kube-system/extension-apiserver-authentication` ConfigMap. Forwarding the
identity and presenting the client certificate both require verified backend TLS.

## Limitations

Node authorization and NodeRestriction implement a subset of upstream
rules. A kubelet can list or watch Pods using an exact `spec.nodeName`
selector for its own Node. In the [v1.37.3 comparison](specs/14-security-status.md),
both servers returned only that Node’s Pods when Pods on two nodes
changed. litek8s also rejected a kubelet setting an arbitrary label such as
`example.com/qualification` on its own Node. Stock Kubernetes allowed that
write. Use an administrator identity for custom Node labels. See
[limitations.md](limitations.md).
