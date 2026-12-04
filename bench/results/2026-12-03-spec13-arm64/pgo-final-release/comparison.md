
### single

| Median of three runs | Pre-Spec 13 PGO | Spec 13 and 14 PGO | Change | Pre-Spec 13 PGO min–max | Spec 13 and 14 PGO min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 23.266 | 25.566 | +2.301 | 23.250–23.582 | 25.246–25.668 |
| Peak PSS (MiB) | 25.967 | 28.021 | +2.054 | 25.748–26.010 | 27.661–28.283 |
| Settled PSS (MiB) | 25.820 | 27.773 | +1.953 | 25.484–25.922 | 27.604–28.080 |
| Idle file PSS (MiB) | 16.887 | 18.074 | +1.188 | 16.699–17.012 | 18.012–18.074 |
| Idle anonymous PSS (MiB) | 6.566 | 7.492 | +0.926 | 6.363–6.570 | 7.234–7.594 |
| Peak sample file PSS (MiB) | 16.928 | 17.813 | +0.886 | 16.740–16.990 | 17.587–17.990 |
| Peak sample anonymous PSS (MiB) | 9.020 | 10.207 | +1.188 | 9.008–9.039 | 10.074–10.293 |
| Startup to API ready (ms) | 247.589 | 246.910 | -0.679 | 247.049–251.481 | 246.396–249.937 |
| Startup to Node Ready (ms) | 293.227 | 287.292 | -5.935 | 285.935–294.018 | 284.757–289.647 |
| Idle CPU over 15 s (% of one core) | 0.041 | 0.040 | -0.001 | 0.032–0.047 | 0.038–0.052 |
| Idle cgroup memory (MiB) | 7.148 | 8.078 | +0.930 | 6.949–7.156 | 7.820–8.188 |
| Peak cgroup memory (MiB) | 14.301 | 15.383 | +1.082 | 14.172–14.547 | 15.285–15.500 |
| Scale and verify traffic (s) | 0.778 | 0.754 | -0.023 | 0.746–0.797 | 0.752–1.338 |
| Pod LIST p50 (ms) | 0.458 | 0.508 | +0.050 | 0.455–0.522 | 0.499–0.526 |
| Pod LIST p99 (ms) | 0.759 | 0.758 | -0.000 | 0.656–1.228 | 0.757–0.874 |
| Deploy (s) | 0.100 | 0.103 | +0.003 | 0.096–0.136 | 0.098–0.109 |
| Rollout (s) | 0.118 | 0.125 | +0.007 | 0.116–0.137 | 0.123–0.144 |
| Pod recovery (s) | 2.200 | 2.205 | +0.005 | 2.177–2.210 | 2.170–2.216 |

Pre-Spec 13 PGO Service probe errors: 0/458.

Spec 13 and 14 PGO Service probe errors: 0/466.

| Executable size (bytes) | Pre-Spec 13 PGO | Spec 13 and 14 PGO | Change |
|---|---:|---:|---:|
| Stripped | 44065560 | 46359488 | +2293928 |
| Unstripped | 65142024 | 67906472 | +2764448 |
