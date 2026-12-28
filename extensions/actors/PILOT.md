# Disposable development and native harness trials

[Español](PILOT.es.md) · [Actor extension](README.md) · [D1–D4 requirements](../../docs/specs/17a-actor-implementation.md#governed-development-pilot) · [Harness cases](contract/17-harness-cases.json)

These two opt-in tests exercise different boundaries. The Git test owns its entire repository and forge. The Pi test exercises the installed SDK against the fixed workspace and scripted inference. Neither command accepts a checkout, project instructions, user credentials or a real provider address. Both run from the repository root.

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

The result must contain `publication.pullRequests = 1`, two distinct operations with `response = lost`, `livePublication = false` and `projectCodeExecuted = false`. A missing receipt leaves its issue and charge reservation in place. The command destroys the temporary repository, forge and journal on normal return. The journal survives connection loss within this trial. Production restart recovery, external pull requests, CI, merge and deployment are outside this connector.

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

## Evidence and remaining gates

On Apple arm64 with macOS 27.3.1, Git 2.54.0 passed nine repository tests. The CLI recovered both lost replies and opened one local review. Node 24.21.0 and Pi 1.12.0 passed seven SDK cases and the registry case. The review admitted four model calls, one patch and one pending request with zero test starts. The empty catalog exposed no tools. Missing tools and a wider schema admitted zero model calls. Revocation and cancellation each stopped after one admission. The command confirmed cleanup.

The sandbox probe only supports this local trial. A site still needs independent runner verification, a qualified image and isolation profile, a dedicated offline VM for arbitrary code, trusted host observations, real owner and reviewer authorization, and a separately enrolled publication connector. The results establish no production qualification, live-model quality, cost or performance ranking.
