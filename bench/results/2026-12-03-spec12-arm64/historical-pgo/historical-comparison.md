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

## PGO executable sizes

The GNU trials ran with symbols retained. Their stripped sizes were measured
by applying LLVM 21.1.8 `llvm-strip --strip-all` to copies of the checksum-verified
executables. The static musl trials ran the stripped builds. The
[first PGO report](original-dec1/report.md) recorded a rounded size of 50.469 MiB.

| Benchmark build | Linkage | Stripped | Symbols retained |
| --- | --- | ---: | ---: |
| [Pre-Spec 12 role-weighted PGO](role-weighted-dec1/report.md) | GNU | 38,756,872 bytes (36.96 MiB) | 53,072,032 bytes (50.61 MiB) |
| [Pre-Spec 13 PGO refresh](refreshed-dec3/report.md) | GNU | 45,769,864 bytes (43.65 MiB) | 62,125,888 bytes (59.25 MiB) |
| [Pre-Spec 13 five-role PGO smoke](../five-profile-smoke/binaries.sha256) | GNU | 45,704,328 bytes (43.59 MiB) | 62,082,624 bytes (59.21 MiB) |
| Pre-Spec 13 five-role PGO rebuild (`5e3332fc`) | Static musl | 44,065,560 bytes (42.02 MiB) | 65,142,024 bytes (62.12 MiB) |
| Spec 13 five-role PGO (`1e807359`) | Static musl | 44,655,416 bytes (42.59 MiB) | 65,818,400 bytes (62.77 MiB) |
| Spec 13 merged release PGO (`393af29`) | Static musl | 44,524,344 bytes (42.46 MiB) | 65,659,408 bytes (62.62 MiB) |
| Spec 13 release candidate PGO (`ba5fb2c5`) | Static musl | 44,852,016 bytes (42.77 MiB) | 66,028,608 bytes (62.97 MiB) |
| Spec 13 and 14 release PGO (`0489493b`) | Static musl | 46,359,488 bytes (44.21 MiB) | 67,906,472 bytes (64.76 MiB) |

The five-role benchmark build `1e807359` added 589,856 bytes (1.34%) stripped
and 676,376 bytes (1.04%) with symbols. The refreshed release candidate adds
786,456 bytes (1.78%) stripped and 886,584 bytes (1.36%) with symbols against
the same pre-Spec 13 musl build.
