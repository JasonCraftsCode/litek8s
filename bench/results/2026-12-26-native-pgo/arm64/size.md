
### shim

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| 1 shim total PSS (KiB) | 580.000 | 576.000 | -4.000 | 576.000–584.000 | 576.000–580.000 |
| 1 shim total file-backed PSS (KiB) | 524.000 | 524.000 | +0.000 | 524.000–524.000 | 524.000–524.000 |
| 1 shim total anonymous PSS (KiB) | 56.000 | 52.000 | -4.000 | 52.000–60.000 | 52.000–56.000 |
| 1 shim total shared-memory PSS (KiB) | 0.000 | 0.000 | +0.000 | 0.000–0.000 | 0.000–0.000 |
| 8 shims total PSS (KiB) | 964.000 | 956.000 | -8.000 | 956.000–972.000 | 952.000–964.000 |
| 8 shims total file-backed PSS (KiB) | 520.000 | 520.000 | +0.000 | 520.000–520.000 | 520.000–520.000 |
| 8 shims total anonymous PSS (KiB) | 444.000 | 436.000 | -8.000 | 436.000–452.000 | 432.000–444.000 |
| 8 shims total shared-memory PSS (KiB) | 0.000 | 0.000 | +0.000 | 0.000–0.000 | 0.000–0.000 |
| Mean PSS per shim at eight shims (KiB) | 120.500 | 119.500 | -1.000 | 119.500–121.500 | 119.000–120.500 |

### worker

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 22.043 | 13.641 | -8.402 | 21.617–22.062 | 13.605–13.871 |
| Peak PSS (MiB) | 24.547 | 15.789 | -8.758 | 24.031–24.703 | 15.473–16.117 |
| Settled PSS (MiB) | 24.398 | 15.617 | -8.781 | 23.891–24.559 | 15.363–15.977 |
| Idle file PSS (MiB) | 21.133 | 12.695 | -8.438 | 20.707–21.137 | 12.688–12.957 |
| Idle anonymous PSS (MiB) | 0.910 | 0.918 | +0.008 | 0.910–0.926 | 0.914–0.945 |
| Peak sample file PSS (MiB) | 22.852 | 13.996 | -8.855 | 22.391–22.883 | 13.820–14.270 |
| Peak sample anonymous PSS (MiB) | 1.695 | 1.793 | +0.098 | 1.641–1.820 | 1.652–1.848 |
| Idle CPU over 15 s (% of one core) | 0.022 | 0.025 | +0.003 | 0.020–0.029 | 0.022–0.039 |
| Idle cgroup memory (MiB) | 2.191 | 1.520 | -0.672 | 1.641–2.719 | 1.465–5.832 |
| Peak cgroup memory (MiB) | 5.480 | 6.117 | +0.637 | 5.250–8.207 | 5.137–9.934 |
| Scale and verify traffic (s) | 0.737 | 0.718 | -0.020 | 0.720–0.741 | 0.716–0.744 |
| Deploy (s) | 0.119 | 0.110 | -0.009 | 0.114–0.129 | 0.107–0.112 |
| Rollout (s) | 0.100 | 0.101 | +0.001 | 0.099–0.109 | 0.093–0.108 |
| Pod recovery (s) | 2.232 | 2.215 | -0.017 | 2.183–2.234 | 2.190–2.240 |

Base Service probe errors: 0/313.

Head Service probe errors: 0/309.

### follower

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 27.906 | 19.648 | -8.258 | 27.844–28.074 | 18.949–19.922 |
| Peak PSS (MiB) | 32.375 | 23.812 | -8.562 | 32.246–32.484 | 22.695–24.109 |
| Settled PSS (MiB) | 32.363 | 23.812 | -8.551 | 32.211–32.418 | 22.594–24.109 |
| Idle file PSS (MiB) | 24.547 | 16.297 | -8.250 | 24.535–24.668 | 15.676–16.504 |
| Idle anonymous PSS (MiB) | 3.359 | 3.352 | -0.008 | 3.309–3.406 | 3.273–3.418 |
| Peak sample file PSS (MiB) | 25.590 | 16.922 | -8.668 | 25.449–25.605 | 16.301–17.121 |
| Peak sample anonymous PSS (MiB) | 6.785 | 6.891 | +0.105 | 6.641–7.035 | 6.395–6.988 |
| Idle CPU over 15 s (% of one core) | 0.215 | 0.240 | +0.025 | 0.195–0.232 | 0.181–0.259 |
| Idle cgroup memory (MiB) | 23.504 | 21.816 | -1.688 | 21.258–23.906 | 20.238–39.742 |
| Peak cgroup memory (MiB) | 30.176 | 26.555 | -3.621 | 27.004–31.336 | 24.383–46.211 |
| Scale and verify traffic (s) | 0.783 | 0.786 | +0.003 | 0.773–1.387 | 0.778–1.368 |
| Pod LIST p50 (ms) | 1.779 | 1.679 | -0.101 | 1.615–2.902 | 1.518–1.817 |
| Pod LIST p99 (ms) | 4.752 | 4.202 | -0.550 | 3.519–5.886 | 2.420–4.857 |
| Service CPU per LIST over 3000 requests (µs) | 205.976 | 187.612 | -18.365 | 202.873–214.821 | 174.912–197.029 |
| Elapsed time for 3000 LISTs (ms) | 3267.597 | 3280.428 | +12.831 | 3142.265–3317.679 | 3134.044–3309.669 |
| Deploy (s) | 0.157 | 0.144 | -0.014 | 0.154–0.166 | 0.139–0.151 |
| Rollout (s) | 0.213 | 0.193 | -0.020 | 0.205–0.216 | 0.193–0.215 |
| Pod recovery (s) | 2.220 | 2.211 | -0.009 | 2.201–2.238 | 2.209–2.221 |

