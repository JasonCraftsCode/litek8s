
### shim

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| 1 shim total PSS (KiB) | 580.000 | 580.000 | +0.000 | 576.000–580.000 | 580.000–584.000 |
| 1 shim total file-backed PSS (KiB) | 524.000 | 524.000 | +0.000 | 520.000–524.000 | 524.000–524.000 |
| 1 shim total anonymous PSS (KiB) | 56.000 | 56.000 | +0.000 | 56.000–56.000 | 56.000–60.000 |
| 1 shim total shared-memory PSS (KiB) | 0.000 | 0.000 | +0.000 | 0.000–0.000 | 0.000–0.000 |
| 8 shims total PSS (KiB) | 964.000 | 956.000 | -8.000 | 960.000–964.000 | 952.000–972.000 |
| 8 shims total file-backed PSS (KiB) | 520.000 | 520.000 | +0.000 | 520.000–520.000 | 520.000–520.000 |
| 8 shims total anonymous PSS (KiB) | 444.000 | 436.000 | -8.000 | 440.000–444.000 | 432.000–452.000 |
| 8 shims total shared-memory PSS (KiB) | 0.000 | 0.000 | +0.000 | 0.000–0.000 | 0.000–0.000 |
| Mean PSS per shim at eight shims (KiB) | 120.500 | 119.500 | -1.000 | 120.000–120.500 | 119.000–121.500 |

### worker

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 16.102 | 16.070 | -0.031 | 15.496–16.285 | 16.031–16.102 |
| Peak PSS (MiB) | 17.602 | 17.625 | +0.023 | 16.992–17.664 | 17.414–17.645 |
| Settled PSS (MiB) | 17.480 | 17.473 | -0.008 | 16.926–17.523 | 17.312–17.516 |
| Idle file PSS (MiB) | 15.215 | 15.207 | -0.008 | 14.617–15.402 | 15.156–15.227 |
| Idle anonymous PSS (MiB) | 0.883 | 0.875 | -0.008 | 0.879–0.887 | 0.863–0.875 |
| Peak sample file PSS (MiB) | 15.965 | 16.020 | +0.055 | 15.438–16.105 | 15.867–16.043 |
| Peak sample anonymous PSS (MiB) | 1.559 | 1.582 | +0.023 | 1.555–1.637 | 1.547–1.625 |
| Idle CPU over 15 s (% of one core) | 0.026 | 0.023 | -0.003 | 0.020–0.036 | 0.019–0.027 |
| Idle cgroup memory (MiB) | 1.715 | 1.504 | -0.211 | 1.574–12.137 | 1.336–1.883 |
| Peak cgroup memory (MiB) | 5.883 | 4.883 | -1.000 | 5.770–15.789 | 4.816–6.230 |
| Scale and verify traffic (s) | 0.730 | 0.729 | -0.001 | 0.712–1.332 | 0.716–0.754 |
| Deploy (s) | 0.112 | 0.117 | +0.005 | 0.110–0.127 | 0.103–0.125 |
| Rollout (s) | 0.095 | 0.093 | -0.002 | 0.092–0.104 | 0.092–0.098 |
| Pod recovery (s) | 2.190 | 2.217 | +0.027 | 2.170–2.197 | 2.198–2.264 |

Base Service probe errors: 0/338.

Head Service probe errors: 0/314.

### follower

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 22.301 | 22.434 | +0.133 | 22.246–22.727 | 22.379–22.848 |
| Peak PSS (MiB) | 26.570 | 26.734 | +0.164 | 25.812–26.754 | 26.641–26.820 |
| Settled PSS (MiB) | 26.453 | 26.734 | +0.281 | 25.809–26.738 | 26.629–26.773 |
| Idle file PSS (MiB) | 19.109 | 19.242 | +0.133 | 19.078–19.461 | 19.133–19.520 |
| Idle anonymous PSS (MiB) | 3.191 | 3.246 | +0.055 | 3.168–3.266 | 3.191–3.328 |
| Peak sample file PSS (MiB) | 19.973 | 20.270 | +0.297 | 19.844–20.211 | 20.062–20.270 |
| Peak sample anonymous PSS (MiB) | 6.543 | 6.551 | +0.008 | 5.969–6.598 | 6.465–6.578 |
| Idle CPU over 15 s (% of one core) | 0.222 | 0.252 | +0.029 | 0.206–0.269 | 0.181–0.279 |
| Idle cgroup memory (MiB) | 20.965 | 20.328 | -0.637 | 20.754–24.320 | 20.141–22.488 |
| Peak cgroup memory (MiB) | 26.723 | 27.047 | +0.324 | 25.836–31.516 | 26.055–29.031 |
| Scale and verify traffic (s) | 0.789 | 0.773 | -0.016 | 0.782–2.522 | 0.762–0.773 |
| Pod LIST p50 (ms) | 1.551 | 2.485 | +0.934 | 1.449–1.663 | 1.461–3.005 |
| Pod LIST p99 (ms) | 2.452 | 4.626 | +2.174 | 2.051–3.331 | 3.402–5.854 |
| Service CPU per LIST over 3000 requests (µs) | 185.390 | 167.769 | -17.620 | 171.095–188.234 | 166.298–168.098 |
| Elapsed time for 3000 LISTs (ms) | 3037.001 | 3052.727 | +15.726 | 2636.483–3083.496 | 3049.483–3056.862 |
| Deploy (s) | 0.151 | 0.150 | -0.000 | 0.135–0.161 | 0.142–0.152 |
| Rollout (s) | 0.201 | 0.188 | -0.013 | 0.197–0.205 | 0.186–0.211 |
| Pod recovery (s) | 2.201 | 2.207 | +0.006 | 2.187–2.215 | 2.182–2.229 |

