# Mapa del código de litek8s

Busca la fila de tu tarea y abre el código o la guía correspondiente.
Las rutas parten de la raíz del repositorio. Las pruebas unitarias están junto a la implementación.

| Tarea | Empieza en | Guía o prueba de integración |
| --- | --- | --- |
| Comandos y opciones | `src/main.rs`, `src/cli.rs`, `src/integrations.rs` | `main_help_lists_every_command`, [opciones de integración](kubernetes-integrations.md) |
| Rutas, contextos y clusters de desarrollo | `src/config.rs`, `src/dev/{cluster,config,env,cells}.rs` | [Clusters de desarrollo](dev.md), [aislamiento del entorno de desarrollo](develop-without-docker.md) |
| VM de macOS o sandbox de Linux | `src/dev/{vm,guest}.rs` o `src/dev/{supervisor,sandbox}.rs` | [Entorno de desarrollo](dev.md), `dev/vm/` |
| Instalación, SSH y archivos de cluster | `src/{install,remote,cluster}.rs` | [Clusters](clusters.md), `bench/{install,cluster}-e2e.sh` |
| Enrutamiento de la API, descubrimiento y esquemas | `src/kube/{server,registry,discovery,openapi,protobuf}.rs`, `build.rs` | `tests/kube_apiserver.rs`, [esquemas incluidos](../../openapi/README.md) |
| Validación, parches y propiedad de campos | `src/kube/{admission,validation,crd_schema,patch,managed}.rs`, `src/kube/cel/` | [CRD y apply](crds.md) |
| Identidad, autorización y políticas | `src/kube/{authn,rbac,node_authz,podsecurity,security}.rs`, `src/kube/tls/` | [Autenticación](auth.md), [auditoría](audit.md), [prioridad de peticiones](api-priority-and-fairness.md), `tests/audit.rs` |
| Persistencia y alta disponibilidad | `src/kube/store.rs`, `src/kube/ha/`, `src/kube/etcd/` | [WAL](wal-encryption.md), [Raft](ha.md), [etcd externo](kubernetes-integrations.md#etcd-externo), `tests/ha.rs` |
| Reconciliación y planificación | `src/kube/controllers/` (empieza en `mod.rs`) | [HPA](kubernetes-integrations.md#controladores-de-cargas-de-trabajo), [despliegues](rollout-policy.md), [volúmenes](local-volumes.md) |
| Conexiones de los workers y Pods | `src/kube/join.rs`, `src/kube/agent/{protocol,hub,pod,runtime}.rs` | [Varios nodos](multi-node.md), [integraciones del runtime](runtime-integrations.md) |
| Imágenes, dispositivos y almacenamiento | `src/kube/agent/{crun,cri,csi,dra}/`, `src/registries.rs` | [Registries](registries.md), [GPUs](gpus.md), [DRA](dra.md), [CSI](kubernetes-integrations.md#csi-y-storageclasses-locales) |
| DNS, Services y red superpuesta | `src/kube/{dns,service,proxy}.rs`, `src/kube/agent/{overlay,relay,netpol}.rs`, `src/vpn/` | [Redes](networking.md), `compat/cases/M1-multinode.sh` |
| API de Docker Engine | `src/docker/{api,engine,images,network}.rs`, `src/docker/build/` | [Docker](docker.md), `compat/docker/run.sh` |
| Métricas, logs y alertas | `src/obs/`, `src/kube/agent/obs.rs` | [Observabilidad](observability.md), `tests/obs_api.rs` |
| Interfaz de terminal | `src/ui/{app,view}.rs`, `src/ui/kube/` | [UI](ui.md), `src/ui/tests.rs`, `src/ui/kube/view_tests.rs` |
| MCP y skill instalada | `src/mcp/{tools,guard,resources}.rs`, `skills/litek8s/` | [Herramientas para agentes](agents.md), `tests/mcp.rs` |
| Sitio de documentación | `web/docs.manifest.mjs`, `web/scripts/sync-docs.mjs` | [Flujo de trabajo del sitio](../../web/README.md) |

El sitio web genera las páginas a partir de los archivos Markdown del
manifiesto, incluidas las traducciones de `docs/es/`. El binario incorpora
los recursos de `src/mcp/resources.rs`. Vuelve a compilarlo después de
modificar una guía o skill integrada.
