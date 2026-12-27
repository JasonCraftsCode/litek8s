
### shim

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| 1 shim total PSS (KiB) | 584.000 | 576.000 | -8.000 | 580.000–584.000 | 576.000–584.000 |
| 1 shim total file-backed PSS (KiB) | 524.000 | 524.000 | +0.000 | 520.000–524.000 | 524.000–524.000 |
| 1 shim total anonymous PSS (KiB) | 60.000 | 52.000 | -8.000 | 60.000–60.000 | 52.000–60.000 |
| 1 shim total shared-memory PSS (KiB) | 0.000 | 0.000 | +0.000 | 0.000–0.000 | 0.000–0.000 |
| 8 shims total PSS (KiB) | 968.000 | 968.000 | +0.000 | 964.000–976.000 | 964.000–972.000 |
| 8 shims total file-backed PSS (KiB) | 520.000 | 520.000 | +0.000 | 520.000–520.000 | 520.000–520.000 |
| 8 shims total anonymous PSS (KiB) | 448.000 | 448.000 | +0.000 | 444.000–456.000 | 444.000–452.000 |
| 8 shims total shared-memory PSS (KiB) | 0.000 | 0.000 | +0.000 | 0.000–0.000 | 0.000–0.000 |
| Mean PSS per shim at eight shims (KiB) | 121.000 | 121.000 | +0.000 | 120.500–122.000 | 120.500–121.500 |

### worker

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 16.539 | 16.020 | -0.520 | 16.297–16.543 | 15.562–16.098 |
| Peak PSS (MiB) | 18.551 | 17.449 | -1.102 | 18.469–18.883 | 17.020–17.496 |
| Settled PSS (MiB) | 18.430 | 17.336 | -1.094 | 18.328–18.727 | 17.020–17.398 |
| Idle file PSS (MiB) | 15.660 | 15.152 | -0.508 | 15.422–15.660 | 14.691–15.234 |
| Idle anonymous PSS (MiB) | 0.879 | 0.867 | -0.012 | 0.875–0.883 | 0.863–0.871 |
| Peak sample file PSS (MiB) | 17.016 | 15.902 | -1.113 | 16.816–17.160 | 15.508–15.949 |
| Peak sample anonymous PSS (MiB) | 1.652 | 1.547 | -0.105 | 1.535–1.723 | 1.512–1.547 |
| Idle CPU over 15 s (% of one core) | 0.018 | 0.020 | +0.002 | 0.017–0.031 | 0.018–0.042 |
| Idle cgroup memory (MiB) | 1.469 | 1.523 | +0.055 | 1.441–7.258 | 1.262–12.090 |
| Peak cgroup memory (MiB) | 5.133 | 4.965 | -0.168 | 5.125–11.926 | 4.676–16.086 |
| Scale and verify traffic (s) | 0.723 | 0.734 | +0.011 | 0.723–0.737 | 0.722–1.880 |
| Deploy (s) | 0.110 | 0.115 | +0.004 | 0.109–0.114 | 0.112–0.115 |
| Rollout (s) | 0.105 | 0.094 | -0.010 | 0.095–0.105 | 0.091–0.097 |
| Pod recovery (s) | 2.205 | 2.205 | +0.000 | 2.189–2.225 | 2.199–2.239 |

Base Service probe errors: 0/317.

Head Service probe errors: 0/334.

### follower

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 23.930 | 22.191 | -1.738 | 23.809–23.957 | 21.164–22.281 |
| Peak PSS (MiB) | 28.645 | 26.160 | -2.484 | 28.566–29.016 | 25.211–26.566 |
| Settled PSS (MiB) | 28.566 | 26.051 | -2.516 | 28.562–28.926 | 25.184–26.469 |
| Idle file PSS (MiB) | 20.723 | 19.062 | -1.660 | 20.676–20.758 | 17.957–19.066 |
| Idle anonymous PSS (MiB) | 3.199 | 3.207 | +0.008 | 3.133–3.207 | 3.125–3.219 |
| Peak sample file PSS (MiB) | 22.242 | 19.852 | -2.391 | 22.062–22.371 | 18.812–19.918 |
| Peak sample anonymous PSS (MiB) | 6.582 | 6.398 | -0.184 | 6.324–6.645 | 6.309–6.648 |
| Idle CPU over 15 s (% of one core) | 0.234 | 0.246 | +0.013 | 0.140–0.272 | 0.179–0.312 |
| Idle cgroup memory (MiB) | 21.285 | 23.633 | +2.348 | 20.656–21.367 | 22.145–36.168 |
| Peak cgroup memory (MiB) | 27.535 | 29.344 | +1.809 | 27.316–29.113 | 28.750–41.488 |
| Scale and verify traffic (s) | 0.763 | 0.774 | +0.011 | 0.757–0.785 | 0.747–1.371 |
| Pod LIST p50 (ms) | 1.532 | 2.108 | +0.576 | 1.488–2.403 | 1.490–2.427 |
| Pod LIST p99 (ms) | 3.062 | 4.869 | +1.807 | 1.968–5.171 | 4.685–5.207 |
| Service CPU per LIST over 3000 requests (µs) | 184.409 | 166.838 | -17.571 | 178.473–213.522 | 160.162–176.268 |
| Elapsed time for 3000 LISTs (ms) | 3197.420 | 3061.580 | -135.840 | 2945.834–3199.681 | 3018.029–3154.817 |
| Deploy (s) | 0.149 | 0.157 | +0.008 | 0.142–0.150 | 0.148–0.157 |
| Rollout (s) | 0.202 | 0.192 | -0.010 | 0.192–0.216 | 0.186–0.217 |
| Pod recovery (s) | 2.224 | 2.221 | -0.003 | 2.197–2.234 | 2.179–2.230 |

