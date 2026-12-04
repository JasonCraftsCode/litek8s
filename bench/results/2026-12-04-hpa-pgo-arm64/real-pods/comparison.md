
### shim

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| 1 shim total PSS (KiB) | 1368.000 | 1072.000 | -296.000 | 1368.000–1368.000 | 1072.000–1072.000 |
| 1 shim total file-backed PSS (KiB) | 1280.000 | 960.000 | -320.000 | 1280.000–1280.000 | 960.000–960.000 |
| 1 shim total anonymous PSS (KiB) | 88.000 | 112.000 | +24.000 | 88.000–88.000 | 112.000–112.000 |
| 8 shims total PSS (KiB) | 2972.000 | 2604.000 | -368.000 | 2968.000–2976.000 | 2604.000–2608.000 |
| 8 shims total file-backed PSS (KiB) | 2272.000 | 1704.000 | -568.000 | 2272.000–2272.000 | 1704.000–1704.000 |
| 8 shims total anonymous PSS (KiB) | 700.000 | 900.000 | +200.000 | 696.000–704.000 | 900.000–904.000 |
| Mean PSS per shim at eight shims (KiB) | 371.500 | 325.500 | -46.000 | 371.000–372.000 | 325.500–326.000 |

### worker

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 17.762 | 15.207 | -2.555 | 17.750–17.898 | 15.082–15.215 |
| Peak PSS (MiB) | 19.048 | 15.857 | -3.190 | 19.044–19.106 | 15.846–15.904 |
| Settled PSS (MiB) | 19.048 | 15.857 | -3.190 | 19.044–19.106 | 15.846–15.900 |
| Idle file PSS (MiB) | 17.191 | 14.449 | -2.742 | 17.191–17.316 | 14.324–14.449 |
| Idle anonymous PSS (MiB) | 0.570 | 0.758 | +0.188 | 0.559–0.582 | 0.758–0.766 |
| Peak sample file PSS (MiB) | 18.149 | 14.334 | -3.815 | 18.149–18.149 | 14.209–14.396 |
| Peak sample anonymous PSS (MiB) | 0.898 | 1.570 | +0.672 | 0.895–0.957 | 1.449–1.648 |
| Idle CPU over 15 s (% of one core) | 0.015 | 0.012 | -0.003 | 0.011–0.016 | 0.011–0.015 |
| Idle cgroup memory (MiB) | 0.934 | 1.117 | +0.184 | 0.910–0.934 | 1.113–1.125 |
| Peak cgroup memory (MiB) | 3.879 | 5.031 | +1.152 | 3.742–4.070 | 4.898–5.191 |
| Scale and verify traffic (s) | 0.724 | 0.735 | +0.012 | 0.724–0.739 | 0.724–0.738 |
| Deploy (s) | 0.114 | 0.126 | +0.013 | 0.091–0.121 | 0.099–0.132 |
| Rollout (s) | 0.088 | 0.119 | +0.030 | 0.085–0.117 | 0.112–0.137 |
| Pod recovery (s) | 1.193 | 2.184 | +0.991 | 1.192–1.208 | 2.180–2.200 |

Base Service probe errors: 0/240.

Head Service probe errors: 0/299.

### follower

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 25.281 | 22.508 | -2.773 | 25.270–25.281 | 22.422–22.555 |
| Peak PSS (MiB) | 26.341 | 25.436 | -0.905 | 26.317–26.449 | 25.018–25.506 |
| Settled PSS (MiB) | 26.341 | 25.436 | -0.905 | 26.317–26.372 | 25.018–25.506 |
| Idle file PSS (MiB) | 23.250 | 19.191 | -4.059 | 23.250–23.250 | 19.191–19.191 |
| Idle anonymous PSS (MiB) | 2.031 | 3.316 | +1.285 | 2.020–2.031 | 3.230–3.363 |
| Peak sample file PSS (MiB) | 22.458 | 19.170 | -3.288 | 22.458–22.875 | 19.107–19.170 |
| Peak sample anonymous PSS (MiB) | 3.859 | 6.266 | +2.406 | 3.574–3.883 | 5.910–6.336 |
| Idle CPU over 15 s (% of one core) | 0.177 | 0.207 | +0.030 | 0.167–0.230 | 0.171–0.209 |
| Idle cgroup memory (MiB) | 19.117 | 20.430 | +1.312 | 19.102–19.145 | 20.371–20.477 |
| Peak cgroup memory (MiB) | 23.645 | 26.301 | +2.656 | 23.320–23.703 | 26.148–26.355 |
| Scale and verify traffic (s) | 1.316 | 1.385 | +0.070 | 0.706–1.325 | 0.793–1.982 |
| Pod LIST p50 (ms) | 1.351 | 2.465 | +1.114 | 1.178–1.652 | 2.385–2.614 |
| Pod LIST p99 (ms) | 2.126 | 3.393 | +1.267 | 1.939–2.399 | 2.670–10.048 |
| Deploy (s) | 0.135 | 0.165 | +0.031 | 0.121–0.135 | 0.159–0.176 |
| Rollout (s) | 0.189 | 0.241 | +0.052 | 0.158–0.197 | 0.234–0.270 |
| Pod recovery (s) | 1.208 | 2.216 | +1.007 | 1.201–1.209 | 2.209–2.219 |

