# Verified release trial results

20 of 20 planned trials completed. 0 failed attempts retained.

PSS is reported in MiB. Cells show median [min, max] and observation count. Δ is the signed difference from Pre-Spec 12 control.

| Build | Single / six trials | Executable MiB | Role | Idle PSS | Peak PSS | Idle Δ | Peak Δ |
|---|---:|---:|---|---:|---:|---:|---:|
| [Pre-Spec 12 control](raw/build/pre/provenance.json) | 5 / 5 | 35.59 | Single-node server | 15.25 [15.03, 15.37] · 5 | 15.50 [15.28, 15.61] · 5 | +0.00 | +0.00 |
| [Pre-Spec 12 control](raw/build/pre/provenance.json) | 5 / 5 | 35.59 | Single-node crun-shim | 1.72 [1.70, 1.72] · 5 | 1.72 [1.70, 1.72] · 5 | +0.00 | +0.00 |
| [Pre-Spec 12 control](raw/build/pre/provenance.json) | 5 / 5 | 35.59 | Cluster raft leader | 23.59 [23.41, 23.71] · 5 | 25.32 [25.29, 25.45] · 5 | +0.00 | +0.00 |
| [Pre-Spec 12 control](raw/build/pre/provenance.json) | 5 / 5 | 35.59 | Cluster raft follower | 22.41 [22.11, 22.55] · 10 | 22.95 [22.74, 23.26] · 10 | +0.00 | +0.00 |
| [Pre-Spec 12 control](raw/build/pre/provenance.json) | 5 / 5 | 35.59 | Cluster worker | 13.03 [12.86, 13.07] · 15 | 13.03 [12.86, 13.07] · 15 | +0.00 | +0.00 |
| [Pre-Spec 12 control](raw/build/pre/provenance.json) | 5 / 5 | 35.59 | Cluster crun-shim | 1.71 [1.55, 1.84] · 30 | 1.71 [1.55, 1.84] · 30 | +0.00 | +0.00 |
| [Pre-Spec 12 refreshed PGO](raw/build/pre-refresh/provenance.json) | 5 / 5 | 35.59 | Single-node server | 14.18 [14.07, 14.19] · 5 | 14.25 [14.17, 14.42] · 5 | -1.07 | -1.25 |
| [Pre-Spec 12 refreshed PGO](raw/build/pre-refresh/provenance.json) | 5 / 5 | 35.59 | Single-node crun-shim | 0.97 [0.97, 0.98] · 5 | 0.97 [0.97, 0.98] · 5 | -0.75 | -0.75 |
| [Pre-Spec 12 refreshed PGO](raw/build/pre-refresh/provenance.json) | 5 / 5 | 35.59 | Cluster raft leader | 19.23 [19.11, 19.45] · 5 | 21.04 [20.95, 21.36] · 5 | -4.36 | -4.29 |
| [Pre-Spec 12 refreshed PGO](raw/build/pre-refresh/provenance.json) | 5 / 5 | 35.59 | Cluster raft follower | 17.02 [16.73, 17.15] · 10 | 17.81 [17.45, 17.96] · 10 | -5.39 | -5.13 |
| [Pre-Spec 12 refreshed PGO](raw/build/pre-refresh/provenance.json) | 5 / 5 | 35.59 | Cluster worker | 13.03 [12.82, 13.16] · 15 | 13.05 [12.82, 13.18] · 15 | -0.00 | +0.02 |
| [Pre-Spec 12 refreshed PGO](raw/build/pre-refresh/provenance.json) | 5 / 5 | 35.59 | Cluster crun-shim | 0.97 [0.97, 1.01] · 30 | 0.97 [0.97, 1.01] · 30 | -0.73 | -0.73 |

[Methodology and build evidence](README.md) · [CSV](summary.csv) · [Summary data](../../2026-12-04-matched-resource/viewer/data.js)
