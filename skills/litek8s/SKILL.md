---
name: litek8s
description: Operate litek8s Kubernetes clusters, diagnose pods, query built-in observability, and use the dev Docker API. Use for litek8s commands, contexts or sockets.
---

# litek8s

Use kubectl or Helm for standard Kubernetes work. Use `litek8s` or its MCP
tools for local clusters, diagnosis, metrics, logs and Docker.

- Verify the target with `contexts_list` or `cluster_status`. Name the context
  on each call. Never redirect a refused operation to another cluster.
- Use a dedicated scratch cluster. `cluster_up` leaves the current context
  unchanged by default. Select its reported Docker socket on each command.
- Preview `delete`, `cluster_down`, `cluster_delete` and `application_sync`
  without `confirm`. Ask before deleting user data. Never delete a cluster
  you didn't create in this task. Use `confirm: true` only when authorized.
- Start pod investigations with `diagnose_pod`. Narrow truncated responses
  by namespace, selector, time range or limit.

## Read one reference when needed

Use `litek8s skill <name>` or `litek8s://skill/references/<name>.md`.

| Task | Reference |
| --- | --- |
| Local clusters, workers and images | [dev-clusters](references/dev-clusters.md) |
| Pod failures and startup problems | [troubleshooting](references/troubleshooting.md) |
| PromQL, log search and alerts | [observability](references/observability.md) |
| Docker builds and Compose | [docker](references/docker.md) |
| Joining nodes and Raft | [ha-and-join](references/ha-and-join.md) |
| Credentials, 401 and 403 | [auth-and-rbac](references/auth-and-rbac.md) |
| Kubernetes compatibility | [differences](references/differences.md) |

For tool arguments use MCP `tools/list`. For GitOps, start with
`applications_list` and `application_status`. See `litek8s://docs/agents.md`
for the tool catalog and `litek8s://docs/litecd.md` for litecd.
