Argo CD chart 10.10.5 (defaults), 2 vCPU / 2048 MiB arm64 guests on Apple M4 Max, litek8s `3a13e047bf6c3b3475aa26dce5e1189db4d40ae3`; runs: raw, raw, raw

### Time

| | litek8s (crun) |
|---|---|
| `helm install` → all Argo CD pods Ready, images pulled | 24.1 s (23.4–24.6, n=3) |
| … again after `helm uninstall`, images cached | 12.2 s (11.9–12.4, n=9) |
| … of which `helm install` itself (pre-install hook Job) | 1.7 s (1.5–1.9, n=9) |
| Application `guestbook` → Synced + Healthy, first (clone, image pull) | 11.1 s (10.8–13.1, n=3) |
| … recreated (cached) | 0.7 s (0.4–0.9, n=9) |
| Application `helm-guestbook` → Synced + Healthy, first | 1.2 s (0.9–1.2, n=3) |
| … recreated | 0.9 s (0.9–1.2, n=9) |
| helm parameter replicaCount 1 → 2: re-synced, 2 pods Ready | 0.9 s (0.9–1.2, n=9) |
| replicaCount 2 → 1: re-synced | 0.7 s (0.4–0.7, n=9) |
| managed Deployment deleted → recreated by self-heal | 0.3 s (0.3–7.2, n=9) |
| … → Available again, app Synced + Healthy | 0.4 s (0.4–7.3, n=9) |

### Memory, PSS MiB (`raw`)

| | litek8s (crun) |
|---|---|
| Orchestrator, no Argo CD (control plane + runtime + addons) | 20 |
| Orchestrator, Argo CD + 1 app idle | 79 |
| … control plane (k3s-server / litek8s apiserver) | 77 |
| … container runtime (containerd, shims, pause / crun shims) | 3 |
| … addon pods (CoreDNS) | 0 |
| Argo CD pods, idle with 1 app | 359 |
| Orchestrator, peak while syncing (5 s samples) | 84 |
| Argo CD pods, peak while syncing | 380 |
| Guest MemAvailable, no Argo CD | 1705 |
| Guest MemAvailable, Argo CD + 1 app idle | 1414 |
| Guest MemAvailable, lowest while syncing | 1314 |
| Control plane after the 5 min idle window | 77 |
| Argo CD application/applicationset controller | 121 |
| Argo CD dex | 89 |
| Argo CD notifications controller | 37 |
| Argo CD redis | 23 |
| Argo CD repo server | 47 |
| Argo CD server | 42 |

### Memory, PSS MiB (`raw`)

| | litek8s (crun) |
|---|---|
| Orchestrator, no Argo CD (control plane + runtime + addons) | 20 |
| Orchestrator, Argo CD + 1 app idle | 80 |
| … control plane (k3s-server / litek8s apiserver) | 77 |
| … container runtime (containerd, shims, pause / crun shims) | 3 |
| … addon pods (CoreDNS) | 0 |
| Argo CD pods, idle with 1 app | 354 |
| Orchestrator, peak while syncing (5 s samples) | 80 |
| Argo CD pods, peak while syncing | 375 |
| Guest MemAvailable, no Argo CD | 1699 |
| Guest MemAvailable, Argo CD + 1 app idle | 1417 |
| Guest MemAvailable, lowest while syncing | 1336 |
| Control plane after the 5 min idle window | 77 |
| Argo CD application/applicationset controller | 118 |
| Argo CD dex | 88 |
| Argo CD notifications controller | 38 |
| Argo CD redis | 23 |
| Argo CD repo server | 46 |
| Argo CD server | 41 |

### Memory, PSS MiB (`raw`)

| | litek8s (crun) |
|---|---|
| Orchestrator, no Argo CD (control plane + runtime + addons) | 20 |
| Orchestrator, Argo CD + 1 app idle | 79 |
| … control plane (k3s-server / litek8s apiserver) | 76 |
| … container runtime (containerd, shims, pause / crun shims) | 3 |
| … addon pods (CoreDNS) | 0 |
| Argo CD pods, idle with 1 app | 361 |
| Orchestrator, peak while syncing (5 s samples) | 86 |
| Argo CD pods, peak while syncing | 381 |
| Guest MemAvailable, no Argo CD | 1707 |
| Guest MemAvailable, Argo CD + 1 app idle | 1397 |
| Guest MemAvailable, lowest while syncing | 1331 |
| Control plane after the 5 min idle window | 76 |
| Argo CD application/applicationset controller | 121 |
| Argo CD dex | 89 |
| Argo CD notifications controller | 38 |
| Argo CD redis | 23 |
| Argo CD repo server | 48 |
| Argo CD server | 43 |

