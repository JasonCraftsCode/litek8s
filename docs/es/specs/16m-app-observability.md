# Especificación 16m · Observabilidad de aplicaciones

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16a](16a-capacity-benchmarks.md), [16c](16c-namespace-isolation.md)

## Flujo del propietario

El propietario selecciona un espacio de nombres, una aplicación y un intervalo en la interfaz o la CLI. Mostrar juntos revisión desplegada, tasa de solicitudes, errores, latencia, métricas personalizadas, CPU, memoria, reinicios, eventos y alertas activas. Desde una alerta, abrir la revisión, el Pod y los registros de contenedor afectados en el mismo intervalo. Conservar el historial al sustituir réplicas. Distinguir entre falta de instrumentación y tráfico nulo.

**Carencia actual.** La [observabilidad integrada](../observability.md) lee registros de contenedores y métricas de plataforma. Falta recoger métricas de aplicación. [AlertRule pertenece a un espacio de nombres, pero los receptores y silencios abarcan el clúster](../../../src/obs/server.rs). El [evaluador](../../../src/obs/alerts.rs) ejecuta expresiones sobre un almacén compartido. El espacio de la regla por sí solo no delimita sus entradas. Reservar los puntos de acceso globales y la gestión ilimitada de reglas a los operadores hasta validar las restricciones siguientes.

## Orden de implementación

Empezar con una API de lectura por espacio de nombres sobre los almacenes actuales de registros y métricas. Autorizar la carga identificada y sus Pods antes de abrir un flujo. Excluir de las consultas del propietario los registros históricos sin procedencia fiable. Añadir después recogida y alertas de aplicación y validar recolectores externos. Mantener la misma vista autorizada en CLI, interfaz y MCP. Unir revisiones mediante identidad estable de la carga sin conceder acceso por una etiqueta. Eliminar campos sensibles antes de retener y exportar. Limitar reintentos, descartar excesos e informar de muestras descartadas por ámbito.

- Reutilizar stdout/stderr y el almacén local. Añadir la recogida opcional de métricas Prometheus en puntos autorizados de los Pods y la recepción opcional mediante [OpenTelemetry](https://opentelemetry.io/docs/platforms/kubernetes/collector/components/) de registros, métricas y trazas de aplicaciones. Incorporar en la recogida los UID verificados del espacio y del Pod, el propietario de la carga y la revisión. Tratar las etiquetas aportadas por la aplicación como datos descriptivos.
- Autorizar antes de leer registros o evaluar selectores, uniones, agregaciones, reglas, consultas de etiquetas y exportaciones. Aplicar el mismo alcance al historial, notificaciones, acuses y silencios. Separar los permisos de lectura y gestión de reglas. Limitar la ingesta, las series, las consultas y la retención por espacio de nombres. Exigir permisos explícitos para el acceso global.
- Probar dos aplicaciones llamadas `web`. Generar errores HTTP 500 en una. Su propietario debe ver el pico, los registros correspondientes, una única notificación incluso durante una conmutación y la posterior resolución. Comprobar que el otro propietario no pueda descubrir ni silenciar el incidente aunque existan etiquetas contradictorias. Repetir con almacenamiento externo. Comprobar que un exportador bloqueado no detenga la aplicación.

**Prueba final.** Generar alta cardinalidad en un espacio y detener un exportador. Comprobar las consultas y plazos de alertas de la otra aplicación, la salud de la API y el límite de memoria. Revertir el exportador sin desactivar registros locales, métricas de recursos ni escalado automático. Documentar lagunas de historial y eliminar notificaciones duplicadas al conmutar.

## Código y pruebas

[`src/obs/api.rs`](../../../src/obs/api.rs) · [`src/obs/logs.rs`](../../../src/obs/logs.rs) · [`src/obs/alerts.rs`](../../../src/obs/alerts.rs) · [`tests/obs_api.rs`](../../../tests/obs_api.rs)
