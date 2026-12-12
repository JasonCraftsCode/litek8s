# Spec 10: BuildKit facade over the classic builder

- Priority: P1
- Status: Draft
- Depends on: none
- Benefits from: `compat/docker/run.sh`

## Context

The litek8s Docker API (in the `src/docker/` directory) exposes the classic builder (`_ping` with `Builder-Version: 1`) and responds with a 501 error to `POST /session` (in `src/docker/api.rs`). When the buildx plugin is installed (on Docker Desktop, OrbStack, and most Linux packages), `docker build` becomes `docker buildx build`. buildx selects its driver as follows (buildx v0.37.2):

- `driver/docker/factory.go`: Use the `docker` driver only if `DialHijack(ctx, "/grpc", "h2c")` is successful.
- If not, it falls to the implicit driver `docker-container`, which starts a `moby/buildkit` container and has `default-load=false` (`build/opt.go`). The image is built but does not reach `docker images` without `--load`.

Today, the user needs `DOCKER_BUILDKIT=0` (and `COMPOSE_BAKE=false` for Compose), or to create a builder with `default-load=true` (as described in docs/docker.md, “Builds: two builders”). The quickstart (`src/cli.rs`) and `dev/lk env` already indicate this.

## Problem

- `docker build` works against LiteK8s, but it leaves the image outside of the daemon, which is confusing.
- The BuildKit container is slower (due to an extra 240 MB container, exporting to a tar archive and subsequent import), and it doesn't display images that only exist in litek8s (a local image `FROM` fails).
- Tools that invoke `docker build` without control over the environment (like Nexus, devcontainers, and third-party scripts) are heading down that path.

## Objectives

- `docker build`, `docker compose build` (with bake) and `docker buildx bake` leave the image in litek8s without environment variables or hand created builders.
- The buildx process appears to be functioning normally (steps, `RUN` logs, cached).
- Reusing the custom builder (`docker/build::run`): without using BuildKit, with local images visible for `FROM`.

## Non-goals

- Executing arbitrary commands (buildctl, Dagger, Earthly, external frontends using `# syntax=`).
- Multi-platform, cache export/import, export OCI: buildx turns it off only (see Design).
- Build history log (`ListenBuildHistory`).

## Design

Litek8s presents itself as a BuildKit that only understands Dockerfiles, and underneath it uses the traditional builder.

### What does buildx ask for when using the `docker` driver?

1. `POST /grpc` with upgrade to HTTP/2.  Regarding this connection, two gRPC services:
   - `moby.buildkit.v1.Control`: `Info`, `ListWorkers`, `Solve`, `Status`, `DiskUsage`, `Prune`, `ListenBuildHistory`.
   - `moby.buildkit.v1.frontend.LLBBridge` (gateway): buildx calls `c.Build(...)` (`build/build.go`), which uses `Ping` (caps), `Solve{Frontend:"dockerfile.v0"}`, `Return`, `Evaluate`, `Warn`, sometimes `ResolveImageConfig`.
2. `POST /session` with upgrade: the CLI is the gRPC server, and the daemon is the client.
   - `FileSync.DiffCopy` (fsutil protocol: stat, req, data, end) for the local directories `context` and `dockerfile`.
   - `Auth` (`Credentials`, `FetchToken`) for registries.
   - Phase 2: `Secrets.GetSecret`, `SSH.ForwardAgent`, `FileSend` for local outputs.
3. The features (`driver/docker/driver.go`, `Features`): if `ListWorkers` doesn't include the tag `org.mobyproject.buildkit.worker.snapshotter`, buildx shuts down OCI/docker, export cache, multi-platform, and direct push, and sets `DefaultLoad=true` to true. This aligns with what the classic builder doesn't offer.

### Mapping to litek8s

| BuildKit component. | In litek8s |
|---|---|
| `/grpc` h2c | Tonic server over the IO that delivers hyper upgrade, in `api.rs` (where today is 501). This requires `http2` in hyper. |
| `/session` | Registered by `X-Docker-Expose-Session-Uuid`; exposed methods in `X-Docker-Expose-Session-Grpc-Method`. litek8s opens a gRPC h2 client over that connection. |
| `Info` / `ListWorkers` | Compatible BuildKit version; a worker using the host platform, without a snapshotter tag. |
| `Solve` from `dockerfile.v0` | Frontend options (`filename`, `target`, `build-arg:*`, `label:*`, `platform`, `no-cache`, `add-hosts`) → `build::Options`.  Passing the context to a directory; `run()` currently uses `context.tar` (deciding whether to accept a directory). |
| `Status` | Each “`Step N/M`” is a “`Vertex`” (representing the status of the step – started, completed, cached, or error); the output of “`RUN`” is sent as “`VertexLog`”. |
| Export `moby` / `image` | Tags from `name=` (e.g., `-t`); `ExporterResponse` with `containerimage.digest` and `containerimage.config.digest`. |
| `DiskUsage` / `Prune` | `build::usage` / `build::prune`. |
| `ListenBuildHistory` | “Unimplemented” (buildx treats it as “without a history”). |
| `ResolveImageConfig` | Resolution processing of `images.rs`. |
| Raw LLB, `--call` | Reject with a clear error message. |
| `# syntax=` | A warning is issued: the builder already understands the BuildKit syntax. |

`_ping` keeps saying `Builder-Version: 1`, so the CLIs without buildx continue to use the classic builder.

### Activation

When `/grpc` responds, buildx will select the `docker` driver for all users. Currently, they have BuildKit fully running in a container (multi-platform, cache export) and would lose it without notice; they can revert to it using `docker buildx create --driver docker-container`. Therefore:

- First, due to a setting in `~/.litek8s/config.yaml` (`docker.buildkit: true`), which is read by `dev up`.
- By default, when the corpus is accessed.

### Dependencies

- `tonic` (+ prost already present), hyper with `http2`.
- Vendored BuildKit prototypes (including control, gateway, filesync, fsutil wire/stat, auth, secrets, sshforward), compiled within `build.rs` as `proto/`.

## Phases

1. Phase 1 (4–6 days): `/grpc`, `/session`, Control, minimum LLBBridge, DiffCopy using the patterns from the `.dockerignore` files provided by the client, Auth, Status, and moby exporters. Goal: the three core commands without variables.
2. Phase 2 (3–5 days): Use `RUN --mount=type=secret` and `type=ssh` for the session, along with named contexts (`--build-context`) and `--output type=local|tar` for the session.

## Tests

- Unit tests: receptor fsutil (stat, req, data, fin; patterns), step mapping to vertices, frontend option mapping.
- `compat/docker/run.sh`: scenarios involving buildx (`docker build`, `-t`, `--target`, `--build-arg`, `FROM` from a local image), `compose build`, and `buildx bake`, verifying that the image remains in `docker images`.
- CI with at least two versions of buildx (the minimum supported version and the latest version): the gateway caps change between versions.

## Risks

- Un undocumented protocol (captures of the gateway `Ping`, wire using fsutil): follow the BuildKit build code and test against the real Buildx from the very beginning.
- New gRPC surface within the Docker socket: using the same access model as the rest of the socket (local, file permissions).

## Decisions made

- Short term (implemented): setting `DOCKER_BUILDKIT=0` in the quickstart and in `dev/lk env`.
- Ruled out as a default: creating and selecting a `docker-container` builder with `default-load=true` in `dev up`. (This modifies the user’s `~/.docker/buildx` file, resulting in slower builds and preventing the viewing of local images).

## Next recommended step

Phase 1, starting with `/grpc` + `Info`/`ListWorkers` to confirm that buildx selects the `docker` driver, followed by `/session` + DiffCopy.
