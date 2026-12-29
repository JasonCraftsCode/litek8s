# Spec 17 site trial

[Español](README.es.md) · [Design](../../../docs/specs/17-actor-extensions.md) · [Qualification gates](../../../docs/specs/17a-actor-implementation.md)

For this isolated Linux trial, the [native site server](../site-server/README.md) hosts the verifier and relays traffic to a separate Agentgateway Pod. The coordinator Pod runs approval, request validation, Job reconciliation and provider dispatch together. Inventory is the test application. Workers run as temporary Jobs. Start with management only. The renderer neither contacts a cluster nor creates credentials. A rendered plan cannot qualify a site.

## Prepare and inspect management

Use Python 3.9 or newer from `extensions/actors`. Make a local copy of [site.example.json](site.example.json) outside the repository. Replace the example digests with approved release artifacts. Set `encryptedStorageClass` to a class with verified encryption, retention and backup. A class name or a PVC alone proves none of these properties. The synthetic catalog currently accepts only `shop-8`. Management needs only `tenant`, `image` and `encryptedStorageClass`.

```sh
python3 -m unittest discover -s tests/site -v
python3 deploy/render.py management "$SITE" > "$TRIAL/management.json"
```

Inspect the generated Kubernetes List. There is one coordinator, one ClusterIP Service, a Recreate rollout, one PVC and no cluster credential. The coordinator egress policy denies outbound connections. Grant private client access only from namespaces labeled `actors.litek8s.dev/client=true`. Verify enforcement after admission. TCP readiness alone does not establish mTLS or journal health.

Use a disposable kubeconfig. Verify its context and the `kube-system` UID independently. Apply only reviewed objects to this fixture. The operator creates each dedicated namespace and provisions the referenced Secrets before starting the Deployments. Never copy the operator kubeconfig, host or MCP signing keys, or provider credentials into a Job. Installation grants no actor rights.

### Credential layout

The coordinator and inventory each use a dedicated `actors-<role>-tls` Secret mounted at `/etc/actors/tls`. Supply `server.json`, `server.pem`, `server-key.pem` and `client-ca.pem` for each. Match the certificate SANs to the Service DNS names and use trust roots separate from Kubernetes. Replace the sample pins with actual SHA-256 digests of the DER leaf certificates. Verify people independently and restrict origins to the site.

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

1. Pin the [Agentgateway image](../gateway/README.md) in `gatewayImage`. Pin the worker image in `placement.image`. Select the node, bridge IP and port. Review the bootstrap and bridge plans separately.

```sh
python3 -IB deploy/render.py bootstrap "$SITE" > "$TRIAL/jobs.json"
python3 -IB deploy/render.py bridge "$SITE" > "$TRIAL/bridge-plan.json"
```

2. Reserve `actors-jobs` exclusively for this trial. Keep Secrets and privileged accounts out of it. After creating it, set `placement.namespaceUid` to its UID and `placement.clusterUid` to the `kube-system` UID. Supply the reviewed `startupConfig` object alone as the [native server’s egress configuration](../site-server/README.md). It contains the bridge listener, `agentGatewayRoute`, `"agentGatewayService":"agentgateway.actors-system.svc:9443"` and empty `routes`. Changing the route requires a server restart. Set `existingBridge` to that exact object after verifying it on the host. Never overwrite an unrelated route.
3. Install inventory in `actors-inventory` with its own journal. In `actors-inventory-tls` use purpose `inventory`, host `inventory.actors-inventory.svc:8443`, empty `allowedOrigins` and no `enrollmentDb`. Pin separate leaves for `service/connector` and `service/reconciliation` with role `connector`. Both clients now run inside the coordinator.
4. Prepare the [verifier](verifier.md) and install its reviewed operator List before enabling execution. The independent webhook constrains Job contents. RBAC alone cannot do this. Keep the host credentials, signing key and control socket outside the Pods.
5. Prepare the execution Secrets below and the [Agentgateway Secret](../gateway/README.md). Review the two Lists before installing them.

```sh
python3 -IB deploy/render.py inventory "$SITE" > "$TRIAL/inventory.json"
python3 -IB deploy/render.py trusted-http "$SITE" > "$TRIAL/execution.json"
```

### Coordinator credentials and access

