# Optional feature execution, Linux arm64, 2026-12-04

These runs used the same optimized musl executable built with rustc 1.99.0 and LLVM source coverage. The Rust application source matches commit `bf8ac05827df3c000d6aebf3bda29e7758b7438f`. Each guest had one vCPU, 512 MiB RAM, an 8 GiB OS disk and an 8 GiB data disk. Each JSON report identifies the binary and profile by SHA-256 and contains the covered source ranges, function counters and gate result. [Build and capture instructions](../../FEATURE-COVERAGE.md)

| Workload | What ran | Coverage report |
|---|---|---|
| Startup | Fresh WAL-backed API server, default controllers and local crun node. Stopped after the readiness probe, before creating user workloads. | [Startup](startup.json) |
| nginx | Full `bench/run.sh kube-crun`, including two 300-second idle windows, five warm time-to-Ready trials and five live nginx Deployments. | [nginx](nginx.json) |
| Helm | Helm 3.19.0 installed the repository's Deployment and Service chart, upgraded the response message, rolled back to revision 1 and uninstalled it. Install, upgrade and rollback waited for readiness. A digest-pinned BusyBox image was supplied through the chart's image value. | [Helm](helm.json) · [Chart](../../../compat/fixtures/spec12/workflow-helm/templates/deployment.yaml) |
| DRA | Enabled DRA, created a DeviceClass, a synthetic one-device ResourceSlice, a ResourceClaim and a consuming Pod. Kubernetes recorded the device allocation and Pod reservation. The capture ends at allocation. No hardware or device driver was attached. | [DRA](dra.json) |
| HPA | Created a memory-based autoscaler for a running Deployment. The HPA wrote the target scale and the workload reached two Ready replicas. | [HPA](hpa.json) |
| RolloutPolicy | Enabled the policy controller, installed the Helm Deployment, created an Observe policy and annotated that Deployment. The policy recorded its current ReplicaSet and reported Healthy. | [RolloutPolicy](rollout.json) |

Startup and HPA were recorded in successive processes on one guest. The other scenarios used fresh guests. Each profile starts when its API server process starts. The no-feature check is expected to reject all three feature-positive controls. The DRA allocation fixture also lacks a plain Deployment, so the check reports missing baseline workload controls there.

The separately bundled Argo CD benchmark changes the guestbook Helm parameter `replicaCount`. Rendering its Argo CD 10.10.5 install chart with the checked-in empty values produced six Deployments, one StatefulSet and no HPA, ResourceClaim, ResourceSlice or RolloutPolicy resources. This was a local manifest inspection using Helm 4.3.0. The measured Helm lifecycle above used the smaller workflow chart. [Argo CD values](../../argocd/values.yaml) · [Scaling step](../../node/argocd.py)

## Executed source lines

| Feature | Mapped | Startup | nginx | Helm | Device claim | HPA | RolloutPolicy |
|---|---:|---:|---:|---:|---:|---:|---:|
| CSI | 2,892 | 34 | 85 | 85 | 85 | 85 | 85 |
| etcd | 2,235 | 11 | 11 | 11 | 11 | 11 | 11 |
| CRI | 1,759 | 0 | 0 | 0 | 0 | 0 | 0 |
| DRA | 1,794 | 10 | 31 | 31 | 847 | 31 | 31 |
| HPA | 2,068 | 17 | 17 | 17 | 17 | 762 | 17 |
| /scale | 529 | 0 | 0 | 0 | 0 | 224 | 0 |
| RolloutPolicy | 619 | 0 | 0 | 0 | 0 | 0 | 219 |

[nginx resource samples and readiness timings](nginx-samples) were collected with instrumentation. Use the release benchmark for footprint or speed comparisons.

The initial full-run shell encountered a parse error in its final reporting section after profile capture and VM teardown because the script was edited during that run. Reanalysis of the saved main-process profile passed the completed no-feature check. A second end-to-end run with shorter idle windows passed and matched every feature line total.
