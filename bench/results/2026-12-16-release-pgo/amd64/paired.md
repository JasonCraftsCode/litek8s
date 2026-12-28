### shim

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| 1 shim total PSS (KiB) | 640.000 | 588.000 | -52.000 | 636.000–652.000 | 572.000–636.000 |
| 1 shim total file-backed PSS (KiB) | 548.000 | 500.000 | -48.000 | 544.000–556.000 | 484.000–548.000 |
| 1 shim total anonymous PSS (KiB) | 92.000 | 88.000 | -4.000 | 92.000–96.000 | 88.000–88.000 |
| 1 shim total shared-memory PSS (KiB) | 0.000 | 0.000 | +0.000 | 0.000–0.000 | 0.000–0.000 |
| 8 shims total PSS (KiB) | 1347.000 | 1236.000 | -111.000 | 1328.000–1354.000 | 1183.000–1257.000 |
| 8 shims total file-backed PSS (KiB) | 591.000 | 544.000 | -47.000 | 576.000–594.000 | 495.000–561.000 |
| 8 shims total anonymous PSS (KiB) | 756.000 | 692.000 | -64.000 | 752.000–760.000 | 688.000–696.000 |
| 8 shims total shared-memory PSS (KiB) | 0.000 | 0.000 | +0.000 | 0.000–0.000 | 0.000–0.000 |
| Mean PSS per shim at eight shims (KiB) | 168.375 | 154.500 | -13.875 | 166.000–169.250 | 147.875–157.125 |

### worker

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 28.348 | 20.797 | -7.551 | 27.453–28.594 | 20.672–20.801 |
| Peak PSS (MiB) | 32.516 | 22.598 | -9.918 | 31.766–32.918 | 22.516–22.730 |
| Settled PSS (MiB) | 32.516 | 22.504 | -10.012 | 31.746–32.918 | 22.434–22.594 |
| Idle file PSS (MiB) | 25.949 | 18.789 | -7.160 | 25.051–26.191 | 18.664–18.797 |
| Idle anonymous PSS (MiB) | 2.402 | 2.008 | -0.395 | 2.398–2.402 | 2.000–2.012 |
| Peak sample file PSS (MiB) | 29.500 | 19.934 | -9.566 | 28.727–29.941 | 19.852–20.004 |
| Peak sample anonymous PSS (MiB) | 3.016 | 2.664 | -0.352 | 2.977–3.039 | 2.664–2.727 |
| Idle CPU over 15 s (% of one core) | 0.029 | 0.024 | -0.005 | 0.027–0.033 | 0.016–0.025 |
| Idle cgroup memory (MiB) | 9.836 | 2.750 | -7.086 | 2.812–24.457 | 2.598–3.805 |
| Peak cgroup memory (MiB) | 17.918 | 6.570 | -11.348 | 5.844–27.574 | 5.879–7.031 |
| Scale and verify traffic (s) | 1.344 | 1.357 | +0.013 | 1.333–1.354 | 1.333–1.381 |
| Deploy (s) | 0.459 | 0.469 | +0.011 | 0.431–0.511 | 0.456–0.484 |
| Rollout (s) | 0.498 | 0.472 | -0.026 | 0.481–0.546 | 0.454–0.506 |
| Pod recovery (s) | 2.579 | 2.558 | -0.020 | 2.574–2.582 | 2.545–2.579 |

Base Service probe errors: 0/385.

Head Service probe errors: 0/382.

### follower

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 42.043 | 28.332 | -13.711 | 41.852–42.074 | 28.133–28.336 |
| Peak PSS (MiB) | 47.055 | 32.469 | -14.586 | 47.039–47.359 | 32.344–33.531 |
| Settled PSS (MiB) | 47.055 | 32.379 | -14.676 | 47.031–47.359 | 32.344–33.531 |
| Idle file PSS (MiB) | 37.031 | 23.879 | -13.152 | 36.926–37.223 | 23.852–23.918 |
| Idle anonymous PSS (MiB) | 4.852 | 4.418 | -0.434 | 4.820–5.117 | 4.281–4.453 |
| Peak sample file PSS (MiB) | 39.461 | 24.980 | -14.480 | 39.188–39.527 | 24.930–26.094 |
| Peak sample anonymous PSS (MiB) | 7.852 | 7.438 | -0.414 | 7.527–7.898 | 7.414–7.488 |
| Idle CPU over 15 s (% of one core) | 0.365 | 0.322 | -0.043 | 0.362–0.390 | 0.286–0.324 |
| Idle cgroup memory (MiB) | 23.590 | 22.293 | -1.297 | 22.281–26.441 | 22.238–26.094 |
| Peak cgroup memory (MiB) | 28.613 | 29.539 | +0.926 | 27.312–33.551 | 28.641–31.449 |
| Scale and verify traffic (s) | 1.595 | 1.468 | -0.127 | 1.564–2.355 | 1.423–1.554 |
| Pod LIST p50 (ms) | 3.396 | 3.014 | -0.382 | 3.395–3.491 | 3.004–3.075 |
| Pod LIST p99 (ms) | 5.689 | 4.794 | -0.896 | 5.039–6.052 | 4.712–6.169 |
| Deploy (s) | 0.746 | 0.665 | -0.082 | 0.683–0.797 | 0.635–0.803 |
| Rollout (s) | 1.087 | 0.971 | -0.116 | 1.042–1.204 | 0.968–1.155 |
| Pod recovery (s) | 2.473 | 2.494 | +0.020 | 2.471–2.531 | 2.473–2.510 |

