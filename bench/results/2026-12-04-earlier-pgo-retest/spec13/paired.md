# Spec 13 paired PGO results

PSS is in MiB. The final column is the median of the within-round differences.
Each trial contributes the median of its nodes for the given role.

| Role | Phase | Control median | Refreshed median | Median paired Δ |
|---|---|---:|---:|---:|
| Single-node server | idle | 18.80 | 17.77 | -1.03 |
| Single-node server | peak | 19.46 | 18.12 | -1.33 |
| Single-node crun-shim | idle | 0.92 | 0.95 | +0.03 |
| Single-node crun-shim | peak | 0.92 | 0.95 | +0.03 |
| Cluster raft leader | idle | 29.04 | 24.86 | -4.32 |
| Cluster raft leader | peak | 31.25 | 27.25 | -4.00 |
| Cluster raft follower | idle | 21.59 | 20.60 | -0.96 |
| Cluster raft follower | peak | 22.70 | 21.51 | -1.13 |
| Cluster worker | idle | 16.33 | 15.54 | -0.86 |
| Cluster worker | peak | 16.56 | 15.63 | -0.94 |
| Cluster crun-shim | idle | 0.92 | 0.95 | +0.03 |
| Cluster crun-shim | peak | 0.92 | 0.95 | +0.03 |

[Measurements](measurements.md) · [Summary data](../../2026-12-04-matched-resource/viewer/data.js) · [Raw trials](raw/trials/)
