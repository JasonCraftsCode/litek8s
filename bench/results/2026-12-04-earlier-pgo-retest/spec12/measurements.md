# Verified release trial results

20 of 20 planned trials completed. 2 failed attempts retained.

PSS is reported in MiB. Cells show median [min, max] and observation count. Δ is the signed difference from Spec 12 control.

| Build | Single / six trials | Executable MiB | Role | Idle PSS | Peak PSS | Idle Δ | Peak Δ |
|---|---:|---:|---|---:|---:|---:|---:|
| [Spec 12 control](raw/build/spec12/provenance.json) | 5 / 5 | 42.02 | Single-node server | 18.34 [18.11, 18.71] · 5 | 18.88 [18.68, 19.22] · 5 | +0.00 | +0.00 |
| [Spec 12 control](raw/build/spec12/provenance.json) | 5 / 5 | 42.02 | Single-node crun-shim | 0.89 [0.89, 0.89] · 5 | 0.89 [0.89, 0.89] · 5 | +0.00 | +0.00 |
| [Spec 12 control](raw/build/spec12/provenance.json) | 5 / 5 | 42.02 | Cluster raft leader | 28.76 [28.59, 28.90] · 5 | 30.66 [30.54, 30.81] · 5 | +0.00 | +0.00 |
| [Spec 12 control](raw/build/spec12/provenance.json) | 5 / 5 | 42.02 | Cluster raft follower | 21.26 [21.16, 21.53] · 10 | 22.34 [22.19, 22.61] · 10 | +0.00 | +0.00 |
| [Spec 12 control](raw/build/spec12/provenance.json) | 5 / 5 | 42.02 | Cluster worker | 15.41 [15.05, 15.53] · 15 | 15.49 [15.21, 15.57] · 15 | +0.00 | +0.00 |
| [Spec 12 control](raw/build/spec12/provenance.json) | 5 / 5 | 42.02 | Cluster crun-shim | 0.92 [0.75, 0.95] · 30 | 0.92 [0.75, 0.95] · 30 | +0.00 | +0.00 |
| [Spec 12 refreshed PGO](raw/build/spec12-refresh/provenance.json) | 5 / 5 | 42.15 | Single-node server | 17.09 [16.73, 17.15] · 5 | 17.58 [17.33, 17.65] · 5 | -1.25 | -1.30 |
| [Spec 12 refreshed PGO](raw/build/spec12-refresh/provenance.json) | 5 / 5 | 42.15 | Single-node crun-shim | 0.92 [0.92, 0.92] · 5 | 0.92 [0.92, 0.92] · 5 | +0.03 | +0.03 |
| [Spec 12 refreshed PGO](raw/build/spec12-refresh/provenance.json) | 5 / 5 | 42.15 | Cluster raft leader | 24.83 [24.33, 25.13] · 5 | 26.82 [26.43, 27.19] · 5 | -3.93 | -3.84 |
| [Spec 12 refreshed PGO](raw/build/spec12-refresh/provenance.json) | 5 / 5 | 42.15 | Cluster raft follower | 20.19 [19.52, 20.55] · 10 | 21.15 [20.84, 21.83] · 10 | -1.07 | -1.19 |
| [Spec 12 refreshed PGO](raw/build/spec12-refresh/provenance.json) | 5 / 5 | 42.15 | Cluster worker | 14.81 [14.64, 14.95] · 15 | 14.95 [14.82, 15.08] · 15 | -0.59 | -0.54 |
| [Spec 12 refreshed PGO](raw/build/spec12-refresh/provenance.json) | 5 / 5 | 42.15 | Cluster crun-shim | 0.94 [0.92, 0.96] · 30 | 0.94 [0.92, 0.96] · 30 | +0.02 | +0.02 |

[Methodology and build evidence](README.md) · [CSV](summary.csv) · [Summary data](../../2026-12-04-matched-resource/viewer/data.js)
