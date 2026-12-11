# Matched litek8s resource benchmarks

**Release memory correction for Spec 14.** This report’s Spec 14 executable was a diagnostic rebuild. Its single-node PSS measures that particular binary. The qualified retail executable has a different SHA-256 and uses substantially less RAM on the same fixture. Three fresh release trials measured **18.95 MiB idle and 19.26 MiB peak** against the published Public v0.2.26 binary’s **22.35 MiB idle and 22.67 MiB peak**. Use the [release-to-release comparison](../2026-12-04-feature-ablation/README.md) for the single-node shipping footprint. [Binary and profile checks](../2026-12-04-feature-ablation/pgo.md)

[Verified release study](../2026-12-04-verified-release-resource/README.md) · [Scenario viewer](viewer/index.html) · [Release viewer](viewer/release.html)

The verified viewer uses refreshed PGO measurements for Pre-Spec 12, Spec 12, Spec 13 and Spec 14. The first three retests cover both topologies. Spec 14's refreshed build has six-node measurements, and the original verified study has the qualified Spec 14 build's single-node results. [Earlier release PGO retests](../2026-12-04-earlier-pgo-retest/README.md) · [Spec 14 PGO retest](../2026-12-04-spec14-leader-pgo/README.md)

[Diagnostic viewer](viewer/diagnostic-index.html) · [Shared summary data](viewer/data.js) · [Diagnostic summary CSV](summary.csv) · [Diagnostic raw data](raw/) · [Historical viewer](../2026-12-04-hpa-pgo-arm64/role-charts/viewer/index.html)

The four viewer pages load the same `viewer/data.js` and can open directly from disk. Raw evidence for the follow-up studies lives under the gitignored `.benchmark-runs/` directory at the repository root. The reports' raw-data and build-receipt links use relative symlinks into that directory. Restore the corresponding local run archive to use those links or verify the summaries against raw samples on another checkout.

The six-node fixture runs three voting Raft servers and three remote workers. Each of the six runs a resident crun Pod. The standalone fixture runs the bundled API server, WAL, and local crun node. Both use fresh 1 vCPU, 512 MiB ARM64 guests with an 8 GiB OS disk and a dedicated 8 GiB runtime and API data disk. [Fixture identity](raw/fixture.json)

Every measured trial starts from a fresh writable overlay and data disk. The dedicated data disk is seeded with the same image store. Resident Pods use a digest-pinned BusyBox web server and are Ready on all expected nodes before the idle settle. The workload creates one additional Deployment replica per node and sends five HTTP requests per second to each resident Pod. The guest client runs in its own systemd unit. The trial records workload readiness, completed requests, Ready node and Pod placement snapshots, Raft membership, Kubernetes events, service restart counters, and guest journals.

One idle observation per node and trial is the median of the 16 one-second memory snapshots and the CPU counter change over the full 15-second interval. One peak observation per node and trial is the highest memory snapshot and highest one-second CPU counter rate over the 24-second workload. Process memory uses PSS and service memory uses the service’s cgroup v2 `memory.current`. The sampler follows one resident shim PID per node even as extra Pods start. The pooled results preserve node and trial identities. Reports use percentage of one core for both process and service CPU. Process CPU has 10 ms counter resolution on these guests. Service cgroup CPU uses the kernel’s microsecond counter.

The Public v0.2.26 binary is the stripped executable in the upstream ARM64 archive, verified using its published SHA256SUMS. The fork builds use opt-level 3 and one revision-specific profile each. The stripped and unstripped sizes both measure the entire optimized executable from the same link. The unstripped executable retains full DWARF. Spec 12, Spec 13, and Spec 14 reuse retained training profiles tied to their exact source revisions. Pre-Spec 12 was trained on the single- and six-node fixtures. Build provenance and both previous and new build logs are under [raw/build](raw/build/). Profiles and binary artifacts used by the runner are in the ignored `bench/.work/matched-resource/` scratch directory.

To regenerate the diagnostic summary and gather the available study summaries into the shared viewer data, run these commands from the repository root. The bundler reuses the published summaries for studies without a local update.

```sh
python3 bench/resource_summary.py bench/results/2026-12-04-matched-resource
python3 bench/resource_summary.py --bundle
```

The runner rotates the release order across five rounds. It uses `bench/run.sh kube-crun` for standalone and the resource lane of `bench/ha.sh` for the six-node fixture. Attempts are under `raw/trials/<topology>/<release>/round-<number>/<timestamp>/`. Failed attempts remain in place with their logs. The summary includes just the completed attempt for each trial and explicitly represents unrecorded phases. Raw fixture preflights and training runs have their own directories.

To run or resume the trial matrix with the same prepared scratch directory and verified binaries, put QEMU 11.1.1 on PATH and run the following.

```sh
python3 bench/resource-rounds.py \
  bench/results/2026-12-04-matched-resource \
  bench/.work/matched-resource/bin \
  bench/.work/matched-resource
```
