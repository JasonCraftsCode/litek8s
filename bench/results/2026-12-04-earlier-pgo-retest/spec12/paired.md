# Spec 12 paired PGO results

PSS is in MiB. The final column is the median of the within-round differences.
Each trial contributes the median of its nodes for the given role.

| Role | Phase | Control median | Refreshed median | Median paired Δ |
|---|---|---:|---:|---:|
| Single-node server | idle | 18.34 | 17.09 | -1.25 |
| Single-node server | peak | 18.88 | 17.58 | -1.30 |
| Single-node crun-shim | idle | 0.89 | 0.92 | +0.03 |
| Single-node crun-shim | peak | 0.89 | 0.92 | +0.03 |
| Cluster raft leader | idle | 28.76 | 24.83 | -3.93 |
| Cluster raft leader | peak | 30.66 | 26.82 | -3.84 |
| Cluster raft follower | idle | 21.26 | 20.19 | -1.14 |
| Cluster raft follower | peak | 22.34 | 21.15 | -1.03 |
| Cluster worker | idle | 15.41 | 14.81 | -0.59 |
| Cluster worker | peak | 15.49 | 14.95 | -0.51 |
| Cluster crun-shim | idle | 0.92 | 0.94 | +0.03 |
| Cluster crun-shim | peak | 0.92 | 0.94 | +0.03 |

[Measurements](measurements.md) · [Summary data](../../2026-12-04-matched-resource/viewer/data.js) · [Raw trials](raw/trials/)
