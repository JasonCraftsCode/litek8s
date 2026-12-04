
### single

| Median of three runs | Pre-Spec 13 PGO | Merged Spec 13 PGO | Change | Pre-Spec 13 PGO min–max | Merged Spec 13 PGO min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 23.172 | 24.160 | +0.988 | 23.055–23.426 | 24.094–24.270 |
| Peak PSS (MiB) | 26.256 | 27.457 | +1.201 | 25.920–26.549 | 27.426–27.719 |
| Settled PSS (MiB) | 26.086 | 27.267 | +1.181 | 25.805–26.453 | 27.259–27.481 |
| Idle file PSS (MiB) | 16.762 | 16.762 | +0.000 | 16.637–16.887 | 16.699–16.824 |
| Idle anonymous PSS (MiB) | 6.535 | 7.461 | +0.926 | 6.293–6.539 | 7.270–7.508 |
| Peak sample file PSS (MiB) | 16.990 | 17.512 | +0.521 | 16.865–17.428 | 17.324–17.512 |
| Peak sample anonymous PSS (MiB) | 9.121 | 10.133 | +1.012 | 9.055–9.266 | 9.914–10.207 |
| Startup to API ready (ms) | 240.679 | 241.534 | +0.855 | 70.690–251.662 | 238.596–243.012 |
| Startup to Node Ready (ms) | 274.118 | 276.614 | +2.496 | 102.038–293.004 | 274.050–279.135 |
| Idle CPU over 15 s (% of one core) | 0.038 | 0.050 | +0.012 | 0.035–0.052 | 0.045–0.057 |
| Idle cgroup memory (MiB) | 7.121 | 8.043 | +0.922 | 6.871–7.129 | 7.855–8.098 |
| Peak cgroup memory (MiB) | 14.289 | 15.887 | +1.598 | 14.141–15.355 | 15.219–15.930 |
| Scale and verify traffic (s) | 1.294 | 0.712 | -0.582 | 0.697–1.298 | 0.705–0.740 |
| Pod LIST p50 (ms) | 0.497 | 0.316 | -0.181 | 0.239–0.526 | 0.228–0.361 |
| Pod LIST p99 (ms) | 1.413 | 0.510 | -0.904 | 0.538–1.469 | 0.447–1.425 |
| Deploy (s) | 0.092 | 0.111 | +0.018 | 0.089–0.122 | 0.100–0.111 |
| Rollout (s) | 0.116 | 0.100 | -0.016 | 0.114–0.130 | 0.099–0.103 |
| Pod recovery (s) | 2.192 | 2.198 | +0.006 | 2.188–2.194 | 2.175–2.203 |

Pre-Spec 13 PGO Service probe errors: 0/472.

Merged Spec 13 PGO Service probe errors: 0/450.

| Executable size (bytes) | Pre-Spec 13 PGO | Merged Spec 13 PGO | Change |
|---|---:|---:|---:|
| Stripped | 44065560 | 44852016 | +786456 |
| Unstripped | 65142024 | 66028608 | +886584 |
