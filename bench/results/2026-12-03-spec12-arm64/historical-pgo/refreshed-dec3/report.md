
### worker

| Median of three runs | Stock | PGO | Change |
|---|---:|---:|---:|
| Idle PSS (MiB) | 24.799 | 16.261 | -8.538 |
| Peak PSS (MiB) | 28.115 | 18.170 | -9.945 |
| Settled PSS (MiB) | 28.115 | 18.170 | -9.945 |
| Idle file PSS (MiB) | 22.553 | 13.991 | -8.562 |
| Idle anonymous PSS (MiB) | 2.230 | 2.270 | +0.039 |
| Deploy (s) | 0.107 | 0.090 | -0.018 |
| Rollout (s) | 0.087 | 0.077 | -0.010 |
| Pod recovery (s) | 2.161 | 2.167 | +0.005 |

Stock Service probe errors: 1/159.

PGO Service probe errors: 1/159.

### single

| Median of three runs | Stock | PGO | Change |
|---|---:|---:|---:|
| Idle PSS (MiB) | 38.227 | 25.659 | -12.567 |
| Peak PSS (MiB) | 41.465 | 29.671 | -11.794 |
| Settled PSS (MiB) | 41.465 | 29.671 | -11.794 |
| Idle file PSS (MiB) | 28.691 | 16.504 | -12.188 |
| Idle anonymous PSS (MiB) | 9.535 | 9.238 | -0.297 |
| Pod LIST p50 (ms) | 0.115 | 0.115 | -0.000 |
| Pod LIST p99 (ms) | 0.259 | 0.237 | -0.022 |
| Deploy (s) | 0.078 | 0.077 | -0.001 |
| Rollout (s) | 0.116 | 0.093 | -0.023 |
| Pod recovery (s) | 2.194 | 2.190 | -0.004 |

Stock Service probe errors: 3/251.

PGO Service probe errors: 2/237.

### leader

| Median of three runs | Stock | PGO | Change |
|---|---:|---:|---:|
| Idle PSS (MiB) | 43.359 | 33.027 | -10.332 |
| Peak PSS (MiB) | 47.671 | 37.204 | -10.467 |
| Settled PSS (MiB) | 47.671 | 37.204 | -10.467 |
| Idle file PSS (MiB) | 31.629 | 21.316 | -10.312 |
| Idle anonymous PSS (MiB) | 11.730 | 11.836 | +0.105 |
| Pod LIST p50 (ms) | 0.488 | 0.477 | -0.011 |
| Pod LIST p99 (ms) | 0.853 | 0.830 | -0.022 |
| Deploy (s) | 0.110 | 0.112 | +0.002 |
| Rollout (s) | 0.178 | 0.168 | -0.009 |
| Pod recovery (s) | 2.196 | 2.181 | -0.015 |
| Leader failover (s) | 5.827 | 4.922 | -0.905 |

Stock Service probe errors: 0/248.
Stock Service probe errors during failover and rejoin: 3/42.

PGO Service probe errors: 0/249.
PGO Service probe errors during failover and rejoin: 3/43.

PGO idle PSS order: observed (worker 16.261 MiB, single 25.659 MiB, leader 33.027 MiB).

PGO peak PSS order: observed (worker 18.170 MiB, single 29.671 MiB, leader 37.204 MiB).

| Executable size | Stock | PGO | Change |
|---|---:|---:|---:|
| File size (MiB) | 62.369 | 59.248 | -3.121 |
