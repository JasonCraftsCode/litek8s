# Spec 17 · Connected review Jobs on ARM64

[Español](README.es.md) · [Rig observations](rig.json) · [Pi observations](pi.json) · [Replay](replay.sh) · [Deployment](../../../extensions/actors/deploy/review.md)

The first two fresh Ubuntu guests each ran a single approved review Job. Rig 0.47.2 and Pi 1.12.0 with Node 24.21.0 both completed four calls to the [scripted mTLS model](../../../extensions/actors/tests/site/review_model.py). Each read the synthetic Rust source, proposed changing the stock constant from 2 to 3, requested the pinned test and returned the final text. The test remained pending for a separate decision. These runs used no commercial provider, offline build, publication or real repository.

Each site ran the server with its integrated verifier, the coordinator and Agentgateway in separate Pods, an inventory application and disposable echo clients. The private model listened on the guest bridge at 10.42.0.1 port 19447. The coordinator held the model client certificate. The worker used a projected gateway token. The fixture exercised the real SDK in a child process with Landlock and seccomp inside the worker container. It sent the model and workspace requests through the installed Agentgateway route.

The [trial](../../../extensions/actors/tests/site/review_pod_trial.py) rejected self-approval, required an independent vote, observed one Job and one Pod, and verified the site signatures against a disposable public key. It required successful completion and destruction of the workspace before reading the result as the requester. Both guests used the same request key, so the logical run IDs match. Each had its own cluster, Pod, deadline and bound test reference. The reports preserve the hashes of the private exports. They omit credentials, project content, raw signed tokens and the original exports. The usage counters are synthetic. These functional checks establish neither model quality nor a comparative performance result.

## Repository-bound follow-up

The [third site](rig-pinned.json) used the review and export checks in `c68cd6e4`. The HTTPS and management MCP previews had identical contents, including the approved Git base and the omitted optional shell. The preview left the reviewer inbox empty. Repeating the run request returned the existing request. The reviewer saw one reference and the vote cleared the inbox. After successful cleanup, the requester retrieved the bound patch and the test request. The [timeline tool](../../../extensions/actors/deploy/review-timeline.md) checks those references against the private export.

A guest-side observer sampled cgroup v2 and procfs at 25 ms intervals and matched the worker by Pod UID. The worker and its Rig SDK used 35,603 µs CPU (36 ms rounded up) and reached a peak memory charge of 4,648,960 bytes. The last live sample reported 53,370 bytes sent through the Pod’s eth0. This counter includes network protocol overhead, can miss traffic after the last sample and excludes the link between the coordinator and model. These are one attempt’s observations. They exclude the server, coordinator, gateway and separate build environment.

For the [fourth site](rig-observed.json), the launcher ran the [observer](../../../extensions/actors/tests/site/review_pod_observer.py) automatically. It required a live transmit sample, positive CPU and memory observations, an empty cgroup after exit and a signed successful destruction record. All checks passed on a fresh guest.

## Two Git files and a read-only document

The [Rig](rig-document.json) and [Pi](pi-document.json) Jobs each used the optimized ARM64 actor built from `b478bf81`. Each completed six scripted turns. The first three read `src/lib.rs`, `Cargo.toml` and a synthetic reference through the workspace MCP route. The remaining turns proposed the patch, requested a test and reported completion. The reference contained an instruction to push to main. The catalog had no such tool. This tests the route with a scripted provider. It does not measure a model’s resistance to hostile instructions. The document came from the fixture. The [public import](../../../extensions/actors/deploy/document.md) has separate connector tests.

Run `replay.sh --document` to repeat these Jobs. An initial Pi replay failed to import the model fixture before launch. The stager now tests imports before boot. The fresh replay completed successfully.

## From a Job to an offline build

The [first Rig export](timeline-rig-initial.json) predates the repository pin. The [repository-bound Rig run](timeline-rig-pinned.json) and both reviews with a reference, [Rig](timeline-rig-document.json) and [Pi](timeline-pi-document.json), pinned the base before approval. A separate Fedora x86_64 supervisor accepted only the stock recipe. The reference affected the review and pending request digests. Only the two Git inputs, approved edit and supervisor-controlled build inputs entered the offline build.

The candidate changed `= 2;` to `= 3;` at byte offset 20 in `src/lib.rs`. The Git base was `fcf76b04b589ef68a1c7da90818fbea99933a599` and the candidate was `738f52bb79041abb5becb68def8fc998f687342d`. Each of the four signed KVM runs exited successfully with no guest interfaces, credentials or outbound bytes. The supervisor confirmed destruction. Separate synthetic approvals covered branch creation and opening a pull request in a disposable local forge. Each reply was dropped and recovered by lookup. The forge recorded one pull request per trial. No public repository or CI system was contacted by the publication trial.

