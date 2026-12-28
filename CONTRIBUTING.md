# Contributing to litek8s

Thanks for trying litek8s. Bug reports, compatibility gaps ("this chart /
kubectl command works on k3s but not here") and small fixes are the most
useful contributions right now. For anything larger, open an issue first so
we can agree on the approach.

By contributing you agree that your contribution is licensed under the
Apache License 2.0 (the project's license, see [LICENSE](LICENSE)), as
section 5 of the license describes.

## Using litek8s vs developing it

Keep the two apart on your machine. **Use** litek8s from a release
(`brew install jairoFernandez/tap/litek8s` or install.sh): its clusters, `~/.litek8s/docker.sock` and `litek8s-<cluster>`
contexts are your own. **Develop** it with `dev/lk`, which runs this
checkout's release build (rebuilt when a source is newer) with
`LITEK8S_HOME=~/.litek8s-dev`: its own dev VM, clusters, Docker socket,
config, kubeconfig and `lkdev-<cluster>` contexts. A build from a checkout
says so: `litek8s --version` and the UI's header show `DEV <commit>` and
the `LITEK8S_HOME` in use.

```bash
dev/lk build-vm                      # the macOS dev VM's guest from this checkout
eval "$(dev/lk env)"                 # its DOCKER_HOST and KUBECONFIG in this shell
dev/lk dev up && dev/lk ui           # a cluster of the checkout's build, next to the release's
```

Details, the first guest on a new Mac and the pinned `dev/stable.sh` in
[docs/develop-without-docker.md](docs/develop-without-docker.md#using-litek8s-vs-developing-it).

## Build

Use Rust stable (≥ 1.90) and `dev/cargo` from the checkout. On Linux it
selects the static musl target for x86_64 or ARM64. On a GNU Linux host,
install `musl-gcc` (`sudo apt-get install musl-tools` on Debian or Ubuntu)
and run `rustup target add "$(dev/cargo --print-target)"`. On Alpine, install
the native build tools (`musl-dev gcc g++ make perl`).

```bash
dev/cargo build                      # debug
dev/cargo build --release            # release profile
```

Release builds use Rust 1.100.1. The [Linux image](dev/release/rust-musl-image)
pins both server architectures. Linux release binaries use `codegen-units = 1`
and `opt-level = "s"`. The [Dragonball build script](dev/microvm/build-vmm.sh)
sets these defaults separately because it builds in Kata's workspace.

Linux release, benchmark, and guest builds use `pgo/<Rust target>.profdata`
when present in the checkout. For these builds, install Python 3.9+ and
run `rustup component add llvm-tools-preview` to order the server's hot
functions at link time. The container builds install these tools automatically.
Train the profile with the same revision, target, and Rust toolchain as the
release. See the [PGO guide](bench/PGO.md) for training and comparing
resource usage across revisions.

On macOS, `litek8s dev up` also needs the dev VM's guest (a static Linux
build of litek8s plus an Alpine kernel and userland):

```bash
dev/lk build-vm                      # needs a Docker API for the musl build
```

You do not need Docker or OrbStack for that: a pinned litek8s can provide
the Docker API ([docs/develop-without-docker.md](docs/develop-without-docker.md)).

### Optional components

The default `litek8s` binary includes MCP, the Docker Engine API and a small
`ui` command that launches `litek8s-ui` beside it. Release archives ship both
executables. Build them separately to keep the terminal dependencies out of
the server build.

```bash
dev/cargo build --release --bin litek8s
dev/cargo build --release --features ui-client --bin litek8s-ui
```

Use `--no-default-features` for a minimal server, or select any of
`docker`, `mcp` and `ui-launcher` explicitly. Add `--features tui` to
embed the UI in the main executable. Run `dev/cargo test --features ui-client`
to include the standalone UI tests.

On Linux, `dev/cargo` builds the container monitor as a separate
`litek8s-shim` executable. On AMD64, `litek8s` also runs inside microVMs
as the guest service. The virtual machine monitor runs separately on the
host as `litek8s-microvm-vmm`.

The standalone TUI accepts the same options as `litek8s ui`. Local dev
cluster actions use the `litek8s` executable beside it or on `PATH`. The
`docker` feature controls serving the API. Clients can still connect to an
external Docker engine. For a macOS dev VM, pass the same Cargo feature
options to `dev/vm/build-guest-binary.sh` when building its Linux binary.

## Test

```bash
dev/cargo test                       # unit and API tests, no Docker needed
dev/cargo nextest run --features ui-client --profile ci   # server and UI tests, in parallel as in CI
dev/cargo test discovery_and_default_objects    # one test
dev/cargo clippy --features ui-client --all-targets -- -D warnings
cargo fmt
```

- `tests/kube_apiserver.rs`, `tests/audit.rs`, `tests/mcp.rs`, `tests/obs_api.rs` and
  `tests/ha.rs` run the API server in-process and need no Docker.
- Unit tests live next to the code (`#[cfg(test)]`). The terminal UI is
  tested with ratatui's TestBackend at 80x24 (`src/ui/tests.rs`).
- crun runtime and rootless sandbox code only runs on Linux; `bench/vm.sh`
  starts an Ubuntu VM to try it from a Mac.

Keep tests enabled unless explicitly asked to ignore them. If a test needs a
specific environment, include it only in the matching fixture. Fail clearly
if setup is missing or the fixture runs fewer tests than expected.

The [manual Linux integration workflow](.github/workflows/kubernetes-integrations.yml)
runs two additional groups outside the default Cargo and nextest suites.

- On a disposable Linux host, `bench/fixture-tests.sh mounts` runs the image
  volume and CSI bind tests. It needs jq and util-linux. It builds as the
  caller and uses `sudo -n` when needed to run the test binary in a private
  mount namespace with `CAP_SYS_ADMIN`.
- The [encrypted etcd fixture](docs/etcd-encryption.md) runs three rewrite
  tests after preparing a disposable mTLS server and importing the test data.
  Run `bench/etcd-encryption-e2e.sh encrypted /absolute/path/to/litek8s`.

## Compatibility corpus

The yardstick for "does it behave like Kubernetes" is the corpus in
[compat/](compat/README.md): kubectl and Helm workflows in tiers L0 to L4.
A change to the API server, controllers or node agent should keep it at
100 %:

Use a disposable checkout cluster. Select its kubeconfig before startup
because an existing `KUBECONFIG` overrides the checkout default.

```bash
eval "$(dev/lk env)"
dev/lk dev up --name compat
kubectl config current-context      # lkdev-compat
compat/run.sh --tiers L0,L1
compat/run.sh
compat/baseline-k3d.sh
```

Use kubectl, perl and python3, plus Helm for L4. New cases must pass on
k3s via k3d. For the official suite, point `KUBECONFIG` at the disposable
test cluster and run `compat/conformance.sh --target litek8s`. Check
`compat/conformance.sh --help` for suite versions and qualification options.
See [conformance results](compat/CONFORMANCE.md).

## Small-host fixture

For bundled Linux benchmarks and bundled Kubernetes conformance and
non-conformance e2e tests, give each litek8s node 1 vCPU, 512 MiB RAM,
an 8 GiB OS disk and an 8 GiB data disk. Use `bench/run.sh kube-crun`
and compare matching release builds. Retain raw PSS, cgroup memory,
guest `MemAvailable`, idle CPU and Pod readiness results.
See [fixture details](bench/SPEC13-FOOTPRINT.md). For local microbenchmarks
and in-process API load tests, see [speed benchmarks](bench/PERF.md).

## Pull requests

- Keep each PR to one change, with tests where the code has them.
- Run `cargo fmt`, `dev/cargo clippy --features ui-client --all-targets -- -D warnings` and
  `dev/cargo test`. [CI](docs/ci.md#ci-of-litek8s-itself) runs nextest on
  Linux and macOS, plus L0/L1 and the GitHub Actions examples on Linux.
- Performance claims come with numbers and how they were measured; the
  harnesses are in [bench/](bench/).
- Comments and docs say what the code does and why, in plain sentences.
- Keep English guides and specs in `docs/` and mirror their paths in
  `docs/es/`. The Spanish counterpart of this guide is
  `docs/es/contributing.md`. Update commands, defaults and links together.
  Register new guides in `web/docs.manifest.mjs` and follow the
  [site build and link checks](web/README.md).

## Releases

With Apple signing credentials configured, the workflow also produces a
[signed and notarized installer](docs/install.md#macos-installer-signing).

A `v*` tag matching `Cargo.toml`'s version runs
[.github/workflows/release.yml](.github/workflows/release.yml): static
Linux binaries (x86_64, aarch64), the macOS arm64 binary (ad-hoc signed with
the Virtualization entitlement) with the dev VM's guest, and `SHA256SUMS`,
attached to a draft release. Running the workflow by hand builds the same
archives as artifacts without releasing.
