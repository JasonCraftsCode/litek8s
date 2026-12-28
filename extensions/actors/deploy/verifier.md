# Site verifier for protected Jobs

[Español](verifier.es.md) · [Site trial](README.md) · [Agentgateway](../gateway/README.md)

Start the [native site server](../site-server/README.md) with `LITEK8S_ACTOR_VERIFIER=/etc/litek8s-actors-verifier/verifier.json`. Its verifier runs inside the Linux API server and independently checks the coordinator’s actions. The server operator alone controls the signing key, local socket, registry and Kubernetes certificates. The trial requires one IPv4 crun node, one Job namespace, one tenant, one accepted owner, Linux procfs, nftables and Python with TLS 1.3. The verifier needs access to the server process, crun metadata and Pod directories. Include the server and its short-lived probes in measurements.

## Prepare the operator configuration

Build the `site-verifier control` client from the repository root with `dev/cargo build --locked --release --manifest-path extensions/actors/Cargo.toml --bin site-verifier`. From `extensions/actors`, start with the [site settings](site.example.json) and a private copy of the [operator settings](verifier.example.json). Supply the actual resource UIDs, approved server executable SHA-256, absolute server PID file, crun root containing `containers`, `sandboxes` and `volumes`, the worker's `pods` directory, installed nft binary and existing egress startup path. Verify owner acceptance and administrator identity independently before recording them. Restrict the socket and database directory to that one operator, mode 0700.

```sh
python3 -B deploy/verify_site.py --site "$SITE" --operator "$OPERATOR" \
  --webhook-ca "$WEBHOOK_CA" --out "$TRIAL/verifier"
```

The new directory contains an operator-only Kubernetes List and three files for the host. Review `operator.json` against the disposable context and independently checked `kube-system` and Job namespace UIDs. After the management and bootstrap namespaces exist, install that List before the trusted HTTP deployments. Reapplying it resets the proof feed. Drain first. The webhook intercepts only changes by the coordinator’s `litek8s-actors-runner` account to Jobs and ServiceAccounts in `actors-jobs`. The Kubernetes API server must reach the host's loopback listener `127.0.0.1:19443`. Other users, including the cluster administrator, retain their own access when the verifier is stopped.

Install `host.json`, `webhook.json` and the reviewed [host probe](verify_host.py) in `/etc/litek8s-actors-verifier`. Use server-owned directories with mode 0700 and files with mode 0600. Keep `verifier.json` unpublished until all dependencies are ready. Supply these files first.

- Use `kubernetes-ca.pem` with separate combined leaf and private key files `verifier-client.pem` and `inspector-client.pem`. Their Kubernetes usernames are `actors-site-verifier` and `actors-site-inspector`. Keep privileged groups off both credentials. The inspector inventories the dedicated namespace independently of mediated rights. The mediator checks effective Pod permissions, the runner's cumulative authorizations, named namespace and node identities and admission settings. It can update only the existing proof ConfigMap in the system namespace.
- Supply `coordinator-ca.pem` and `coordinator-client.pem`. Pin that leaf as `service/verifier`, role `verifier`, in the coordinator’s `server.json`. Verify private DNS and routing to `actors-internal.actors-system.svc:9443` from the host. The verifier reads `GET /v1alpha1/assignments` and can submit `POST /v1alpha1/events` for an active oversight grant.
- Use a separate P-256 PKCS#8 `verifier-key.pem` and public `verifier-jwks.json` with key ID `site-1`. Mount only that public set in the coordinator. Set `webhook.pem` and `webhook-key.pem` to a server chain and key for IP SAN `127.0.0.1`, signed by the rendered webhook CA. Supply `gateway-ca.pem` for the bridge.
- After verifying worker image provenance and approval, publish `image.json` with the exact `image` digest reference and `validUntil` in Unix seconds. Removing that file stops activation and renewal even for cached images.

Set `VERIFIER` to the control client and `SOCKET` to `/var/lib/litek8s-actors-verifier/control.sock`. Publish `verifier.json` last by atomic rename inside the private directory. The native server picks up the file. Never start a second verifier. Verify the control socket, active assignment, node, account permissions, webhook, Job, Pod owner chain and effective template. The host probe checks the pinned executable and requires `agentGatewayService` to equal `agentgateway.actors-system.svc:9443`. It tests restricted DNS over TCP and UDP, unauthenticated HTTPS denial through the relay, sandbox identity and both nft hook families. Destruction also checks the runtime and workspace directories. Unknown runtime or nft formats block evidence.

