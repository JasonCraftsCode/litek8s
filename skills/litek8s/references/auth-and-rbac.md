# Authentication and RBAC on litek8s servers

Servers and new dev clusters use verified HTTPS and RBAC by default.
Use the generated kubeconfig. See `litek8s://docs/auth.md` for details.

## Modes (`--authorization-mode`)

- `RBAC` (servers' default): 401 without valid credentials, 403 when denied.
- `RBAC-audit`: decides, logs `RBAC-audit: DENY ...` / `would reject ...`, allows.
- `AlwaysAllow`: permissive authorization for explicit compatibility.

## Identities

- kubectl/Helm/`litek8s ui`: client certificate from the cluster's client CA
  (CN user, O groups). Admin contexts written by `cluster apply` /
  `install --ssh` / `/etc/litek8s/kubeconfig.yaml` = `system:admin` in
  `system:litek8s:administrators` for seven days.
- Pods: their service account token (audience checked).
- Workers use per-node credentials after enrollment. Keep worker and
  server invitations separate. See `litek8s://docs/ha.md` for peer mTLS.
- `kubectl auth whoami` and `kubectl auth can-i ... --as=...` answer for real.

## Symptom → fix

| Symptom | Cause | Fix |
|---|---|---|
| 401 or expired admin certificate | stale credentials | For dev, repeat `litek8s dev up --name N --no-switch`. For servers, check the local context and renew with `litek8s server credentials` on the server. Refresh local copies. |
| context works, then 401 again after `cluster apply` | an older `litek8s` CLI on PATH rewrote the token | upgrade the CLI (lkcloud uses `litek8s` on PATH or `LITEK8S_BIN`) |
| a pod/controller gets `403 Forbidden ... cannot <verb> resource ...` | its service account has no Role for that (worked only because everyone was admin) | add a Role/RoleBinding (or ClusterRole/Binding) for exactly that access; verify with `kubectl auth can-i <verb> <resource> -n <ns> --as=system:serviceaccount:<ns>:<sa>` |
| unsure what will break before enforcing | — | run `RBAC-audit` for a day, then `journalctl -u litek8s-server | grep "RBAC-audit: DENY"` on the server |
| want to see denials in `RBAC` mode | — | `journalctl -u litek8s-server | grep -E "RBAC: forbidden|authentication failed"` (one line per user and kind of access) |
| an aggregated API answers 403 | the extension rejected the forwarded user or its APIService disables backend TLS verification | configure the APIService CA bundle and check the extension’s delegated authorization |

Cluster-scope bindings to `admin`/`edit` (CI runners, workflow servers) now
really grant reading Secrets in every namespace: suggest RoleBindings instead.
