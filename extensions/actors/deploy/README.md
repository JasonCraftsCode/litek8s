# Spec 17 site trial

[Español](README.es.md) · [Design](../../../docs/specs/17-actor-extensions.md) · [Qualification gates](../../../docs/specs/17a-actor-implementation.md)

These manifests target an isolated, single-server Linux trial. They do not qualify a live site. Start with management. The execution profile requires site-specific host evidence and a gateway with request signing. The renderer does not contact a cluster, create credentials or alter a host route.

## Prepare and inspect management

Use Python 3.9 or newer from `extensions/actors`. Make a local copy of [site.example.json](site.example.json) outside the repository. Replace the example digests with approved release artifacts. Set `encryptedStorageClass` to a class with verified encryption, retention and backup. A class name or a PVC alone proves none of these properties. The synthetic catalog currently accepts only `shop-8`. Management needs only `tenant`, `image` and `encryptedStorageClass`.

```sh
python3 -m unittest discover -s tests/site -v
python3 deploy/render.py management "$SITE" > "$TRIAL/management.json"
```

Inspect the generated Kubernetes List. There is one coordinator, one ClusterIP Service, a Recreate rollout, one PVC and no cluster credential. The coordinator egress policy denies outbound connections. Grant private client access only from namespaces labeled `actors.litek8s.dev/client=true`. Verify enforcement after admission. TCP readiness alone does not establish mTLS or journal health.

Use a disposable kubeconfig. Verify its context and the `kube-system` UID independently. Apply only reviewed objects to this fixture. The operator creates each dedicated namespace and provisions the referenced Secrets before starting the Deployments. Never copy the operator kubeconfig, signing keys for the host or gateway, or provider credentials into a Job. Installation grants no actor rights.

### Credential layout

Each service uses its own `actors-<role>-tls` Secret mounted at `/etc/actors/tls`. Supply `server.json`, `server.pem`, `server-key.pem` and `client-ca.pem` for every server. The leaf certificate SANs must match the Service names. Use private trust roots separate from Kubernetes. The following management transport example needs real DER leaf SHA-256 pins, separately verified people, purpose-specific credentials and the site's exact origins.

```json
{
  "purpose": "management", "listen": "0.0.0.0:8443",
  "serverCert": "server.pem", "serverKey": "server-key.pem", "clientCa": "client-ca.pem",
  "allowedHosts": ["actors.actors-system.svc:8443"],
  "allowedOrigins": ["https://client.example"],
  "enrollmentDb": "/var/lib/actors/enrollment.db",
  "identities": [
    {"tenant": "shop-8", "sha256": "<operator-pin>", "subject": "operator/install", "role": "operator"},
    {"tenant": "shop-8", "sha256": "<owner-pin>", "subject": "user/mira", "role": "owner"}
  ]
}
```

Pin requester, reviewer and recovery identities independently. Record `verifiedAt` in Unix seconds only after fresh human verification. Complete the invitation through the separately authenticated owner session. Verify both the API and MCP before adding any execution credential.

## Add the trusted HTTP trial

```sh
python3 deploy/render.py bootstrap "$SITE" > "$TRIAL/jobs.json"
python3 deploy/render.py bridge "$SITE"
python3 deploy/render.py inventory "$SITE" > "$TRIAL/inventory.json"
python3 deploy/render.py trusted-http "$SITE" > "$TRIAL/execution.json"
```

