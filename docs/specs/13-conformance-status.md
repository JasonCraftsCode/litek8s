# Spec 13 implementation status

The fixed comparison revision is the final accepted Spec 12 `main` at `5e3332fc440edd86df1f4e0ffa89d8fee2098add`. On Linux arm64 with crun and built-in networking, storage and observability, it passed 419/419 Kubernetes v1.33.13 conformance cases and 85/85 core compatibility cases. The bundled workflow score was 92/100 with all required workflows passing. The plain release's three paired single-node trials measured median idle process PSS of 38.17 MiB and idle CPU of 0.026% of one core. Establish the separate 1 GiB amd64/KVM and 512 MiB baselines on that same source revision. [Spec 12 qualification](../../target/spec12/final-qualification/release/5e3332fc440edd86df1f4e0ffa89d8fee2098add/qualification.md) · [Plain baseline measurements](../../target/spec12/final-qualification/pgo/5e3332fc440edd86df1f4e0ffa89d8fee2098add/attempts/before-after.tF813dXQ/resource-comparison.md)

## Status by piece

| Piece | Status | Next evidence |
| --- | --- | --- |
| Runner and first baseline | In progress | Checksummed runner, expected inventory, and full reports from the upstream reference, the unchanged litek8s build, and the lab build with v1.37 version reporting. |
| API schemas and discovery | Pending baseline | v1.37 schema and protobuf compatibility, strict decoding, and regression coverage for existing stored objects. |
| Existing controllers and Pod semantics | Pending baseline | Focused upstream results for generation, namespace deletion, environment variables, Services, and EndpointSlices. |
| In-place container resize | Pending baseline | All three resize conformance cases and applied Linux resource settings verified through an agent restart. |
| MutatingAdmissionPolicy | Pending baseline | All four upstream conformance cases, including live mutations. |
| Trust bundles and Pod certificates | Pending baseline | v1.37 CRUD, projection, and mTLS results alongside Spec 09 regressions. |
| Image-backed volumes | Pending baseline | Linux conformance case and mount lifecycle results. |
| Additional stable API resources | Pending baseline | Upstream API results for the DRA, `VolumeAttributesClass`, and `StorageVersionMigration` resources in the suite. |
| Small Linux hosts | In progress | Reproduce the published 1-GiB footprint and qualify the bundled workload on 512 MiB with attached storage and 1–2 vCPUs. |
| Final PGO and release qualification | Pending implementation | Shipping `v1.37.3+litek8s` version bump, integrated standard build passes conformance, musl PGO training and go/no-go decision (`release.yml` parity), full final tests and resource benchmarks, and before-and-after graphs. |

## Initial baseline checks

- The released v1.37.3 test binary and the pinned conformance YAML have the same 462 distinct full names after normalizing whitespace. The binary lists 433 parallel and 29 serial cases. Twenty-two names carry a minimum kubelet version above the unchanged litek8s metadata. The lab-only revision `2c284193821a814a2e4063287fd022a801abfa29` changes server and node version reporting to `v1.37.3+litek8s`. [Inventory check](../../target/spec13/input/inventory-check.txt) · [Version-gated names](../../target/spec13/input/inventory-name-delta.json)
- The unchanged API server passed all 57 L0–L1 cases with both kubectl v1.33.13 and v1.37.3 on macOS arm64 with an isolated data directory and no node agent. The host test run on the base reported a Raft recovery test race while reading the first published metrics. All 1,451 host tests passed with nine skips after the test waited for the expected Raft log index on `3f9a31508e3fd24f557b36cc45a5b81ca5379ec2`. [Legacy kubectl](../../target/spec13/api-baseline.P0oIJU/corpus-1.33/summary.md) · [v1.37.3 kubectl](../../target/spec13/api-baseline.P0oIJU/corpus-1.37/summary.md) · [Initial host tests](../../target/spec13/host-baseline-nextest.log) · [Rerun](../../target/spec13/host-baseline-metrics-sync-nextest.log)
- The v1.37.3 projected Pod certificate conformance fixtures request `ECDSAP256`. The current bundled `apiserver` CLI defaults to RBAC. Record the authorization mode when testing resize. [Upstream certificate fixture](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/auth/projected_podcertificate.go) · [CLI defaults](../../src/cli.rs)

## Evidence to retain

Update each row with the tested and merged revisions, profile, tests and benchmark results, review status, and the next pending check. Keep the pinned version, exact commands, build settings, and report links with each result.

For the release, link the full conformance, compatibility, workflow, and upgrade results, the raw resource trials and LLVM profiles, and the graphs for the pre-Spec 13, integrated standard v1.37, and integrated PGO v1.37 builds. [Release measurements and gates](13-kubernetes-1.37-conformance.md#final-pgo-and-before-and-after-measurements)
