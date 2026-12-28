# Spec 17c · Actor runtime and optional integrations

**Proposed defaults · 27 December 2026** · [Design](17-actor-extensions.md) · [Implementation plan](17a-actor-implementation.md) · [Standards and research](17b-actor-evidence.md) · [Español](../es/specs/17c-actor-components.md)

**Build one Rust executable, `litek8s-actors`, outside litek8s.** Ship it as a native binary and one OCI image. Run the actor API and MCP server together in the coordinator container on litek8s. Offer a thin CLI as an optional build feature. Keep any management UI in a separate project. The protected site adds one existing Rust program, [Agentgateway](https://github.com/agentgateway/agentgateway). Neither program becomes a dependency of a normal litek8s cluster.

## What stays running

| Profile | Resident extension processes per site | What works |
| --- | --- | --- |
| Extension absent | **0** | No additional code, tables, watches or listeners in litek8s. |
| Offline rehearsal | **1** coordinator | Synthetic identities and inventory, native CEL Policy YAML and Cedar checks, API approvals, costs, receipts and recovery. Run without a cluster. |
| Management only (`management`) | **1** coordinator Pod | Real accounts, delegation, requests, review and audit through private API and MCP endpoints. No execution, Kubernetes client or shared gateway. |
| Protected HTTP site (`trusted-http`) | **4** total · coordinator, runner, connector and shared gateway | Real identities and a trusted Job on one Linux host. One inventory write with supporting reads. Reuse a compatible gateway if present, so only three processes are added. |

These counts cover one trust domain assuming the cluster already provides the required assignment checks. If a separate [cluster-side adapter](#kubernetes-permissions) is needed, include its process and memory in the measured site total. Count the gateway even when shared. Account separately for the SaaS application, active Jobs, runtime monitors and short-lived clients. No per-actor proxy, database server, message broker, dashboard server or collector. Require a qualified gateway for the protected profile. A missing gateway stops dispatch. The [proposed target](17a-actor-implementation.md#proposed-engineering-targets) is 64 MiB idle PSS for the four services together. This remains unmeasured.

## Container layout

1. **Install management first.** In a dedicated namespace such as `actors-system`, deploy one coordinator replica, a private `ClusterIP` Service and an encrypted persistent volume for SQLite. Use a single-writer rollout with the old writer stopped and fenced before replacement. Serve `/v1alpha1` and `/mcp` on the same private TLS listener. Give authorized clients a private network route, without requiring `kubectl port-forward` or access to the Kubernetes API proxy.
2. **Add execution explicitly.** Deploy the runner and connector as separate Pods from the same pinned image. Give each a distinct ServiceAccount, service identity and mounts. Serve assignments and claims on a separate internal mutual TLS listener excluded from the client Service. Authorize each service identity only for its own methods. The gateway remains operator-managed on the current host bridge. Run tenant Jobs in a different namespace such as `actors-jobs`. The runner cannot create Pods or change workloads in `actors-system`.
3. **Limit cluster privileges.** Set `automountServiceAccountToken: false` on the service Pods. In the base execution profile, explicitly project a short-lived Kubernetes API token only into the runner. Bind its Role in the Job namespace. Keep actor credentials, provider keys and the journal out of that namespace. Trusted Job projections are for the gateway alone. Verify the effective mounts, network paths and permissions after admission.

## What we build

| Mode of the same executable | Built-in functionality | Credentials and state |
| --- | --- | --- |
| `coordinator` | Serve HTTPS and [rmcp](https://github.com/modelcontextprotocol/rust-sdk) in one process. Resolve identities, route permission checks, record ownership, grants and approvals, and expose the inbox, audit history and costs. | Sole writer of the journal. Actor trust roots, server keys and scoped credentials for enabled identity or policy integrations. No cluster credential, runner token or upstream application keys. |
| `runner` | Pull typed assignments. Reconcile approved Jobs, verify the effective Pod, bind the attempt, stop it and confirm cleanup. | Separate actor service identity and Kubernetes ServiceAccount. Use the latter for dedicated Jobs, their accounts and assigned Pods. No approval, spending or provider rights. |
| `connector` | Implement the typed HTTP action. Verify the caller and actual destination, track source restrictions, obtain one claim, send once and reconcile receipts or closure markers. | Private endpoint. Mount only the selected upstream credential. No cluster credentials or direct journal access. |
| Optional stdio adapter | Connect a local MCP client to the same actor tools. Exit with the session. | Use a dedicated actor credential. No kubeconfig or inherited reviewer session. |
| Optional CLI | Inspect access, request changes, review, revoke and export over the same API. | Use the authenticated caller's authority. A human decision needs a separate reviewer session. |

Run each service under its own identity with separate mounts. Share a connector across actions only within one credential and trust boundary. For the native inventory trial the application must enforce its business rules, record the effect with the receipt and implement [recovery](17-actor-extensions.md#resolve-an-uncertain-effect). The rehearsal simulates inventory inside the coordinator. The site trial uses a separate inventory application to test recovery across process failures.

### Why the runner uses the Kubernetes API

The [existing `litek8s mcp` tools](../../src/mcp/tools.rs) already start, inspect, advance and cancel trusted Jobs. They call the [same implementation as the CLI](../../src/agent_runs/mod.rs). Keep using those tools for existing runs. The [live client](../../src/agent_runs/live.rs) can activate the Job before `agent_run_start` returns unless an image grant is pending. Waiting for an image grant does not establish an actor assignment.

The protected runner must register the Job and ServiceAccount UIDs while the Job is still suspended. It must then independently verify the effective Pod before allowing calls. It drives cleanup even when no MCP client is connected. Only one writer may manage a given Job. Never give the model the runner's credentials. The coordinator's MCP endpoint never invokes the cluster MCP server.

**kube-rs is optional.** It is a Rust client library linked into the runner. It adds no cluster service. Start with its [namespaced API operations](https://docs.rs/kube/latest/kube/api/struct.Api.html) to avoid maintaining another Kubernetes transport. Compare with the existing Hyper client under [the same tests](17a-actor-implementation.md#integration-checkpoints). The scheduler, Job controller and node runtime remain in litek8s.

### Kubernetes permissions

Use [the example Roles and bindings](17-runner-rbac.yaml) as a snapshot of one assignment. The administrator owns the bindings. The example binds Pod permissions directly to the runner. Use this variant only where the cluster can enforce the identity and revocation checks below. The runner uses `actors-system/litek8s-actors-runner` to call litek8s directly for approved Jobs and their ServiceAccounts in `actors-jobs`. The Job controller creates the Pods. Give an optional application installer its own identity. Never copy the Job Role into an external application's namespace to share one Pod.

1. **Check the installation.** Require enforcing RBAC. Check each required verb with `SelfSubjectAccessReview` and verify denials with real requests. Check for cumulative grants, including group bindings. Publish only allowed and missing capabilities for authorized assignments in `GET /integrations` and `access_preview`. Block launch on missing rights or excessive scope. Kubernetes reauthorizes each request.
2. **Resolve assignments on the cluster side.** The administrator preauthorizes a workload scope. A trusted cluster-side adapter under the administrator's authority verifies the assignment and controller UIDs, then publishes only the matching Pod names and UIDs. Reconcile replacements only for an authorized controller. For an imported Pod require the administrator's exact selection. Never infer a grant from labels. Require confirmed [management access](17-actor-extensions.md#pod-management) before enabling the attempt.
3. **Scope the Pod Role.** For `readOnly` retain only `get`, `list` and `watch`. For `fullControl` add `patch`, `update` and `delete`. With [named RBAC rules](https://kubernetes.io/docs/reference/access-authn-authz/rbac/#referring-to-resources), list or watch each granted name using `fieldSelector=metadata.name=example-managed` and combine authorized results. Remove the rule or binding when the last name leaves. Empty `resourceNames` allows all names.
4. **Enforce identity and withdrawal.** RBAC alone cannot distinguish [a replacement Pod with the same name](https://kubernetes.io/docs/concepts/workloads/pods/pod-lifecycle/) or terminate an already authorized stream. Where reuse or mixed workloads are possible, mediate Pod access through a trusted cluster-side endpoint that checks UID and grant revision before returning data or forwarding a mutation. Check each watch event, including the initial snapshot. Give only that endpoint the underlying Pod Role. Remove any direct bypass. Use UID and `resourceVersion` preconditions as applicable, redact unrelated metadata and close streams on revocation. Refuse enrollment if these guarantees cannot be enforced.
5. **Check indirect control.** Before confirming removal, fence stale assignments and cleanup retries. Check parent updates and deletion, garbage collection, Job expiry and release reconciliation. If a broader Role or controller still exposes or controls the Pod, report the handoff as incomplete and require the administrator to narrow that scope or arrange controller handoff first. Never silently delete the controller to detach a Pod.

### What the connector does

A warehouse manager approves three units of SKU-42 at West for R-17. The gateway verifies the caller and routes the request. The inventory connector constructs the provider request from those exact fields and refuses an extra unit or a different warehouse. It asks the coordinator to consume the approval and reserve the budget. Only the winner sends, using the provider credential and stable operation ID. If the reply is lost, the connector looks up the receipt. The agent never gets a general inventory key.

Use a separate connector when protecting a broader API or isolating a provider secret. An application that implements the same claim, source, idempotency and recovery contract can eventually host that logic itself after qualification. Keep the separate process in the first trial.

### SaaS integration levels

Enroll each application with a verified human owner. Publish the highest **demonstrated level per route** in preflight, access preview and `GET /integrations`. State which traffic bypasses the route, which credentials remain usable and which effects cannot be verified. Block a requested guarantee when any usable path escapes its controls.

| Level | What the site can enforce | Limit |
| --- | --- | --- |
| Unmodified | Put an existing app behind authenticated ingress. Apply workload isolation, host egress, quotas and access logs where controlled. No SDK required. | An observed login or HTTP response cannot prove an object-level decision, cost or committed change. |
| Gateway-integrated | Route an approved method and path through a mandatory gateway and typed connector. Check argument schemas, actor rights, approval and request limits. | Refuse unmediated alternatives. Keep uncertain writes open when the application lacks final evidence. |
| Native | The application checks tenant, object, fields and preconditions when committing the effect and receipt. Verify operation deduplication, closure and recovery listing. | Qualify each action independently. The synthetic inventory service exercises this level. |

**Optional lifecycle management.** A versioned application definition references owner, tenant, image, configuration and secret references, identity, routes and integration levels, quotas, scaling, DNS, certificates, storage, backup and retention. Preview the resource and permission changes before installation or upgrade. Reuse litek8s Deployments, Services, volumes and existing controllers through a separately scoped installer. Keep the Job runner's permissions unchanged.

Test health, data migration and restore before cutover. Roll back only to compatible state. On removal stop new calls, reconcile outstanding work, revoke identities and routes, then retain or erase data according to policy. Existing applications can enroll without transferring lifecycle control.

### Helm release access

Enforce [release sharing](17-actor-extensions.md#helm-releases-installed-directly) **before data reaches the actor service**. Keep the coordinator without Kubernetes credentials and confine the runner's Job privileges to dedicated namespaces. Reserve those namespaces for the runner's workloads. Never give the extension a cluster inventory or a watch across a mixed namespace and filter it afterwards.

1. The cluster administrator selects a release on the cluster side. Bind the grant to cluster and namespace UIDs, release name, a verified installation identity, recipient tenant, access level and grant revision. A chart or release name alone cannot identify a reinstall. Deny access if continuity cannot be proved. Record grants and withdrawals in the cluster audit trail.
2. Use the optional, operator-controlled lifecycle adapter to return only approved status fields. Keep [Helm storage](https://helm.sh/docs/topics/advanced/#storage-backends) on the cluster side. Release records can contain sensitive values. Neither access level gives actor components credentials to read Helm Secrets, ConfigMaps or the backing database.
3. For full control, recheck the grant and expected release revision at dispatch. Coordinate handoff from any existing reconciler. Verify the affected resources and [hooks](https://helm.sh/docs/topics/charts_hooks/) before each change. Reject out-of-scope effects, including shared or cluster-wide resources. [Named RBAC rules](https://kubernetes.io/docs/reference/access-authn-authz/rbac/#referring-to-resources) alone cannot constrain top-level creates. Refuse the operation if the adapter cannot enforce the boundary.

## What we reuse

| Dependency | Placement and reason |
| --- | --- |
| [Tokio, Hyper, Serde and rustls](../../Cargo.toml) · Rust | Link one async HTTP, serialization and TLS stack using the same libraries as litek8s. Use local client certificates with verified enrollment and short-lived projected workload tokens. Check the negotiated TLS group on each hop. |
| [rustls client verification](https://docs.rs/rustls/latest/rustls/server/struct.WebPkiClientVerifier.html) · Rust | Verify client certificates against actor-specific trust roots and bind each credential to an enrolled identity. Keep cluster client certificates outside this trust store. Keep passwords, MFA and account recovery with the identity provider. |
| [CEL Policy YAML](https://github.com/cel-expr/cel-policy) · Rust | Load YAML rules over the embedded [CEL expression evaluator](https://github.com/cel-expr/cel-spec) for ownership, delegation, reviewer eligibility and actions. Pin the available functions, types and evaluation limits. |
| [Cedar](https://docs.rs/cedar-policy/latest/cedar_policy/) · Rust | Use the `cedar-policy` Rust crate directly to validate policies against the schema and decide permissions. Supply the verified entity graph. With either engine, recheck each mandatory parent. The coordinator enforces [transactional and identity requirements](17-actor-extensions.md#who-decides-and-who-records-the-decision). |
| [rusqlite](https://github.com/rusqlite/rusqlite) + SQLite · Rust and C | Embed a patched SQLite build. Use a single writer thread, bounded queue and short transactions on encrypted, persistent local storage. Use [WAL](https://sqlite.org/wal.html) and [`synchronous=FULL`](https://sqlite.org/pragma.html#pragma_synchronous). Verify sync and recovery on the actual disk. No shared network filesystem. |
| [kube-rs client trial](https://docs.rs/crate/kube/latest/features) · Rust | Enable client and rustls support. Use [scoped watches](https://kube.rs/controllers/optimization/) in the runner. Fetch full objects for verification. Avoid a cluster-wide cache or a watch per actor. |
| [Agentgateway](https://agentgateway.dev/docs/standalone/latest/) · Rust | Supply a pinned, independently upgradable bridge listener and configuration for routing, TLS, identity checks and rate limits. The connector verifies the request binding and owns dispatch. |
| [Existing litek8s facilities](../kubernetes-integrations.md) | Reuse RBAC, admission, crun, quotas, restricted networking, DNS, local volumes and [resource metrics, logs and alerts](../observability.md). Keep actor decisions and hard budgets in the coordinator. |

Include manifests, migrations, trust policies, a preflight check and removal instructions. Verify signed artifacts and provenance during packaging and enrollment with [Cosign](https://docs.sigstore.dev/cosign/verifying/verify/) or equivalent verified evidence. Recheck trust before activation. This adds no resident verifier. Pin builds and digests, review licenses and ship dependency notices.

### What to add first

Ship both [native evaluators](17-actor-extensions.md#native-policy-languages) in one binary. Write the starter policies in CEL Policy YAML. Parse and validate a revision once, then evaluate it against current facts. Recheck ownership, consume approval and reserve funds in the same journal transaction. Use gateway rules to narrow traffic. When an external authority owns a rule, keep its editable definition there.

For shared deployments, reuse the site's identity provider, secret store and telemetry destination. Add managed PostgreSQL when the site needs managed recovery or concurrent writers. Give the coordinator one authoritative journal at a time. Compare the same claim, budget, revocation and recovery tests on both backends before switching. Never send a provider request inside a database transaction that can be retried.

### When to sign artifacts and policies

Sign a release when another system must verify who published the exact bytes it is about to trust. Use [Cosign](https://docs.sigstore.dev/cosign/verifying/verify/) or an equivalent verifier at publication and installation. The trusted signer or issuer and release identity must come from the site's trust policy.

| Change | Required evidence |
| --- | --- |
| Publish or update an image, executable or plugin | The release pipeline signs the immutable digest. Verify signer, digest and build provenance before activation. Recheck cached artifacts against current trust and the [workload's image grant](16h-artifact-trust.md). |
| Ship CEL Policy YAML and Cedar policies inside the coordinator image | The image signature covers the packaged bytes. No separate signature is needed while those bytes remain immutable and share the release authority. |
| Distribute policies independently through GitOps, a registry or an offline bundle | Sign the policy source, check kind, authority, format, schema and version together. Verify the expected policy publisher, target scope and approved digest. Reject a substituted bundle or a stale signed revision. Require a separately approved change to roll back. |
| Edit a rule through the authenticated actor API, grant access or approve a request | Apply the [governance rules](17-actor-extensions.md#govern-changes-to-authority). Record identity, exact change, revision and approval evidence in the journal. No per-request Cosign call. Sign a subsequent export if another site will rely on it. |

A valid signature establishes origin and integrity. The site still decides whether to activate the release, and the coordinator still authorizes each operation. Rauthy's login and token keys are independent of release and policy signing keys.

## Features that can share the existing processes

Enable each module only after its [controls and protocols](17b-actor-evidence.md#protocol-and-accounting-profiles) pass qualification. They can share the existing processes within the same trust domain. Measure the incremental cost of each.

- **MCP tool execution and A2A.** Qualify tool execution separately from the management tools. Map A2A messages to the coordinator's tasks and inbox. Recheck tool arguments, callbacks, artifacts and delegated rights. HTTP and MCP use the same connector and operation ID.
- **Models.** Add one provider adapter to the connector. Route through the same gateway. Bind model alias, session, cache scope, rate, price and maximum charge before sending. Settle input, output, reasoning and cache usage from provider evidence. Block unapproved retries and fallbacks. [Agentgateway's per-key budgets](https://agentgateway.dev/docs/standalone/latest/documentation/llm/cost-controls/budget-limits/) charge after a response. A request can cross the limit or lack usage data. Reserve the maximum against shared limits before dispatch and retain uncertain charges.

**On-demand workloads.** Keep the [agent harness and build tools](17d-agent-environments.md) in separate workload images outside the four resident services. The runner supplies the same plan to each worker. The worker translates it into native settings. No per-harness policy engine, proxy or daemon is required.

## Opt-in integrations

Follow the [Kubernetes integration model](../kubernetes-integrations.md). Select one provider for each fact or enforcement point. Prefer an existing qualified endpoint. Declare only overrides in the actor site file’s `integrations` block. No external provider in this table starts by default.

| Proposed setting and need | Default | Optional integration and operating cost |
| --- | --- | --- |
| `humanIdentity` · Directory sign-in | Local enrollment, client certificates and groups | Use the site's OIDC issuer via [openidconnect](https://docs.rs/openidconnect/latest/openidconnect/). When adding a new self-hosted issuer, use [Rauthy](#identity-provider-storage) by default. Verify stable subjects and group removal. |
| `workloadIdentity` · Cross-cluster workload identity | Projected token and observed Pod UID | [SPIRE](https://github.com/spiffe/spire) server and node agents. Match attestation to the live attempt. |
| `relationships` · Shared relationship graph | Local parent and group checks | [SpiceDB](https://github.com/authzed/spicedb) service and datastore. Require a sufficiently recent relationship revision after revocation. |
| `policy` · Who decides each permission | CEL Policy YAML | Select native Cedar or assign specific checks to an [AuthZEN](https://openid.net/specs/authorization-api-1_0-final.html) endpoint or a qualified native adapter such as [OPA](https://www.openpolicyagent.org/docs/rest-api). The identity provider may also offer this service. [Example](#assigning-policy-checks). |
| `secrets` · Dynamic provider secrets | Scoped credential mounted only in the connector | [OpenBao](https://github.com/openbao/openbao) service and recovery custody. Use [control groups](https://openbao.org/docs/concepts/control-groups/) for independent approval of secret release where needed. The inventory write still requires its own authorization. |
| `telemetry` · Central monitoring | Local timeline, counters, alerts and signed evidence export | Send redacted [OTLP](https://docs.rs/opentelemetry-otlp/latest/opentelemetry_otlp/) to an existing backend. Add a shared [OpenTelemetry Collector](https://opentelemetry.io/docs/collector/) for filtering or fan-out. Bound queues. Keep audit evidence under independent custody. |
| `journal` · Concurrent writers or managed recovery | Single-writer SQLite | Managed [PostgreSQL](https://www.postgresql.org/docs/current/transaction-iso.html) via [tokio-postgres](https://docs.rs/tokio-postgres/latest/tokio_postgres/) with verified TLS. Prove unique claims and shared budget enforcement during retries and failover. |
| `isolation` · Untrusted workloads | Refuse untrusted execution | Compare [Kata Containers](https://github.com/kata-containers/kata-containers) with the [bundled VM design](15-bundled-microvm-pods.md). Budget one VM per attempt. Require verified isolation, network enforcement and teardown on the actual node. |
| `harness` · Model and tool loop | Goose for new agent environments once qualified. The inventory trial needs no harness. | Register [approved worker revisions](17e-harness-adapters.md#switch-the-default). Run only the selected image during an attempt. Measure the full worker and its runtime. |

### Identity provider storage

Require native support for external PostgreSQL, including managed deployments, from self-hosted identity providers we recommend. A lightweight provider should also run with embedded storage. Sites using an existing issuer need only qualify its identity interface. Configure storage in the provider's deployment. Changing it must leave the actor journal and Kubernetes storage unchanged.

- **[Rauthy](https://sebadob.github.io/rauthy/) (Rust)** is the default for new self-hosted OIDC installations. It supports passwords, passkeys and [service clients](https://sebadob.github.io/rauthy/work/oidc_basics.html). Start with one separate Rauthy container using embedded Hiqlite or connect it to managed PostgreSQL. Count its resources separately from the coordinator. Its [migration tool](https://sebadob.github.io/rauthy/config/db_migration.html) overwrites the destination on every startup until the migration setting is removed.
- **[Pocket ID](https://pocket-id.org/docs/setup/database) (Go)** remains an option for passkey-only sign-in. Use local SQLite for one replica or PostgreSQL for one or more replicas. With PostgreSQL, account for uploaded files and keep a separate backup of the encryption key. Its [import procedure](https://pocket-id.org/docs/setup/backups) is experimental and replaces destination data.
- **[Keycloak](https://www.keycloak.org/server/db)** also supports MySQL, MariaDB, SQL Server and Oracle. Check the provider's supported engine versions before provisioning.

The provider and coordinator may share one managed PostgreSQL instance with separate databases, [restricted roles](https://www.postgresql.org/docs/current/ddl-priv.html) and credentials. Verify TLS server identity. Neither application can read or change the other's data. Plan for a shared outage and [test recovery separately](17a-actor-implementation.md#identity-storage-tests).

### Identity mapping

Enroll people by verified issuer and subject. Prefer passkeys for humans. Map a confidential client using `client_credentials` to a stable service or agent, with a separate human owner. Bind each run to its own short-lived workload identity. Never give the Job a reusable client secret or create a directory account per run.

**Rauthy.** Use authorization code with PKCE for people. Set [allowed resources](https://sebadob.github.io/rauthy/work/resource_indicators.html) per client, leave `default_aud` empty and request one `resource` per access token. Keep Kubernetes outside the actor clients' allowed resources. Qualify [delegated token exchange](https://sebadob.github.io/rauthy/work/token_exchange.html) separately. The `act` claim identifies the caller. The coordinator still checks the live delegation, ownership, approvals and limits under the [authorization contract](17-actor-extensions.md#the-authorization-contract).

**Keycloak.** Map a [confidential client with a service account](https://www.keycloak.org/docs/latest/server_admin/index.html#_service_accounts) to the same actor model. In [Keycloak 26.8](https://www.keycloak.org/2026/12/keycloak-as-authorization-server-for-multi-hop-delegation), standard token exchange is supported, delegation claims are in preview and resource indicators are experimental. Keep the base deployment independent of preview features.

The federation profile uses the same OIDC configuration for Rauthy and an existing issuer. This proposed fragment belongs to the actor system.

```json
{
  "profile": "management",
  "integrations": {
    "humanIdentity": {
      "provider": "oidc",
      "configRef": "actor-login",
      "apiAudience": "https://actors.example/v1alpha1",
      "mcpAudience": "https://actors.example/mcp"
    }
  }
}
```

The `actor-login` reference supplies the issuer, actor client registration and trust configuration. Kubernetes keeps its own [OIDC client ID](../auth.md) and RBAC bindings. Preflight checks for audience overlap, independent credentials and provider support for the [access boundary](17-actor-extensions.md#separate-access-even-with-one-sign-in). Refuse an unsafe configuration. Provider outages block dependent work while preserving independently authorized recovery.

### Assigning policy checks

The starter catalog classifies `parentWarehouseAccess` as a `grant` for `inventory.reserve@1`. Apply the [warehouse schema](17-warehouse-input.schema.json), which extends the [shared input](17-actor-extensions.md#shared-policy-input). Here the support agent calls on Ana’s behalf. This input checks the stock service, one of the two required parents, during an active attempt.

```json
{
  "version": "v1alpha1",
  "principal": {"type": "service", "id": "service/stock", "warehouses": ["West"]},
  "action": "inventory.reserve@1",
  "resource": {"type": "warehouse", "id": "warehouse/west", "warehouse": "West", "order": "R-17", "revision": 6},
  "context": {
    "tenant": "shop-8",
    "check": "parentWarehouseAccess",
    "caller": "agent/support",
    "initiator": "user/ana",
    "actingFor": {"type": "person", "id": "user/ana"},
    "workload": "pod/p7",
    "arguments": {"sku": "SKU-42", "quantity": 3}
  }
}
```

Repeat with only `principal` changed to `{"type":"human","id":"user/ana","warehouses":["West","East"]}`. CEL sees the warehouse names as a list. Cedar sees the same unordered values as a set on each parent entity. The order and revision identify the target precondition. Never substitute the warehouse name for its verified ID.

The starter policy uses `authority: cel` and `format: cel-policy-yaml`.

```yaml
name: parent-warehouse
rule:
  variables:
    - name: allowed
      expression: "principal.warehouses"
  match:
    - condition: "resource.warehouse in variables.allowed"
      output: "true"
    - output: "false"
```

The quoted outputs are CEL source. They evaluate to booleans. The final entry denies access when the list omits the warehouse. For the same check, `format: cel-expression` accepts this shorthand.

```cel
resource.warehouse in principal.warehouses
```

To use Cedar, select `authority: cedar` with `format: cedar-text` for the policy below or `format: cedar-json` for the equivalent [JSON policy set](https://docs.rs/cedar-policy/latest/cedar_policy/struct.PolicySet.html#method.from_json_value). Map the parent to the principal entity with a set of warehouse names and the target to the resource entity. Scope this policy set to the named check for `inventory.reserve@1`.

```cedar
permit (principal, action == Action::"inventory.reserve@1", resource)
when { principal.warehouses.contains(resource.warehouse) };
```

Both parents pass for West. For East (`warehouse/east`), only Ana passes. The stock check returns `{"decision":"deny","reason":"missing_grant"}`. With no verified warehouse list it returns `unavailable` with `invalid_input` instead. A separate `restriction` against reserving in West returns `deny` with `prohibited` even if both parents have access. Only the first denial can lead to a [separate sponsorship request](17-actor-extensions.md#decision-and-reason).

The following fragment changes two assignments. AuthZEN decides Ana’s own permission and Cedar decides whether she may delegate. The remaining checks, including the agent’s permission, stay with CEL Policy YAML. Each local `configRef` resolves to a reviewed catalog entry with the format, source and schema.

```json
{
  "integrations": {
    "policy": {
      "catalogRef": "shop-policy-v1",
      "assignments": [
        {
          "tenant": "shop-8",
          "subjectType": "human",
          "action": "inventory.reserve@1",
          "resourceType": "warehouse",
          "check": "representedSubjectMayPerform",
          "authority": "authzen",
          "configRef": "company-inventory"
        },
        {
          "tenant": "shop-8",
          "subjectType": "human",
          "action": "inventory.reserve@1",
          "resourceType": "warehouse",
          "check": "representedSubjectMayDelegate",
          "authority": "cedar",
          "configRef": "shop-delegation-v1"
        }
      ]
    }
  }
}
```

Resolve the complete mapping before activation. The provider receives the verified subject, action, exact resource and required context, including SKU, quantity and tenant. Send only the fields needed for this check. Keep the service credential in `company-inventory` separate from the caller's credentials. The mapping covers all warehouses in this tenant. A refusal for East is final for that check.

A complete external mapping can leave both local evaluators idle. Activate a mapping change under the existing policy, record its revision and recheck outstanding work. A comparison run may log differences but cannot affect a live decision.

## First replacement test

1. Replace one source of parent permissions in the [site trial](17a-actor-implementation.md#milestones-and-merge-criteria) with a simulated HTTP service. Keep every other check active with its assigned authority. For `inventory.reserve@1` Ana can use West and East. The stock parent can use West. Expect `allow` for West, `deny` for East on the ordinary path and `unavailable` for missing evidence. An allow still requires review. For East, test both a verified absence of permission (`missing_grant`) and a bare refusal (`unclassified_denial`). Only the former can qualify for a separate sponsorship request.
2. Run the [52 cases](17-actor-cases.json) with two synthetic tenants. Compare decisions, effects, retained amounts and settlement. Test timeout, missing result, stale membership and revocation after approval. A shadow adapter cannot send, approve or charge.
3. Before enabling a real integration, record its version, human owner, permissions, measured resource change, failure behavior and rollback. Drain old authority before switching. Reconcile outstanding effects before reopening.

The [ARM64 trial](../spec16-core.md) covered synthetic traffic through Agentgateway 1.8.1. Its process measurements excluded the gateway. Qualify the identity handoff and write separately. Compare a direct Rust listener only as a controlled alternative under the [same limits](17a-actor-implementation.md#proposed-engineering-targets). Keep one listener active and require equivalent identity, rate, revocation and bypass checks.
