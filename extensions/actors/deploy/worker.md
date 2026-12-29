# Build a worker for one site

[Español](worker.es.md) · [Site deployment](README.md) · [Review enrollment](review.md)

A reusable worker image pins the gateway address, its public trust bundle and one adapter. The runner passes only the attempt ID, deadline and gateway address. Prepare a fresh build context outside the checkout with these three common files.

- `litek8s-actors` is the verified Linux musl release for the node architecture. Use [the actor profile](README.md) for that architecture.
- `gateway-ca.pem` is the public trust bundle for the TLS listener. Its certificate must include the bridge IP in the SANs.
- `worker.json` must match the selected target exactly. Replace the example address with the enrolled private IPv4 endpoint.

| Target | Example configuration | Additional files |
| --- | --- | --- |
| `inventory` | `{"bridge":"10.42.0.1:9443"}` | None |
| `rig` | `{"bridge":"10.42.0.1:9443","harness":"rig@1"}` | Static `actors-rig-worker` built below |
| `goose-managed` | `{"bridge":"10.42.0.1:9443","harness":"goose-managed@1"}` | Static `actors-goose-worker` from the [skill guide](skills.md) |
| `pi` | `{"bridge":"10.42.0.1:9443","harness":"pi@1"}` | Node 24 release as `node`, self-contained Pi 1.12.0 installation as `sdk/` |

For Rig 0.47.2, run from the repository root on a matching Linux builder. Its independent workspace uses the same release optimization and code generation settings as the actor. Verify the binary and dependency lock against the approved build before packaging.

```sh
manifest=extensions/actors/src/harness/rig/Cargo.toml
target=$(dev/cargo --print-target)
dev/cargo build --locked --release --manifest-path "$manifest"
worker="${CARGO_TARGET_DIR:-extensions/actors/src/harness/rig/target}/$target/release/actors-rig-worker"
sha256sum "$worker"
install -m 0555 "$worker" "$RIG_CONTEXT/actors-rig-worker"
```

For Pi, verify the [Node and SDK inventory](../PILOT.md#exercise-native-pi-on-macos) on the actual target artifacts. The SDK tree must include runtime dependencies, contain no symlinks or package-manager shims and be readable by UID 65532. Use a digest-pinned `PI_RUNTIME` image with only the matching dynamic loader and shared libraries. Exclude project files, credentials, private keys, tool installers and user state.

Build only the matching target from its own context. These examples assume a builder for the target architecture.

```sh
recipe=extensions/actors/deploy/worker.Dockerfile
docker build -f "$recipe" --target inventory -t worker-inventory "$INVENTORY_CONTEXT"
docker build -f "$recipe" --target rig -t worker-rig "$RIG_CONTEXT"
docker build -f "$recipe" --target pi --build-arg PI_RUNTIME="$PI_RUNTIME" -t worker-pi "$PI_CONTEXT"
```

Enroll the resulting image digest in `placement.image` and the matching review configuration. Drain existing Jobs before switching. Never switch adapters on a running attempt. The inventory target fetches its approved proposal after verification. Existing images with a fixed `proposal` still require that exact input.

## Execution boundary

Use the [trusted Job template](../src/runner/template.rs) with read-only root, a fresh `/workspace` emptyDir and short-lived gateway projection. The SDK child uses private stdio. Linux must enforce Landlock ABI 3 or newer and allow the additional seccomp filter. The launcher restricts file access to the runtime and fresh directory and denies socket creation. Pi receives a private models file and uses an in-memory session. All SDKs must confirm a denied loopback listener before plan delivery. Missing isolation or a mismatched revision stops the Job.

The client authenticates over TLS 1.3 on every call. It verifies the attempt, deadline, revision 19 catalog digest and schema shapes, checks MCP discovery and checks the native SDK aliases on each model turn. The coordinator owns history, model credentials, usage accounting and the workspace. It independently authorizes each call. A review allows up to eight turns. A patch stays private and a test request requires separate review. No checkout, terminal or native build is provided. The stock Goose CLI stays disabled. [Managed Goose](skills.md) can expose `load_skill` for an explicitly approved set of names.

## Exercise the installed runtime

In a disposable Linux guest, stage one image's files at their absolute paths, with an empty writable `/workspace`. Set the example bridge to an unused port on that guest's isolated private IPv4 interface. Provide a temporary server certificate with the IP SAN, its matching key and the corresponding public CA in `/etc/actors/gateway-ca.pem`. Use exactly `a.fake.sig` without a newline in `/var/run/litek8s/egress/token`. Run as an unprivileged user. The key belongs to the test server and must stay outside the image and SDK directories.

```sh
python3 -IB tests/site/worker_sdk.py --binary /litek8s-actors --cert "$CERT" --key "$KEY"
```

The [fixture](../tests/site/worker_sdk.py) checks 13 messages for Rig or Pi through two file reads, a patch proposal, a test request and a terminal result. A fresh process then receives a denial on message six and must stop. Managed Goose adds a skill call for 15 messages. An empty catalog takes five messages. The [Goose runs](../../../bench/results/2026-12-28-spec17-connected/goose-sdk.jsonl) passed on ARM64. Every run must leave scratch empty. Rig and Pi passed on an ARM64 Ubuntu 24.04 guest using Linux 6.8. This test uses a synthetic TLS gateway. Verify the actual Pod, Agentgateway, admission, resource limits, egress and cleanup separately on the target site.
