# Verified release trial results

20 of 20 planned trials completed. 0 failed attempts retained.

PSS is reported in MiB. Cells show median [min, max] and observation count. Δ is the signed difference from Spec 13 control.

| Build | Single / six trials | Executable MiB | Role | Idle PSS | Peak PSS | Idle Δ | Peak Δ |
|---|---:|---:|---|---:|---:|---:|---:|
| [Spec 13 control](raw/build/spec13/provenance.json) | 5 / 5 | 42.59 | Single-node server | 18.80 [18.54, 19.04] · 5 | 19.46 [19.28, 19.84] · 5 | +0.00 | +0.00 |
| [Spec 13 control](raw/build/spec13/provenance.json) | 5 / 5 | 42.59 | Single-node crun-shim | 0.92 [0.92, 0.93] · 5 | 0.92 [0.92, 0.93] · 5 | +0.00 | +0.00 |
| [Spec 13 control](raw/build/spec13/provenance.json) | 5 / 5 | 42.59 | Cluster raft leader | 29.04 [28.57, 29.45] · 5 | 31.25 [30.47, 31.38] · 5 | +0.00 | +0.00 |
| [Spec 13 control](raw/build/spec13/provenance.json) | 5 / 5 | 42.59 | Cluster raft follower | 21.59 [21.07, 21.70] · 10 | 22.70 [22.22, 23.15] · 10 | +0.00 | +0.00 |
| [Spec 13 control](raw/build/spec13/provenance.json) | 5 / 5 | 42.59 | Cluster worker | 16.33 [16.05, 16.44] · 15 | 16.56 [16.32, 16.74] · 15 | +0.00 | +0.00 |
| [Spec 13 control](raw/build/spec13/provenance.json) | 5 / 5 | 42.59 | Cluster crun-shim | 0.92 [0.78, 0.93] · 30 | 0.92 [0.78, 0.93] · 30 | +0.00 | +0.00 |
| [Spec 13 refreshed PGO](raw/build/spec13-refresh/provenance.json) | 5 / 5 | 42.65 | Single-node server | 17.77 [17.75, 17.96] · 5 | 18.12 [18.04, 18.23] · 5 | -1.03 | -1.33 |
| [Spec 13 refreshed PGO](raw/build/spec13-refresh/provenance.json) | 5 / 5 | 42.65 | Single-node crun-shim | 0.95 [0.95, 0.96] · 5 | 0.95 [0.95, 0.96] · 5 | +0.03 | +0.03 |
| [Spec 13 refreshed PGO](raw/build/spec13-refresh/provenance.json) | 5 / 5 | 42.65 | Cluster raft leader | 24.86 [23.48, 25.41] · 5 | 27.25 [25.61, 27.65] · 5 | -4.17 | -4.00 |
| [Spec 13 refreshed PGO](raw/build/spec13-refresh/provenance.json) | 5 / 5 | 42.65 | Cluster raft follower | 20.60 [20.37, 20.72] · 10 | 21.51 [21.30, 21.95] · 10 | -0.99 | -1.19 |
| [Spec 13 refreshed PGO](raw/build/spec13-refresh/provenance.json) | 5 / 5 | 42.65 | Cluster worker | 15.54 [15.29, 15.65] · 15 | 15.63 [15.55, 15.75] · 15 | -0.78 | -0.93 |
| [Spec 13 refreshed PGO](raw/build/spec13-refresh/provenance.json) | 5 / 5 | 42.65 | Cluster crun-shim | 0.95 [0.30, 0.96] · 30 | 0.95 [0.30, 0.96] · 30 | +0.03 | +0.03 |

[Methodology and build evidence](README.md) · [CSV](summary.csv) · [Summary data](../../2026-12-04-matched-resource/viewer/data.js)