Base Service probe errors: 0/631.

Head Service probe errors: 0/618.

### single

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 39.883 | 31.414 | -8.469 | 39.496–40.871 | 31.188–31.535 |
| Peak PSS (MiB) | 45.797 | 35.926 | -9.871 | 43.305–47.242 | 35.613–35.957 |
| Settled PSS (MiB) | 45.625 | 35.695 | -9.930 | 43.211–47.141 | 35.367–35.758 |
| Idle file PSS (MiB) | 30.965 | 22.855 | -8.109 | 30.523–31.883 | 22.520–22.977 |
| Idle anonymous PSS (MiB) | 8.973 | 8.559 | -0.414 | 8.918–8.988 | 8.559–8.668 |
| Peak sample file PSS (MiB) | 34.320 | 24.781 | -9.539 | 31.785–35.680 | 24.348–24.914 |
| Peak sample anonymous PSS (MiB) | 11.520 | 11.176 | -0.344 | 11.477–11.562 | 11.012–11.266 |
| Startup to API ready (ms) | 583.687 | 505.939 | -77.748 | 541.733–612.904 | 504.313–570.999 |
| Startup to Node Ready (ms) | 730.662 | 651.117 | -79.545 | 689.206–783.291 | 649.587–717.530 |
| Idle CPU over 15 s (% of one core) | 0.091 | 0.100 | +0.008 | 0.087–0.104 | 0.086–0.101 |
| Idle cgroup memory (MiB) | 22.801 | 9.969 | -12.832 | 10.277–26.539 | 9.305–14.844 |
| Peak cgroup memory (MiB) | 29.633 | 16.754 | -12.879 | 17.020–40.613 | 16.246–21.609 |
| Scale and verify traffic (s) | 1.443 | 1.439 | -0.004 | 1.425–1.449 | 1.431–1.465 |
| Pod LIST p50 (ms) | 0.760 | 0.735 | -0.025 | 0.758–0.831 | 0.710–0.751 |
| Pod LIST p99 (ms) | 1.631 | 1.742 | +0.111 | 1.602–2.329 | 1.640–1.744 |
| Deploy (s) | 0.553 | 0.530 | -0.023 | 0.531–0.607 | 0.522–0.545 |
| Rollout (s) | 0.598 | 0.564 | -0.035 | 0.541–0.611 | 0.563–0.567 |
| Pod recovery (s) | 2.622 | 2.645 | +0.023 | 2.620–2.625 | 2.621–2.681 |

Base Service probe errors: 0/538.

Head Service probe errors: 0/538.

### leader

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 48.031 | 35.527 | -12.504 | 47.945–48.043 | 34.969–35.637 |
| Peak PSS (MiB) | 53.840 | 40.254 | -13.586 | 53.312–53.945 | 39.641–40.926 |
| Settled PSS (MiB) | 53.801 | 40.254 | -13.547 | 53.262–53.816 | 39.586–40.926 |
| Idle file PSS (MiB) | 36.961 | 24.762 | -12.199 | 36.855–37.078 | 24.297–24.938 |
| Idle anonymous PSS (MiB) | 11.082 | 10.699 | -0.383 | 10.953–11.090 | 10.672–10.766 |
| Peak sample file PSS (MiB) | 39.559 | 26.648 | -12.910 | 39.453–39.711 | 26.219–26.938 |
| Peak sample anonymous PSS (MiB) | 14.129 | 13.605 | -0.523 | 13.859–14.387 | 13.422–13.988 |
| Idle CPU over 15 s (% of one core) | 0.532 | 0.481 | -0.051 | 0.529–0.533 | 0.434–0.495 |
| Idle cgroup memory (MiB) | 29.355 | 28.418 | -0.938 | 28.266–30.438 | 27.902–34.164 |
| Peak cgroup memory (MiB) | 38.547 | 34.676 | -3.871 | 33.863–38.832 | 33.277–40.789 |
| Scale and verify traffic (s) | 2.339 | 1.535 | -0.803 | 1.565–2.394 | 1.532–1.538 |
| Pod LIST p50 (ms) | 2.412 | 2.139 | -0.273 | 2.355–2.427 | 2.135–2.244 |
| Pod LIST p99 (ms) | 4.286 | 3.775 | -0.511 | 3.602–5.055 | 3.263–4.065 |
| Deploy (s) | 0.820 | 0.739 | -0.082 | 0.728–0.824 | 0.735–0.823 |
| Rollout (s) | 1.090 | 1.089 | -0.001 | 1.038–1.283 | 0.958–1.145 |
| Pod recovery (s) | 2.534 | 2.516 | -0.017 | 2.509–2.546 | 2.502–2.516 |
| Leader failover (s) | 4.889 | 4.840 | -0.050 | 4.865–5.049 | 4.788–5.259 |

Base Service probe errors: 0/638.
Base Service probe errors during failover and rejoin: 0/301.

Head Service probe errors: 0/598.
Head Service probe errors during failover and rejoin: 6/411.

| Executable size (bytes) | Base | Head | Change |
|---|---:|---:|---:|
| File size | 65450224 | 56764728 | -8685496 |
