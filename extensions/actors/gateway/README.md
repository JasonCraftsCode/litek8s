# Private inventory listener

[Español](README.es.md) · [Site plan](../deploy/README.md)

Use the pinned [Agentgateway 1.8.1 release](https://github.com/agentgateway/agentgateway/releases/tag/v1.8.1) for your Linux architecture. Package the verified static binary as the image entrypoint. From `extensions/actors`, use the [gateway Dockerfile](Dockerfile) with a clean context containing only the verified executable named `agentgateway`.

```sh
docker build --platform "linux/$ARCH" -f gateway/Dockerfile -t "agentgateway:1.8.1-$ARCH" "$CONTEXT"
```

Set `gatewayImage` in the [site settings](../deploy/site.example.json) to the resulting registry reference with the approved OCI digest. Verify the executable checksum separately. The [native site server](../site-server/README.md) forwards the protected bridge’s TCP stream to a ready local Pod of `agentgateway.actors-system.svc:9443`. TLS terminates in that Pod. Keep the Job’s bridge address unchanged and issue the `listener.pem` certificate for that IP.

Supply Secret `actors-agentgateway-tls` in `actors-system` with `listener.pem`, `listener.key`, the dedicated client chain and key `agentgateway.pem` and `agentgateway.key`, `signer-ca.pem` for the coordinator's gateway listener, and public `cluster-jwks.json`. Keep the optional MCP continuation key, provider credentials and Kubernetes API tokens out of this Pod. Its network policy allows inbound TCP 9443 from the bridge address and outbound DNS and TCP 19444 to the coordinator.

From `extensions/actors`, validate the listener against a private copy of the Secret files in `$KEYS`. Use the verified binary and an independently trusted SHA-256. Set `existingBridge` to the confirmed `startupConfig` before validation.

```sh
umask 077
python3 -B gateway/configure.py --site "$SITE" --keys "$KEYS" --binary "$GATEWAY" --sha256 "$SHA256" > "$PRIVATE/listener.json"
python3 -IB deploy/render.py trusted-http "$SITE" > "$PRIVATE/execution.json"
```

The validation command checks the executable version, revision and digest and runs `--validate-only`. Its output uses the installed mount at `/etc/actors/tls`. The renderer includes that same listener in ConfigMap `actors-agentgateway`. Deploy the reviewed List. The Pod starts with `-f /etc/actors/config.json`.

The proxy checks the Job token, replaces untrusted headers and forwards the verified bearer and JSON over mTLS to `actors-gateway.actors-system.svc:19444`. Use the [coordinator’s dedicated bridge.json](../deploy/README.md#gateway-handoff) to pin only `service/agentgateway`. The coordinator verifies the token and live assignment again before passing a typed request binding to the connector. Tokens missing the required Job claims fail closed.

The [loopback test](../tests/common/agentgateway.rs) uses temporary credentials and a synthetic assignment. Run it from the repository root with the matching pinned release binary.

```sh
ACTORS_AGENTGATEWAY="$GATEWAY" dev/cargo test --release --locked \
  --manifest-path extensions/actors/Cargo.toml --features agentgateway-trial \
  --test connector agentgateway::real_gateway_to_private_inventory -- --exact
```

Check the output for one passing test. This verifies the proxy and TLS hops. A site still needs current host, admission, projection and bypass proofs. Withdraw the route and drain workers before changing credentials. Rotate the coordinator and gateway trust independently and repeat the denial tests.

## Optional private MCP execution

Set `"executionMcp": true` in the site settings and regenerate both Pods together. The renderer enables the same route in Agentgateway and the coordinator. Keep the HTTP identity, placement, public keys and review requirements. Send a projected token and JSON via `POST /v1alpha1/mcp` with `Accept: application/json, text/event-stream`. Browser origins and session headers are refused. The coordinator checks the live Job before discovery and submission and exposes only `inventory_action` for the reviewed run. Arguments must match the approved proposal digest.

- With `MCP-Protocol-Version: 2025-06-18`, initialize, list tools and submit the proposal. For a pending write, repeat the same proposal with the returned `operationId` after independent review.
- With [2026-07-28 Streamable HTTP](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http), use [sessionless discovery](https://modelcontextprotocol.io/specification/2026-07-28/server/discover) and the matching version, method, tool name and request metadata. After `input_required`, follow the [multi-round protocol](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/mrtr). Wait for independent review, use a new JSON-RPC ID, keep the arguments unchanged and echo the opaque `params.requestState`. The signed state expires within five minutes or earlier at the Job or operation deadline. It carries no authority. A stale state requires fresh discovery and the original request key.

The gateway passes these HTTP requests to the coordinator without MCP translation. Neither profile advertises MCP tasks or OAuth. The [upstream binary trial](../tests/common/agentgateway.rs) uses separate Jobs to check replay, a changed quantity, forged state, a downgrade, key withdrawal, membership loss between rounds, cancellation and HTTP recovery. Verify exactly one claim on success and zero after withdrawal.

## Compare the two ingress processes in isolation

The [direct Rust listener](../tests/common/direct_gateway.rs) exists only in the opt-in integration test binary. The deployment, configuration renderer and installed commands still require Agentgateway. The comparison creates temporary test identities and two loopback ports for the listener and signer. It never reads a cluster configuration. It starts exactly one ingress process per disposable site and destroys it before creating the next site. These loopback listeners exercise the protocol in isolation. The installed coordinator passes private Rust values to the connector. The signed loopback tests below cover the network protocol only. Do not use their timings to estimate the installed coordinator’s cost.

From the checkout root, set `ACTORS_AGENTGATEWAY` to the verified release executable and run

```sh
export ACTORS_AGENTGATEWAY
dev/cargo test --release --locked --manifest-path extensions/actors/Cargo.toml \
  --features agentgateway-trial --test connector \
  agentgateway::compare_gateway_routes -- --exact --nocapture
```

Require one passing test and the `ACTORS_GATEWAY_COMPARISON` record. The same [driver](../tests/common/agentgateway.rs) exercises both listeners. Each accepts TLS 1.3 and the projected bearer on two exact POST paths. The private signer verifies the live workload and emits a short-lived request assertion. The connector checks the assertion before a durable claim and inventory delivery. Both trials reject a second audience, wrong Pod, wrong route, forged identity and request state, withdrawn keys, lost group membership, stale attempts and direct access to the signer and connector. The success case requires one claim, three settled units and a single charge of 42 micro-units. Withdrawal must leave zero claims and zero spend.

The denial test sets the HTTP bucket to 12 tokens with one refill per minute. The normal synthetic load profile uses 64 tokens and refills 32 each second. MCP always uses the latter limits. Only the TLS credentials and public workload keys are provisioned in the listener directory. The signing key and the connector's client identity stay with the signer.

### Check denials and key replacement

With the same pinned executable in `ACTORS_AGENTGATEWAY`, run the [independent denial trial](../tests/common/gateway_denials.rs) from the repository root.

```sh
dev/cargo test --release --locked --manifest-path extensions/actors/Cargo.toml \
  --features agentgateway-trial --test connector \
  agentgateway::compare_gateway_denials -- --exact --nocapture
```

Require one passing test and `ACTORS_GATEWAY_DENIALS`. Every listener must refuse the same 21 invalid projections on **each** protocol, including an extra audience, a stale Job UID, a different ServiceAccount or Pod, a Secret binding, an unknown key and an expired token. Injected identity headers cannot supply authentication or change the proposal. The Job has no client certificate. Neither it nor a different enrolled peer can address the signer, connector or inventory directly.

Each disposable site initially accepts two public cluster keys. The private signer then withdraws the older key while the listener still sees both. Separately, the connector retires the original assertion key before the signer restarts with its replacement. The trial stops the listener while a pending proposal awaits its reply, checks for transport loss and starts a single replacement with the current public key set. After cancellation the old Job loses tool discovery and submission. A captured, formerly valid assertion cannot reach the proposal handler.

The coordinator fixture accepts six pending proposals, with zero claims and zero provider effects. The normal rate limits apply throughout. These results cover the loopback profile only. They do not establish enforcement on a real node, protection against replay of a live bearer, or permission to deploy the comparison listener.

### Local measurements

These are historical measurements of ingress only. The [saved macOS arm64 run](comparison-macos-arm64.json) used macOS 27.3.1 and a Rust 1.99 release build of the test binary. The table gives medians from three paired trials with alternating order. Every trial used a new process and site. Two additional sites tested group withdrawal. Times include loopback transport, live identity and authorization checks, the journal transaction and the reply. The MCP completion also includes the inventory write and receipt.

| Ingress | RSS before / after (KiB) | Readiness (ms) | Pending HTTP (ms) | Approved MCP completion (ms) |
| --- | ---: | ---: | ---: | ---: |
| Agentgateway 1.8.1 | 29,120 / 34,672 | 4.064 | 8.650 | 13.682 |
| Direct Rust test | 10,128 / 14,432 | 4.115 | 7.421 | 12.961 |

The first memory sample occurs 120 ms after the socket opens. The last comes after cancellation and throttling. The listener used a median 0.04 CPU seconds between samples in each profile. Startup time in the JSON includes rendering and binary validation for Agentgateway. Both the signer and the rest of the site run outside these child-process samples. Linux also reports PSS from `smaps_rollup`. macOS reports RSS only. These short trials do not establish the five-minute idle or sustained throughput targets and confer no deployment approval.
