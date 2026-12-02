# Spec 13 implementation status

Spec 13 is planned. Implementation starts after all of [Spec 12](12-kubernetes-workflow-coverage.md) is complete and accepted, using the final post-Spec 12 `main` revision as the fixed pre-Spec 13 baseline. The first work is to qualify the runner and measure the Kubernetes v1.37.3 baseline on stock Kubernetes and bundled litek8s. [Spec 13 plan](13-kubernetes-1.37-conformance.md)

## Status by piece

| Piece | Status | Next evidence |
| --- | --- | --- |
| Runner and first baseline | Pending | Checksummed runner, expected inventory, and full reports from the upstream reference, the unchanged litek8s build, and the lab build with v1.37 version reporting. |
| API schemas and discovery | Pending baseline | v1.37 schema and protobuf compatibility, strict decoding, and regression coverage for existing stored objects. |
| Existing controllers and Pod semantics | Pending baseline | Focused upstream results for generation, namespace deletion, environment variables, Services, and EndpointSlices. |
| In-place container resize | Pending baseline | All three resize conformance cases and applied Linux resource settings verified through an agent restart. |
| MutatingAdmissionPolicy | Pending baseline | All four upstream conformance cases, including live mutations. |
| Trust bundles and Pod certificates | Pending baseline | v1.37 CRUD, projection, and mTLS results alongside Spec 09 regressions. |
| Image-backed volumes | Pending baseline | Linux conformance case and mount lifecycle results. |
| Additional stable API resources | Pending baseline | Upstream API results for the DRA, `VolumeAttributesClass`, and `StorageVersionMigration` resources in the suite. |
| Small Linux hosts | Pending baseline | Reproduce the published 1-GiB footprint and qualify the bundled workload on 512 MiB with attached storage and 1–2 vCPUs. |
| Final PGO and release qualification | Pending implementation | Shipping `v1.37.3+litek8s` version bump, integrated standard build passes conformance, musl PGO training and go/no-go decision (`release.yml` parity), full final tests and resource benchmarks, and before-and-after graphs. |

## Evidence to retain

Update each row with the tested and merged revisions, profile, tests and benchmark results, review status, and the next pending check. Record the pre-Spec 13 comparison revision before the first implementation change. Keep the pinned version, exact commands, build settings, and report links with each result.

For the release, link the full conformance, compatibility, workflow, and upgrade results, the raw resource trials and LLVM profiles, and the graphs for the pre-Spec 13, integrated standard v1.37, and integrated PGO v1.37 builds. [Release measurements and gates](13-kubernetes-1.37-conformance.md#final-pgo-and-before-and-after-measurements)
