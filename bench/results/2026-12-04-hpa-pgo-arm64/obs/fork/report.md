Observability on k3s vs built into litek8s, measured window 60 min after a warm-up, same workload (bench/obs/workload.yaml).

### Memory, PSS MiB (end of the window)

| | k3s minimal + kube-prometheus-stack + Loki + Alloy | litek8s (built in) |
|---|---|---|
| Orchestrator, workload only (no observability) | 0 | 34 |
| Orchestrator, with observability | 0 | 28 |
| Observability stack's pods | 0 | 0 |
| **Observability's cost** (orchestrator growth + its pods) | **0** | **-6** |
| Guest memory used (MemTotal − MemAvailable), before → after | 0 → 0 | 275 → 272 |

### CPU, % of one vCPU (average over the window)

| | k3s minimal + kube-prometheus-stack + Loki + Alloy | litek8s (built in) |
|---|---|---|
| Control plane, workload only | 0.00 | 0.02 |
| Control plane, with observability | 0.00 | 0.08 |
| Observability stack's pods | 0.00 | 0.00 |
| Runtime (containerd/shims, crun shims) | 0.00 | 0.08 |
| **Observability's cost** | **0.00** | **0.09** |
| Whole guest busy, % of all vCPUs | - | 1.39 |

### Disk

| | k3s minimal + kube-prometheus-stack + Loki + Alloy | litek8s (built in) |
|---|---|---|
| Installed (images, binaries) | - | -44.0 KiB |
| Series | - | 386 |
| Samples ingested / s | - | 38.6 |
| Metric store growth over the window (all files) | 0 B | -68.0 KiB |
| … compressed samples only (Prometheus: chunks_head; litek8s: blocks) | 0 B | 240.0 KiB |
| Bytes per sample (compressed) | - | 1.77 |
| Log store growth over the window (Loki after a flush, WAL included; litek8s: its archive) | 0 B | 0 B |
| … compressed chunks only (Loki) | – | – |
| Container log files (CRI, both systems keep them) | - | 14.1 MiB |
| Metrics per day of retention, compressed | 0 B | 5.6 MiB |
| Logs per day of retention (Loki: chunks) | 0 B | 0 B |

### Queries, median ms (p90), 20 runs each

| query | k3s minimal + kube-prometheus-stack + Loki + Alloy | litek8s (built in) |
|---|---|---|
| cpu by namespace (instant) | - | 0.2 (0.3), 1 series |
| top 5 pods by memory (instant) | - | 0.2 (0.2), 5 series |
| pods by phase (instant) | - | 0.3 (0.3), 5 series |
| restarts in 1h (instant) | - | 0.3 (0.3), 5 series |
| node memory available (instant) | - | 0.2 (0.2), 1 series |
| node cpu busy (instant) | - | 0.2 (0.2), 1 series |
| cpu vs requests (instant) | - | 0.2 (0.2), 5 series |
| cpu by namespace (1 h range, 15 s step) | - | 1.1 (1.1), 1 series |
| top 5 pods by memory (1 h range, 15 s step) | - | 1.5 (1.6), 5 series |
| pods by phase (1 h range, 15 s step) | - | 4.3 (4.4), 5 series |
| restarts in 1h (1 h range, 15 s step) | - | 3.7 (3.8), 5 series |
| node memory available (1 h range, 15 s step) | - | 0.6 (0.6), 1 series |
| node cpu busy (1 h range, 15 s step) | - | 1.0 (1.1), 1 series |
| cpu vs requests (1 h range, 15 s step) | - | 2.8 (2.9), 5 series |
| logs: errors of app=loggen, 1h | - | 19.8 (20.1), 1000 lines |
| logs: 'timeout' in every pod, 15m | - | 7.9 (8.2), 1000 lines |

- litek8s (built in): v1.37.3+litek8s, crun version 1.14.1; 5 pods, 0 restarts
  charts: 
