# Especificaciones de litek8s

El proyecto actual implementa la API de Kubernetes en Rust. Para ubicar
código y pruebas, consulta el [mapa del repositorio](../code-map.md).
Los planes conservan sus supuestos iniciales. Elige solo el tema de tu
tarea y comprueba el estado en el informe correspondiente.

## Planes e implementación

| Tema | Estado y referencias |
| --- | --- |
| [09 · Certificados de pods](09-pod-certificates.md) | Implementación y [pruebas con Substrate](../substrate.md) |
| [10 · Fachada BuildKit](10-buildkit-facade.md) | Propuesta. [Builders disponibles](../docker.md#builds-dos-builders) |
| [11 · Integraciones de Kubernetes](11-kubernetes-integrations.md) | [Configuración y valores actuales](../kubernetes-integrations.md) |
| [12 · Flujos de Kubernetes](12-kubernetes-workflow-coverage.md) | [Resultados](12-workflow-status.md), [referencia](12-workflow-baseline.md) y [adaptadores HPA](12-hpa-adapters.md) |
| [13 · Conformidad v1.37.3](13-kubernetes-1.37-conformance.md) | [Resultados en Linux ARM64](13-conformance-status.md#versión-candidata-tras-la-revisión) |
| [14 · Seguridad](14-security-hardening.md) | [Completada y validada](14-security-status.md) |
| [15 · Pods en microVM](15-bundled-microvm-pods.md) | Propuesta para Linux con KVM |
| [16 · Gestión de flotas, servicios y cargas aisladas](16-production-and-agents.md) | [Límites entre proyectos](16-production-and-agents.md#límites-propuestos-entre-proyectos) y [21 borradores de implementación y dependencias](16-production-and-agents.md#especificaciones-de-implementación). Empezar por [capacidad](16a-capacity-benchmarks.md), [compatibilidad entre versiones](16d-release-compatibility.md) e [inventario de flotas](16t-multiple-fleets.md). Ver el [ejemplo de autoservicio](16u-application-maintenance.md). |
| [17 · Ejecución de servicios y agentes sobre litek8s](17-actor-extensions.md) | Arquitectura de extensiones propuesta. [Plan de implementación](17a-actor-implementation.md), [estándares e investigación](17b-actor-evidence.md), [componentes de código abierto](17c-actor-components.md), [casos de decisión](../../specs/17-actor-cases.json) y [acceso, aprobaciones y costes](actor-access.md). |
| [17h · Panel de actores](17h-actor-dashboard.md) | PWA propuesta para Trabajo, Bandeja de entrada, Directorio y Capacidad. [17i · Plan de implementación](17i-dashboard-implementation.md), [17j · Registro y retención](17j-telemetry-retention.md), [prototipo interactivo](../../specs/17-dashboard/index.html) y [ejemplo del mapa](../../specs/17-dashboard/map.png). |
| [18 · Reconciliación por eventos y soporte de plugins por defecto](18-event-driven-reconciliation.md) | CSI, DRA y plugins de dispositivos activos por defecto en nodos compatibles. Ver [temporizadores restantes](18-event-driven-reconciliation.md#temporizadores-restantes-y-alcance) y [pruebas específicas](18-event-driven-reconciliation.md#pruebas-específicas-de-cargas-en-reposo). |

El [registro de sesiones](SESSION-TRACKER.md) conserva los hitos. Los
enlaces a `target/` en los informes apuntan a artefactos locales de la
máquina de pruebas. Los resultados publicados se guardan en
[bench/results](../../../bench/results/) y [compat](../../../compat/).

## Propuestas históricas

Las propuestas 01–08 se redactaron para el orquestador anterior a 0.2.0.
El [historial de cambios](../../../CHANGELOG.md) documenta la retirada del
daemon y de los manifiestos propios. Aquí se conservan los diseños originales.

| Diseño original | Implementación relacionada |
| --- | --- |
| [01 · Seguridad](01-security-baseline.md) | [Seguridad del cluster](../../../SECURITY.md) |
| [02 · Secretos y configuración](02-secrets-and-config.md) | [Cifrado en el WAL](../wal-encryption.md), [Raft](../raft-encryption.md) y [etcd](../etcd-encryption.md) |
| [03 · VPN](03-vpn-pack.md), [07 · VPC](07-vpc-lite.md) | [WireGuard, relays y políticas de red](../networking.md) |
| [04 · Observabilidad](04-observability.md) | [Métricas, logs y alertas](../observability.md) |
| [05 · Aislamiento](05-sandbox-isolation.md) | [Runtimes](../runtime-integrations.md) y [namespaces no confiables](../networking.md#namespaces-no-confiables) |
| [06 · Planificación por coste](06-scheduler-cost-aware.md) | [Scheduler integrado y externo](../kubernetes-integrations.md#scheduler-externo) |
| [08 · Inferencia distribuida](08-ai-inference-mesh.md) | [Ejemplo con llama.cpp](../llm-cluster.md) |
