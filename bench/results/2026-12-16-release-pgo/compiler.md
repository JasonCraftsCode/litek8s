# ARM64 with fresh training on each compiler

Base uses Rust 1.90.0. Head uses Rust 1.100.1. Both use function ordering and a stock shim built with the corresponding compiler.

### shim

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| 1 shim total PSS (KiB) | 644.000 | 580.000 | -64.000 | 640.000–644.000 | 572.000–580.000 |
| 1 shim total file-backed PSS (KiB) | 564.000 | 524.000 | -40.000 | 564.000–564.000 | 520.000–524.000 |
| 1 shim total anonymous PSS (KiB) | 80.000 | 56.000 | -24.000 | 76.000–80.000 | 52.000–56.000 |
| 1 shim total shared-memory PSS (KiB) | 0.000 | 0.000 | +0.000 | 0.000–0.000 | 0.000–0.000 |
| 8 shims total PSS (KiB) | 1180.000 | 976.000 | -204.000 | 1172.000–1184.000 | 964.000–976.000 |
| 8 shims total file-backed PSS (KiB) | 560.000 | 520.000 | -40.000 | 560.000–560.000 | 520.000–520.000 |
| 8 shims total anonymous PSS (KiB) | 620.000 | 456.000 | -164.000 | 612.000–624.000 | 444.000–456.000 |
| 8 shims total shared-memory PSS (KiB) | 0.000 | 0.000 | +0.000 | 0.000–0.000 | 0.000–0.000 |
| Mean PSS per shim at eight shims (KiB) | 147.500 | 122.000 | -25.500 | 146.500–148.000 | 120.500–122.000 |

### worker

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 16.711 | 15.637 | -1.074 | 16.547–16.766 | 15.516–15.758 |
| Peak PSS (MiB) | 18.066 | 17.164 | -0.902 | 18.059–18.180 | 16.938–17.176 |
| Settled PSS (MiB) | 18.020 | 17.043 | -0.977 | 17.973–18.145 | 16.797–17.121 |
| Idle file PSS (MiB) | 15.742 | 14.770 | -0.973 | 15.574–15.793 | 14.645–14.895 |
| Idle anonymous PSS (MiB) | 0.973 | 0.867 | -0.105 | 0.969–0.973 | 0.863–0.871 |
| Peak sample file PSS (MiB) | 16.426 | 15.520 | -0.906 | 16.352–16.543 | 15.395–15.645 |
| Peak sample anonymous PSS (MiB) | 1.641 | 1.543 | -0.098 | 1.637–1.707 | 1.531–1.645 |
| Idle CPU over 15 s (% of one core) | 0.014 | 0.017 | +0.002 | 0.012–0.036 | 0.015–0.017 |
| Idle cgroup memory (MiB) | 2.301 | 2.109 | -0.191 | 1.512–7.605 | 1.438–2.977 |
| Peak cgroup memory (MiB) | 5.895 | 5.734 | -0.160 | 4.801–11.047 | 4.629–6.652 |
| Scale and verify traffic (s) | 1.294 | 0.713 | -0.581 | 0.706–1.317 | 0.704–1.889 |
| Deploy (s) | 0.108 | 0.103 | -0.005 | 0.108–0.119 | 0.103–0.109 |
| Rollout (s) | 0.101 | 0.091 | -0.010 | 0.091–0.109 | 0.085–0.099 |
| Pod recovery (s) | 2.204 | 2.201 | -0.003 | 2.196–2.238 | 2.188–2.220 |

Base Service probe errors: 0/316.

Head Service probe errors: 0/336.

### follower

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 23.863 | 22.129 | -1.734 | 23.562–23.918 | 22.113–22.230 |
| Peak PSS (MiB) | 27.387 | 25.711 | -1.676 | 26.902–27.809 | 25.703–25.727 |
| Settled PSS (MiB) | 27.320 | 25.648 | -1.672 | 26.902–27.707 | 25.633–25.727 |
| Idle file PSS (MiB) | 20.418 | 18.965 | -1.453 | 20.277–20.465 | 18.965–19.020 |
| Idle anonymous PSS (MiB) | 3.445 | 3.164 | -0.281 | 3.285–3.453 | 3.148–3.211 |
| Peak sample file PSS (MiB) | 21.105 | 19.523 | -1.582 | 21.012–21.273 | 19.512–19.633 |
| Peak sample anonymous PSS (MiB) | 6.281 | 6.188 | -0.094 | 5.891–6.535 | 6.094–6.191 |
| Idle CPU over 15 s (% of one core) | 0.239 | 0.245 | +0.006 | 0.152–0.264 | 0.223–0.277 |
| Idle cgroup memory (MiB) | 20.250 | 20.113 | -0.137 | 19.949–21.699 | 19.945–20.352 |
| Peak cgroup memory (MiB) | 27.195 | 25.793 | -1.402 | 26.355–27.695 | 25.734–26.160 |
| Scale and verify traffic (s) | 1.370 | 0.774 | -0.596 | 1.370–2.571 | 0.773–1.379 |
| Pod LIST p50 (ms) | 2.494 | 2.406 | -0.088 | 2.065–2.577 | 1.775–2.546 |
| Pod LIST p99 (ms) | 6.156 | 5.792 | -0.364 | 5.535–6.219 | 4.597–5.888 |
| Deploy (s) | 0.139 | 0.147 | +0.008 | 0.136–0.158 | 0.140–0.149 |
| Rollout (s) | 0.212 | 0.209 | -0.003 | 0.190–0.220 | 0.207–0.211 |
| Pod recovery (s) | 2.226 | 2.207 | -0.019 | 2.204–2.233 | 2.205–2.210 |