Base Service probe errors: 0/676.

Head Service probe errors: 0/704.

### single

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 26.672 | 24.406 | -2.266 | 24.660–26.691 | 24.312–24.762 |
| Peak PSS (MiB) | 32.266 | 28.855 | -3.410 | 30.320–32.273 | 28.820–28.918 |
| Settled PSS (MiB) | 32.035 | 28.695 | -3.340 | 30.172–32.113 | 28.672–28.699 |
| Idle file PSS (MiB) | 19.367 | 17.070 | -2.297 | 17.305–19.367 | 16.984–17.367 |
| Idle anonymous PSS (MiB) | 7.324 | 7.336 | +0.012 | 7.305–7.355 | 7.328–7.395 |
| Peak sample file PSS (MiB) | 22.391 | 18.930 | -3.461 | 20.426–22.430 | 18.773–19.062 |
| Peak sample anonymous PSS (MiB) | 9.883 | 9.926 | +0.043 | 9.836–9.895 | 9.855–10.047 |
| Startup to API ready (ms) | 248.759 | 244.027 | -4.732 | 247.355–252.144 | 239.669–253.884 |
| Startup to Node Ready (ms) | 281.264 | 275.504 | -5.760 | 279.009–289.255 | 272.017–292.205 |
| Idle CPU over 15 s (% of one core) | 0.049 | 0.050 | +0.001 | 0.032–0.098 | 0.037–0.057 |
| Idle cgroup memory (MiB) | 8.125 | 9.961 | +1.836 | 8.066–24.328 | 9.961–20.477 |
| Peak cgroup memory (MiB) | 14.969 | 19.023 | +4.055 | 14.957–35.570 | 17.645–28.027 |
| Scale and verify traffic (s) | 1.305 | 0.730 | -0.575 | 0.717–1.313 | 0.715–0.757 |
| Pod LIST p50 (ms) | 0.238 | 0.287 | +0.048 | 0.185–0.591 | 0.210–0.703 |
| Pod LIST p99 (ms) | 1.287 | 1.262 | -0.024 | 1.148–2.147 | 0.724–2.156 |
| Service CPU per LIST over 3000 requests (µs) | 41.002 | 43.622 | +2.621 | 39.641–43.028 | 41.404–44.939 |
| Elapsed time for 3000 LISTs (ms) | 368.589 | 383.440 | +14.851 | 368.155–372.296 | 362.649–385.767 |
| Deploy (s) | 0.127 | 0.130 | +0.003 | 0.122–0.138 | 0.127–0.131 |
| Rollout (s) | 0.109 | 0.108 | -0.001 | 0.107–0.117 | 0.107–0.115 |
| Pod recovery (s) | 2.215 | 2.241 | +0.025 | 2.200–2.215 | 2.190–2.248 |

Base Service probe errors: 0/527.

Head Service probe errors: 0/504.

### leader

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 30.219 | 28.387 | -1.832 | 29.867–30.363 | 28.066–28.812 |
| Peak PSS (MiB) | 35.590 | 33.328 | -2.262 | 35.113–35.844 | 32.746–33.902 |
| Settled PSS (MiB) | 35.551 | 33.305 | -2.246 | 35.035–35.785 | 32.746–33.863 |
| Idle file PSS (MiB) | 21.043 | 19.027 | -2.016 | 20.434–21.191 | 18.891–19.582 |
| Idle anonymous PSS (MiB) | 9.176 | 9.230 | +0.055 | 9.172–9.434 | 9.176–9.359 |
| Peak sample file PSS (MiB) | 23.434 | 20.984 | -2.449 | 22.691–23.621 | 20.848–21.445 |
| Peak sample anonymous PSS (MiB) | 12.223 | 12.344 | +0.121 | 12.156–12.422 | 11.898–12.457 |
| Idle CPU over 15 s (% of one core) | 0.236 | 0.187 | -0.048 | 0.179–0.383 | 0.172–0.417 |
| Idle cgroup memory (MiB) | 26.332 | 31.695 | +5.363 | 26.309–48.535 | 26.086–33.785 |
| Peak cgroup memory (MiB) | 32.098 | 36.273 | +4.176 | 31.875–57.207 | 33.066–40.680 |
| Scale and verify traffic (s) | 0.769 | 1.345 | +0.576 | 0.738–1.336 | 0.745–1.978 |
| Pod LIST p50 (ms) | 1.217 | 1.193 | -0.024 | 0.963–1.763 | 0.911–2.446 |
| Pod LIST p99 (ms) | 4.303 | 3.814 | -0.489 | 1.640–4.336 | 1.383–4.721 |
| Service CPU per LIST over 3000 requests (µs) | 159.695 | 162.973 | +3.278 | 156.994–211.836 | 146.281–164.929 |
| Elapsed time for 3000 LISTs (ms) | 1869.955 | 1928.318 | +58.363 | 1854.512–2009.792 | 1822.159–1952.072 |
| Deploy (s) | 0.171 | 0.181 | +0.010 | 0.170–0.174 | 0.178–0.185 |
| Rollout (s) | 0.189 | 0.187 | -0.002 | 0.182–0.221 | 0.181–0.194 |
| Pod recovery (s) | 2.208 | 2.200 | -0.009 | 2.174–2.212 | 2.182–2.210 |
| Leader failover (s) | 5.274 | 4.792 | -0.482 | 5.126–5.352 | 4.668–5.469 |

Base Service probe errors: 0/604.
Base Service probe errors during failover and rejoin: 6/379.

Head Service probe errors: 0/624.
Head Service probe errors during failover and rejoin: 4/329.

| Executable size (bytes) | Base | Head | Change |
|---|---:|---:|---:|
| File size | 47788656 | 47103544 | -685112 |