Base Service probe errors: 0/444.

Head Service probe errors: 0/538.

### single

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 28.008 | 25.047 | -2.961 | 27.961–28.012 | 25.031–25.078 |
| Peak PSS (MiB) | 28.969 | 27.661 | -1.308 | 28.914–29.072 | 27.595–27.694 |
| Settled PSS (MiB) | 28.969 | 27.503 | -1.466 | 28.914–29.070 | 27.401–27.694 |
| Idle file PSS (MiB) | 22.316 | 17.512 | -4.805 | 22.316–22.316 | 17.449–17.512 |
| Idle anonymous PSS (MiB) | 5.691 | 7.566 | +1.875 | 5.645–5.695 | 7.535–7.582 |
| Peak sample file PSS (MiB) | 21.504 | 17.595 | -3.909 | 21.504–21.545 | 17.532–17.655 |
| Peak sample anonymous PSS (MiB) | 7.465 | 10.039 | +2.574 | 7.410–7.527 | 10.000–10.129 |
| Startup to API ready (ms) | 81.359 | 242.875 | +161.516 | 76.293–252.975 | 241.217–245.681 |
| Startup to Node Ready (ms) | 119.424 | 278.917 | +159.493 | 115.824–289.855 | 274.874–283.620 |
| Idle CPU over 15 s (% of one core) | 0.036 | 0.037 | +0.001 | 0.033–0.047 | 0.036–0.042 |
| Idle cgroup memory (MiB) | 6.242 | 8.156 | +1.914 | 6.184–6.246 | 8.121–8.168 |
| Peak cgroup memory (MiB) | 12.191 | 15.574 | +3.383 | 12.062–12.191 | 15.375–15.586 |
| Scale and verify traffic (s) | 0.730 | 0.759 | +0.030 | 0.726–1.908 | 0.738–1.883 |
| Pod LIST p50 (ms) | 0.455 | 0.423 | -0.032 | 0.259–0.458 | 0.417–0.490 |
| Pod LIST p99 (ms) | 0.771 | 0.733 | -0.038 | 0.620–0.843 | 0.540–0.808 |
| Deploy (s) | 0.116 | 0.107 | -0.009 | 0.108–0.119 | 0.100–0.127 |
| Rollout (s) | 0.095 | 0.136 | +0.040 | 0.083–0.104 | 0.105–0.140 |
| Pod recovery (s) | 1.206 | 2.193 | +0.987 | 1.199–1.217 | 2.182–2.198 |

Base Service probe errors: 0/415.

Head Service probe errors: 0/474.

### leader

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 30.863 | 31.180 | +0.316 | 30.820–30.910 | 31.094–31.289 |
| Peak PSS (MiB) | 32.251 | 34.248 | +1.997 | 31.966–32.286 | 33.904–34.451 |
| Settled PSS (MiB) | 32.251 | 34.201 | +1.950 | 31.966–32.286 | 33.869–34.404 |
| Idle file PSS (MiB) | 23.938 | 21.629 | -2.309 | 23.938–23.938 | 21.629–21.691 |
| Idle anonymous PSS (MiB) | 6.926 | 9.551 | +2.625 | 6.883–6.973 | 9.402–9.660 |
| Peak sample file PSS (MiB) | 23.271 | 21.514 | -1.757 | 23.083–23.271 | 21.514–21.701 |
| Peak sample anonymous PSS (MiB) | 8.980 | 12.734 | +3.754 | 8.883–9.016 | 12.391–12.750 |
| Idle CPU over 15 s (% of one core) | 0.235 | 0.216 | -0.019 | 0.228–0.286 | 0.211–0.232 |
| Idle cgroup memory (MiB) | 24.070 | 26.734 | +2.664 | 23.992–24.113 | 26.555–26.836 |
| Peak cgroup memory (MiB) | 28.613 | 32.957 | +4.344 | 28.359–28.715 | 32.320–33.043 |
| Scale and verify traffic (s) | 0.714 | 0.772 | +0.058 | 0.708–0.723 | 0.751–0.783 |
| Pod LIST p50 (ms) | 0.852 | 1.174 | +0.322 | 0.850–0.859 | 1.138–1.568 |
| Pod LIST p99 (ms) | 1.687 | 1.883 | +0.196 | 1.639–1.865 | 1.651–2.688 |
| Deploy (s) | 0.121 | 0.145 | +0.024 | 0.110–0.146 | 0.136–0.157 |
| Rollout (s) | 0.168 | 0.220 | +0.052 | 0.166–0.170 | 0.188–0.229 |
| Pod recovery (s) | 1.205 | 2.187 | +0.982 | 1.167–1.214 | 2.160–2.223 |
| Leader failover (s) | 5.043 | 5.051 | +0.008 | 5.017–5.880 | 4.874–5.831 |

Base Service probe errors: 0/412.
Base Service probe errors during failover and rejoin: 3/366.

Head Service probe errors: 0/490.
Head Service probe errors during failover and rejoin: 4/385.

| Executable size (bytes) | Base | Head | Change |
|---|---:|---:|---:|
| File size | 38487392 | 46621632 | +8134240 |