Base Service probe errors: 0/708.

Head Service probe errors: 0/724.

### single

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 31.836 | 23.109 | -8.727 | 31.832–31.863 | 22.754–23.191 |
| Peak PSS (MiB) | 36.090 | 26.879 | -9.211 | 36.020–36.227 | 26.734–27.109 |
| Settled PSS (MiB) | 35.922 | 26.754 | -9.168 | 35.832–36.102 | 26.555–26.887 |
| Idle file PSS (MiB) | 24.434 | 15.691 | -8.742 | 24.430–24.434 | 15.352–15.754 |
| Idle anonymous PSS (MiB) | 7.402 | 7.418 | +0.016 | 7.398–7.434 | 7.402–7.438 |
| Peak sample file PSS (MiB) | 25.934 | 16.879 | -9.055 | 25.930–25.934 | 16.648–17.004 |
| Peak sample anonymous PSS (MiB) | 10.156 | 10.086 | -0.070 | 10.090–10.293 | 10.000–10.105 |
| Startup to API ready (ms) | 246.307 | 245.426 | -0.881 | 239.537–251.564 | 245.132–245.672 |
| Startup to Node Ready (ms) | 280.440 | 281.880 | +1.440 | 272.638–286.037 | 280.324–282.714 |
| Idle CPU over 15 s (% of one core) | 0.052 | 0.059 | +0.007 | 0.042–0.085 | 0.029–0.094 |
| Idle cgroup memory (MiB) | 8.188 | 8.730 | +0.543 | 8.145–9.105 | 8.016–10.648 |
| Peak cgroup memory (MiB) | 15.691 | 17.109 | +1.418 | 15.227–16.547 | 14.648–18.758 |
| Scale and verify traffic (s) | 0.737 | 0.728 | -0.009 | 0.731–0.746 | 0.722–1.357 |
| Pod LIST p50 (ms) | 0.247 | 0.280 | +0.033 | 0.247–0.281 | 0.260–0.500 |
| Pod LIST p99 (ms) | 1.274 | 1.451 | +0.177 | 0.772–1.721 | 1.396–1.683 |
| Service CPU per LIST over 3000 requests (µs) | 52.937 | 41.631 | -11.306 | 50.609–54.766 | 38.286–42.745 |
| Elapsed time for 3000 LISTs (ms) | 415.948 | 381.771 | -34.178 | 408.712–439.028 | 354.667–388.391 |
| Deploy (s) | 0.140 | 0.138 | -0.002 | 0.134–0.141 | 0.127–0.155 |
| Rollout (s) | 0.118 | 0.112 | -0.007 | 0.114–0.132 | 0.109–0.117 |
| Pod recovery (s) | 2.208 | 2.217 | +0.009 | 2.197–2.217 | 2.202–2.239 |

Base Service probe errors: 0/503.

Head Service probe errors: 0/532.

### leader

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 34.531 | 26.004 | -8.527 | 34.309–34.773 | 25.770–26.887 |
| Peak PSS (MiB) | 38.484 | 30.320 | -8.164 | 38.457–39.031 | 30.188–31.277 |
| Settled PSS (MiB) | 38.426 | 30.168 | -8.258 | 38.410–38.910 | 30.117–31.148 |
| Idle file PSS (MiB) | 25.156 | 16.328 | -8.828 | 24.793–25.426 | 16.246–17.188 |
| Idle anonymous PSS (MiB) | 9.375 | 9.676 | +0.301 | 9.348–9.516 | 9.523–9.699 |
| Peak sample file PSS (MiB) | 26.078 | 17.402 | -8.676 | 25.723–26.363 | 17.398–18.312 |
| Peak sample anonymous PSS (MiB) | 12.668 | 12.918 | +0.250 | 12.379–12.762 | 12.789–12.965 |
| Idle CPU over 15 s (% of one core) | 0.531 | 0.242 | -0.289 | 0.236–0.562 | 0.160–0.256 |
| Idle cgroup memory (MiB) | 30.902 | 27.270 | -3.633 | 26.531–41.117 | 26.855–39.828 |
| Peak cgroup memory (MiB) | 37.059 | 33.281 | -3.777 | 32.562–47.574 | 32.754–46.469 |
| Scale and verify traffic (s) | 0.776 | 0.767 | -0.009 | 0.762–1.922 | 0.758–1.909 |
| Pod LIST p50 (ms) | 1.176 | 1.097 | -0.079 | 0.905–1.320 | 0.938–2.037 |
| Pod LIST p99 (ms) | 3.394 | 2.988 | -0.407 | 1.455–4.157 | 1.703–4.850 |
| Service CPU per LIST over 3000 requests (µs) | 202.278 | 161.740 | -40.538 | 195.526–212.172 | 157.966–184.191 |
| Elapsed time for 3000 LISTs (ms) | 2059.374 | 1873.457 | -185.917 | 2008.086–2067.950 | 1858.018–2195.479 |
| Deploy (s) | 0.181 | 0.172 | -0.009 | 0.173–0.190 | 0.162–0.200 |
| Rollout (s) | 0.207 | 0.213 | +0.006 | 0.205–0.209 | 0.187–0.216 |
| Pod recovery (s) | 2.223 | 2.196 | -0.027 | 2.185–2.228 | 2.186–2.219 |
| Leader failover (s) | 5.016 | 5.484 | +0.468 | 4.781–5.626 | 5.453–6.067 |

Base Service probe errors: 0/628.
Base Service probe errors during failover and rejoin: 4/325.

Head Service probe errors: 0/630.
Head Service probe errors during failover and rejoin: 6/382.

| Executable size (bytes) | Base | Head | Change |
|---|---:|---:|---:|
| File size | 39528144 | 41748736 | +2220592 |
