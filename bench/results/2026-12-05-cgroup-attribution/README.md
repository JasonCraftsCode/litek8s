# litek8s service cgroup memory

One fresh single-node trial and one fresh six-node trial per executable, on the matched ARM64 fixture. Public v0.2.26 and refreshed Spec 14 used the same approved binaries as the viewer. Only the guest sampler was extended. Each row includes idle and peak values in MiB, separated by a slash. Idle uses the median of 16 samples. Peak components are taken at the sample with maximum service memory.current across the 25 load samples. For roles with multiple nodes the table gives the median across nodes. The file-mapped column is part of file memory. Kernel includes slab and page tables. Linux updates these counters in batches.

| Executable | Role | Service total | Anonymous | File cache | File mapped | Kernel |
|---|---|---:|---:|---:|---:|---:|
| [Public v0.2.26](public/attempt.json) | single | 12.28 / 13.39 | 1.49 / 1.94 | 9.99 / 10.31 | 7.21 / 7.27 | 0.80 / 1.14 |
| [Spec 14 refreshed PGO](spec14-refresh/attempt.json) | single | 5.59 / 6.66 | 2.32 / 2.83 | 2.45 / 2.65 | 0.66 / 0.66 | 0.82 / 1.19 |
| [Public v0.2.26](six-public/attempt.json) | leader | 23.49 / 25.42 | 4.11 / 5.92 | 17.90 / 17.67 | 0.24 / 0.24 | 1.47 / 1.83 |
| [Public v0.2.26](six-public/attempt.json) | follower | 25.64 / 26.97 | 2.65 / 3.47 | 21.58 / 21.72 | 2.50 / 2.50 | 1.41 / 1.77 |
| [Public v0.2.26](six-public/attempt.json) | worker | 4.73 / 5.39 | 0.78 / 0.98 | 3.23 / 3.33 | 1.88 / 1.88 | 0.71 / 1.07 |
| [Spec 14 refreshed PGO](six-spec14-refresh/attempt.json) | leader | 34.83 / 37.54 | 6.90 / 9.06 | 26.38 / 26.55 | 5.15 / 5.17 | 1.55 / 1.93 |
| [Spec 14 refreshed PGO](six-spec14-refresh/attempt.json) | follower | 26.72 / 28.48 | 4.10 / 5.35 | 21.14 / 21.29 | 1.09 / 1.09 | 1.47 / 1.84 |
| [Spec 14 refreshed PGO](six-spec14-refresh/attempt.json) | worker | 4.51 / 5.26 | 1.25 / 1.55 | 2.46 / 2.56 | 0.00 / 0.00 | 0.79 / 1.14 |

The six-node per-file snapshots count resident regular-file pages owned by the service cgroup in the installed executable and litek8s data directory after sampling. They use mincore, pagemap and kpagecgroup. A snapshot has a different timestamp from the peak and covers only the scanned paths. [Snapshot collector](files.py) · [Linux memory ownership](https://docs.kernel.org/admin-guide/cgroup-v2.html#memory-ownership)