Base Service probe errors: 0/572.

Head Service probe errors: 0/524.

### single

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 26.500 | 25.289 | -1.211 | 25.828–26.633 | 25.188–25.316 |
| Peak PSS (MiB) | 30.875 | 29.180 | -1.695 | 30.457–30.930 | 29.137–29.285 |
| Settled PSS (MiB) | 30.605 | 28.977 | -1.629 | 29.992–30.609 | 28.957–29.152 |
| Idle file PSS (MiB) | 19.059 | 17.879 | -1.180 | 18.352–19.133 | 17.879–17.953 |
| Idle anonymous PSS (MiB) | 7.477 | 7.336 | -0.141 | 7.441–7.500 | 7.309–7.438 |
| Peak sample file PSS (MiB) | 20.617 | 19.191 | -1.426 | 20.094–20.688 | 19.172–19.191 |
| Peak sample anonymous PSS (MiB) | 10.258 | 10.008 | -0.250 | 10.242–10.363 | 9.945–10.094 |
| Startup to API ready (ms) | 246.587 | 248.760 | +2.173 | 246.379–257.544 | 245.734–250.690 |
| Startup to Node Ready (ms) | 284.780 | 281.716 | -3.064 | 279.280–290.306 | 276.747–283.080 |
| Idle CPU over 15 s (% of one core) | 0.054 | 0.045 | -0.009 | 0.044–0.232 | 0.034–0.049 |
| Idle cgroup memory (MiB) | 9.090 | 8.109 | -0.980 | 8.297–9.988 | 8.008–9.855 |
| Peak cgroup memory (MiB) | 15.945 | 15.609 | -0.336 | 15.672–18.164 | 14.621–18.488 |
| Scale and verify traffic (s) | 0.747 | 0.737 | -0.009 | 0.745–0.771 | 0.723–0.750 |
| Pod LIST p50 (ms) | 0.428 | 0.307 | -0.121 | 0.245–0.715 | 0.257–0.545 |
| Pod LIST p99 (ms) | 1.914 | 1.968 | +0.054 | 0.933–2.276 | 0.994–2.182 |
| Deploy (s) | 0.139 | 0.129 | -0.010 | 0.134–0.151 | 0.123–0.141 |
| Rollout (s) | 0.141 | 0.120 | -0.021 | 0.115–0.142 | 0.113–0.134 |
| Pod recovery (s) | 2.235 | 2.213 | -0.023 | 2.208–2.244 | 2.188–2.269 |

Base Service probe errors: 0/474.

Head Service probe errors: 0/474.

### leader

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 30.352 | 28.508 | -1.844 | 30.242–30.523 | 28.082–28.848 |
| Peak PSS (MiB) | 34.961 | 32.742 | -2.219 | 34.953–35.176 | 32.273–32.852 |
| Settled PSS (MiB) | 34.945 | 32.492 | -2.453 | 34.922–35.145 | 32.180–32.805 |
| Idle file PSS (MiB) | 20.770 | 19.328 | -1.441 | 20.727–20.773 | 18.738–19.445 |
| Idle anonymous PSS (MiB) | 9.582 | 9.344 | -0.238 | 9.516–9.750 | 9.180–9.402 |
| Peak sample file PSS (MiB) | 22.445 | 20.375 | -2.070 | 22.328–22.457 | 19.887–20.445 |
| Peak sample anonymous PSS (MiB) | 12.625 | 12.387 | -0.238 | 12.516–12.719 | 12.367–12.406 |
| Idle CPU over 15 s (% of one core) | 0.326 | 0.485 | +0.159 | 0.283–0.365 | 0.216–0.501 |
| Idle cgroup memory (MiB) | 26.488 | 27.012 | +0.523 | 25.172–27.832 | 26.148–41.840 |
| Peak cgroup memory (MiB) | 32.594 | 33.617 | +1.023 | 30.891–35.262 | 32.043–48.973 |
| Scale and verify traffic (s) | 0.755 | 0.761 | +0.007 | 0.750–0.770 | 0.740–1.348 |
| Pod LIST p50 (ms) | 1.028 | 1.575 | +0.547 | 1.019–2.133 | 1.472–3.094 |
| Pod LIST p99 (ms) | 4.657 | 4.895 | +0.237 | 3.766–6.036 | 4.692–5.764 |
| Deploy (s) | 0.178 | 0.172 | -0.006 | 0.175–0.178 | 0.161–0.184 |
| Rollout (s) | 0.208 | 0.197 | -0.011 | 0.204–0.227 | 0.195–0.201 |
| Pod recovery (s) | 2.195 | 2.216 | +0.021 | 2.193–2.214 | 2.198–2.223 |
| Leader failover (s) | 5.458 | 5.189 | -0.269 | 4.959–5.589 | 4.936–5.470 |

Base Service probe errors: 0/492.
Base Service probe errors during failover and rejoin: 4/368.

Head Service probe errors: 0/528.
Head Service probe errors during failover and rejoin: 5/367.

| Executable size (bytes) | Base | Head | Change |
|---|---:|---:|---:|
| File size | 48019248 | 46596616 | -1422632 |
