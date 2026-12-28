### microvm

Steady-state samples only. Rollout and surge qualification remain unmeasured.

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| P50 Pod Ready (ms) | 13656.353 | 13062.767 | -593.586 | 13583.548–13946.516 | 12470.175–13191.777 |
| P95 Pod Ready (ms) | 13656.353 | 13062.767 | -593.586 | 13583.548–13946.516 | 12470.175–13191.777 |
| Idle host CPU (% of one core) | 3.599 | 3.384 | -0.215 | 3.584–3.612 | 3.315–3.602 |
| VM count (VMs) | 1.000 | 1.000 | +0.000 | 1.000–1.000 | 1.000–1.000 |
| Boot asset size (MiB) | 105.525 | 97.230 | -8.295 | 105.525–105.525 | 97.230–97.230 |
| Idle incremental host working set (MiB) | 187.363 | 191.863 | +4.500 | 160.207–208.281 | 177.223–196.605 |
| Idle host agent PSS (MiB) | 25.043 | 27.441 | +2.398 | 23.168–28.523 | 24.816–28.531 |
| Idle host agent anonymous PSS (MiB) | 9.711 | 9.367 | -0.344 | 9.691–9.734 | 9.340–9.375 |
| Idle host agent file-backed PSS (MiB) | 15.309 | 18.102 | +2.793 | 13.477–18.812 | 15.449–19.156 |
| Idle host VMM PSS (MiB) | 203.297 | 189.492 | -13.805 | 203.281–204.336 | 186.715–189.551 |
| Idle guest litek8s PSS (MiB) | 14.927 | 10.646 | -4.281 | 14.731–15.153 | 10.599–10.677 |
| Idle guest litek8s anonymous PSS (MiB) | 1.742 | 1.469 | -0.273 | 1.730–1.746 | 1.469–1.473 |
| Idle guest litek8s file-backed PSS (MiB) | 13.181 | 9.173 | -4.008 | 12.989–13.423 | 9.130–9.208 |
| Loaded incremental host working set (MiB) | 180.219 | 192.445 | +12.227 | 171.613–202.461 | 169.164–198.961 |
| Loaded host agent PSS (MiB) | 20.496 | 24.586 | +4.090 | 19.984–26.988 | 24.137–25.500 |
| Loaded host agent anonymous PSS (MiB) | 9.719 | 9.383 | -0.336 | 9.719–9.773 | 9.379–9.383 |
| Loaded host agent file-backed PSS (MiB) | 10.777 | 15.203 | +4.426 | 10.211–17.270 | 14.758–16.117 |
| Loaded host VMM PSS (MiB) | 204.000 | 187.973 | -16.027 | 203.891–204.066 | 187.312–188.570 |
| Loaded guest litek8s PSS (MiB) | 15.665 | 10.903 | -4.762 | 15.622–15.739 | 10.849–10.950 |
| Loaded guest litek8s anonymous PSS (MiB) | 1.750 | 1.469 | -0.281 | 1.742–1.754 | 1.469–1.473 |
| Loaded guest litek8s file-backed PSS (MiB) | 13.915 | 9.435 | -4.480 | 13.868–13.997 | 9.376–9.481 |

| Executable size | Base | Head | Change |
|---|---:|---:|---:|
| File size (MiB) | 62.418 | 54.135 | -8.283 |