1. Review the bootstrap separately. Reserve `actors-jobs` exclusively for the runner. Keep secrets and privileged accounts out of it. A Role cannot constrain Job contents. Require independent admission enforcement if the runner is outside the trust boundary. After creation set `placement.namespaceUid` and `placement.clusterUid` to the observed namespace and `kube-system` UIDs. Pin the server node, trusted worker image and bridge. The worker image supplies its own entrypoint and bridge trust roots. Only the short-lived gateway projection and temporary workspace are mounted.
2. Compare the bridge plan with the actual host configuration. A changed or new `LITEK8S_EGRESS_CONFIG` requires an operator-controlled server restart. Reuse a compatible route without a restart. The renderer refuses a conflict. Set `existingBridge` to the verified `startupConfig` only after verifying the host. Use [the pinned Agentgateway configuration](../gateway/README.md) with TLS, rate limits and the [request-binding interface](../src/runner/gateway.rs). A generic JWT allow rule is insufficient. Keep dispatch disabled until alternate paths, DNS, outages, existing flows and sender binding have been tested.
3. Install inventory independently in `actors-inventory` with its own journal. Its server uses purpose `inventory` and host `inventory.actors-inventory.svc:8443`. Pin `service/connector` and `service/reconciliation` separately with role `connector`. The connector server uses purpose `connector` and host `connector.actors-system.svc:8443`. Pin `service/gateway` with role `gateway` and `service/recovery` with role `recovery`. Both service configurations omit `enrollmentDb` and use empty `allowedOrigins`.
4. The execution List updates the coordinator. Add `internalListen` set to `0.0.0.0:9443`, add `actors-internal.actors-system.svc:9443` to its hosts and certificate, and enroll separate pins for the runner, connector, readiness gateway and recovery client under their respective roles. Supply `gateway-jwks.json` to coordinator and connector. Both coordinator and runner require `verifier-jwks.json`, independent of the gateway keys. The runner also needs `coordinator-ca.pem` and `coordinator-client.pem`. The connector needs separate `<name>-ca.pem` and `<name>-client.pem` pairs for `coordinator`, `inventory`, `recovery` and `reconciliation`. Each client PEM combines one certificate chain and private key. Restart one fenced replica to rotate service credentials. Verify denial with the old key.
5. Provision the independent host verifier feed below. Only the runner gets a projected Kubernetes API token. It reads two named namespaces and manages Jobs and their ServiceAccounts in `actors-jobs`. The gateway remains outside Kubernetes. Check the connector sees the expected bridge source IP. Verify every direct alternate ingress and egress path separately. The policies here cannot guarantee host controls.

### Trusted demonstration image

Use the pinned actor image as the build argument `BASE` with the Dockerfile fragment below. Preserve its entrypoint. Package the following synthetic `worker.json` and the public CA bundle `gateway-ca.pem`. The gateway certificate needs the bridge IP in its SANs. Set `placement.image` to the digest of this derived image and approve it in the dedicated namespace. The runner supplies fixed `worker` arguments for attempt, deadline and bridge only. Drain older assignments before changing the template or image.

```json
{
  "bridge": "10.42.0.1:9443",
  "proposal": {
    "requestKey": "west-demo-1",
    "action": "inventory.reserve@1",
    "target": {"order": "R-17", "revision": 6, "warehouse": "West"},
    "arguments": {"sku": "SKU-42", "quantity": 3},
    "purpose": {"id": "fulfil-R-17", "revision": 1}
  }
}
```

```dockerfile
ARG BASE
FROM ${BASE}
COPY --chmod=0444 worker.json gateway-ca.pem /etc/actors/
```

Request `POST /v1alpha1/runs` with a unique launch `requestKey`, `actor` set to `agent/support`, `actorVersion` 1, `profile` set to `trusted`, a Unix `deadline` within one hour and the exact `proposal` above. The coordinator compares the actual proposal with the reviewed launch input. The worker uses only the projected bearer over TLS 1.3. It polls readiness and the keyed proposal once a second for up to 300 rounds within the deadline. A second independent review authorizes the reservation. The worker sends one continuation and stops on an unknown outcome. Reconcile through the journal. For a separate lookup trial, use `inventory.lookup@1` and a distinct request key in both image and launch. One image pins one synthetic input. Reusing the same key across attempts fails.

### Administrator handoff

This renderer selects **mediated Pod access**. The runner account `actors-system/litek8s-actors-runner` needs Job and account permissions, two namespace UID reads and its authenticated self-access review. Give it no direct Pod, Helm storage or RBAC editing grants. Do not apply the direct Pod binding in the [illustrative RBAC](../../../docs/specs/17-runner-rbac.yaml) to this profile. Remove any broader old bindings before enabling a new runner.

