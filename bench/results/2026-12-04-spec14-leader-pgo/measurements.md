# Verified release trial results

20 of 20 planned trials completed. 0 failed attempts retained.

PSS is reported in MiB. Cells show median [min, max] and observation count. Δ is the signed difference from Spec 14 qualified PGO.

| Build | Single / six trials | Executable MiB | Role | Idle PSS | Peak PSS | Idle Δ | Peak Δ |
|---|---:|---:|---|---:|---:|---:|---:|
| [Spec 14 qualified PGO](raw/build/spec14/provenance.json) | 5 / 5 | 44.46 | Single-node server | 19.19 [19.04, 19.29] · 5 | 19.42 [19.28, 19.57] · 5 | +0.00 | +0.00 |
| [Spec 14 qualified PGO](raw/build/spec14/provenance.json) | 5 / 5 | 44.46 | Single-node crun-shim | 1.02 [1.02, 1.02] · 5 | 1.02 [1.02, 1.02] · 5 | +0.00 | +0.00 |
| [Spec 14 qualified PGO](raw/build/spec14/provenance.json) | 5 / 5 | 44.46 | Cluster raft leader | 31.10 [30.64, 31.46] · 5 | 33.07 [32.58, 33.35] · 5 | +0.00 | +0.00 |
| [Spec 14 qualified PGO](raw/build/spec14/provenance.json) | 5 / 5 | 44.46 | Cluster raft follower | 22.83 [22.43, 23.35] · 10 | 23.89 [23.54, 24.28] · 10 | +0.00 | +0.00 |
| [Spec 14 qualified PGO](raw/build/spec14/provenance.json) | 5 / 5 | 44.46 | Cluster worker | 16.55 [16.30, 16.64] · 15 | 16.62 [16.35, 16.69] · 15 | +0.00 | +0.00 |
| [Spec 14 qualified PGO](raw/build/spec14/provenance.json) | 5 / 5 | 44.46 | Cluster crun-shim | 1.02 [1.02, 1.02] · 30 | 1.02 [1.02, 1.02] · 30 | +0.00 | +0.00 |
| [Spec 14 refreshed PGO](raw/build/spec14-refresh/provenance.json) | 5 / 5 | 44.52 | Single-node server | 18.45 [18.42, 18.52] · 5 | 18.70 [18.65, 18.77] · 5 | -0.73 | -0.72 |
| [Spec 14 refreshed PGO](raw/build/spec14-refresh/provenance.json) | 5 / 5 | 44.52 | Single-node crun-shim | 0.93 [0.92, 0.93] · 5 | 0.93 [0.92, 0.93] · 5 | -0.09 | -0.09 |
| [Spec 14 refreshed PGO](raw/build/spec14-refresh/provenance.json) | 5 / 5 | 44.52 | Cluster raft leader | 26.57 [26.01, 26.71] · 5 | 28.69 [28.26, 28.80] · 5 | -4.52 | -4.38 |
| [Spec 14 refreshed PGO](raw/build/spec14-refresh/provenance.json) | 5 / 5 | 44.52 | Cluster raft follower | 22.27 [21.89, 22.46] · 10 | 23.35 [23.06, 23.51] · 10 | -0.55 | -0.54 |
| [Spec 14 refreshed PGO](raw/build/spec14-refresh/provenance.json) | 5 / 5 | 44.52 | Cluster worker | 15.98 [15.84, 16.04] · 15 | 16.04 [15.97, 16.13] · 15 | -0.57 | -0.57 |
| [Spec 14 refreshed PGO](raw/build/spec14-refresh/provenance.json) | 5 / 5 | 44.52 | Cluster crun-shim | 0.92 [0.92, 1.02] · 30 | 0.92 [0.92, 1.02] · 30 | -0.09 | -0.09 |

[Methodology and build evidence](README.md) · [CSV](summary.csv) · [Summary data](../2026-12-04-matched-resource/viewer/data.js)
