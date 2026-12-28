# Actor qualification evidence · 28 December 2026

[Español](README.es.md) · [Qualification and limits](../../../docs/spec17-qualification.md) · [Independent package](../../../extensions/actors/README.md)

These are experiments on disposable installations. Each measurement applies to the recorded build, hardware and controls. No production access, public release or external notification service is required. Historical installation data, process rehearsals and benchmarks cover different environments. Do not pool them or compare their times as interchangeable estimates.
The [commit index](commits.tsv) lists the 291 implementation and evidence commits through `d6fd7792` with full IDs, line counts and changed files. Use `git show <id>` in the worktree to inspect a change. The index excludes the packaging of this report and its own checksums.

**Measurement eligibility.** Use only verified optimized releases of every participating binary. Development, unoptimized and unverified runs provide functional evidence only. This excludes the idle sample at `97cf0c6f`, [oversight](oversight-linux-arm64.json) and the [core builds](core-darwin-arm64.json) from performance analysis. The full site’s 64 MiB target remains unassessed.

| Question | Evidence | Scope |
| --- | --- | --- |
| What ran together? | [Test counts and five process reports](tests.json), [source hashes](sources.sha256) | macOS arm64. The manifest pins all 248 non-Markdown package files at `90ebbbd4`. The real gateway, all-feature lint and VM fixture checks used `82a51777`. |
| What ran on Kubernetes? | [Management](fedora/live/summary.json), [execution](fedora/97cf0c6f/live/post-revoke.txt), [Helm](fedora/97cf0c6f/live/helm-exercise.txt), [idle sample](fedora/97cf0c6f/live/idle.txt) | Fedora x86_64, separate isolated sites. The sample mixes release and development binaries. Exclude it from memory and performance analysis. The earlier runner recorded late terminal observations as fenced. |
| How much did management cost? | [Linux arm64](linux-arm64/README.md) | Three 15-minute trials in one guest. The unloaded coordinator alone exceeded the proposed 16 MiB rehearsal target. |
| How fast were local claims? | [macOS](accounting-darwin-arm64.json), [Linux](linux-arm64/accounting.json) | Committed SQLite claims, settlement and a separate direct provider. No HTTP or Job cost. |
| What did protected HTTP add? | [macOS comparison and earlier failures](gateway-darwin-arm64.json) | Each request uses an independent preapproved order. Job observations are synthetic. The direct Rust comparison remains test-only. |
| What about optional integrations? | [Identity](identity/README.md), [PostgreSQL](postgres-darwin-arm64.json), [notification sender](notifications-linux-arm64.json), [KVM](fedora/73ff7d10/resources.json) | These are separate configurations. The sender uses local receipts. The KVM resource probes measure individual offline guests. |

## Follow-up checks

The [final integrated run](final.json) and [source inventory](final-sources.sha256) cover `dffd0594`. They include a Git regression test and two policy example tests. Starting a private copy of Git in parallel on Linux twice returned `ETXTBSY`. The fix rechecks the binary digest and retries only if the OS refused to start Git before execution. See the [earlier failures](fedora/956f931d/checks.json) and [arm64 checks](checks-linux-arm64.json).

The [transport trials](../../../extensions/actors/trials/runner-client/README.md) use a synthetic Job API. On [Linux arm64](runner-linux-arm64.json) the 12 requests used one TLS connection with kube-rs and 12 with Hyper. Median PSS was 5,620 and 3,640 KiB respectively. Concurrent host builds can affect timing. These values exclude the rest of the runner.

The [Fedora rerun](fedora/956f931d/live/verified-drain.txt) verified cleanup in a disposable guest. The [upgrade](fedora/956f931d/lifecycle.json) and [three management trials](fedora/956f931d/management/summary.json) used another guest without external networking. The long [Agentgateway](fedora/841f96a1/load-gateway.json) and [Rust](fedora/841f96a1/load-direct.json) reports belong to `841f96a1`. The [subsequent checks](fedora/90ebbbd4/checks.json) included 15 connector tests and short trials.

The [last Fedora check](fedora/d637a1a7/checks.json) exercised the Git fix in three repeats of 12 tests. The [client comparison](fedora/d637a1a7/runner-linux.json) reproduced the one versus twelve TLS connections. The [x86_64 policy run](fedora/d637a1a7/policy-linux.json) recorded median PSS of 11,180 KiB over 60 seconds with both catalogs loaded. On [Linux arm64](policy-linux-arm64.json) the median was 8,048 KiB over 300 seconds. On each architecture the example performed 30 reloads and checked 3,800 grants and 3,800 denials per engine. The first arm64 attempt could not evaluate Cedar on the initial musl thread. The rerun used the coordinator’s 8 MiB stack. See the [measurement method](../../../extensions/actors/policies/README.md).

## Verify and reproduce

From the repository root, check the evidence and the corresponding source archive separately. A local checksum detects drift. For released artifacts also [verify signed provenance](../../../extensions/actors/README.md#packaging).

```sh
root=$PWD
results=bench/results/2026-12-28-spec17-actors
(cd "$results" && shasum -a 256 -c SHA256SUMS)
archive=$(mktemp -d)
git archive 90ebbbd4 extensions/actors | tar -xf - -C "$archive"
(cd "$archive/extensions/actors" && shasum -a 256 -c "$root/$results/sources.sha256")
final=$(mktemp -d)
git archive dffd0594 extensions/actors | tar -xf - -C "$final"
(cd "$final/extensions/actors" && shasum -a 256 -c "$root/$results/final-sources.sha256")
(cd extensions/actors && ci/check.sh)
```

The long gateway trial requires the [pinned binary and local prerequisites](../../../extensions/actors/gateway/README.md). Set `ACTORS_AGENTGATEWAY` to the verified absolute executable path. Run the two listeners in sequence in a disposable environment. The test fails on an unsuccessful response. It cannot replay an uncertain delivery to fill a missing sample.

```sh
export ACTORS_AGENTGATEWAY
export ACTORS_LOAD=five-minutes
unset ACTORS_LOAD_LISTENER
for route in upstream direct-rust-test; do
  if [ "$route" = direct-rust-test ]; then export ACTORS_LOAD_LISTENER=$route; fi
  dev/cargo test --release --locked --manifest-path extensions/actors/Cargo.toml \
    --features agentgateway-trial --test connector \
    throughput::protected_write_and_direct_inventory -- --exact --nocapture || exit 1
done
```

Run the offline verifier with OpenSSL 3 or newer. It checks the inventory and historical signatures for the recipe, resource probes and paired Git candidate. All three reports must keep publication authority and site qualification disabled.

```sh
python3 -IB "$results/verify.py" --openssl "$(command -v openssl)"
```
