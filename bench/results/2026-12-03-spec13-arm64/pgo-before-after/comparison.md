
### shim

| Median of three runs | Pre-Spec 13 PGO | Spec 13 PGO | Change | Pre-Spec 13 PGO min–max | Spec 13 PGO min–max |
|---|---:|---:|---:|---:|---:|
| 1 shim total PSS (KiB) | 912.000 | 944.000 | +32.000 | 912.000–912.000 | 944.000–948.000 |
| 1 shim total file-backed PSS (KiB) | 800.000 | 832.000 | +32.000 | 800.000–800.000 | 832.000–832.000 |
| 1 shim total anonymous PSS (KiB) | 112.000 | 112.000 | +0.000 | 112.000–112.000 | 112.000–116.000 |
| 8 shims total PSS (KiB) | 2316.000 | 2368.000 | +52.000 | 2312.000–2316.000 | 2364.000–2368.000 |
| 8 shims total file-backed PSS (KiB) | 1416.000 | 1472.000 | +56.000 | 1416.000–1416.000 | 1472.000–1472.000 |
| 8 shims total anonymous PSS (KiB) | 900.000 | 896.000 | -4.000 | 896.000–900.000 | 892.000–896.000 |
| Mean PSS per shim at eight shims (KiB) | 289.500 | 296.000 | +6.500 | 289.000–289.500 | 295.500–296.000 |

### worker

| Median of three runs | Pre-Spec 13 PGO | Spec 13 PGO | Change | Pre-Spec 13 PGO min–max | Spec 13 PGO min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 14.234 | 15.168 | +0.934 | 14.227–14.371 | 15.043–15.250 |
| Peak PSS (MiB) | 14.856 | 15.682 | +0.825 | 14.813–14.919 | 15.658–15.699 |
| Settled PSS (MiB) | 14.841 | 15.643 | +0.802 | 14.813–14.919 | 15.576–15.678 |
| Idle file PSS (MiB) | 13.512 | 14.449 | +0.938 | 13.512–13.637 | 14.324–14.512 |
| Idle anonymous PSS (MiB) | 0.723 | 0.719 | -0.004 | 0.715–0.734 | 0.719–0.738 |
| Peak sample file PSS (MiB) | 13.313 | 14.178 | +0.864 | 13.313–13.438 | 14.178–14.324 |
| Peak sample anonymous PSS (MiB) | 1.500 | 1.480 | -0.020 | 1.480–1.543 | 1.375–1.504 |
| Idle CPU over 15 s (% of one core) | 0.012 | 0.014 | +0.002 | 0.012–0.015 | 0.013–0.015 |
| Idle cgroup memory (MiB) | 1.082 | 1.078 | -0.004 | 1.082–1.098 | 1.074–1.102 |
| Peak cgroup memory (MiB) | 4.723 | 4.695 | -0.027 | 4.637–4.809 | 4.609–4.820 |
| Scale and verify traffic (s) | 0.789 | 0.754 | -0.035 | 0.784–1.494 | 0.729–0.910 |
| Deploy (s) | 0.115 | 0.105 | -0.010 | 0.098–0.122 | 0.098–0.215 |
| Rollout (s) | 0.237 | 0.115 | -0.121 | 0.171–0.301 | 0.111–0.284 |
| Pod recovery (s) | 2.235 | 2.320 | +0.085 | 2.216–2.279 | 2.185–2.361 |

Pre-Spec 13 PGO Service probe errors: 0/338.

Spec 13 PGO Service probe errors: 0/313.

### follower

| Median of three runs | Pre-Spec 13 PGO | Spec 13 PGO | Change | Pre-Spec 13 PGO min–max | Spec 13 PGO min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 20.645 | 21.281 | +0.637 | 20.512–21.031 | 21.070–21.738 |
| Peak PSS (MiB) | 23.521 | 24.701 | +1.181 | 23.411–23.794 | 24.545–24.748 |
| Settled PSS (MiB) | 23.458 | 24.639 | +1.181 | 23.341–23.794 | 24.490–24.686 |
| Idle file PSS (MiB) | 17.816 | 18.316 | +0.500 | 17.629–18.004 | 18.129–18.566 |
| Idle anonymous PSS (MiB) | 2.883 | 2.965 | +0.082 | 2.828–3.027 | 2.941–3.172 |
| Peak sample file PSS (MiB) | 17.587 | 18.482 | +0.896 | 17.337–17.774 | 18.420–18.670 |
| Peak sample anonymous PSS (MiB) | 6.020 | 6.078 | +0.059 | 5.934–6.074 | 6.062–6.281 |
| Idle CPU over 15 s (% of one core) | 0.209 | 0.211 | +0.002 | 0.196–0.218 | 0.205–0.240 |
| Idle cgroup memory (MiB) | 20.020 | 20.102 | +0.082 | 19.965–20.164 | 20.082–20.316 |
| Peak cgroup memory (MiB) | 25.703 | 25.926 | +0.223 | 25.680–26.191 | 25.746–25.980 |
| Scale and verify traffic (s) | 1.372 | 0.902 | -0.470 | 0.772–2.083 | 0.877–1.050 |
| Pod LIST p50 (ms) | 1.549 | 2.466 | +0.917 | 1.442–2.702 | 2.353–2.702 |
| Pod LIST p99 (ms) | 3.992 | 4.927 | +0.935 | 3.638–5.575 | 4.009–15.306 |
| Deploy (s) | 0.253 | 0.288 | +0.035 | 0.209–0.682 | 0.177–0.415 |
| Rollout (s) | 0.282 | 0.387 | +0.104 | 0.274–0.899 | 0.273–0.417 |
| Pod recovery (s) | 2.222 | 2.214 | -0.008 | 2.215–2.283 | 2.211–2.253 |