Install the [site verifier](verifier.md) outside the actor deployment. It hosts the [Pod registry](../src/pods/mod.rs), validates admission and publishes signed evidence using its own credentials. Require the [management proof](../src/runner/management.rs) for the specific attempt with a lifetime of at most ten seconds. The subject uses null `podUid`. Set `runner` to the full ServiceAccount principal. Verify controller authority, exclusivity, denied direct access, negative access tests, revision enforcement and accepted ownership. The `pods` array contains at most one verified effective Pod and its matching receipt. Use an empty array only when the independent observer establishes absence. Explicitly authorize cleanup separately. Never infer these checks from labels or a submitted Job.

On downgrade or removal stop publishing the old grant, fence already queued edits and indirect controller operations at the cluster, close streams and evict cached data. Keep the Pod running. A short-lived file alone cannot enforce immediate withdrawal. Confirm handoff only after reconciling issued operations and ruling out alternate RBAC and controller paths. A separate [Helm adapter](helm/README.md) requires its own administrator, credentials and database. The operator renders the verifier separately. Count both adapters in site costs if used.

### Host and gateway evidence

The operator renderer initializes ConfigMap `actors-host-evidence` in `actors-system` with a `proofs.json` object indexed first by attempt and then by `management`, `activate`, `running` or `destroyed`. Each value is a compact ES256 JWT from the independent site verifier. Use separate JWKS sets for each trust domain. Missing or stale evidence blocks activation or renewal. Delayed ConfigMap propagation may make this profile unavailable. Do not extend the evidence lifetime to compensate.

The [runner check](../src/runner/client.rs) requires issuer `litek8s.dev/site-verifier`, sole audience `litek8s.dev/actors/runner`, `iat`, `nbf`, `exp` with lifetime at most 30 seconds, the exact `check` and a `subject` with tenant, placement, attempt, generation, templateDigest, jobUid, accountUid and podUid. Use null for a Pod that is not yet bound. Activation and renewal require runtime `bundled-ipv4-crun` and verified `rbac`, `singleServer`, `workerGuard`, `imageTrusted`, `bridgeTls`, `dnsRestricted`, `noAlternateRoute`, `gatewayBinding` and `workloadIsolated`. Destruction requires `stopped` and `workspaceRemoved`. Never derive these assertions from a workload or an input manifest.

### Gateway handoff

Use the signing functions in the gateway process, or run the optional host adapter with `litek8s-actors bridge --config bridge.json`. The latter adds a fifth process. Keep it in the gateway trust boundary and bind it only to loopback. Extract `signerConfig` from the bridge plan as `bridge.json`. Use the enrolled cluster JWKS, the gateway's P-256 PKCS#8 key and its actual key ID. Place `bridge-tls.json` beside it with purpose `bridge`, listen address `127.0.0.1:19444`, `allowedHosts` set to `["127.0.0.1:19444"]`, `allowedOrigins` set to `[]` and only the upstream Agentgateway mTLS pin for `service/agentgateway` with role `gateway`. Issue the server certificate for `localhost`. The adapter uses different `readiness` and `connector` client PEMs and CAs from `/etc/actors/tls`. Enroll those leaves as `service/gateway` with role `gateway` at coordinator and connector respectively. Ensure host DNS, trust roots, source address and private reachability match the plan.

The trusted listener strips incoming identity headers and forwards only `POST /v1alpha1/operations` over mTLS. Agentgateway rebuilds the Authorization header with the verified bearer and sends the ordinary JSON body `{"attempt":"a-..."}` to the signer. This read-only shape returns 503 until the runner independently binds one Pod. Only retry the readiness read within the deadline. Add `proposal` and later `operationId` at the top level for the inventory workflow. The adapter sends a separate signed attestation to the coordinator's internal readiness endpoint. Neither that endpoint nor the connector receives the Job JWT. Never retry the dispatch automatically.

