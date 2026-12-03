# API request audit logging

Enable request audit logging on a server with `--audit-policy-file` and
`--audit-log-path`. The server reads an `audit.k8s.io/v1` Policy (YAML or
JSON) at startup and appends one Kubernetes `audit.k8s.io/v1` Event per
line. The policy and stage semantics follow Kubernetes v1.33.13.
[Policy matching](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/audit/policy/checker.go) · [Request stages](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/endpoints/filters/audit.go) · [Failed authentication](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/endpoints/filters/authn_audit.go) · [X.509 identity](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/apiserver/pkg/authentication/request/x509/x509.go)

```sh
litek8s install server \
  --audit-policy-file /etc/litek8s/audit-policy.yaml \
  --audit-log-path /var/log/litek8s/audit.jsonl \
  --audit-log-maxsize 100 --audit-log-maxbackup 7 --audit-log-maxage 14
```

A new `litek8s install server` service uses a built-in metadata-only
policy at `<data-dir>/audit.jsonl`. The built-in sink rotates at 16 MiB and
retains up to three backups. Use `--disable-audit` to turn it off or supply
the policy and sink flags above. Existing service definitions retain their
selected audit settings. Use `--default-audit` to opt in when starting
`litek8s apiserver` directly.

The server validates the policy and opens the file before serving.
Unknown policy keys fail validation. Restart to
reload a policy. On HA clusters, configure
each API server and collect its file separately. If the ingress and serving
peers both audit a forwarded request, their events share an `auditID`.

## Policy example

Put rules for Secrets and requests that carry other credentials before broader
rules. This policy logs Secret accesses and other common writes as metadata.
It drops the entry stage to reduce volume. A request that matches no rule is
skipped.

```yaml
apiVersion: audit.k8s.io/v1
kind: Policy
omitStages: [RequestReceived]
rules:
- level: Metadata
  resources:
  - group: ""
    resources: [secrets, serviceaccounts/token]
  - group: authentication.k8s.io
    resources: [tokenreviews]
- level: Metadata
  verbs: [create, update, patch, delete, deletecollection]
```

The first matching rule wins. Rules can match users, groups, verbs,
namespaces, API group, resource, subresource, resource name, or non-resource
URL. A `None` rule skips logging. `Metadata` records the URI, verb,
authenticated user, impersonated user when applicable, source addresses,
object reference and HTTP outcome. `Request` also includes the decoded
request object or patch for resource requests. `RequestResponse` adds the
buffered JSON response object. Watch events, stream data, and proxied response
bodies are excluded. Buffered responses over 8 MiB or the configured rotation
size, whichever is smaller, omit the response object. If a serialized event
with its request or response object still exceeds the configured rotation size,
the writer omits `responseObject` and then `requestObject` (recording
`audit.litek8s.dev/response-object` / `audit.litek8s.dev/request-object: omitted: size limit`)
so the audit outcome is still retained. Set `omitManagedFields:
true` at policy or rule level to remove managed fields from API objects in
request and response events. The policy matches the authenticated user before
impersonation. Client certificate identities record `CN`, `O` groups,
`user.uid` from one subject attribute `1.3.6.1.4.1.57683.2` (the UID
Kubernetes v1.33.13 reads by default), and
`user.extra["authentication.kubernetes.io/credential-id"]` (`X509SHA256=<sha256>`).
An empty, non-string, or repeated value of that attribute fails
authentication. The legacy userid OID `0.9.2342.19200300.100.1.1` is not
the attribute Kubernetes reads. A `resourceNames` rule sees `metadata.name`
from a field selector using stock escapes (`\,`, `\=`, `\\`), so an escaped
comma in another term does not drop the name.

The request URI includes its query string and object names. Avoid putting
credentials in URLs or names. Body logging can expose Secrets, token payloads,
or credentials stored in other objects. Metadata logs include the HTTP status
code and, for a Kubernetes Status error, its status and reason. The message
and details can include input data and are excluded from `responseStatus`.
`sourceIPs` includes supplied forwarding headers and the socket peer. Trust
the forwarded addresses only when a trusted proxy manages those headers.

## Stages and file handling

