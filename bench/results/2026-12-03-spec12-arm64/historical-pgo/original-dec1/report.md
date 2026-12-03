
### single

| Median of three runs | Stock | PGO | Change |
|---|---:|---:|---:|
| Idle PSS (MiB) | 32.621 | 23.276 | -9.345 |
| Peak PSS (MiB) | 35.867 | 25.256 | -10.611 |
| Settled PSS (MiB) | 35.867 | 25.256 | -10.611 |
| Idle file PSS (MiB) | 24.441 | 14.879 | -9.562 |
| Idle anonymous PSS (MiB) | 8.262 | 8.461 | +0.199 |
| Pod LIST p50 (ms) | 0.309 | 0.457 | +0.148 |
| Pod LIST p99 (ms) | 1.402 | 1.491 | +0.089 |
| Deploy (s) | 0.093 | 0.085 | -0.008 |
| Rollout (s) | 0.108 | 0.097 | -0.012 |
| Pod recovery (s) | 1.201 | 1.174 | -0.027 |

Stock Service probe errors: 3/203.

PGO Service probe errors: 3/213.

### leader

| Median of three runs | Stock | PGO | Change |
|---|---:|---:|---:|
| Idle PSS (MiB) | 37.051 | 28.672 | -8.379 |
| Peak PSS (MiB) | 40.034 | 31.567 | -8.467 |
| Settled PSS (MiB) | 40.034 | 31.567 | -8.467 |
| Idle file PSS (MiB) | 27.004 | 18.629 | -8.375 |
| Idle anonymous PSS (MiB) | 10.047 | 10.043 | -0.004 |
| Pod LIST p50 (ms) | 1.046 | 0.900 | -0.147 |
| Pod LIST p99 (ms) | 2.846 | 2.883 | +0.037 |
| Deploy (s) | 0.140 | 0.120 | -0.019 |
| Rollout (s) | 0.172 | 0.168 | -0.004 |
| Pod recovery (s) | 1.172 | 1.163 | -0.010 |
| Leader failover (s) | 5.150 | 5.163 | +0.013 |

Stock Service probe errors: 0/207.
Stock Service probe errors during failover and rejoin: 3/38.

PGO Service probe errors: 0/205.
PGO Service probe errors during failover and rejoin: 3/42.

| Executable size | Stock | PGO | Change |
|---|---:|---:|---:|
| File size (MiB) | 53.822 | 50.469 | -3.353 |
