45 samples over 0.7 h

| series | first | last | min | max | slope/h (2nd half) |
|---|---:|---:|---:|---:|---:|
| API delete mean ms | 0.30 | 0.31 | 0.14 | 1.17 | -0.295 |
| API get mean ms | 0.24 | 0.22 | 0.07 | 0.34 | +0.427 |
| API list mean ms | 0.07 | 0.06 | 0.05 | 0.14 | -0.008 |
| API patch mean ms | 0.48 | 0.69 | 0.30 | 0.69 | +1.412 |
| GET /api/v1/namespaces/soak/configmaps ms | 0.28 | 0.15 | 0.13 | 0.47 | +0.032 |
| GET /api/v1/namespaces/soak/pods ms | 0.37 | 0.19 | 0.17 | 0.66 | +0.044 |
| GET /api/v1/nodes ms | 0.35 | 0.24 | 0.21 | 0.45 | +0.072 |
| GET /apis/apps/v1/namespaces/soak/deployments/web ms | 0.38 | 0.20 | 0.17 | 0.63 | +0.033 |
| container restarts | 0.00 | 1.00 | 0.00 | 3.00 | -4.209 |
| litek8s_agent_connections | 3.00 | 3.00 | 2.00 | 3.00 | +0.177 |
| litek8s_agent_streams | 0.00 | 0.00 | 0.00 | 0.00 | +0.000 |
| litek8s_apiserver_watches | 0.00 | 0.00 | 0.00 | 1.00 | -0.177 |
| litek8s_process_resident_MiB | 39.00 | 56.98 | 39.00 | 56.98 | +18.784 |
| litek8s_store_compactions_total | 0.00 | 0.00 | 0.00 | 0.00 | +0.000 |
| litek8s_store_feed_receivers | 8.00 | 8.00 | 6.00 | 8.00 | +0.177 |
| litek8s_store_history_MiB | 0.84 | 10.13 | 0.84 | 10.13 | +10.681 |
| litek8s_store_objects | 212.00 | 1128.00 | 212.00 | 1128.00 | +1308.621 |
| litek8s_store_wal_MiB | 0.77 | 11.32 | 0.77 | 11.32 | +16.120 |
| litek8s_store_wal_records | 357.00 | 4348.00 | 357.00 | 4348.00 | +5903.941 |
| lk1 MemAvailable MiB | 702.74 | 695.44 | 665.64 | 716.48 | -60.921 |
| lk1 apiserver CPU % | 0.18 | 0.38 | 0.15 | 1.05 | -0.132 |
| lk1 apiserver PSS MiB | 37.44 | 55.42 | 37.44 | 55.42 | +18.966 |
| lk1 apiserver count | 1.00 | 1.00 | 1.00 | 1.00 | +0.000 |
| lk1 apiserver fds | 24.00 | 26.00 | 24.00 | 27.00 | +0.237 |
| lk1 apiserver threads | 6.00 | 5.00 | 5.00 | 6.00 | +0.000 |
| lk1 crun-shim CPU % | 0.00 | 0.00 | 0.00 | 0.02 | -0.036 |
| lk1 crun-shim PSS MiB | 1.94 | 1.94 | 1.94 | 2.29 | -0.606 |
| lk1 crun-shim count | 4.00 | 4.00 | 4.00 | 6.00 | -3.320 |
| lk1 crun-shim fds | 32.00 | 32.00 | 32.00 | 48.00 | -26.559 |
| lk1 crun-shim threads | 4.00 | 4.00 | 4.00 | 6.00 | -3.320 |
| lk2 MemAvailable MiB | 708.38 | 724.81 | 698.90 | 747.59 | -52.451 |
| lk2 agent CPU % | 0.03 | 0.08 | 0.02 | 0.28 | +0.204 |
| lk2 agent PSS MiB | 21.52 | 20.77 | 19.21 | 22.08 | +2.240 |
| lk2 agent count | 1.00 | 1.00 | 1.00 | 1.00 | +0.000 |
| lk2 agent fds | 16.00 | 17.00 | 13.00 | 17.00 | +7.197 |
| lk2 agent threads | 7.00 | 4.00 | 4.00 | 7.00 | +0.000 |
| lk2 crun-shim CPU % | 0.00 | 0.00 | 0.00 | 0.03 | +0.003 |
| lk2 crun-shim PSS MiB | 1.94 | 2.11 | 1.03 | 2.11 | +1.323 |
| lk2 crun-shim count | 4.00 | 5.00 | 1.00 | 5.00 | +7.197 |
| lk2 crun-shim fds | 32.00 | 40.00 | 8.00 | 40.00 | +57.573 |
| lk2 crun-shim threads | 4.00 | 5.00 | 1.00 | 5.00 | +7.197 |
| lk3 MemAvailable MiB | 701.08 | 732.68 | 700.51 | 739.12 | +18.607 |
| lk3 agent CPU % | 0.02 | 0.07 | 0.02 | 0.28 | +0.016 |
| lk3 agent PSS MiB | 22.10 | 19.85 | 19.85 | 23.75 | -0.132 |
| lk3 agent count | 1.00 | 1.00 | 1.00 | 1.00 | +0.000 |
| lk3 agent fds | 16.00 | 16.00 | 16.00 | 17.00 | -0.270 |
| lk3 agent threads | 7.00 | 4.00 | 4.00 | 7.00 | +0.000 |
| lk3 crun-shim CPU % | 0.00 | 0.02 | 0.00 | 0.02 | +0.017 |
| lk3 crun-shim PSS MiB | 1.93 | 1.91 | 1.91 | 2.12 | -0.061 |
| lk3 crun-shim count | 4.00 | 4.00 | 4.00 | 5.00 | -0.270 |
| lk3 crun-shim fds | 32.00 | 32.00 | 32.00 | 40.00 | -2.160 |
| lk3 crun-shim threads | 4.00 | 4.00 | 4.00 | 5.00 | -0.270 |
| pods (all namespaces) | 12.00 | 15.00 | 12.00 | 16.00 | -0.177 |
| prober success % | 50.00 | 100.00 | 50.00 | 100.00 | +0.000 |

prober: 2144 ok, 8 failed (0.372 %) in 2 sample(s) with failures