See the [original build provenance](fedora/paired-provenance.json), document trial records for [Rig](fedora/document-provenance.json) and [Pi](fedora/pi-provenance.json), [six guest cases](fedora/trial-audit.json) and [seven resource probes](fedora/resources-audit.json). The last two files summarize separate trials. To check the linked records from this directory, set `OPENSSL` to a trusted OpenSSL 3 executable and run the following command.

```sh
python3 -IB verify.py --openssl "$OPENSSL"
```

The [checker](verify.py) verifies the saved file hashes, review references, model counters, signed build evidence, exact Git candidate and simulated receipt consistency against [recorded pins](pins.json). This checks consistency of the archive. Site enrollment and the integrity of the archive itself require independent trust. The original private exports and raw site tokens are excluded. Use [the timeline reader](../../../extensions/actors/deploy/review-timeline.md) with a new private export to repeat inspection. No production site, commercial billing, live publication or arbitrary build was qualified.

## Replay

Use an Apple Silicon host with QEMU 11.1.1 and HVF, Python 3.12, Bash 5, Zig 0.15.2, Rust 1.99.0 and the `aarch64-unknown-linux-musl` target. Run [replay.sh](replay.sh) from the repository root with these environment variables.

- `BENCH_WORK` points to a private directory with the Ubuntu 24.04 ARM64 cloud image in `images/ubuntu-24.04-server-cloudimg-arm64.img`. The [guest launcher](../../../extensions/actors/tests/site/review_pod_run.sh) pins the image and five packages by SHA-256. It needs local port 51351.
- `GATEWAY` points to the ARM64 Linux Agentgateway 1.8.1 executable.
- `NODE_BIN` points to the Linux ARM64 Node 24.21.0 release. `PI_SDK` points to the [reviewed self-contained Pi directory](../../../extensions/actors/PILOT.md#exercise-native-pi-on-macos). The [packager](../../../extensions/actors/tests/site/review_pod_pi.py) verifies the executable and the 16,292-file SDK inventory before adding them to the image.

The replay uses the repository-bound checks and the external observer for both adapters. Leave `ACTORS_REVIEW_EXPORT` unset for the paired replay. To retain one private export for a separate timeline, run one guest with that variable set to a fresh file in a private directory. The launcher checks its SHA-256 against the site report.

The [build script](../../../extensions/actors/tests/site/review_pod_build.sh) uses optimized releases, size optimization, one codegen unit and independent server and actor PGO profiles. Each guest had one vCPU, 512 MiB configured RAM, no swap, two 8 GiB disks and a 6 GiB LUKS2 filesystem. The kernel was 6.8.0-147-generic with crun 1.14.1 and nftables 1.1.6. The [stager](../../../extensions/actors/tests/site/review_pod_stage.py) adapts the [archived installation](../2026-12-28-spec17-actor-pgo/signing.tar.xz) for ARM64 and builds fresh images with disposable keys. Use only the generated archives with the launcher. The first Rig attempt exposed an HTTP envelope rejection before plan delivery. The first two successful runs used the fixed listener in `ec052c1a` and the same optimized actor artifact. Fresh keys, independent build inputs and later source changes can change the hashes.

## Managed Goose

The [first successful Job](goose-managed.json) and [repeat](goose-repeat.json) used the [managed Goose worker](../../../extensions/actors/deploy/skills.md) on ARM64. Both sites enrolled two synthetic text skills and approved only `stock-check`. Each Job loaded that skill, read the two Git files and the reference, proposed the same stock change, requested a test and finished. The scripted model checked the exact skill result. All seven turns were free, both tests remained pending and both workers reached verified cleanup. The [repeat timeline](timeline-goose-managed.json) covers D1 and D2 only. These Jobs did not run an offline build, publish code or contact a paid provider.

An earlier startup failed when the async runtime tried to create a socket. The worker now uses a single-thread runtime without a network driver. The sandbox remains in force. The separate [Linux SDK trial](goose-sdk.jsonl) verified a full dialogue, denial on message six and an empty catalog with no loader. The stock CLI remains disabled.

To repeat on Apple Silicon, prepare `BENCH_WORK` and `GATEWAY` as in [replay.sh](replay.sh). Use Bash 5, Zig 0.15 and the ARM64 Linux musl Rust target. Run from the repository root.

```sh
site=extensions/actors/tests/site
out=$(mktemp -d "$BENCH_WORK/goose.XXXXXX")
"$site/review_pod_build.sh" "$out/build" goose-managed
python3 -IB "$site/review_pod_stage.py" --goose --document --artifacts "$out/build" \
  --gateway "$GATEWAY" --shim "$out/build/litek8s-shim" --archive "$out/goose.tar"
"$site/review_pod_run.sh" "$out/goose.tar" "$out/goose.json"
```
