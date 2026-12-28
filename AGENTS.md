# litek8s · Kubernetes in one Rust binary

## Load only what the task needs

- Start with the affected code and nearby tests. Use [the code map](docs/code-map.md) to find one subsystem and its guide.
- For setup, CI or compatibility runs, open the relevant section of [CONTRIBUTING.md](CONTRIBUTING.md).
- Read specs and benchmark reports only for the work they describe. Check current defaults in code.

## Build and run

- Use `dev/cargo build` and `dev/cargo test <filter>`. Run `dev/cargo test` for the default suite or `dev/cargo nextest run --profile ci` as in CI. See [fixture tests](CONTRIBUTING.md#test) for privileged mounts and encrypted etcd.
- Do not add ignored tests or disable existing tests unless explicitly requested. Select tests that require special setup only in compatible runs. Fail the run if the required setup or expected tests are missing. Never return success to skip a test.
- Run checkout builds with `dev/lk` (defaults to `~/.litek8s-dev`) or an isolated `LITEK8S_HOME`. Never target the user's clusters.
- Check the context and Docker socket before using clients. `eval "$(dev/lk env)"` selects the checkout's kubeconfig and socket.
- Use verified optimized release builds for every measured binary in memory and performance analysis. Record the build profile, optimization settings and binary digest. Use debug, unoptimized or unverified builds for functional checks only.
- For bundled Linux benchmarks and Kubernetes e2e runs, follow the [small-host fixture](CONTRIBUTING.md#small-host-fixture).

## Conventions

- Keep docs in English and update the matching Spanish pages under `docs/es/` with the same change.
- Follow nearby Rust 2024 code, Tokio and `anyhow::Result` with `.context()`. Keep unit tests beside the code.
- Use `config::Paths` for every per-user path and `Cluster::context()` or `config::context_prefix()` for context names.
