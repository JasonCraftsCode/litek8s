# Seguimiento de sesiones

Consulta el [índice de especificaciones](README.md) para encontrar el plan
o el informe de una pieza concreta. Las propuestas 01–08 y sus prioridades
corresponden al orquestador anterior a 0.2.0.

## Estado por spec

| Spec | Prioridad original | Estado | Referencia |
|------|-----------|--------|--------------|
| [09 · Certificados de pods](09-pod-certificates.md) | P1 | Implementado | [Substrate](../substrate.md) |
| [10 · Fachada BuildKit](10-buildkit-facade.md) | P1 | Borrador | [Builders disponibles](../docker.md#builds-dos-builders) |
| [11 · Integraciones de Kubernetes](11-kubernetes-integrations.md) | Por definir | Implementado | [Perfiles probados](../kubernetes-integrations.md#combinaciones-probadas) |
| [`docs/specs/12-kubernetes-workflow-coverage.md`](12-kubernetes-workflow-coverage.md) | P1 | Completado en `main` (`5e3332f`) | La validación ARM64 pasó los 419 casos de conformidad y los 85 casos básicos. Se conservaron las mediciones con y sin PGO. [Seguimiento de Spec 12](12-workflow-status.md#traspaso). [Estado por pieza](12-workflow-status.md#avance-por-pieza) · [Referencia de cobertura y rendimiento](12-workflow-baseline.md) |
| [13 · Conformidad](13-kubernetes-1.37-conformance.md) | Por definir | 462/462 en Linux ARM64 con crun | [Resultados de v1.37.3](13-conformance-status.md#versión-candidata-tras-la-revisión) |
| [14 · Seguridad](14-security-hardening.md) | P0 inicial | Implementado, con validación pendiente | [Estado por pieza](14-security-status.md) |
| [`docs/specs/15-bundled-microvm-pods.md`](15-bundled-microvm-pods.md) | Por definir | Borrador | Integrar el runtime interno y los artefactos de release en Linux con KVM. Validar recuperación, compatibilidad y consumo de memoria. |

## Registro histórico de las propuestas 01–08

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

### Decisiones abiertas en el diseño original

- Decidir si el manifiesto usará un perfil propio (`securityProfile`) o un subset k8s-like de `securityContext`.
- Decidir si el VPN pack será gestionado por `litek8s` o si primero se soportará un mesh externo con autodetección.
- Decidir si `Secret` y `ConfigMap` salen juntos o por fases.
- Decidir el modelo mínimo de capacidad por nodo para varias VMs pequeñas.
