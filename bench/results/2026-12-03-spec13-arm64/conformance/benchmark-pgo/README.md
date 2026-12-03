# Benchmarked ARM64 PGO conformance

Both fresh three-node Linux ARM64 VMs ran the PGO executable from revision
`1e80735971d5f102289ea84c32c147424a2802bb` with crun and litek8s's built-in
networking, policy and local storage. The unmodified Linux v1.37.3 client
ran 433 parallel cases and 29 serial cases. Both fixtures passed every case.
Each record includes the pinned selection and the raw archive checksum.

[First qualification](first/summary.md) · [Repeat](repeat/summary.md) · [Matched performance](../../pgo-before-after/README.md)
