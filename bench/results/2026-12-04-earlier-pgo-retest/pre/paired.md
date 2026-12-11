# Pre-Spec 12 paired PGO results

PSS is in MiB. The final column is the median of the within-round differences.
Each trial contributes the median of its nodes for the given role.

| Role | Phase | Control median | Refreshed median | Median paired Δ |
|---|---|---:|---:|---:|
| Single-node server | idle | 15.25 | 14.18 | -1.06 |
| Single-node server | peak | 15.50 | 14.25 | -1.20 |
| Single-node crun-shim | idle | 1.72 | 0.97 | -0.74 |
| Single-node crun-shim | peak | 1.72 | 0.97 | -0.74 |
| Cluster raft leader | idle | 23.59 | 19.23 | -4.25 |
| Cluster raft leader | peak | 25.32 | 21.04 | -4.28 |
| Cluster raft follower | idle | 22.41 | 17.02 | -5.45 |
| Cluster raft follower | peak | 22.95 | 17.81 | -5.17 |
| Cluster worker | idle | 13.03 | 13.03 | +0.01 |
| Cluster worker | peak | 13.03 | 13.05 | +0.02 |
| Cluster crun-shim | idle | 1.71 | 0.97 | -0.74 |
| Cluster crun-shim | peak | 1.71 | 0.97 | -0.74 |

[Measurements](measurements.md) · [Summary data](../../2026-12-04-matched-resource/viewer/data.js) · [Raw trials](raw/trials/)
