# Session Tracker

## Estado global

- Proyecto: `litek8s`
- Objetivo de esta línea de trabajo: orquestar varias máquinas virtuales o nodos modestos con pocos recursos, sumando seguridad, conectividad privada, observabilidad, aislamiento y scheduling orientado a capacidad/costo.
- Nota: la malla de inferencia IA queda documentada para más adelante; no forma parte del foco inmediato.
- Dueño: por definir

## Estado por spec

| Spec | Prioridad | Estado | Próximo paso |
|------|-----------|--------|--------------|
| `docs/specs/01-security-baseline.md` | P0 | Draft | Definir shape final de `securityProfile` y mapeo a Docker HostConfig/Config |
| `docs/specs/02-secrets-and-config.md` | P0 | Draft | Definir modelo de cifrado en reposo y soporte inicial de `Secret` |
| `docs/specs/03-vpn-pack.md` | P0 | Draft | Elegir provider inicial: WireGuard nativo o integración Tailscale/Headscale |
| `docs/specs/04-observability.md` | P0 | Draft | Acordar endpoint Prometheus, formato de métricas y retención de eventos |
| `docs/specs/05-sandbox-isolation.md` | P1 | Draft | Diseñar abstracción de runtime y capability discovery por nodo |
| `docs/specs/06-scheduler-cost-aware.md` | P1 | Draft | Definir `requests`, capacidad por nodo y scoring policy inicial |
| `docs/specs/07-vpc-lite.md` | P2 | Draft | Delimitar el alcance mínimo viable de red privada de servicios |
| `docs/specs/08-ai-inference-mesh.md` | P3 | Deferred | Reabrir después de multi-VM liviano, scheduler por capacidad y conectividad privada |
| `docs/specs/09-pod-certificates.md` | P1 | Implementado | `hostPath` type y `mountPropagation` en crun, luego instalar Substrate (`docs/substrate.md`) |
| [`docs/specs/11-kubernetes-integrations.md`](11-kubernetes-integrations.md) | Por definir | Implementado, validación de release pendiente | Completar la validación de release después de Spec 12 |
| [`docs/specs/12-kubernetes-workflow-coverage.md`](12-kubernetes-workflow-coverage.md) | P1 | Completado en `main` (`5e3332f`) | La validación ARM64 pasó los 419 casos de conformidad y los 85 casos básicos. Se conservaron las mediciones con y sin PGO. [Seguimiento de Spec 12](12-workflow-status.md#handoff). [Estado por pieza](12-workflow-status.md#piece-progress) · [Referencia de cobertura y rendimiento](12-workflow-baseline.md) |
| [`docs/specs/13-kubernetes-1.37-conformance.md`](13-kubernetes-1.37-conformance.md) | Por definir | Borrador | Reutilizar la referencia completada de Spec 12, validar el runner y medir la primera ejecución de conformidad v1.37.3. [Estado por pieza](13-conformance-status.md) |
| [`docs/specs/14-security-hardening.md`](14-security-hardening.md) | P0 inicial | Borrador | Empezar por la autorización de agentes, el transporte HTTP configurable y el aislamiento de namespaces no confiables. Integrar los avisos con la primera opción de compatibilidad. [Estado por pieza](14-security-status.md) |
| [`docs/specs/15-bundled-microvm-pods.md`](15-bundled-microvm-pods.md) | Por definir | Borrador | Integrar el runtime interno y los artefactos de release en Linux con KVM. Validar recuperación, compatibilidad y consumo de memoria. |

## Sesión actual recomendada

- Trabajar el camino de multi-VM liviano con `docs/specs/03-vpn-pack.md` y `docs/specs/06-scheduler-cost-aware.md`
- Entregable esperado: modelo mínimo de conectividad privada entre VMs, capacidad por nodo y scheduling por requests/costo

## Registro de decisiones

### Pendientes

- Decidir si el manifiesto usará un perfil propio (`securityProfile`) o un subset k8s-like de `securityContext`.
- Decidir si el VPN pack será gestionado por `litek8s` o si primero se soportará un mesh externo con autodetección.
- Decidir si `Secret` y `ConfigMap` salen juntos o por fases.
- Decidir el modelo mínimo de capacidad por nodo para varias VMs pequeñas.

### Notas para futuras sesiones

- Actualizar este archivo primero cuando cambie la prioridad.
- Añadir rutas de archivos tocados para cada spec cuando haya implementación.
- Mantener una sola línea de “próximo paso” por spec para facilitar retomar contexto rápido.
