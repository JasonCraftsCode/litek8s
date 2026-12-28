# litek8s for LLM agents

An agent that knows Kubernetes already knows most of litek8s: it serves the
real API, so kubectl and Helm work. What it cannot guess is litek8s's own
surface (dev clusters, the Docker socket, built-in metrics/logs/alerts, HA
and node join) and where litek8s differs from upstream. Three pieces cover
that:

1. **`litek8s mcp`**: an MCP server in the same binary, with tools that
   answer in structured JSON and guardrails.
2. **The agent skill** (`skills/litek8s/`, printed by `litek8s skill`):
   when to use litek8s vs kubectl, workflows, PromQL recipes, differences
   from upstream, troubleshooting.
3. **`-o json`** on the litek8s-specific commands: `dev status`, `dev list`,
   `query`, `alerts` (and its subcommands), `logs`.

For one task, use `litek8s skill --list` and then read just the matching
reference, such as `litek8s skill troubleshooting`. On the web,
[/llms.txt](https://litek8s.dev/llms.txt) links to individual Markdown pages.

## Claude Code

```bash
claude mcp add litek8s -- litek8s mcp                       # all tools
claude mcp add litek8s -- litek8s mcp --context litek8s-dev # pin a default cluster
claude mcp add litek8s-ro -- litek8s mcp --read-only        # no apply/delete/cluster changes
litek8s skill --install ~/.claude/skills                    # the skill, for every project
litek8s skill --install .claude/skills                      # or for this project only
```

Other MCP clients: the server speaks MCP over stdio (JSON-RPC, one message
per line), protocol versions 2025-06-18, 2025-03-26 and 2024-11-05:
`{"command": "litek8s", "args": ["mcp"]}`.

## Tools

| tool | what | changes things |
|---|---|---|
| `agent_run_*` | [Simulated and trusted Jobs](#isolated-agent-runs), status, logs, reports and cleanup | start, step, retry, cancel (with `confirm`) |
| `clusters_list`, `cluster_status` | dev clusters: running, server, context, Docker socket, nodes, pods, memory | |
| `cluster_up` | start/create a dev cluster (`nodes`, or one stopped worker with `node`), wait for Ready; adds context `litek8s-<name>` without switching | yes |
| `cluster_down`, `cluster_delete` | stop / delete a dev cluster (or stop one worker) | yes, `confirm` |
| `contexts_list` | kubeconfig contexts; `probe: true` tells which are litek8s | |
| `get` | a table like `kubectl get` (server columns), or one object with its events and owner chain | |
| `describe` | `kubectl describe` text plus the owner chain | |
| `events` | events of a namespace or object, newest last | |
| `diagnose_pod` | why a pod is not Ready: findings with cause and next step, conditions, container states, last exit, probes, node readiness, events, owners, current and previous logs | |
| `apply` | server-side apply of YAML/JSON (text or file), `dry_run` | yes |
| `delete` | delete one object | yes, `confirm` |
| `pod_logs` | one container's last lines (`previous`) | |
| `logs_search` | the built-in log search across pods and nodes, including deleted containers | |
| `query`, `query_range` | PromQL on the built-in metrics | |
| `alerts_list`, `alert_silence`, `alert_unsilence` | alerts and silences | silences |
| `applications_list`, `application_status` | Argo CD Applications (`argoproj.io`, whichever controller reconciles them): sync, health, revision, last operation, conditions; one app's resources that are out of sync, not healthy or to be pruned, with health messages (read from the live objects where the status has none, as with Argo CD v3: `health_from: live object`), its operation's failed resources, history and events | |
| `application_diff` | what differs from git, per resource: a unified diff (`-` live, `+` git) of the fields git sets, from the Secret `<app>.diff` its controller publishes (see docs/ui.md); with Argo CD, which publishes none, it says so | |
| `application_sync` | write the sync operation the argocd CLI writes (the app's sync options, `prune`, `revision`), `wait_seconds` for its result; without `confirm` it lists what is out of sync and what would be pruned | yes, `confirm` |
| `application_refresh` | the refresh annotation (`hard` too); answers once the controller has taken it | yes |
| `docker_ps`, `docker_images`, `docker_logs` | a dev cluster's Docker API | |

Kubernetes API tools accept `context` (default: `--context`,
else like `litek8s ui`: `$KUBECONFIG`'s current context, else the running
default dev cluster). Docker tools take `cluster`.

Use `resources/list` to discover the documents embedded in this build.
Fetch a single URI with `resources/read`, for example `litek8s://docs/auth.md`
or `litek8s://skill/references/troubleshooting.md`.

## Guardrails

- **litek8s only.** Before the first call to an API server (and again
  every minute) the server reads `/version` *without credentials* and
  refuses unless `gitVersion` carries `+litek8s`. A kubeconfig's exec
  plugin (cloud logins) therefore never runs for a server that is not
  litek8s, and a context pointing at a production cluster is refused with
  a message saying to use kubectl. Docker tools refuse an engine whose
  `/version` platform is not `litek8s`.
- **Confirmation.** `delete`, `application_sync`, `cluster_down` and `cluster_delete` change
  nothing without `confirm: true`; without it they answer what would happen
  (`would_delete`, the cluster's status). The tools carry MCP annotations
  (`readOnlyHint`, `destructiveHint`) so clients can ask the user.
- **`--read-only`** leaves out every tool that changes something.
- **Size.** A result over `--max-output` characters (20000) is cut: lists
  keep their head, logs and events their newest entries, and `_truncated`
  says how to narrow the request.
- **No stdout leaks.** Dev cluster commands run as child processes with
  their output captured into the result.
- Only `cluster_up` with `switch_context: true` switches the kubectl context. The Docker context stays unchanged.

## Example: a broken pod

```text
> diagnose_pod {"context": "litek8s-demo", "namespace": "default", "selector": "app=web"}
{"pod": "default/web-7c9f-abcde", "ready": false, "phase": "Running",
 "findings": [{"severity": "error", "reason": "CrashLoopBackOff",
   "message": "container web keeps exiting (4 restarts); last exit code 1 (Error: application error (see its logs))",
   "next_step": "Read previous_logs below: the reason it exited is usually in its last lines."}],
 "containers": [...], "owners": [{"kind": "ReplicaSet", ...}, {"kind": "Deployment", "status": "ready 0/1"}],
 "events": [...], "logs": {"web": {"previous_logs": ["Error: DATABASE_URL is not set"]}}}
```

litek8s records the kubelet's container events (Pulled, Created, Started,
`Unhealthy` with what the probe checks, `Killing`, `BackOff`, `Failed` for
pulls; repeats counted on one Event), and the diagnosis also reads
container states, last terminations and probe specs, which say more.

## Isolated agent runs

Use `litek8s agent-run` to rehearse one operation, publishing a synthetic report. **Choose `mock` for a simulation.** The separate `trusted-oci` profile launches a real Job. In mock mode the client submits a dedicated ServiceAccount and suspended Job with `dryRun=All`. It never starts a Pod, pulls the placeholder image, calls a provider or creates a credential. The simulated worker advances only on `step`. No controller, poller or daemon is installed.

Use a disposable context. In the following shell example set `CTX` and `NS` to its context and namespace. Keep the same kubeconfig, litek8s home and principal for the CLI and MCP server.

```sh
agent_demo() { litek8s agent-run --context "$CTX" -n "$NS" "$@"; }
queued=$(agent_demo start --profile mock --seconds 900)
id=$(echo "$queued" | jq -r .run_id)
attempt=$(echo "$queued" | jq -r .attempt_id)
agent_demo template "$id"
agent_demo step "$id" "$attempt"   # running
agent_demo step "$id" "$attempt"   # waiting_for_approval
agent_demo status "$id"
```

Review the principal, action, arguments and expiry. To authorize that exact operation, set `DIGEST` to the reviewed `approval_digest` and continue in the CLI.

```sh
agent_demo approve "$id" "$DIGEST"
agent_demo step "$id" "$attempt"   # reserve, dispatch and lose the reply
next=$(agent_demo retry "$id" "$attempt")
attempt=$(echo "$next" | jq -r .attempt_id)
agent_demo step "$id" "$attempt"   # start the replacement
agent_demo step "$id" "$attempt"   # reconcile by operation ID
agent_demo step "$id" "$attempt"   # clean up
agent_demo logs "$id"
agent_demo export "$id"            # JSON report on stdout
```

To stop early use `agent_demo cancel "$id"`. This immediately fences the attempt. Run `step` with the current IDs to reconcile any receipt and finish cleanup. The deadline also invalidates the lease. Check `phase` and `cleanup_pending` separately. Only lifecycle events are logged. The manifest hashes the compact JSON report. An unknown outcome without a receipt pauses in `review` with funds reserved. Do not replay it.

MCP exposes `agent_run_start` (send `namespace` and `profile`), `agent_run_status`, `agent_run_template`, `agent_run_logs`, `agent_run_export`, `agent_run_step`, `agent_run_retry` and `agent_run_cancel`. Pass `namespace` and `run_id` after start, plus `attempt_id` for step and retry. Cancellation requires `confirm: true`. Approval is CLI only. Use a separate human-controlled terminal. The mock assumes a trusted local account. Read-only MCP hides start, step, retry and cancel. Read tools can refresh the local journal, including observed expiry, Job status and the saved result. They never change cluster resources.

Each call uses SelfSubjectReview, SelfSubjectAccessReview and reads the target and `kube-system` namespaces for their UIDs. Grant namespace Job create and update plus ServiceAccount create to start the mock. Mock approval requires a human principal with Job update. A ServiceAccount cannot start or approve a mock run. Use Job get for inspection and export, get and create for active mock steps, create for retries, get and delete for cancellation and cleanup, and Pod list plus Pod log get for logs. Use RBAC for separate identities. AlwaysAllow identifies unauthenticated clients as the development administrator.

Both profiles share two slots per local namespace journal. Trusted Jobs keep a slot through cleanup, even after expiry. The mock allows three retries per run. The template requests and limits 250m CPU, 128 MiB of memory and 64 MiB of ephemeral storage with a fresh `emptyDir`. There is no PVC reuse. Runtime is 1–3600 seconds. Defaults for `--cost-micros`, `--tokens`, `--requests` and `--outbound-bytes` are 100, 128, 1 and 1024. These are also the minimum reservation for the single operation. Actual use is 42, 64, 1 and 256. Retries retain the original budget and deadline. Keep the journal in the data directory under `agent-runs/` until all runs are terminal and cleaned up. To roll back, stop using the command and archive the directory. The mock creates no cluster state to migrate.

**Qualification boundary.** Hardened Pod, gVisor, dedicated VM and dedicated node requests fail closed. Local verification with `LITEK8S_HOST_TRUST` alone cannot attest a worker. On a worker using `LITEK8S_IMAGE_TRUST`, authorize the digest for the new ServiceAccount UID, namespace UID and cluster UID. An untrusted backend needs verified host and image policy, the live ServiceAccount and Pod UIDs, and enforceable resource, storage and gateway leases. The mock template carries the route, run and attempt annotations and a single 600-second token projection for `litek8s.dev/egress`. The IPv4 crun guard does not qualify VM TAP traffic. Live providers, VM isolation, browser profiles, partitioned node cleanup and cross-host accounting remain untested. Run `dev/cargo test --lib agent_runs` and `dev/cargo test --test mcp agent_runs` for the simulation and in-process API tests.

### Trusted OCI Jobs

**This profile runs a real image.** In a trusted namespace, an administrator can set the Namespace annotation `litek8s.dev/trusted-agent-image` to an approved immutable image such as `registry.example/team/batch@sha256:<64 lowercase hex digits>`. Specify a registry hostname with a dot, localhost or an explicit port, such as `registry:5000/team/batch`. Use a trusted registry and an image whose default entrypoint runs as UID 65532 with a read-only root and writes only to `/workspace`. Restrict Namespace writes and admission changes to trusted administrators. Choose an image safe to execute more than once because Kubernetes can replace a Pod even with Job retries disabled.

If `LITEK8S_HOST_TRUST` is set on the client, submission requires a verified local release and records its revision. To check [signed image grants](registries.md#authorize-pod-images) before activating the Job, also set `LITEK8S_IMAGE_TRUST` on the client. Start then returns `waiting_for_approval` with the new `job.account_uid`. Provision a signed grant for that UID, `owner.cluster_uid`, `owner.namespace_uid`, the exact repository and digest. Use `step` to verify it and release the Job. A missing or invalid grant keeps the Job suspended. Keep image authorization enabled independently on each worker.

With the same shell function and an explicitly selected trusted context, use the following commands.

```sh
job=$(agent_demo start --profile trusted-oci --seconds 300)
id=$(echo "$job" | jq -r .run_id)
attempt=$(echo "$job" | jq -r .attempt_id)
agent_demo status "$id"
agent_demo logs "$id"
agent_demo step "$id" "$attempt"
agent_demo export "$id"
```

Repeat `step` until a terminal phase and `cleanup_pending: false`. Use `cancel` to request deletion early. A suspended Job owns a fresh ServiceAccount. The client checks the approval again before activation. By default the Pod gets the same resource limits, no token, no provider grant and no gateway route. Ordinary namespace networking applies. There is no isolation guarantee for untrusted code. The client refuses untrusted or isolated namespaces, provider dispatch, mock action approval and retries on this profile. The Job deadline remains active without the client.

An administrator can also pin `litek8s.dev/trusted-agent-route` on that Namespace for the experimental single-node IPv4 crun proxy. With this setting the Job projects a 600-second `litek8s.dev/egress` token at `/var/run/litek8s/egress/token`. Enforce restricted Pod security and configure a route with the actual `run`, `attempt` and `jobUid` in addition to the cluster, namespace, ServiceAccount and Pod bindings. Naming a route grants no access by itself. The proxy checks live ownership and approvals on each request.

To share an external **Agentgateway** across trusted Jobs, use RBAC, crun and the built-in single-server IPv4 network. Set `LITEK8S_EGRESS_CONFIG` before server startup. Use a server-owned mode `0600` file and the actual bridge IPv4 address. For example, use `{"listen":"10.42.0.1:8444","agentGatewayRoute":"tools","routes":{}}` for the `tools` route. Run your own TLS gateway at that address. This mode excludes fixed routes.

Alongside the approved image, set the Namespace annotations `litek8s.dev/trusted-agent-route=tools` and `litek8s.dev/trusted-agent-gateway=agentgateway`. The projected token lasts 600 seconds and has audience `litek8s.dev/agentgateway`. The gateway must validate signature, issuer, audience, expiry and attempt identity on each request. It also owns provider credentials, quotas and upstream selection. litek8s restricts Pod traffic and removes the network sandbox on loss of approval or ownership. Withdrawing access cannot undo a request already accepted by the provider. This mode remains limited to trusted Jobs.

Status records the terminal result and manifest. Export returns a JSON execution report with the image, Job UID, phase and counts. A successful image may write a small JSON object such as `{"items":7,"errors":0}` to `/dev/termination-log`. Only those two unsigned 32-bit counts are exported in `output`. The workspace is disposable. Logs show lifecycle events and, before cleanup, only the exact container lines `agent: started`, `agent: finished` and `agent: failed`. Other lines are redacted. Trusted start requires Job and ServiceAccount create plus the permissions for step and cancel. Those two commands require Job get, patch and delete, ServiceAccount get and delete and Pod list. They can finish cleanup after create access is revoked. Cancellation remains `cancelling` until the API confirms the Job, owned Pods and ServiceAccount are gone. Explicit provider budget flags are rejected for trusted Jobs. A result finalizer retains the Job past its TTL until the client saves the report and runs cleanup. If submission is interrupted, use the IDs from the error with status and step. Finish cleanup before removing the client or journal. If the journal is lost, an administrator must inspect the Job and its owner UIDs, save any needed result and remove the `litek8s.dev/agent-result` finalizer before deletion.

### Signed Job fixture

On a fresh disposable Linux ARM64 [small host](../CONTRIBUTING.md#small-host-fixture)
with crun, kubectl, Python and OpenSSL, run
`sudo python3 bench/node/agent_runs.py --disposable-vm PAIR CACHE`.
Use a directory containing `litek8s` and `litek8s-shim` for PAIR and the
pinned BusyBox resource image archive for CACHE. The fixture creates a local
signing key, verifies both executables, checks that a missing grant holds
the Job, signs the new account's grant, runs BusyBox and verifies export
and removal of the Job, Pod and account. Destroy the guest after the test.
The ephemeral key tests enforcement only. It provides no release provenance.

Copy `bench/node/resource-sample.py` beside the fixture to use `--evidence FILE`. It records the server and observed monitors every 10 ms and accounts for short-lived litek8s CLI CPU separately. Add `--restricted` in a separate fresh guest with the IPv4 workload guard to check a route and 600-second token projection with no upstream grants. The BusyBox Job makes no provider request.

## `-o json`

```bash
litek8s dev list -o json            # {"clusters": [...], "environment": {...}}
litek8s dev status --name ci -o json
litek8s query 'up' -o json          # the Prometheus API's data object
litek8s alerts -o json              # active alerts (--all for resolved too)
litek8s alerts silences -o json
litek8s logs -l app=web --since 1h -o json   # one JSON object per line
```

## Tests

Unit tests next to the code (`src/mcp/*`: schemas, guardrails, truncation,
diagnosis rules); `tests/mcp.rs` drives `litek8s mcp` over stdio against an
in-process API server (no Docker), including the refusal of a non-litek8s
server. `compat/agents-e2e.sh` is the whole loop with a real agent: a
throwaway dev cluster with a crash-looping and a never-ready Deployment,
Claude Code headless (`claude -p`, only the litek8s MCP tools allowed, the
skill installed), and a check that its answer names both causes
(`DATABASE_URL` from the previous logs, the probe's port 8080).
