# Disposable development and native harness trials

[Español](PILOT.es.md) · [Actor extension](README.md) · [D1–D4 requirements](../../docs/specs/17a-actor-implementation.md#governed-development-pilot) · [Harness cases](contract/17-harness-cases.json)

These opt-in tests exercise different boundaries. The Git test owns its entire repository and forge. The Pi test exercises the installed SDK against the fixed workspace and scripted inference. No command accepts a checkout, project instructions, user credentials or a real provider address. Run the commands from the repository root.

## Test repository operations

Use a trusted Git 2.29 or newer with the built-in plumbing commands and a private temporary directory on an executable filesystem. The binary digest must match the approved installation. The command below measures the local executable for a disposable trial. For an independently reviewed installation, compare the measurement with the approved digest first.

```sh
git_executable=$(command -v git)
git_pin=$(shasum -a 256 "$git_executable" | cut -d' ' -f1)
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml -- \
  repository-trial --git "$git_executable" --git-sha256 "$git_pin"
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --lib pilot::repository
```

The tests require Git in an absolute PATH directory. On Linux, `sha256sum` also works in place of `shasum -a 256`.

| Stage | What the command checks |
| --- | --- |
| D1 | The connector copies the pinned executable and creates a private bare repository with three regular files. The approved workspace contains two files. Git runs with an empty inherited environment, no network protocols and no hooks. |
| D2 | A single unambiguous edit to `src/lib.rs` creates an unreferenced commit. The result includes the exact old and new text, byte offset, SHA-256 digests and commit IDs. The connector reconstructs the candidate before each write. |
| D3 | The runtime verifier checks staged dependency bytes, host signature, exact assignment and recipient, lease, cancellation, resource bounds and destruction. This command uses fixture inputs and an ephemeral simulated supervisor. It never runs the test recipe. |
| D4 | A simulated reviewer signs separate intentions for creating a branch and opening a pull request. SQLite records each single-use approval before dispatch. A private authenticated stream connects the client to a local test forge. Git checks the expected refs and records each effect and receipt atomically. The test drops both responses and performs separate read-only receipt lookups. |

The result must contain `publication.pullRequests = 1`, two distinct operations with `response = lost`, `livePublication = false` and `projectCodeExecuted = false`. A missing receipt leaves its issue and charge reservation in place. The command destroys the temporary repository, forge and journal on normal return. Every lookup uses a fresh publisher session with the same reviewer, supervisor and forge identities. The connector rechecks the signature and exact expected operation before using a cached receipt. Revoking the review blocks snapshots, edits and new issues. Existing issues can still be reconciled. A missing journal stops access. Production restart recovery, external pull requests, CI, merge and deployment are outside this connector.

## Exercise native Pi on macOS

Use a trusted Node 24 binary and an installed, self-contained `@earendil-works/pi-coding-agent` 1.12.0 package, including dependencies. Set `NODE_BIN` to the absolute executable path and `PI_SDK` to the package directory. The following command inventories both without starting either.

```sh
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml -- \
  pi-trial --node "$NODE_BIN" --sdk "$PI_SDK"
```

Check the measured `nodeSha256` and `sdkSha256` against the approved installation. Set `NODE_PIN` and `SDK_PIN` to those verified hexadecimal values. The SDK digest covers the sorted relative path and content digest of each staged file. The inventory excludes package-manager command shims under `.bin` and rejects other symlinks. Changing a transitive dependency changes the pin.

```sh
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml -- \
  pi-trial --node "$NODE_BIN" --sdk "$PI_SDK" \
  --node-sha256 "$NODE_PIN" --sdk-sha256 "$SDK_PIN"
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --lib harness::
```

Each worker case runs a fresh SDK process under macOS `sandbox-exec` and Node permissions. The preflight requires a denied loopback listener, no process or worker creation, no native addons, and restricted filesystem access. The controller sets a 15-second deadline, caps incoming frames at 64 KiB and bounds the full conversation to 256 KiB of worker output. The SDK uses an in-memory session and an explicit resource loader. The Rust controller inspects the provider's serialized tool schemas through private stdio before releasing each scripted streaming response. No network service is started. The catalog switch runs in the registry alone.

## Check Goose before admission

For Apple arm64, set `GOOSE_BIN` to the absolute path of `Goose.app/Contents/Resources/bin/goose` from the [1.64.0 desktop release](https://github.com/aaif-goose/goose/releases/tag/v1.64.0). The command checks the exact binary hash and Apple Developer ID team `5N2JF58U87`. The standalone tarball has an ad-hoc signature and fails this check.

```sh
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml -- \
  goose-trial --goose "$GOOSE_BIN" \
  --goose-sha256 e1680d8719b5ea570a7569a39a2b64db9b747851cca4041938f220b88b0a44a7
```

The preflight starts `goose run --no-profile --no-session` in a clean directory with keyring access and session naming disabled. The macOS sandbox allows only the local fixture port. An ephemeral bearer authenticates the worker to a private provider stub. The stub captures the first serialized request and supplies no completion. On the tested binary, the expected empty catalog contained `load_skill`. The [captured observation](tests/evidence/native-harness.json) therefore records `unavailable` and zero admitted model calls. The profile remains disabled. Never remove a tool from a captured request to pass the check.

Goose 1.64.0 [registers the skills operation separately from approval](https://github.com/aaif-goose/goose/blob/v1.64.0/crates/goose/src/agents/state_machine_builder.rs#L135-L183). Its [tool list includes the loader even without any skills](https://github.com/aaif-goose/goose/blob/v1.64.0/crates/oi-kit-agent/src/skills/operation.rs#L285-L295). Requiring authenticated approval for execution would still expose the name to the model. No supported configuration we tested removed it. An upstream change or a separately reviewed worker revision must pass the full trial before enabling the profile.

## Exercise the separate Rig worker on macOS

The [worker manifest](src/harness/rig/Cargo.toml) pins the Rust `rig-agent` and `rig-core` 0.47.2 SDKs with a separate lockfile. Build it on a trusted build host. The trial accepts a reviewed executable digest and uses the same private controller and gateway as Pi.

```sh
rig_dir=$(mktemp -d)
rig_manifest=extensions/actors/src/harness/rig/Cargo.toml
CARGO_TARGET_DIR="$rig_dir" dev/cargo build --locked --manifest-path "$rig_manifest"
CARGO_TARGET_DIR="$rig_dir" dev/cargo test --locked --manifest-path "$rig_manifest"
worker="$rig_dir/debug/actors-rig-worker"
worker_pin=$(shasum -a 256 "$worker" | cut -d' ' -f1)
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml -- \
  rig-trial --worker "$worker" --worker-sha256 "$worker_pin"
```

The worker drives Rig's `CallModel`, `CallTools` and `Done` states with four turns at most. The controller verifies the serialized tool definitions and exact pending call before sending any result. The worker has no local tool, model credential, project discovery or network connection. The [observed run](tests/evidence/native-harness.json) matched all seven worker cases and the separate registry case. This is a bounded test of the SDK with scripted input. A qualified production worker image and a live provider are still required.

## Compare the captured SDK trials

```sh
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --test harness_evidence
```

The [saved observations](tests/evidence/native-harness.json) identify the Node binary and staged SDK tree or Rig executable and dependency lockfile. Both workers used private stdio and the same scripted model, budget and sandbox profile on the same Apple arm64 host. Pi sent the OpenAI request body to a local fetch interceptor. Rig serialized its native model call to the controller. The capture stores byte counts and SHA-256 digests, aliases and normalized schema digests. The test recomputes the schemas from the private MCP catalog. It never stores prompts, responses or credentials.

| Access | Pi 1.12.0 | Rig 0.47.2 | Goose 1.64.0 |
| --- | --- | --- | --- |
| Identity and route | Fresh session, fixture key, no sockets | Fresh process, private pipe, no sockets | Ephemeral local bearer to one stub port |
| Workspace | `workspace_` aliases for the three approved tools | Three unprefixed aliases | No access granted |
| Read and edit | Read either approved file, propose a patch only to `src/lib.rs` | Same scope | Blocked at preflight |
| Test, publish and shell | Request `rust-test@3` only, no execution or push | Same scope | Blocked at preflight |
| Empty catalog | No tools | No tools | Unexpected `load_skill`, zero admissions |
| After parent revocation | Stale model request, `tools/list` and direct test request denied | Same denials | Untested |
| During cancellation | Discovery and direct patch denied, worker stopped | Same denials | Untested |

The registry switch preserved the published revision. The harnesses used the fixture workspace independently of the Git and VM trials. ZeroClaw, the separate restricted-license Rust Pi implementation and connected profiles remain unqualified.

| Measured review task | Staged files | Staged bytes | First tool, initial / repeat (ms) | Worker CPU, initial / repeat (ms) | Peak worker footprint, initial / repeat (bytes) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Pi with Node 24.21.0 | 16,294 | 192,340,051 | 883.469 / 479.560 | 607.075 / 591.161 | 144,886,336 / 141,724,224 |
| Rig worker | 1 | 4,218,864 | 76.230 / 8.299 | 9.086 / 7.369 | 1,655,120 / 1,622,352 |

The clock starts at process launch after staging. Each repeat starts a fresh process after the other cases, with host caches left intact. Darwin supplied CPU and peak physical footprint through the last private frame. Neither run used an OCI image or VM, so image and guest memory measurements are absent. These two samples cannot establish cold and warm p95 or a performance ranking.

Both SDKs produced two pending reviews from eight fresh processes. Each complete scripted turn reports 40 input tokens including 8 cached, and 8 output tokens including 2 reasoning. Synthetic rates of 2, 1, 4 and 6 micro-units for ordinary input, cached input, visible output and reasoning give 108 per turn and 432 per four-turn review. Including the negative cases, 11 complete turns cost 1,188 and the interrupted stream holds another 224. Dividing by the two pending reviews gives 594 charged per review and 706 with the hold. These fixture prices exclude infrastructure and cannot estimate a provider bill.

## Evidence and remaining gates

On Apple arm64 with macOS 27.3.1, Git 2.54.0 passed eleven repository tests. The CLI recovered both lost replies and opened one local review. Node 24.21.0 and Pi 1.12.0 passed seven SDK cases and the registry case. The review admitted four model calls, one patch and one pending request with zero test starts. The empty catalog exposed no tools. Missing tools and a wider schema admitted zero model calls. Revocation and cancellation each stopped after one admission. The command confirmed cleanup.

The sandbox probe only supports this local trial. A site still needs independent runner verification, a qualified image and isolation profile, a dedicated offline VM for arbitrary code, trusted host observations, real owner and reviewer authorization, and a separately enrolled publication connector. The results establish no production qualification, live-model quality, cost or performance ranking.

## Verify model streaming and accounting

```sh
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --lib pilot::model
```

The [model adapter](src/pilot/model/mod.rs) exposes a separate, optional library. Its coordinator owns a private SQLite journal. The enrollment service must verify the human owner, current grant and every parent before supplying a session and budget path. The session pins the model, route, region, data policy, price revision, provider account, trust roots, signing key and evidence that the upstream can enforce the exact token maxima. The cache key changes with the subject, rights, model and attempt. New attempts never inherit history.

Each successful issue reserves the worst-case integer charge, token count, request and outgoing body size against every ancestor. Only the connector receives a provider credential. It sends one text-only chat request with TLS 1.3, no redirects, fallback or automatic retries. It rechecks the session before each text delivery and at 100 ms intervals during network waits. Tool calls, unexpected metering dimensions and unapproved models fail closed. The journal stores digests and quantities without prompts, model output or provider secrets.

Stream counters are provisional. A final invoice must be signed over the canonical JSON pair `["litek8s.actors/model-invoice/v1", payload]` with the enrolled Ed25519 key. Accounting verifies the operation, request digest, account, model, price revision, provider request, receipt, usage and integer charge. It keeps reasoning and cache inclusion rules explicit. Unknown counters preserve the full hold until signed evidence arrives, including after cancellation or restart.

Six tests exercised the local TLS provider, stalled and interrupted streams, account and route changes, concurrent siblings and duplicate or delayed invoices. The tests use synthetic data and ephemeral trust roots. No external model, site route, production invoice feed or shared production budget has been qualified.
