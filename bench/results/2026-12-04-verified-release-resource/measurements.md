# Verified release trial results

50 of 50 planned trials completed. 1 failed attempts retained.

PSS is reported in MiB. Cells show median [min, max] and observation count. Δ is the signed difference from shipped Public v0.2.26.

| Build | Single / six trials | Executable MiB | Role | Idle PSS | Peak PSS | Idle Δ | Peak Δ |
|---|---:|---:|---|---:|---:|---:|---:|
| [Public v0.2.26](raw/build/public/provenance.json) | 5 / 5 | 36.45 | Single-node server | 22.46 [22.18, 22.67] · 5 | 22.59 [22.35, 22.83] · 5 | +0.00 | +0.00 |
| [Public v0.2.26](raw/build/public/provenance.json) | 5 / 5 | 36.45 | Single-node crun-shim | 1.30 [0.35, 1.30] · 5 | 1.30 [0.35, 1.30] · 5 | +0.00 | +0.00 |
| [Public v0.2.26](raw/build/public/provenance.json) | 5 / 5 | 36.45 | Cluster raft leader | 26.66 [26.38, 26.67] · 5 | 28.05 [27.91, 28.15] · 5 | +0.00 | +0.00 |
| [Public v0.2.26](raw/build/public/provenance.json) | 5 / 5 | 36.45 | Cluster raft follower | 24.97 [24.79, 25.17] · 10 | 25.37 [25.19, 25.54] · 10 | +0.00 | +0.00 |
| [Public v0.2.26](raw/build/public/provenance.json) | 5 / 5 | 36.45 | Cluster worker | 18.80 [18.45, 18.81] · 15 | 18.80 [18.45, 18.82] · 15 | +0.00 | +0.00 |
| [Public v0.2.26](raw/build/public/provenance.json) | 5 / 5 | 36.45 | Cluster crun-shim | 1.30 [1.30, 1.30] · 30 | 1.30 [1.30, 1.30] · 30 | +0.00 | +0.00 |
| [Pre-Spec 12](raw/build/pre/provenance.json) | 5 / 5 | 35.59 | Single-node server | 15.22 [15.09, 15.47] · 5 | 15.56 [15.35, 15.73] · 5 | -7.23 | -7.03 |
| [Pre-Spec 12](raw/build/pre/provenance.json) | 5 / 5 | 35.59 | Single-node crun-shim | 1.72 [1.70, 1.75] · 5 | 1.72 [1.70, 1.75] · 5 | +0.42 | +0.42 |
| [Pre-Spec 12](raw/build/pre/provenance.json) | 5 / 5 | 35.59 | Cluster raft leader | 23.47 [23.12, 23.73] · 5 | 25.21 [25.10, 25.57] · 5 | -3.19 | -2.84 |
| [Pre-Spec 12](raw/build/pre/provenance.json) | 5 / 5 | 35.59 | Cluster raft follower | 22.31 [22.09, 22.52] · 10 | 22.98 [22.78, 23.23] · 10 | -2.66 | -2.39 |
| [Pre-Spec 12](raw/build/pre/provenance.json) | 5 / 5 | 35.59 | Cluster worker | 13.02 [12.95, 13.10] · 15 | 13.05 [12.98, 13.13] · 15 | -5.77 | -5.75 |
| [Pre-Spec 12](raw/build/pre/provenance.json) | 5 / 5 | 35.59 | Cluster crun-shim | 1.73 [1.40, 1.84] · 30 | 1.73 [1.40, 1.84] · 30 | +0.42 | +0.42 |
| [Spec 12](raw/build/spec12/provenance.json) | 5 / 5 | 42.02 | Single-node server | 18.26 [17.89, 18.71] · 5 | 19.07 [18.83, 19.27] · 5 | -4.20 | -3.52 |
| [Spec 12](raw/build/spec12/provenance.json) | 5 / 5 | 42.02 | Single-node crun-shim | 0.89 [0.89, 0.89] · 5 | 0.89 [0.89, 0.89] · 5 | -0.41 | -0.41 |
| [Spec 12](raw/build/spec12/provenance.json) | 5 / 5 | 42.02 | Cluster raft leader | 28.28 [27.82, 28.87] · 5 | 30.22 [30.15, 30.61] · 5 | +1.62 | +2.17 |
| [Spec 12](raw/build/spec12/provenance.json) | 5 / 5 | 42.02 | Cluster raft follower | 21.33 [21.01, 21.47] · 10 | 22.40 [22.32, 22.53] · 10 | -3.64 | -2.97 |
| [Spec 12](raw/build/spec12/provenance.json) | 5 / 5 | 42.02 | Cluster worker | 15.35 [15.03, 15.53] · 15 | 15.42 [15.28, 15.59] · 15 | -3.45 | -3.38 |
| [Spec 12](raw/build/spec12/provenance.json) | 5 / 5 | 42.02 | Cluster crun-shim | 0.92 [0.75, 0.96] · 30 | 0.92 [0.75, 0.96] · 30 | -0.38 | -0.38 |
| [Spec 13](raw/build/spec13/provenance.json) | 5 / 5 | 42.59 | Single-node server | 18.73 [18.64, 18.84] · 5 | 19.35 [19.24, 19.51] · 5 | -3.73 | -3.23 |
| [Spec 13](raw/build/spec13/provenance.json) | 5 / 5 | 42.59 | Single-node crun-shim | 0.92 [0.92, 0.92] · 5 | 0.92 [0.92, 0.92] · 5 | -0.38 | -0.38 |
| [Spec 13](raw/build/spec13/provenance.json) | 5 / 5 | 42.59 | Cluster raft leader | 29.40 [29.12, 29.62] · 5 | 31.54 [31.04, 32.39] · 5 | +2.74 | +3.50 |
| [Spec 13](raw/build/spec13/provenance.json) | 5 / 5 | 42.59 | Cluster raft follower | 21.46 [21.27, 21.62] · 10 | 22.62 [22.27, 24.08] · 10 | -3.52 | -2.75 |
| [Spec 13](raw/build/spec13/provenance.json) | 5 / 5 | 42.59 | Cluster worker | 16.27 [16.05, 16.44] · 15 | 16.53 [16.31, 16.69] · 15 | -2.53 | -2.26 |
| [Spec 13](raw/build/spec13/provenance.json) | 5 / 5 | 42.59 | Cluster crun-shim | 0.92 [0.92, 0.93] · 30 | 0.92 [0.92, 0.93] · 30 | -0.38 | -0.38 |
| [Spec 14](raw/build/spec14/provenance.json) | 5 / 5 | 44.46 | Single-node server | 19.04 [18.83, 19.20] · 5 | 19.17 [19.05, 19.49] · 5 | -3.41 | -3.41 |
| [Spec 14](raw/build/spec14/provenance.json) | 5 / 5 | 44.46 | Single-node crun-shim | 1.02 [0.84, 1.02] · 5 | 1.02 [0.84, 1.02] · 5 | -0.29 | -0.29 |
| [Spec 14](raw/build/spec14/provenance.json) | 5 / 5 | 44.46 | Cluster raft leader | 31.08 [30.94, 31.33] · 5 | 32.94 [32.77, 33.33] · 5 | +4.42 | +4.89 |
| [Spec 14](raw/build/spec14/provenance.json) | 5 / 5 | 44.46 | Cluster raft follower | 22.72 [20.80, 23.01] · 10 | 23.80 [21.96, 23.99] · 10 | -2.25 | -1.57 |
| [Spec 14](raw/build/spec14/provenance.json) | 5 / 5 | 44.46 | Cluster worker | 16.53 [16.28, 16.62] · 15 | 16.58 [16.35, 16.68] · 15 | -2.27 | -2.21 |
| [Spec 14](raw/build/spec14/provenance.json) | 5 / 5 | 44.46 | Cluster crun-shim | 1.02 [1.02, 1.06] · 30 | 1.02 [1.02, 1.06] · 30 | -0.29 | -0.29 |

[Methodology and build evidence](README.md) · [CSV](summary.csv) · [Summary data](../2026-12-04-matched-resource/viewer/data.js)
