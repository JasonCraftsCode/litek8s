# Verified release trial results

20 of 20 planned trials completed. 2 failed attempts retained.

PSS is reported in MiB. Cells show median [min, max] and observation count. Δ is the signed difference from Public v0.2.26.

| Build | Single / six trials | Executable MiB | Role | Idle PSS | Peak PSS | Idle Δ | Peak Δ |
|---|---:|---:|---|---:|---:|---:|---:|
| [Public v0.2.26](raw/build/public/provenance.json) | 5 / 5 | 36.45 | Single-node server | 22.46 [22.18, 22.67] · 5 | 22.59 [22.35, 22.83] · 5 | +0.00 | +0.00 |
| [Public v0.2.26](raw/build/public/provenance.json) | 5 / 5 | 36.45 | Single-node crun-shim | 1.30 [0.35, 1.30] · 5 | 1.30 [0.35, 1.30] · 5 | +0.00 | +0.00 |
| [Public v0.2.26](raw/build/public/provenance.json) | 5 / 5 | 36.45 | Cluster raft leader | 26.66 [26.38, 26.67] · 5 | 28.05 [27.91, 28.15] · 5 | +0.00 | +0.00 |
| [Public v0.2.26](raw/build/public/provenance.json) | 5 / 5 | 36.45 | Cluster raft follower | 24.97 [24.79, 25.17] · 10 | 25.37 [25.19, 25.54] · 10 | +0.00 | +0.00 |
| [Public v0.2.26](raw/build/public/provenance.json) | 5 / 5 | 36.45 | Cluster worker | 18.80 [18.45, 18.81] · 15 | 18.80 [18.45, 18.82] · 15 | +0.00 | +0.00 |
| [Public v0.2.26](raw/build/public/provenance.json) | 5 / 5 | 36.45 | Cluster crun-shim | 1.30 [1.30, 1.30] · 30 | 1.30 [1.30, 1.30] · 30 | +0.00 | +0.00 |
| [Public PGO v0.2.26](raw/build/public-pgo/provenance.json) | 5 / 5 | 33.77 | Single-node server | 13.24 [12.31, 13.41] · 5 | 13.42 [12.67, 13.53] · 5 | -9.21 | -9.16 |
| [Public PGO v0.2.26](raw/build/public-pgo/provenance.json) | 5 / 5 | 33.77 | Single-node crun-shim | 0.96 [0.27, 0.96] · 5 | 0.96 [0.27, 0.96] · 5 | -0.34 | -0.34 |
| [Public PGO v0.2.26](raw/build/public-pgo/provenance.json) | 5 / 5 | 33.77 | Cluster raft leader | 18.00 [17.76, 18.20] · 5 | 19.54 [19.19, 19.61] · 5 | -8.66 | -8.51 |
| [Public PGO v0.2.26](raw/build/public-pgo/provenance.json) | 5 / 5 | 33.77 | Cluster raft follower | 15.83 [15.59, 16.05] · 10 | 16.32 [16.12, 16.60] · 10 | -9.14 | -9.05 |
| [Public PGO v0.2.26](raw/build/public-pgo/provenance.json) | 5 / 5 | 33.77 | Cluster worker | 11.77 [11.70, 11.85] · 15 | 11.78 [11.73, 11.85] · 15 | -7.02 | -7.02 |
| [Public PGO v0.2.26](raw/build/public-pgo/provenance.json) | 5 / 5 | 33.77 | Cluster crun-shim | 0.96 [0.96, 0.97] · 30 | 0.96 [0.96, 0.97] · 30 | -0.34 | -0.34 |

[Methodology and build evidence](README.md) · [CSV](summary.csv) · [Summary data](../2026-12-04-matched-resource/viewer/data.js)