Base Service probe errors: 0/698.

Head Service probe errors: 0/672.

### single

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 25.465 | 25.316 | -0.148 | 25.195–25.531 | 25.094–25.391 |
| Peak PSS (MiB) | 29.641 | 29.527 | -0.113 | 29.480–29.723 | 29.523–29.715 |
| Settled PSS (MiB) | 29.418 | 29.402 | -0.016 | 29.305–29.488 | 29.379–29.598 |
| Idle file PSS (MiB) | 18.086 | 17.965 | -0.121 | 17.840–18.172 | 17.789–18.070 |
| Idle anonymous PSS (MiB) | 7.359 | 7.320 | -0.039 | 7.355–7.379 | 7.305–7.352 |
| Peak sample file PSS (MiB) | 19.703 | 19.672 | -0.031 | 19.656–19.801 | 19.516–19.719 |
| Peak sample anonymous PSS (MiB) | 9.922 | 9.996 | +0.074 | 9.777–9.984 | 9.855–10.008 |
| Startup to API ready (ms) | 251.631 | 256.747 | +5.116 | 248.112–254.179 | 251.456–256.998 |
| Startup to Node Ready (ms) | 283.297 | 289.037 | +5.740 | 279.121–289.963 | 284.287–291.105 |
| Idle CPU over 15 s (% of one core) | 0.064 | 0.062 | -0.002 | 0.059–0.095 | 0.050–0.105 |
| Idle cgroup memory (MiB) | 8.137 | 9.652 | +1.516 | 8.008–10.258 | 9.629–9.816 |
| Peak cgroup memory (MiB) | 17.551 | 17.047 | -0.504 | 15.000–18.004 | 17.000–18.918 |
| Scale and verify traffic (s) | 0.751 | 1.319 | +0.568 | 0.716–0.754 | 0.728–1.325 |
| Pod LIST p50 (ms) | 0.253 | 0.689 | +0.436 | 0.178–0.702 | 0.636–0.773 |
| Pod LIST p99 (ms) | 1.898 | 2.179 | +0.281 | 0.657–2.222 | 1.713–2.558 |
| Service CPU per LIST over 3000 requests (µs) | 43.651 | 42.179 | -1.472 | 43.332–44.264 | 40.675–44.043 |
| Elapsed time for 3000 LISTs (ms) | 387.433 | 376.055 | -11.378 | 371.400–397.663 | 371.136–386.037 |
| Deploy (s) | 0.137 | 0.134 | -0.003 | 0.125–0.139 | 0.126–0.144 |
| Rollout (s) | 0.114 | 0.111 | -0.003 | 0.108–0.121 | 0.106–0.112 |
| Pod recovery (s) | 2.236 | 2.212 | -0.024 | 2.226–2.238 | 2.185–2.223 |

Base Service probe errors: 0/507.

Head Service probe errors: 0/515.

### leader

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 28.688 | 28.742 | +0.055 | 28.684–28.840 | 28.543–28.906 |
| Peak PSS (MiB) | 33.801 | 33.664 | -0.137 | 33.754–33.801 | 33.582–34.105 |
| Settled PSS (MiB) | 33.707 | 33.621 | -0.086 | 33.598–33.770 | 33.570–33.949 |
| Idle file PSS (MiB) | 19.453 | 19.574 | +0.121 | 19.246–19.461 | 19.219–19.586 |
| Idle anonymous PSS (MiB) | 9.379 | 9.324 | -0.055 | 9.230–9.441 | 9.156–9.332 |
| Peak sample file PSS (MiB) | 21.340 | 21.465 | +0.125 | 21.246–21.395 | 21.254–21.527 |
| Peak sample anonymous PSS (MiB) | 12.414 | 12.328 | -0.086 | 12.406–12.555 | 12.137–12.641 |
| Idle CPU over 15 s (% of one core) | 0.276 | 0.257 | -0.019 | 0.204–0.365 | 0.233–0.452 |
| Idle cgroup memory (MiB) | 26.531 | 26.723 | +0.191 | 26.398–28.156 | 26.090–27.344 |
| Peak cgroup memory (MiB) | 32.129 | 33.656 | +1.527 | 31.914–35.797 | 31.812–35.500 |
| Scale and verify traffic (s) | 1.364 | 0.771 | -0.593 | 0.762–1.372 | 0.754–1.319 |
| Pod LIST p50 (ms) | 2.359 | 0.969 | -1.390 | 1.064–2.370 | 0.959–2.303 |
| Pod LIST p99 (ms) | 4.417 | 4.284 | -0.133 | 1.910–4.586 | 2.867–5.143 |
| Service CPU per LIST over 3000 requests (µs) | 150.766 | 154.603 | +3.837 | 144.350–187.569 | 154.596–165.777 |
| Elapsed time for 3000 LISTs (ms) | 1849.803 | 1877.084 | +27.281 | 1825.517–1925.471 | 1873.900–1949.704 |
| Deploy (s) | 0.172 | 0.171 | -0.001 | 0.171–0.174 | 0.160–0.173 |
| Rollout (s) | 0.184 | 0.197 | +0.013 | 0.176–0.214 | 0.180–0.202 |
| Pod recovery (s) | 2.210 | 2.206 | -0.004 | 2.204–2.221 | 2.203–2.243 |
| Leader failover (s) | 5.202 | 5.405 | +0.204 | 5.201–5.370 | 5.022–5.755 |

Base Service probe errors: 0/626.
Base Service probe errors during failover and rejoin: 6/374.

Head Service probe errors: 0/624.
Head Service probe errors during failover and rejoin: 2/298.

| Executable size (bytes) | Base | Head | Change |
|---|---:|---:|---:|
| File size | 47103544 | 47103544 | +0 |