Keep the active operator and owner enrollment. In `actors-coordinator-tls/server.json` add `"internalListen":"0.0.0.0:9443"` and include `actors-internal.actors-system.svc:9443` in `allowedHosts`. Include the Service DNS name in the server certificate. Pin `service/verifier` with role `verifier` and `service/recovery` with role `recovery`. Remove all `runner`, `connector` and `gateway` pins from this file. The dedicated [gateway listener](#gateway-handoff) has its own credentials.

Add these files to `actors-coordinator-tls`.

- `cluster-jwks.json` holds the enrolled Kubernetes public keys. Provide `verifier-jwks.json` for independent site proofs. Remove `gateway-key.pem` and `gateway-jwks.json` from this Secret and regenerate the configuration without `gatewayKeys`, `signingKey` or `keyId`.
- Only with `executionMcp: true`, provide an independent P-256 PKCS#8 `mcp-continuation.pem`. The renderer sets `continuationKey` and `continuationKeyId` for signed MCP request state returned to clients. Drain outstanding continuations before rotation.
- `inventory-client.pem` and `reconciliation-client.pem` each combine a separate client chain and private key. Provide `inventory-ca.pem` and `reconciliation-ca.pem` for the same inventory origin.
- `bridge.json` and its three TLS files authorize requests from Agentgateway. Never copy these server files to the gateway Pod.

The two Pods use distinct ServiceAccounts, read-only root filesystems and separate network policies. Only the execution coordinator projects a ten-minute Kubernetes API token for `litek8s-actors-runner`. Its egress policy allows DNS, inventory and the bundled API at `10.43.0.1:443` and the bridge IP on port 6443. Confirm those addresses and actual policy enforcement. A compromised coordinator could access its journal, any MCP continuation key, inventory rights and Job permissions. Module checks do not isolate credentials within the process.

For an uncertain operation, authenticate as `service/recovery` on the management endpoint and send `POST /v1alpha1/operations/{id}/close` with only the current `revision`. Check the receipt and outstanding holds. The worker and gateway cannot use this route.

### Migrate from separate processes

Fence new work, drain Jobs, settle outstanding operations and back up the current journals, enrollment and keys. Stop the old writer, runner, connector, signing bridge, host gateway and standalone verifier. Verify that the old runner no longer uses the ServiceAccount before reassigning it. Remove obsolete dedicated Deployments, Services, policies and Secrets after reviewing ownership. Applying the new List alone leaves old objects in place.

Rotate the service identities, update the inventory policy and pins, install the native server with the new bridge configuration and enroll its verifier. Start a single coordinator against the drained journal and one gateway Pod. Test denial with retired credentials, the gateway route, DNS, direct bypasses and a reviewed Job through cleanup before reopening access. For rollback, drain again and restore a compatible configuration with the current fenced state. Never run both writers or restore a stale journal over live work.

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

This profile uses **mediated Pod access**. The coordinator’s `actors-system/litek8s-actors-runner` account needs Job and ServiceAccount permissions, two namespace UID reads and its authenticated self-access review. Remove broader grants before starting it. Do not grant direct Pod, Helm storage or RBAC editing rights or install the direct Pod binding from the [illustrative RBAC](../../../docs/specs/17-runner-rbac.yaml).

Enroll the [site verifier](verifier.md) in the native server. It hosts the [Pod registry](../src/pods/mod.rs), validates admission and publishes signed evidence using its own credentials. Require the [management proof](../src/runner/management.rs) for the specific attempt with a lifetime of at most ten seconds. The subject uses null `podUid`. Set `runner` to the full ServiceAccount principal. Verify controller authority, exclusivity, denied direct access, negative access tests, revision enforcement and accepted ownership. The `pods` array contains at most one verified effective Pod and its matching receipt. Use an empty array only when the independent observer establishes absence. Explicitly authorize cleanup separately. Never infer these checks from labels or a submitted Job.

On downgrade or removal stop publishing the old grant, fence already queued edits and indirect controller operations at the cluster, close streams and evict cached data. Keep the Pod running. A short-lived file alone cannot enforce immediate withdrawal. Confirm handoff only after reconciling issued operations and ruling out alternate RBAC and controller paths. A separate [Helm adapter](helm/README.md) requires its own administrator, credentials and database. Count the native server and any separate Helm adapter in site costs.

### Host and gateway evidence

The operator renderer initializes ConfigMap `actors-host-evidence` in `actors-system` with a `proofs.json` object indexed first by attempt and then by `management`, `activate`, `running` or `destroyed`. Each value is a compact ES256 JWT from the independent site verifier. Use separate JWKS sets for each trust domain. Missing or stale evidence blocks activation or renewal. Delayed ConfigMap propagation may make this profile unavailable. Do not extend the evidence lifetime to compensate.

The [runner check](../src/runner/client.rs) requires issuer `litek8s.dev/site-verifier`, sole audience `litek8s.dev/actors/runner`, `iat`, `nbf`, `exp` with lifetime at most 30 seconds, the exact `check` and a `subject` with tenant, placement, attempt, generation, templateDigest, jobUid, accountUid and podUid. Use null for a Pod that is not yet bound. Activation and renewal require runtime `bundled-ipv4-crun` and verified `rbac`, `singleServer`, `workerGuard`, `imageTrusted`, `bridgeTls`, `dnsRestricted`, `noAlternateRoute`, `gatewayBinding` and `workloadIsolated`. Destruction requires `stopped` and `workspaceRemoved`. Never derive these assertions from a workload or an input manifest.

### Gateway handoff

In `actors-coordinator-tls` supply this `bridge.json` and the files it names. Issue the server certificate for `actors-gateway.actors-system.svc`. Agentgateway 1.8.1 connects to port 19444 and sends just the Service DNS name in the HTTP `Host` header. Pin the SHA-256 of the gateway’s DER client leaf. This listener has a dedicated client trust root and no enrollment database.

```json
{
  "purpose": "bridge", "listen": "0.0.0.0:19444",
  "serverCert": "bridge-server.pem", "serverKey": "bridge-server-key.pem",
  "clientCa": "bridge-client-ca.pem",
  "allowedHosts": ["actors-gateway.actors-system.svc"],
  "allowedOrigins": [],
  "identities": [
    {"tenant": "shop-8", "sha256": "<agentgateway-pin>", "subject": "service/agentgateway", "role": "gateway"}
  ]
}
```

The [native relay](../../../src/kube/egress/gateway/relay.rs) forwards the worker’s TLS stream to a ready local Agentgateway Pod. Agentgateway validates the projection, replaces untrusted identity headers and forwards the token and ordinary JSON over mTLS. Verify a readiness read with `POST /v1alpha1/operations` and `{"attempt":"a-..."}`. Until the coordinator binds a verified Pod the response may be 503. Retry only that read within the deadline. For inventory add `proposal` and later `operationId` at the top level. Never retry dispatch automatically.

The [combined execution path](../src/coordinator/resident.rs) checks the projected token and live assignment. It passes a private Rust value binding the method, route, path and canonical body to that assignment. The binding expires within ten seconds and no later than the projection or assignment. The journal checks current authority and consumes a unique nonce in the claim transaction. The inventory service never receives the Job bearer. A copied bearer can still be reused while the trusted Pod is live. This trial cannot qualify sender-bound or untrusted workloads.

## Check and reverse

Run the access checks from a client with private reachability. The certificate directory contains `server-ca.pem` and separate combined PEMs `operator.pem`, `requester.pem` and `unassigned.pem`. The latter chains to the actor CA and has no inbox grant. The test requires kubectl, read access and impersonation for the runner permission checks. It never reads Secrets.

For memory or performance measurements, generate a manifest on the builder before installing the binaries. Run these commands from the repository root with an existing private directory in `$TRIAL`.

On the Linux builder, install Rust’s `llvm-tools-preview` and unpack the checked litek8s profile for the target. Both release builds below use the same profile through `dev/cargo`. Keep the exported variable in the same shell.

```sh
target=$(dev/cargo --print-target) &&
profile="$target.profdata" &&
gzip -dc "pgo/$profile.gz" > "$TRIAL/$profile" &&
(cd "$TRIAL" && sha256sum --check -) < "pgo/$profile.sha256" &&
export LITEK8S_PGO_PROFILE="$(cd "$TRIAL" && pwd)/$profile" &&
dev/cargo build --release --locked --manifest-path extensions/actors/Cargo.toml --bins \
  --message-format=json > "$TRIAL/actor-messages.jsonl" &&
dev/cargo build --release --locked --manifest-path extensions/actors/site-server/Cargo.toml \
  --bin litek8s --target-dir target/actor-site --message-format=json > "$TRIAL/server-messages.jsonl" &&
python3 -IB extensions/actors/tests/site/builds.py --site-server "$TRIAL/server-messages.jsonl" \
  < "$TRIAL/actor-messages.jsonl" > "$TRIAL/builds.json"
```

<a id="actor-pgo"></a>

**Optional actor PGO**

On Linux x86_64, the optional [actor profile](../../../bench/results/2026-12-28-spec17-actor-pgo/README.md) covers the coordinator, inventory application and worker. To compare it with the server profile, set `export LITEK8S_PGO_ORDER=off` before the preceding builds, use a clean Rust flag environment and save the baseline manifest and binaries separately. Run the following from the repository root to rebuild only `litek8s-actors` with the actor profile and refresh the manifest. Keep the same server, shim and Agentgateway. Rebuild the images and update the pinned digests before deployment.

```sh
(
  set -eu
  test "$(dev/cargo --print-target)" = x86_64-unknown-linux-musl
  profile=litek8s-actors-x86_64-unknown-linux-musl.profdata
  gzip -dc "pgo/$profile.gz" > "$TRIAL/$profile"
  (cd "$TRIAL" && sha256sum --check -) < "pgo/$profile.sha256"
  LITEK8S_PGO_PROFILE="$(cd "$TRIAL" && pwd)/$profile" LITEK8S_PGO_ORDER=off \
    dev/cargo build --release --locked --manifest-path extensions/actors/Cargo.toml \
      --bin litek8s-actors --message-format=json > "$TRIAL/actor-messages.jsonl"
  python3 -IB extensions/actors/tests/site/builds.py --site-server "$TRIAL/server-messages.jsonl" \
    < "$TRIAL/actor-messages.jsonl" > "$TRIAL/builds.json"
)
```

Keep the manifest with the verified artifacts and copy it to the Linux fixture. Both release profiles use `opt-level = "s"` and `codegen-units = 1`. The generator requires the size optimization setting and rejects debug assertions. The sampler verifies each `/proc/PID/exe` digest before and after the window, including the pinned Agentgateway 1.8.1 digest for the architecture. Without verified optimized builds, run functional checks only. Run the next commands from `extensions/actors`.

```sh
python3 tests/site/live.py trusted-http --site "$SITE" --url "$ACTOR_URL" \
  --operator-certs "$CERTS" --kubeconfig "$FIXTURE_CONFIG" --context "$FIXTURE_CONTEXT" \
  --cluster-uid "$CLUSTER_UID"
python3 tests/site/cost.py trusted-http coordinator="$C" gateway="$G" inventory="$I" litek8s="$S" \
  --builds "$TRIAL/builds.json" > "$TRIAL/idle.json"
```

Use `live.py management` before enabling execution. The `trusted-http` check also requires `inProcessExecution` in the integration report. For `cost.py` use four distinct host PIDs for the coordinator, gateway, inventory and native server. For management alone use `management coordinator="$C"`. Include extra processes with their own verified build records, for example `--extra notify="$M"`.

The default five-minute window samples once a second. Compare the simultaneous PSS medians for the two Pods, for both plus the native server (`withServerMedianPssKiB`), and for the whole site including inventory. Compare server-inclusive totals against the earlier layout so the embedded verifier remains visible. Include reaped probe CPU. Check host memory and account for Jobs and runtime monitors separately. Record a matching baseline and never infer qualification from one sample.

Before replacement or removal, fence new claims, revoke leases, drain Jobs, reconcile uncertain operations, export evidence and back up both databases and keys under separate custody. Preserve host restrictions until destruction is confirmed. Keep the site locked on evidence gaps. Revoke service credentials and the dedicated RBAC bindings. Retain the encrypted PVCs under the site's retention policy. Remove only dedicated resources and leave a pre-existing shared bridge intact. Confirm DNS, the unrelated application and normal cluster operations before declaring removal complete.

## Compare SaaS integration levels

From `extensions/actors`, run `python3 -IB tests/site/saas.py "$BINARY"` with the absolute path to the built actor binary, OpenSSL and Python linked with TLS 1.3. The fixture uses private loopback listeners, disposable certificates and fresh databases. It compares an unchanged HTTP server behind authenticated ingress with the native inventory process. The first application exposes a deliberately reachable direct endpoint. The report records only access evidence and refuses to classify this route as protected. The inventory test rejects direct actor writes, wrong tenants and revisions and verifies deduplication, closure, final charge, recovery history and restart. Neither result qualifies egress for a long-running Deployment. Require a separately verified workload identity, enforced private routes and revocation before claiming that protection.

## Rehearse enablement and rollback privately

From `extensions/actors`, run `python3 -IB tests/site/lifecycle.py "$BINARY"` with OpenSSL and Python linked to TLS 1.3. For startup timing, add `--builds "$TRIAL/builds.json"` and, if the binary changes, `--candidate-builds "$TRIAL/candidate-builds.json"`. Use `--candidate "$CANDIDATE"` for a separate compatible build. The default tests a configuration change on the same binary. The fixture uses temporary credentials, SQLite journals, an empty kubeconfig and loopback listeners only.

The trial enrolls the actors in management, rejects startup with shared signing keys or missing evidence, then enables the private trusted HTTP listener. It verifies role separation and refusal of unsigned requests. It cancels a reviewed launch before activation, interrupts the drain, verifies that a premature downgrade fails, restarts the execution profile and simulates only the runner's empty-set acknowledgment. It checks for outstanding work before rollback. The old service pins must lose access, the internal listener must close and the decision and audit trail must survive both rollback and restore from an up-to-date, drained copy. Removal verifies socket closure and disposal of the temporary installation. A separate localhost service is checked at eight stages. The report identifies unmeasured cluster and availability requirements. Never use this procedure to restore an older backup over an active journal. The loopback trial simulates the old service interfaces for failure injection. Only the combined execution configuration can open the deployed listeners.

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
