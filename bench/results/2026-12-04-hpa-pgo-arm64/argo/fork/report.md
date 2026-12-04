Argo CD chart 10.10.5 (defaults), 2 vCPU / 2048 MiB arm64 guests on Apple M4 Max, litek8s `bf8ac05827df3c000d6aebf3bda29e7758b7438f`; runs: raw, raw, raw

### Time

| | litek8s (crun) |
|---|---|
| `helm install` → all Argo CD pods Ready, images pulled | 22.7 s (21.8–26.1, n=3) |
| … again after `helm uninstall`, images cached | 12.4 s (12.2–12.5, n=9) |
| … of which `helm install` itself (pre-install hook Job) | 1.7 s (1.5–1.9, n=9) |
| Application `guestbook` → Synced + Healthy, first (clone, image pull) | 11.4 s (10.9–12.9, n=3) |
| … recreated (cached) | 0.6 s (0.6–0.7, n=9) |
| Application `helm-guestbook` → Synced + Healthy, first | 1.2 s (0.9–1.2, n=3) |
| … recreated | 0.9 s (0.9–5.9, n=9) |
| helm parameter replicaCount 1 → 2: re-synced, 2 pods Ready | 0.9 s (0.9–1.2, n=9) |
| replicaCount 2 → 1: re-synced | 0.7 s (0.4–1.0, n=9) |
| managed Deployment deleted → recreated by self-heal | 0.3 s (0.3–7.5, n=9) |
| … → Available again, app Synced + Healthy | 0.4 s (0.4–7.5, n=9) |

### Memory, PSS MiB (`raw`)

| | litek8s (crun) |
|---|---|
| Orchestrator, no Argo CD (control plane + runtime + addons) | 21 |
| Orchestrator, Argo CD + 1 app idle | 92 |
| … control plane (k3s-server / litek8s apiserver) | 90 |
| … container runtime (containerd, shims, pause / crun shims) | 3 |
| … addon pods (CoreDNS) | 0 |
| Argo CD pods, idle with 1 app | 392 |
| Orchestrator, peak while syncing (5 s samples) | 92 |
| Argo CD pods, peak while syncing | 458 |
| Guest MemAvailable, no Argo CD | 1703 |
| Guest MemAvailable, Argo CD + 1 app idle | 1363 |
| Guest MemAvailable, lowest while syncing | 1237 |
| Control plane after the 5 min idle window | 90 |
| Argo CD application/applicationset controller | 157 |
| Argo CD dex | 87 |
| Argo CD notifications controller | 36 |
| Argo CD redis | 23 |
| Argo CD repo server | 49 |
| Argo CD server | 41 |

### Memory, PSS MiB (`raw`)

| | litek8s (crun) |
|---|---|
| Orchestrator, no Argo CD (control plane + runtime + addons) | 21 |
| Orchestrator, Argo CD + 1 app idle | 91 |
| … control plane (k3s-server / litek8s apiserver) | 88 |
| … container runtime (containerd, shims, pause / crun shims) | 3 |
| … addon pods (CoreDNS) | 0 |
| Argo CD pods, idle with 1 app | 398 |
| Orchestrator, peak while syncing (5 s samples) | 91 |
| Argo CD pods, peak while syncing | 458 |
| Guest MemAvailable, no Argo CD | 1691 |
| Guest MemAvailable, Argo CD + 1 app idle | 1362 |
| Guest MemAvailable, lowest while syncing | 1235 |
| Control plane after the 5 min idle window | 88 |
| Argo CD application/applicationset controller | 160 |
| Argo CD dex | 88 |
| Argo CD notifications controller | 36 |
| Argo CD redis | 23 |
| Argo CD repo server | 49 |
| Argo CD server | 41 |

### Memory, PSS MiB (`raw`)

| | litek8s (crun) |
|---|---|
| Orchestrator, no Argo CD (control plane + runtime + addons) | 21 |
| Orchestrator, Argo CD + 1 app idle | 94 |
| … control plane (k3s-server / litek8s apiserver) | 91 |
| … container runtime (containerd, shims, pause / crun shims) | 3 |
| … addon pods (CoreDNS) | 0 |
| Argo CD pods, idle with 1 app | 411 |
| Orchestrator, peak while syncing (5 s samples) | 94 |
| Argo CD pods, peak while syncing | 477 |
| Guest MemAvailable, no Argo CD | 1689 |
| Guest MemAvailable, Argo CD + 1 app idle | 1351 |
| Guest MemAvailable, lowest while syncing | 1237 |
| Control plane after the 5 min idle window | 91 |
| Argo CD application/applicationset controller | 170 |
| Argo CD dex | 92 |
| Argo CD notifications controller | 37 |
| Argo CD redis | 23 |
| Argo CD repo server | 49 |
| Argo CD server | 42 |

