# Spec 13 Linux ARM64 release conformance

Both fresh three-node clusters passed all 462 upstream Kubernetes
v1.37.3 cases on the PGO executable built from `ba5fb2c5`. The runner
reported zero failures, runtime skips, and missing cases. Both fixtures
used crun and litek8s’s built-in networking, policy, and local storage.
These runs isolate Spec 13 before the Spec 14 integration.

[First run](first/summary.md) · [Repeat](repeat/summary.md) · [Matched PGO benchmarks](../../pgo-spec13-release/README.md)
