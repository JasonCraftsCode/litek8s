### microvm-shared

| Median of three runs | Base | Head | Change | Base min–max | Head min–max |
|---|---:|---:|---:|---:|---:|
| P50 Pod Ready (ms) | 13471.177 | 12294.168 | -1177.009 | 13208.433–13582.604 | 11929.477–12417.438 |
| P95 Pod Ready (ms) | 13471.177 | 12294.168 | -1177.009 | 13208.433–13582.604 | 11929.477–12417.438 |
| Idle host CPU (% of one core) | 4.271 | 4.268 | -0.002 | 4.132–4.495 | 4.057–4.290 |
| VM count (VMs) | 1.000 | 1.000 | +0.000 | 1.000–1.000 | 1.000–1.000 |
| Boot asset size (MiB) | 105.525 | 97.230 | -8.295 | 105.525–105.525 | 97.230–97.230 |
| Idle incremental host working set (MiB) | 191.285 | 189.102 | -2.184 | 172.480–210.852 | 176.496–202.512 |
| Idle host agent PSS (MiB) | 26.070 | 27.176 | +1.105 | 23.863–27.227 | 26.258–27.383 |
| Idle host agent anonymous PSS (MiB) | 9.715 | 9.305 | -0.410 | 9.664–9.723 | 9.242–9.336 |
| Idle host agent file-backed PSS (MiB) | 16.406 | 17.871 | +1.465 | 14.141–17.512 | 17.016–18.047 |
| Idle host VMM PSS (MiB) | 204.770 | 191.102 | -13.668 | 204.602–205.027 | 190.539–191.246 |
| Idle guest litek8s PSS (MiB) | 15.142 | 11.685 | -3.457 | 15.087–15.356 | 11.571–11.724 |
| Idle guest litek8s anonymous PSS (MiB) | 1.746 | 1.473 | -0.273 | 1.734–1.746 | 1.473–1.473 |
| Idle guest litek8s file-backed PSS (MiB) | 13.396 | 10.212 | -3.184 | 13.353–13.610 | 10.099–10.251 |
| Loaded incremental host working set (MiB) | 191.629 | 193.562 | +1.934 | 180.715–211.625 | 175.902–203.934 |
| Loaded host agent PSS (MiB) | 25.852 | 25.977 | +0.125 | 24.727–27.633 | 21.754–26.246 |
| Loaded host agent anonymous PSS (MiB) | 9.723 | 9.312 | -0.410 | 9.664–9.754 | 9.258–9.352 |
| Loaded host agent file-backed PSS (MiB) | 16.098 | 16.719 | +0.621 | 15.062–17.910 | 12.441–16.895 |
| Loaded host VMM PSS (MiB) | 205.219 | 188.703 | -16.516 | 204.996–205.352 | 188.203–191.488 |
| Loaded guest litek8s PSS (MiB) | 15.938 | 11.888 | -4.051 | 15.790–16.060 | 11.821–12.087 |
| Loaded guest litek8s anonymous PSS (MiB) | 1.754 | 1.473 | -0.281 | 1.746–1.754 | 1.473–1.473 |
| Loaded guest litek8s file-backed PSS (MiB) | 14.185 | 10.415 | -3.770 | 14.044–14.306 | 10.349–10.614 |
| Rollout time (ms) | 13196.005 | 12827.103 | -368.901 | 12952.375–13624.719 | 12651.718–12827.622 |
| Rollout p50 replacement Pod Ready (ms) | 3487.915 | 3176.177 | -311.738 | 3487.549–3515.269 | 3160.935–3251.916 |
| Rollout p95 replacement Pod Ready (ms) | 3487.915 | 3176.177 | -311.738 | 3487.549–3515.269 | 3160.935–3251.916 |
| Rollout peak active Pods (Pods) | 2.000 | 2.000 | +0.000 | 2.000–2.000 | 2.000–2.000 |
| Rollout peak VM count (VMs) | 1.000 | 1.000 | +0.000 | 1.000–1.000 | 1.000–1.000 |
| Rollout peak host working set above empty baseline (MiB) | 193.688 | 206.871 | +13.184 | 186.699–216.223 | 187.922–212.723 |
| Rollout peak host working set above steady state (MiB) | 13.168 | 12.016 | -1.152 | 10.750–20.320 | 11.676–13.309 |
| Rollout host CPU (% of one core) | 25.662 | 24.698 | -0.963 | 25.223–26.659 | 24.286–24.725 |
| Rollout host CPU above idle (percentage points of one core) | 21.167 | 20.436 | -0.731 | 21.091–22.389 | 20.018–20.641 |
| Rollout peak VMM working set above empty baseline (MiB) | 212.059 | 197.066 | -14.992 | 211.730–212.281 | 195.391–197.645 |
| Rollout peak VMM working set above steady state (MiB) | 4.387 | 5.402 | +1.016 | 3.176–4.660 | 4.941–5.973 |
| Rollout VMM CPU (% of one core) | 19.759 | 19.364 | -0.395 | 19.552–20.225 | 18.995–19.367 |

Base rollout Service traffic ran 166 requests with 166 successes, including 48 successes during a Ready surge, and 0 errors.

Head rollout Service traffic ran 161 requests with 161 successes, including 48 successes during a Ready surge, and 0 errors.

| Executable size | Base | Head | Change |
|---|---:|---:|---:|
| File size (MiB) | 62.418 | 54.135 | -8.283 |