### Idle CPU with Argo CD and 1 synced app, % of one vCPU (`raw`)

| | litek8s (crun) |
|---|---|
| whole guest busy | 0.71 |
| control-plane | 0.21 |
| runtime | 0.00 |
| addons | 0.00 |
| argocd | 0.39 |
| workload | 0.01 |
| os/other | 0.11 |

### Idle CPU with Argo CD and 1 synced app, % of one vCPU (`raw`)

| | litek8s (crun) |
|---|---|
| whole guest busy | 0.70 |
| control-plane | 0.21 |
| runtime | 0.00 |
| addons | 0.00 |
| argocd | 0.40 |
| workload | 0.00 |
| os/other | 0.09 |

### Idle CPU with Argo CD and 1 synced app, % of one vCPU (`raw`)

| | litek8s (crun) |
|---|---|
| whole guest busy | 1.27 |
| control-plane | 0.33 |
| runtime | 0.00 |
| addons | 0.00 |
| argocd | 0.84 |
| workload | 0.01 |
| os/other | 0.08 |

### API requests seen by the API server (`raw`)

| | litek8s (crun) |
|---|---|
| no Argo CD (60 s) | 0.02/s |
| Argo CD + 1 app idle | 0.10/s |
| during the GitOps steps (all clients) | 8.76/s |
| … of which the benchmark driver: GETs + other kubectl runs | 179 + 24 |
| during the GitOps steps without the driver's GETs | 7.40/s |
| open watches, no Argo CD | 0 |
| open watches, Argo CD + 1 app | 93 |

litek8s (crun), idle window (300 s, 30 requests): WATCH secrets 13, WATCH configmaps 6, WATCH applications 4, WATCH appprojects 3, WATCH applicationsets 2, GET (discovery, openapi, ...) 1, PATCH applications 1

litek8s (crun), sync window (131 s, 1150 requests): GET applications 218, GET (discovery, openapi, ...) 183, PATCH applications 150, POST events 143, GET deployments 103, GET namespaces 78, GET services 36, PUT applications 26, POST deployments 11, DELETE deployments 10, LIST pods 8, LIST deployments 8

### API requests seen by the API server (`raw`)

| | litek8s (crun) |
|---|---|
| no Argo CD (60 s) | 0.02/s |
| Argo CD + 1 app idle | 0.10/s |
| during the GitOps steps (all clients) | 8.69/s |
| … of which the benchmark driver: GETs + other kubectl runs | 170 + 24 |
| during the GitOps steps without the driver's GETs | 7.37/s |
| open watches, no Argo CD | 0 |
| open watches, Argo CD + 1 app | 93 |

litek8s (crun), idle window (300 s, 29 requests): WATCH secrets 12, WATCH configmaps 6, WATCH applications 4, PATCH applications 2, WATCH applicationsets 2, WATCH appprojects 2, GET (discovery, openapi, ...) 1

litek8s (crun), sync window (129 s, 1119 requests): GET applications 208, GET (discovery, openapi, ...) 181, PATCH applications 141, POST events 136, GET deployments 98, GET namespaces 77, GET services 40, PUT applications 25, POST deployments 11, DELETE deployments 10, LIST pods 8, LIST deployments 8

### API requests seen by the API server (`raw`)

| | litek8s (crun) |
|---|---|
| no Argo CD (60 s) | 0.02/s |
| Argo CD + 1 app idle | 0.09/s |
| during the GitOps steps (all clients) | 9.12/s |
| … of which the benchmark driver: GETs + other kubectl runs | 183 + 24 |
| during the GitOps steps without the driver's GETs | 7.73/s |
| open watches, no Argo CD | 0 |
| open watches, Argo CD + 1 app | 93 |

litek8s (crun), idle window (300 s, 28 requests): WATCH secrets 13, WATCH configmaps 5, WATCH applications 4, PATCH applications 2, WATCH appprojects 2, GET (discovery, openapi, ...) 1, WATCH applicationsets 1

litek8s (crun), sync window (132 s, 1202 requests): GET applications 227, GET (discovery, openapi, ...) 199, PATCH applications 157, POST events 146, GET deployments 106, GET namespaces 81, GET services 44, PUT applications 29, POST deployments 11, DELETE deployments 10, LIST pods 8, LIST deployments 8