### Idle CPU with Argo CD and 1 synced app, % of one vCPU (`raw`)

| | litek8s (crun) |
|---|---|
| whole guest busy | 0.65 |
| control-plane | 0.19 |
| runtime | 0.00 |
| addons | 0.00 |
| argocd | 0.39 |
| workload | 0.01 |
| os/other | 0.06 |

### Idle CPU with Argo CD and 1 synced app, % of one vCPU (`raw`)

| | litek8s (crun) |
|---|---|
| whole guest busy | 0.64 |
| control-plane | 0.20 |
| runtime | 0.00 |
| addons | 0.00 |
| argocd | 0.38 |
| workload | 0.01 |
| os/other | 0.04 |

### Idle CPU with Argo CD and 1 synced app, % of one vCPU (`raw`)

| | litek8s (crun) |
|---|---|
| whole guest busy | 1.33 |
| control-plane | 0.35 |
| runtime | 0.00 |
| addons | 0.00 |
| argocd | 0.84 |
| workload | 0.01 |
| os/other | 0.11 |

### API requests seen by the API server (`raw`)

| | litek8s (crun) |
|---|---|
| no Argo CD (60 s) | 0.02/s |
| Argo CD + 1 app idle | 0.10/s |
| during the GitOps steps (all clients) | 8.82/s |
| … of which the benchmark driver: GETs + other kubectl runs | 181 + 24 |
| during the GitOps steps without the driver's GETs | 7.45/s |
| open watches, no Argo CD | 0 |
| open watches, Argo CD + 1 app | 82 |

litek8s (crun), idle window (300 s, 29 requests): WATCH secrets 13, WATCH configmaps 7, WATCH applications 3, WATCH appprojects 3, GET (discovery, openapi, ...) 1, PATCH applications 1, WATCH applicationsets 1

litek8s (crun), sync window (131 s, 1160 requests): GET (discovery, openapi, ...) 233, GET applications 214, PATCH applications 142, POST events 138, GET deployments 102, GET namespaces 77, GET services 38, PUT applications 25, POST deployments 11, DELETE deployments 10, LIST pods 8, LIST deployments 8

### API requests seen by the API server (`raw`)

| | litek8s (crun) |
|---|---|
| no Argo CD (60 s) | 0.02/s |
| Argo CD + 1 app idle | 0.10/s |
| during the GitOps steps (all clients) | 8.58/s |
| … of which the benchmark driver: GETs + other kubectl runs | 369 + 24 |
| during the GitOps steps without the driver's GETs | 6.24/s |
| open watches, no Argo CD | 0 |
| open watches, Argo CD + 1 app | 82 |

litek8s (crun), idle window (300 s, 31 requests): WATCH secrets 14, WATCH configmaps 7, WATCH applications 3, WATCH appprojects 3, WATCH applicationsets 2, GET (discovery, openapi, ...) 1, PATCH applications 1

litek8s (crun), sync window (157 s, 1351 requests): GET (discovery, openapi, ...) 231, GET applications 208, PATCH applications 145, POST events 139, LIST pods 108, LIST deployments 108, GET deployments 99, GET namespaces 77, GET services 36, PUT applications 25, POST deployments 11, DELETE deployments 10

### API requests seen by the API server (`raw`)

| | litek8s (crun) |
|---|---|
| no Argo CD (60 s) | 0.02/s |
| Argo CD + 1 app idle | 0.11/s |
| during the GitOps steps (all clients) | 8.49/s |
| … of which the benchmark driver: GETs + other kubectl runs | 528 + 24 |
| during the GitOps steps without the driver's GETs | 5.54/s |
| open watches, no Argo CD | 0 |
| open watches, Argo CD + 1 app | 82 |

litek8s (crun), idle window (300 s, 33 requests): WATCH secrets 14, WATCH configmaps 7, WATCH applications 4, WATCH appprojects 3, PATCH applications 2, WATCH applicationsets 2, GET (discovery, openapi, ...) 1

litek8s (crun), sync window (179 s, 1519 requests): GET (discovery, openapi, ...) 236, GET applications 204, LIST pods 203, LIST deployments 203, PATCH applications 147, POST events 135, GET namespaces 78, GET deployments 76, GET services 36, PUT applications 26, POST deployments 11, DELETE deployments 10