The bridge must validate the projection against the enrolled cluster keys and fresh runner observations. Discard caller identity headers and credentials. Sign the exact method, route, path and canonical body for one connector request. Inject only the signed assertion into the body and use the gateway client certificate. The connector and coordinator both verify it. The coordinator consumes each nonce once. A copied bearer projection can still be replayed while the trusted Pod is live. This trial cannot qualify sender-bound or untrusted workloads.

## Check and reverse

Run the access checks from a client with private reachability. The certificate directory contains `server-ca.pem` and separate combined PEMs `operator.pem`, `requester.pem` and `unassigned.pem`. The latter chains to the actor CA and has no inbox grant. The test requires kubectl, read access and impersonation for the runner permission checks. It never reads Secrets.

For memory or performance measurements, generate a manifest on the builder before installing the binaries. Run these commands from the repository root with an existing private directory in `$TRIAL`.

```sh
dev/cargo build --release --locked --manifest-path extensions/actors/Cargo.toml --bins \
  --message-format=json > "$TRIAL/cargo.jsonl" &&
python3 -IB extensions/actors/tests/site/builds.py < "$TRIAL/cargo.jsonl" > "$TRIAL/builds.json"
```

Keep the manifest with the trusted build artifacts and copy it to the test fixture. The generator checks the release profile, optimization level and debug assertions. The sampler verifies the SHA-256 of each `/proc/PID/exe` before and after the window. Agentgateway 1.8.1 uses the pinned upstream checksum for the architecture. Without build evidence, use the trial for functional checks only. Run the following commands from `extensions/actors`.

```sh
python3 tests/site/live.py management --site "$SITE" --url "$ACTOR_URL" \
  --operator-certs "$CERTS" --kubeconfig "$FIXTURE_CONFIG" --context "$FIXTURE_CONTEXT" \
  --cluster-uid "$CLUSTER_UID"
python3 tests/site/cost.py trusted-http-adapter coordinator="$C" runner="$R" connector="$A" \
  gateway="$G" verifier="$V" inventory="$I" bridge="$B" \
  --builds "$TRIAL/builds.json" > "$TRIAL/idle.json"
```

Repeat the access check with `trusted-http` only after execution setup. On Linux, supply distinct PIDs for the coordinator, runner, connector, gateway, independent verifier and inventory. The separate signing process requires `trusted-http-adapter` and `bridge="$B"` as shown. Use `trusted-http` only with an in-process signer and omit `bridge`. Each extra process needs a verified build entry keyed by role, for example `--extra notify="$M"` for the sender. For management use `management coordinator="$C"`.

The sampler reads each process and host counters once per second for five minutes. It reports the four-role subtotal, extension total including the verifier and signer, and overall total including inventory and any extras. It takes the median of the simultaneous sums, counts the full gateway once, and separates CPU time for reaped children such as probe processes. A missing process, replacement or missed interval fails the sample. Account for short-lived Jobs and runtime helpers separately. Host memory is total minus available, including unrelated activity. Record a matched baseline to estimate incremental cost when the gateway already existed. One sample does not qualify the site.

Before replacement or removal, fence new claims, revoke leases, drain Jobs, reconcile uncertain operations, export evidence and back up both databases and keys under separate custody. Preserve host restrictions until destruction is confirmed. Keep the site locked on evidence gaps. Revoke service credentials and the dedicated RBAC bindings. Retain the encrypted PVCs under the site's retention policy. Remove only dedicated resources and leave a pre-existing shared bridge intact. Confirm DNS, the unrelated application and normal cluster operations before declaring removal complete.

## Compare SaaS integration levels

From `extensions/actors`, run `python3 -IB tests/site/saas.py "$BINARY"` with the absolute path to the built actor binary, OpenSSL and Python linked with TLS 1.3. The fixture uses private loopback listeners, disposable certificates and fresh databases. It compares an unchanged HTTP server behind authenticated ingress with the native inventory process. The first application exposes a deliberately reachable direct endpoint. The report records only access evidence and refuses to classify this route as protected. The inventory test rejects direct actor writes, wrong tenants and revisions and verifies deduplication, closure, final charge, recovery history and restart. Neither result qualifies egress for a long-running Deployment. Require a separately verified workload identity, enforced private routes and revocation before claiming that protection.