Pre-Spec 13 PGO Service probe errors: 0/562.

Spec 13 PGO Service probe errors: 0/524.

### single

| Median of three runs | Pre-Spec 13 PGO | Spec 13 PGO | Change | Pre-Spec 13 PGO min–max | Spec 13 PGO min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 23.316 | 24.461 | +1.145 | 23.230–23.410 | 24.402–24.621 |
| Peak PSS (MiB) | 25.828 | 27.259 | +1.431 | 25.744–25.980 | 27.122–27.500 |
| Settled PSS (MiB) | 25.719 | 27.148 | +1.430 | 25.637–25.734 | 26.953–27.500 |
| Idle file PSS (MiB) | 16.762 | 16.949 | +0.188 | 16.637–16.824 | 16.887–17.137 |
| Idle anonymous PSS (MiB) | 6.586 | 7.512 | +0.926 | 6.555–6.594 | 7.484–7.516 |
| Peak sample file PSS (MiB) | 16.793 | 17.282 | +0.489 | 16.678–16.855 | 17.282–17.648 |
| Peak sample anonymous PSS (MiB) | 9.066 | 9.852 | +0.785 | 9.035–9.125 | 9.840–9.977 |
| Startup to API ready (ms) | 246.355 | 245.774 | -0.581 | 244.073–248.364 | 243.629–247.391 |
| Startup to Node Ready (ms) | 287.946 | 285.167 | -2.779 | 283.256–287.985 | 279.107–285.474 |
| Idle CPU over 15 s (% of one core) | 0.034 | 0.038 | +0.004 | 0.033–0.040 | 0.034–0.042 |
| Idle cgroup memory (MiB) | 7.172 | 8.098 | +0.926 | 7.141–7.180 | 8.070–8.109 |
| Peak cgroup memory (MiB) | 14.352 | 15.129 | +0.777 | 14.254–14.840 | 15.004–15.273 |
| Scale and verify traffic (s) | 0.788 | 0.758 | -0.030 | 0.744–1.360 | 0.746–1.330 |
| Pod LIST p50 (ms) | 0.378 | 0.424 | +0.046 | 0.305–0.462 | 0.318–0.609 |
| Pod LIST p99 (ms) | 0.766 | 0.634 | -0.133 | 0.700–0.806 | 0.617–1.272 |
| Deploy (s) | 0.095 | 0.102 | +0.007 | 0.092–0.157 | 0.100–0.108 |
| Rollout (s) | 0.127 | 0.125 | -0.002 | 0.116–0.181 | 0.112–0.159 |
| Pod recovery (s) | 2.207 | 2.205 | -0.002 | 2.192–2.216 | 2.160–2.213 |

Pre-Spec 13 PGO Service probe errors: 0/480.

Spec 13 PGO Service probe errors: 0/470.

### leader

| Median of three runs | Pre-Spec 13 PGO | Spec 13 PGO | Change | Pre-Spec 13 PGO min–max | Spec 13 PGO min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 28.742 | 29.977 | +1.234 | 28.605–28.785 | 29.914–30.012 |
| Peak PSS (MiB) | 31.868 | 33.217 | +1.349 | 31.716–32.028 | 33.041–33.436 |
| Settled PSS (MiB) | 31.794 | 33.143 | +1.349 | 31.642–31.935 | 32.975–33.369 |
| Idle file PSS (MiB) | 20.316 | 20.629 | +0.312 | 20.316–20.441 | 20.566–20.691 |
| Idle anonymous PSS (MiB) | 8.301 | 9.348 | +1.047 | 8.289–8.469 | 9.223–9.445 |
| Peak sample file PSS (MiB) | 20.368 | 20.795 | +0.427 | 20.181–20.493 | 20.545–20.982 |
| Peak sample anonymous PSS (MiB) | 11.535 | 12.453 | +0.918 | 11.500–11.535 | 12.422–12.496 |
| Idle CPU over 15 s (% of one core) | 0.269 | 0.325 | +0.055 | 0.203–0.525 | 0.275–0.344 |
| Idle cgroup memory (MiB) | 25.461 | 26.520 | +1.059 | 25.449–25.629 | 26.383–26.617 |
| Peak cgroup memory (MiB) | 31.555 | 32.562 | +1.008 | 31.223–31.672 | 32.465–32.629 |
| Scale and verify traffic (s) | 1.368 | 1.324 | -0.044 | 1.326–1.870 | 0.741–1.454 |
| Pod LIST p50 (ms) | 0.991 | 0.995 | +0.004 | 0.955–1.631 | 0.943–1.969 |
| Pod LIST p99 (ms) | 3.444 | 2.058 | -1.386 | 2.169–6.306 | 1.523–9.699 |
| Deploy (s) | 0.155 | 0.140 | -0.016 | 0.127–0.265 | 0.115–0.288 |
| Rollout (s) | 0.435 | 0.195 | -0.240 | 0.177–0.847 | 0.181–0.468 |
| Pod recovery (s) | 2.191 | 2.200 | +0.009 | 2.161–2.238 | 2.181–2.202 |
| Leader failover (s) | 5.670 | 5.093 | -0.577 | 5.528–6.397 | 4.841–5.200 |

Pre-Spec 13 PGO Service probe errors: 0/555.
Pre-Spec 13 PGO Service probe errors during failover and rejoin: 6/381.

Spec 13 PGO Service probe errors: 0/540.
Spec 13 PGO Service probe errors during failover and rejoin: 5/376.

| Executable size (bytes) | Pre-Spec 13 PGO | Spec 13 PGO | Change |
|---|---:|---:|---:|
| Stripped | 44065560 | 44655416 | +589856 |
| Unstripped | 65142024 | 65818400 | +676376 |
