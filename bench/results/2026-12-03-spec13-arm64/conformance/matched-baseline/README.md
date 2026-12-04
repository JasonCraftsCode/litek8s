# Linux ARM64 conformance baseline

The stock Kubernetes v1.37.3 cluster passed 462/462 cases. Unchanged
litek8s at `5e3332fc440edd86df1f4e0ffa89d8fee2098add` passed 436/462,
with 26 failures, zero runtime skips, and zero missing cases. Each
fixture used three Linux ARM64 nodes with 4 GiB RAM and two vCPUs each,
the pinned Linux v1.37.3 client, seed 137003, and two parallel workers.
The unchanged report lists all 26 failing case names.

[Stock Kubernetes](reference/summary.md) · [Unchanged litek8s](unchanged/summary.md)