## Rehearse enablement and rollback privately

From `extensions/actors`, run `python3 -IB tests/site/lifecycle.py "$BINARY"` with OpenSSL and Python linked to TLS 1.3. For startup timing, add `--builds "$TRIAL/builds.json"` and, if the binary changes, `--candidate-builds "$TRIAL/candidate-builds.json"`. Use `--candidate "$CANDIDATE"` for a separate compatible build. The default tests a configuration change on the same binary. The fixture uses temporary credentials, SQLite journals, an empty kubeconfig and loopback listeners only.

The trial enrolls the actors in management, rejects startup with shared signing keys or missing evidence, then enables the private trusted HTTP listener. It verifies role separation and refusal of unsigned requests. It cancels a reviewed launch before activation, interrupts the drain, verifies that a premature downgrade fails, restarts the execution profile and simulates only the runner's empty-set acknowledgment. It checks for outstanding work before rollback. The old service pins must lose access, the internal listener must close and the decision and audit trail must survive both rollback and restore from an up-to-date, drained copy. Removal verifies socket closure and disposal of the temporary installation. A separate localhost service is checked at eight stages. The report identifies unmeasured cluster and availability requirements. Never use this procedure to restore an older backup over an active journal.

## Measure the local management profile on Linux

Run `python3 -IB tests/site/matrix.py "$BINARY" --builds "$TRIAL/builds.json" --output "$TRIAL/new-management-results"` on each isolated Linux architecture with a release binary and readable `/proc/*/smaps_rollup`. The directory must be new. Allow about 46 minutes. Three fresh trials measure process start through the first authenticated reply, five minutes idle, 1, 5 and 20 simultaneous proposal and read tasks, five minutes after cancellation and five minutes of host counters after removal. Each trial verifies zero claims and receipts. The normal listener has 16 admission slots, so the report includes every explicit pre-admission `429 busy` and time spent retrying the same request. Transport errors and unknown outcomes fail the trial.

Each trial file includes the raw synchronized samples. Only a complete matched matrix produces `summary.json`. The host measurements include the test client and sampler. The trial excludes container image cost, cluster operations, protected dispatch and plugins. The binary starts with fresh application state and no attempt to clear OS caches. Keep separate measurements for the installed profiles and the gateway.

## Optional supervised run

The default deployment does not install a watcher. For the separate [supervision trial](../policies/OVERSIGHT.md), add a top-level `oversight` object to the site file before rendering the coordinator. Enroll the public [witness key](../AUDIT.md), the owner, a reviewer and separate mTLS leaves for `service/auditor` and `service/watch` in their respective roles. Replace the example values. The operator's permission list is an upper bound. A reviewed assignment is still required.

```json
{"auditKey":"<64 hex digits>","owner":"user/mira","permissions":["report","notify","pause","cancel"]}
```

Render and inspect the usual `trusted-http` plan. It registers the service against the pinned site image digest. After approval, set `oversight.watch` to the following object with the actual revision, run and generation.

```json
{"assignment":"<64 hex digits>","revision":1,"run":"support-41","generation":1,
 "cancelOnFinding":true,"maxPolls":120}
```

Run `python3 deploy/render.py supervisor site.json` from this package. Inspect the Job, account, settings and policy separately. The sole operator-provided Secret is `actors-supervise-tls` in `actors-system` with `coordinator-ca.pem` and the combined `coordinator-client.pem` for the supervisor. Keep all server, issuer, publisher, signer and host credentials out of this Secret. The Job has no retries. It uses the public management listener within the private network and requests egress only to that coordinator and cluster DNS. Verify DNS labels, actual enforcement and absence of bypass on the installed network before use. The renderer tests inspect manifests. The container acceptance test uses an isolated Docker engine with signed fixture observations.

Revoke the assignment before removing this Job and its private objects. Check the independent incident inbox, settle outstanding effects and retain the witness. Reusing a name grants no access to a replacement Pod.
