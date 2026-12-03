
### worker

| Median of three runs | Stock | PGO | Change |
|---|---:|---:|---:|
| Idle PSS (MiB) | 21.684 | 13.730 | -7.953 |
| Peak PSS (MiB) | 23.875 | 14.608 | -9.267 |
| Settled PSS (MiB) | 23.875 | 14.608 | -9.267 |
| Idle file PSS (MiB) | 19.629 | 11.629 | -8.000 |
| Idle anonymous PSS (MiB) | 2.055 | 2.086 | +0.031 |
| Deploy (s) | 0.125 | 0.099 | -0.026 |
| Rollout (s) | 0.072 | 0.068 | -0.004 |
| Pod recovery (s) | 1.176 | 1.193 | +0.018 |

Stock Service probe errors: 0/129.

PGO Service probe errors: 1/124.

### single

| Median of three runs | Stock | PGO | Change |
|---|---:|---:|---:|
| Idle PSS (MiB) | 32.526 | 22.324 | -10.202 |
| Peak PSS (MiB) | 35.953 | 25.291 | -10.662 |
| Settled PSS (MiB) | 35.953 | 25.291 | -10.662 |
| Idle file PSS (MiB) | 24.315 | 14.065 | -10.250 |
| Idle anonymous PSS (MiB) | 8.441 | 8.320 | -0.121 |
| Pod LIST p50 (ms) | 0.660 | 0.631 | -0.028 |
| Pod LIST p99 (ms) | 1.718 | 1.402 | -0.315 |
| Deploy (s) | 0.095 | 0.110 | +0.015 |
| Rollout (s) | 0.126 | 0.108 | -0.018 |
| Pod recovery (s) | 1.185 | 1.179 | -0.006 |

Stock Service probe errors: 2/202.

PGO Service probe errors: 1/198.

### leader

| Median of three runs | Stock | PGO | Change |
|---|---:|---:|---:|
| Idle PSS (MiB) | 37.098 | 28.219 | -8.879 |
| Peak PSS (MiB) | 40.296 | 31.580 | -8.716 |
| Settled PSS (MiB) | 40.296 | 31.580 | -8.716 |
| Idle file PSS (MiB) | 27.066 | 18.379 | -8.688 |
| Idle anonymous PSS (MiB) | 9.969 | 9.840 | -0.129 |
| Pod LIST p50 (ms) | 1.130 | 1.376 | +0.246 |
| Pod LIST p99 (ms) | 2.169 | 3.192 | +1.023 |
| Deploy (s) | 0.122 | 0.134 | +0.012 |
| Rollout (s) | 0.178 | 0.161 | -0.016 |
| Pod recovery (s) | 1.175 | 1.175 | +0.000 |
| Leader failover (s) | 4.996 | 5.388 | +0.393 |

Stock Service probe errors: 0/215.
Stock Service probe errors during failover and rejoin: 3/40.

PGO Service probe errors: 0/208.
PGO Service probe errors during failover and rejoin: 3/45.

PGO idle PSS order: observed (worker 13.730 MiB, single 22.324 MiB, leader 28.219 MiB).

PGO peak PSS order: observed (worker 14.608 MiB, single 25.291 MiB, leader 31.580 MiB).

| Executable size | Stock | PGO | Change |
|---|---:|---:|---:|
| File size (MiB) | 53.822 | 50.613 | -3.209 |