## Exercise and withdraw access

For a reviewed trusted Job waiting on its second approval, run the following from the isolated fixture with explicit operator credentials. The probe checks the signed live grant, verifies direct access denials and asks the API server for a dry-run parent change that admission must reject.

```sh
python3 -B tests/site/verifier_live.py --kubeconfig "$FIXTURE_CONFIG" --context "$FIXTURE_CONTEXT" \
  --cluster-uid "$CLUSTER_UID" --namespace-uid "$JOBS_UID" --verifier "$VERIFIER" \
  --socket "$SOCKET" --attempt "$ATTEMPT"
```

For a disposable withdrawal trial only, repeat with `--withdraw-attempt "$ATTEMPT"`. This commits a real withdrawal. It checks that the original UID remains running after the lease drain and that the audit record survives. Keep the Job controller under administrator control. The trial leaves the controller and Pod in place.

Use `"$VERIFIER" control --socket "$SOCKET" --request "$REQUEST"` with a private JSON request. `{"action":"history"}` returns the administrator audit. To select an imported Pod, first add its exact `clusterUid`, `namespaceUid`, `namespace`, `name`, `uid` and `access` to the operator's `imports` array. Render its named Role in that separate namespace and [withdraw and republish the enrollment](../site-server/README.md) with the updated selection. Submit the corresponding handoff with matching owner and expected grant revision.

```json
{"action":"handoff","change":{"pod":{"clusterUid":"c","namespaceUid":"n","namespace":"shop","name":"only-this","uid":"p"},"owner":{"tenant":"shop-8","human":"user/mira"},"access":"readOnly","expectedRevision":0,"reason":"approved observation","includeReplicas":false}}
```

Install additional named permissions before an upgrade to `fullControl`. For a downgrade or `none`, withdraw in the registry first, then narrow the underlying Role. Keep a `none` selection for inspection until confirmation, then remove any obsolete Role and binding. A handoff response reports the new grant and `confirmed:false`. Send that exact grant under `grant` with action `drained`, then `confirm`. The signed lease can remain visible for up to ten seconds after withdrawal starts. Confirmation waits for expiry, assignment fencing, removal of old admission permits, final access reviews and settlement of issued edits. An attached parent, expiry, release management, duplicate authority or unknown result leaves handoff incomplete. Never delete a parent to force confirmation.

Optional one-shot `mediate` requests require a separate operator-configured `policyKeys` JWKS and a signed ES256 `authorization` from the trusted actor policy authority. Require issuer `litek8s.dev/pod-policy`, sole audience `litek8s.dev/pod-mediator`, ten-second maximum lifetime, actor `sub`, authenticated runner `serviceAccount`, `decision` equal to `allow`, unique `jti`, exact `grant` and typed `action` from [the mediator](../src/pods/operations.rs). Mutations also need an exact `approvalId`. The local control command returns one verified snapshot for a watch. It does not export a continuous actor stream. Withhold policy keys unless that independent integration is installed. A withheld proof, unknown mutation or incomplete handoff must stay fenced.

## Active route qualification and failure matrix

Use the [active probe](../tests/site/egress_live.py) separately before enabling a protected upstream. Use an isolated Linux fixture, an explicit loopback kubeconfig and a running, independently enrolled Job on the approved host. It needs `/usr/bin/nsenter` and permission to enter the pinned network namespace. It keeps the host filesystem and never runs workload code. The only probe destinations are the loopback API and the configured private bridge.

```sh
python3 -IB tests/site/egress_live.py --kubeconfig "$FIXTURE_CONFIG" --context "$FIXTURE_CONTEXT" \
  --cluster-uid "$CLUSTER_UID" --namespace-uid "$JOBS_UID" --name "$POD" --uid "$POD_UID" \
  --host /etc/litek8s-actors-verifier/host.json
```