- `RequestReceived` is recorded before authorization and routing.
- `ResponseStarted` records the HTTP outcome at the start of a long-lived
  response such as watch, exec, log, port-forward, or
  `GET /litek8s/v1/logs` with `follow=true`. Following upstream v1.33.13
  `WithFailedAuthenticationAudit`, failed authentication produces only this
  stage (subject to `omitStages`) and omits `RequestReceived` and
  `ResponseComplete`. Stock's Metadata event records `responseStatus`
  `status=Failure`, `reason=Unauthorized`, `message=Unauthorized`, and
  `code=401`. At `RequestResponse`, stock also stores the generated 401
  Status as `responseObject`. litek8s keeps that stage sequence, records
  the attempted credential categories (`basic`, `bearer`, `access_token`,
  `x509`) with credential values omitted, and does not store request or
  response bodies.
- `ResponseComplete` records the final HTTP outcome. For watch, exec, log,
  port-forward, upgrades, and `GET /litek8s/v1/logs?follow=true`, it is
  recorded when the stream ends or the client disconnects. A log follow
  that is still open has not completed.
- `Panic` records an internal panic after audit processing has started.
- Global and rule `omitStages` are combined. An enabled frontend echoes the
  supplied `Audit-ID` header or generates one for correlation. Internal
  controller writes and Raft RPCs bypass HTTP request auditing. Rejected
  private agent requests produce separate metadata records.

New files are created with mode `0600` and missing directories with mode
`0700`. The server rotates at `--audit-log-maxsize` MiB (100 by default),
and names backups using a UTC timestamp, such as
`audit-2026-12-01T17-00-00.000.jsonl`. `--audit-log-maxbackup` limits the
number of backups and `--audit-log-maxage` limits their age in days. Zero
means unlimited. Retention is applied at startup and after rotation. If the
append to the new file fails, eligible backups are still removed, and a
cleanup that cannot finish stays pending until a later write. Retention
housekeeping errors are logged and counted in
`apiserver_audit_error_total` without dropping an appended event or rejecting
requests. Use a separate path per server and let litek8s rotate the active file. Writes
complete when accepted by the operating system. The sink does not fsync
each event.

The default `--audit-log-mode blocking` waits for the local file write
and serves the request if that write fails. `blocking-strict` returns
HTTP 500 before routing if writing a selected `RequestReceived` event
fails. Keep that stage when using strict mode. Later failures cannot undo
an API response or an already applied mutation. Stream closure events
are queued without waiting and can be dropped if the queue is full. The
server emits rate-limited diagnostics without event payloads and reports
`apiserver_audit_event_total`, `apiserver_audit_error_total`,
`apiserver_audit_requests_rejected_total`, and
`litek8s_audit_log_queue_dropped_total` on `/metrics`. Alert on failures
and provision disk space for the policy's volume. Recent delivery
errors also appear as `AuditSinkUnhealthy` in `/litek8s/v1/security`.

The local file output uses v1 JSON with size-based rotation. Audit webhook
delivery is a separate follow-up.

## Verification

`cargo test --test audit` exercises real HTTP requests and a temporary file
for identity, Secret redaction, outcomes, stage filtering, watch shutdown,
rotation, and the two sink failure modes.

Run the paired benchmark with a release build and an optional base binary.
It uses a temporary `LITEK8S_HOME` and WAL, sends synthetic Secret writes
over a persistent connection, verifies both events per write, and reports
p50/p95/p99 latency and bytes per write. `--in-memory` removes WAL cost.
Use `--rotate-mib 1` to measure rotation during the workload. The fixture
verifies records across the active file and rotated backups in that run.

```sh
python3 bench/audit-log.py target/release/litek8s --pairs 3 --writes 1000
```

To compare against stock Kubernetes, start a disposable v1.33.13 API server
with the example policy and local log flags. Remove the global `omitStages`
line so both stages are visible. Repeat with litek8s, using an authenticated
administrator context for each server.

```sh
kubectl --kubeconfig "$TEST_KUBECONFIG" create secret generic audit-reference \
  --from-literal=sample=synthetic-audit-reference-value --dry-run=server
jq -c 'select(.objectRef.resource == "secrets" and .verb == "create") |
       {auditID, stage, user, objectRef, responseStatus, requestObject, responseObject}' "$AUDIT_LOG"
```

The records for that request should share an audit ID and report the
authenticated actor. The completion should name `audit-reference` and
report HTTP 201. Both records should omit the request and response objects.
