# First and refreshed PGO resource measurements

These archived runs each used ARM64 Linux and real Kubernetes Pods. Each median covers three trials. The original run measured standalone and Raft configurations. Worker trials begin with the role-weighted run. The datasets are from separate experiments.

| Run | Role | Plain idle PSS (MiB) | PGO idle PSS (MiB) | Plain peak PSS (MiB) | PGO peak PSS (MiB) |
| --- | --- | ---: | ---: | ---: | ---: |
| First PGO run | Single node | 32.62 | 23.28 | 35.87 | 25.26 |
| First PGO run | Raft leader | 37.05 | 28.67 | 40.03 | 31.57 |
| First role-weighted run | Worker | 21.68 | 13.73 | 23.88 | 14.61 |
| First role-weighted run | Single node | 32.53 | 22.32 | 35.95 | 25.29 |
| First role-weighted run | Raft leader | 37.10 | 28.22 | 40.30 | 31.58 |
| Spec 12 PGO refresh | Worker | 24.80 | 16.26 | 28.12 | 18.17 |
| Spec 12 PGO refresh | Single node | 38.23 | 25.66 | 41.46 | 29.67 |
| Spec 12 PGO refresh | Raft leader | 43.36 | 33.03 | 47.67 | 37.20 |

[First run](original-dec1/report.md) · [First role-weighted run](role-weighted-dec1/report.md) · [Spec 12 refresh](refreshed-dec3/report.md)
