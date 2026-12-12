# litek8s code map

Find the row for the change, then open the source or guide in that row.
Paths start at the repository root. Unit tests live alongside the implementation.

| Task | Start in | Guide or integration test |
| --- | --- | --- |
| Commands and flags | `src/main.rs`, `src/cli.rs`, `src/integrations.rs` | `main_help_lists_every_command`, [integration options](kubernetes-integrations.md) |
| Paths, contexts and dev clusters | `src/config.rs`, `src/dev/{cluster,config,env,cells}.rs` | [Dev clusters](dev.md), [checkout isolation](develop-without-docker.md) |
| macOS VM or Linux sandbox | `src/dev/{vm,guest}.rs` or `src/dev/{supervisor,sandbox}.rs` | [Dev environment](dev.md), `dev/vm/` |
| Install, SSH and cluster files | `src/{install,remote,cluster}.rs` | [Clusters](clusters.md), `bench/{install,cluster}-e2e.sh` |
| API routing, discovery and schemas | `src/kube/{server,registry,discovery,openapi,protobuf}.rs`, `build.rs` | `tests/kube_apiserver.rs`, [vendored schemas](../openapi/README.md) |
| Validation, patch and ownership | `src/kube/{admission,validation,crd_schema,patch,managed}.rs`, `src/kube/cel/` | [CRDs and apply](crds.md) |
| Identity, authorization and policy | `src/kube/{authn,rbac,node_authz,podsecurity,security}.rs`, `src/kube/tls/` | [Auth](auth.md), [audit](audit.md), [request priority](api-priority-and-fairness.md), `tests/audit.rs` |
| Persistence and HA | `src/kube/store.rs`, `src/kube/ha/`, `src/kube/etcd/` | [WAL](wal-encryption.md), [Raft](ha.md), [external etcd](kubernetes-integrations.md#external-etcd), `tests/ha.rs` |
| Reconciliation and scheduling | `src/kube/controllers/` (start at `mod.rs`) | [HPA](kubernetes-integrations.md#workload-controllers), [rollouts](rollout-policy.md), [volumes](local-volumes.md) |
| Worker connections and pods | `src/kube/join.rs`, `src/kube/agent/{protocol,hub,pod,runtime}.rs` | [Multi-node](multi-node.md), [runtime integrations](runtime-integrations.md) |
| Images, devices and storage | `src/kube/agent/{crun,cri,csi,dra}/`, `src/registries.rs` | [Registries](registries.md), [GPUs](gpus.md), [DRA](dra.md), [CSI](kubernetes-integrations.md#csi-and-local-storageclasses) |
| DNS, Services and overlay | `src/kube/{dns,service,proxy}.rs`, `src/kube/agent/{overlay,relay,netpol}.rs`, `src/vpn/` | [Networking](networking.md), `compat/cases/M1-multinode.sh` |
| Docker Engine API | `src/docker/{api,engine,images,network}.rs`, `src/docker/build/` | [Docker](docker.md), `compat/docker/run.sh` |
| Metrics, logs and alerts | `src/obs/`, `src/kube/agent/obs.rs` | [Observability](observability.md), `tests/obs_api.rs` |
| Terminal UI | `src/ui/{app,view}.rs`, `src/ui/kube/` | [UI](ui.md), `src/ui/tests.rs`, `src/ui/kube/view_tests.rs` |
| MCP and installed skill | `src/mcp/{tools,guard,resources}.rs`, `skills/litek8s/` | [Agent tools](agents.md), `tests/mcp.rs` |
| Documentation site | `web/docs.manifest.mjs`, `web/scripts/sync-docs.mjs` | [Site workflow](../web/README.md) |

The website generates pages from the manifest's Markdown sources, including
translations under `docs/es/`. The binary embeds the resources listed in
`src/mcp/resources.rs`. Rebuild after editing an embedded guide or skill.
