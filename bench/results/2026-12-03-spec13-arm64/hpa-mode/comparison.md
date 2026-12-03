
### single

| Median of three runs | HPA disabled | HPA builtin | Change | HPA disabled min–max | HPA builtin min–max |
|---|---:|---:|---:|---:|---:|
| Idle PSS (MiB) | 24.781 | 24.840 | +0.059 | 24.730–24.898 | 24.734–25.027 |
| Peak PSS (MiB) | 27.833 | 27.716 | -0.117 | 27.540–28.196 | 27.509–28.099 |
| Settled PSS (MiB) | 27.617 | 27.586 | -0.031 | 27.414–28.156 | 27.316–27.832 |
| Idle file PSS (MiB) | 17.262 | 17.324 | +0.062 | 17.262–17.387 | 17.262–17.387 |
| Idle anonymous PSS (MiB) | 7.512 | 7.516 | +0.004 | 7.469–7.520 | 7.473–7.641 |
| Peak sample file PSS (MiB) | 17.720 | 17.657 | -0.062 | 17.470–17.845 | 17.407–17.845 |
| Peak sample anonymous PSS (MiB) | 10.113 | 10.102 | -0.012 | 10.070–10.352 | 10.059–10.254 |
| Startup to API ready (ms) | 245.103 | 244.219 | -0.884 | 244.049–246.327 | 242.728–244.245 |
| Startup to Node Ready (ms) | 281.366 | 280.448 | -0.918 | 278.341–285.383 | 278.861–282.595 |
| Idle CPU over 15 s (% of one core) | 0.030 | 0.035 | +0.005 | 0.028–0.040 | 0.031–0.039 |
| Idle cgroup memory (MiB) | 8.105 | 8.098 | -0.008 | 8.055–8.105 | 8.055–8.234 |
| Peak cgroup memory (MiB) | 16.145 | 15.773 | -0.371 | 15.398–16.191 | 15.703–15.785 |
| Scale and verify traffic (s) | 0.745 | 0.723 | -0.022 | 0.720–0.745 | 0.722–0.727 |
| Pod LIST p50 (ms) | 0.351 | 0.382 | +0.031 | 0.347–0.415 | 0.377–0.407 |
| Pod LIST p99 (ms) | 0.790 | 0.810 | +0.020 | 0.512–0.962 | 0.544–0.917 |
| Deploy (s) | 0.101 | 0.094 | -0.007 | 0.096–0.111 | 0.092–0.120 |
| Rollout (s) | 0.132 | 0.104 | -0.028 | 0.111–0.134 | 0.098–0.110 |
| Pod recovery (s) | 2.195 | 2.187 | -0.008 | 2.194–2.208 | 2.177–2.187 |

HPA disabled Service probe errors: 0/454.

HPA builtin Service probe errors: 0/452.

| Executable size (bytes) | HPA disabled | HPA builtin | Change |
|---|---:|---:|---:|
| File size | 44655416 | 44655416 | +0 |
