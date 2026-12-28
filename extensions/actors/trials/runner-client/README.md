# Runner transport trial

[Español](README.es.md) · [Darwin arm64 data](darwin-arm64.json) · [Spec 17a](../../../../docs/specs/17a-actor-implementation.md#integration-checkpoints)

Keep kube-rs in the runner. The standalone Hyper example produced a smaller executable, but opened a new TLS connection for every call. The experiment does not measure an incremental saving in the linked actor binary or establish parity for authentication, admission, revocation and cleanup.

## Reproduce

Use a checkout of `1dd1177e` with Rust 1.99.0, Python 3.9 or newer linked to a TLS 1.3 implementation, and the OpenSSL CLI. From the repository root run the following commands.

```sh
dev/cargo build --locked --release --manifest-path extensions/actors/Cargo.toml \
  --example runner-kube --example runner-hyper
target=$(dev/cargo --print-target)
python3 -IB extensions/actors/trials/runner-client/run.py \
  "extensions/actors/target/${target:+$target/}release/examples" --idle-seconds 60
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --lib runner::
```

With a custom Cargo target directory, substitute its path for `extensions/actors/target`. The [peer](run.py) creates a temporary CA and an HTTP/1.1 server on IPv4 loopback. Both examples use the pinned CA and the same synthetic credential. The fixture needs no kubeconfig, Kubernetes server, user credentials or MCP session. It fails on a missing request, a changed body or scope, an extra retry, a debug binary or an incomplete sample window.

## What is measured

The [kube-rs example](../../examples/runner-kube.rs) uses the client-only features from the actor manifest, a pooled client and raw requests with automatic retries disabled, as in the [runner](../../src/runner/client.rs). The [Hyper example](../../examples/runner-hyper.rs) independently implements the verified TLS connection and HTTP/1.1 handshake per request from the [UI client](../../../../src/ui/client.rs). Neither links private core modules. Both run the [same bounded trace](../../examples/client_trial/mod.rs) with three seconds per call and a 4 MiB response limit.

Each clean run uses a new client process. Timing begins before the suspended Job POST and ends at a matching Ready observation. Seven calls reach that point, including account creation, both registration reads, a conditional activation patch, an exact-name Pod list and a Pod read. Five cancellation calls recheck ownership, delete with UID and resource version preconditions, then verify Job absence. This models the [Job flow](../../../../src/agent_runs/live.rs) with a local registration barrier. No workload executes. Real dispatch requires the [runner's independent evidence](../../src/runner/reconcile.rs). Production uses verifier-approved Pod observations. The field-selector list is a test of transport behavior only.

The peer records the suspended Job before dropping its POST reply. A fresh process recovers it by name, handles HTTP 410 with one scoped relist and discards a delayed observation. The two processes make 17 calls combined, including separate forbidden and oversized-response probes. The replacement Job trace stops before activation. A swapped account after readiness prevents both deletes. The separate [runner tests](../../src/runner/tests.rs) cover the actual registration, cancellation, restart and cleanup decisions.

## Local observations

The [record](darwin-arm64.json) covers release builds with thin LTO on Apple silicon. The table shows the median of three clean traces. The 61 one-second samples cover the warm third client after cancellation. The Python peer is excluded. Darwin reports RSS and CPU time through `ps`. Linux measures PSS and RSS through `smaps_rollup` and CPU ticks through procfs. A zero CPU delta means no measurable tick. Darwin PSS is unavailable.

| Client | Executable bytes | Requests | TLS connections | Ready (ms) | Median idle RSS (KiB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| kube-rs | 9,095,280 | 12 | 1 | 24.301 | 9,968 |
| Hyper | 4,315,152 | 12 | 12 | 25.817 | 8,832 |

These short observations include peer latency and other host activity. They exclude scheduling, image pulls, provider calls, full-site idle cost and throughput.