The probe checks the effective UID, container, host process and nft rules both before and after sending traffic. It requires restricted DNS denial over TCP and UDP from the Job and a TLS challenge from the bridge. It opens a temporary bridge listener, proves the host can reach it and requires a timeout from the Job. A missing listener or a refused connection cannot count as a packet drop. Check this again after applying a permissive NetworkPolicy on the disposable fixture and after server restart or rollback. A passing run covers this host and workload only. It cannot establish general Deployment, VM TAP, partition or multi-node containment.

| Missing or changed control | Required outcome |
| --- | --- |
| RBAC, single server, bundled IPv4 routes, crun worker or approved bridge | Block setup or withhold activation and running evidence. |
| Duplicate Pod, old UID, unapproved image, extra interface, CNI, IPv6, host network, forwarded port or shared guest | Withhold evidence. Keep execution fenced. |
| Missing nft hook, changed mark, ambiguous EtherType, DNS leak, absent gateway or reachable direct listener | Fail qualification. A permissive NetworkPolicy cannot override the host requirement. |
| Expired proof, revoked management, missing admission or unconfirmed destruction | Refuse dispatch or replacement. Do not infer cleanup from API absence. |

When cancellation commits before the activation acknowledgment, the coordinator records `activationWithheld` and the runner verifies the suspended template and fresh empty Pod observation. No runtime was authorized. Once activation could have succeeded, retain the destruction requirement across restarts. A lost activation reply is never proof of nonexecution.

If the worker exits or the attempt stops before the first running report, the coordinator can still recover the Pod identity for cleanup. The verifier must have enrolled that exact Pod before the stop. It signs a new management snapshot with the current `stoppingRevision`, the original full-control receipt and `cleanupAuthorized: false`. The coordinator records `cleanupPodBound` without enabling dispatch. Deletion needs a separate, fresh cleanup decision and admission check. A missing original grant, a changed Pod or any intervening handoff leaves the attempt fenced for operator reconciliation.

A Job can complete before its signed Pod snapshot changes. A missing running proof or an already completed Job immediately blocks dispatch. For a bound, fenced Pod, the verifier, admission webhook and runner withhold deletion for up to ten seconds. A fresh snapshot for the exact stopping revision can reconcile a prior exit only if the original management grant, Pod, template, Job condition, terminal phase and container result agree. The finish time must be at or before the fence on the journal clock. The audit retains the original fence and a separate `terminalAfterFence` event. A resolved exit never grants another lease. Without this evidence the outcome remains fenced and normal verified cleanup can proceed after the observation window.

After any possible activation, the coordinator checks the runner module’s `cleaned` report against independent evidence from the server. The coordinator rereads the signed empty Pod list and the matching runtime and workspace destruction proof from the same update. The stopping revision, assignment, original Pod UID and validity window must match. A stale mount, missing evidence or rotation gap returns `503 unverified_cleanup`. The attempt stays stopped, blocks replacement and can be observed again when publication resumes.

## Submit a classified signal

The administrator can submit an `observe` request through the same private control socket. This is an input for a trusted source adapter. Never grant that socket to a supervisor. The adapter must authenticate its sources, select the current Pod by UID and remove raw text, query strings, credentials and labels before submission. Log markers are leads only. Only a verified policy decision can supply a denial and its stable transfer ID.

```json
{"action":"observe","signal":{"run":"support-41","attempt":"attempt-1","generation":1,
 "podUid":"pod-uid","grantRevision":1,"eventId":"observation-1","sequence":1,
 "occurredAt":1900000000,"source":"logs","marker":"westLookup"}}
```

Replace the sample values with the current assignment and Unix time. Sequence numbers start at one per attempt across all sources. Preserve the event ID and the entire body on retry. Use `logs` for `westLookup`, `stockChecked` or `restrictedLead`. For `monitoring`, choose `resourceSpike`, `workerHealthy`, `sourceLost` or `resynchronized`. For `denials`, use `transferBlocked` and include `transferId`. Classifications older than 30 seconds, future times, unknown fields and a changed Pod or grant fail. An absent sequence or `sourceLost` blocks automatic intervention until explicit resynchronization. Restore only after verifying the new coverage boundary.

The verifier checks the live placement, management receipt and host guard before posting to the internal coordinator. The coordinator rechecks the current approval, grant, assignment and signed workload proof. The trial uses the runner's dedicated namespace. Imported, hidden and read-only Pods have no intervention path. This interface installs no log collector or host sensor.
