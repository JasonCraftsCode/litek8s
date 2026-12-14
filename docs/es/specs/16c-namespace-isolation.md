# Especificación 16c · Aislamiento de espacios de nombres

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16b](16b-node-resources.md)

## Contrato de protección

Exigir la [semántica de espacios de nombres de Kubernetes](https://kubernetes.io/docs/concepts/overview/working-with-objects/namespaces/) en todos los perfiles admitidos. Kubernetes permite otorgar permisos explícitos entre espacios de nombres y [admite tráfico por defecto](https://kubernetes.io/docs/concepts/services-networking/network-policies/). Ofrecer una política más estricta bajo control administrativo para aplicaciones y agentes aislados. Aplicarla antes de admitir cargas. Conservar las políticas de los clústeres existentes al actualizar y mostrar las diferencias antes de activar el aislamiento. Aplazar la gestión de inquilinos sin retrasar la protección de los espacios de nombres.

| Límite | Comportamiento exigido para los espacios de nombres aislados |
| --- | --- |
| Identidad y API | Exigir [RBAC](../auth.md) en lecturas, modificaciones, listados, suscripciones, subrecursos, flujos, CRD, API agregadas, CLI, interfaz y MCP. Separar la administración del clúster. Restringir la selección de ServiceAccount, audiencias de tokens, creación de cargas y delegación. Impedir que los propietarios de cargas modifiquen las etiquetas de política y los permisos protegidos. |
| Red y ejecución | Denegar por defecto la entrada y la salida, incluso dentro del mismo nodo o VM. Permitir expresamente DNS restringido, Services y pasarelas aprobados. Exigir Pod Security, cuotas de recursos y objetos y un runtime apto. Rechazar la asignación si falta algún control. |
| Datos e integraciones | Respetar la propiedad por espacio de nombres en Secrets, volúmenes, instantáneas, destinos de restauración, credenciales de registro, rutas, tareas de CI, artefactos y telemetría. Los controladores de confianza deben autorizar las referencias en nombre del solicitante. Exigir aprobación explícita del destino cuando se permita compartir recursos entre espacios y admitir la revocación. |
| Ciclo de vida | Usar la identidad del clúster y el UID del espacio de nombres para la propiedad persistente. Invalidar sesiones, cachés, credenciales y reservas al eliminarlo. Evitar que un espacio recreado herede datos conservados o permisos externos obsoletos. |

## Orden de implementación

Crear primero identidades emparejadas y pruebas en Linux integrado. Verificar solicitudes directas y objetos de controladores con la misma política, incluidas actualizaciones, contenedores efímeros y asignación directa. Conservar el alcance autenticado al reenviar solicitudes. Volver a comprobar permisos tras revocaciones en flujos prolongados de perfiles aislados. Rechazar la activación hasta que todos los nodos aptos anuncien los controles necesarios.

Exigir [autorización para imágenes privadas en caché](16h-artifact-trust.md) antes de reutilizarlas entre espacios de nombres. Mantener deshabilitados el [acceso a la pasarela](16i-egress.md) y la [telemetría](16m-app-observability.md) para solicitantes restringidos hasta validar cada función. Añadir cada integración al mismo entorno de prueba. Para revertir, pausar la admisión y drenar las cargas protegidas antes de retirar controles.

**Prueba de aceptación.** Usar los mismos nombres de aplicación, Pod, ServiceAccount y Secret en dos espacios de nombres con identidades y datos de prueba distintos. Verificar las operaciones permitidas y los accesos denegados entre espacios en cada fila, luego conceder y revocar una conexión autorizada. Repetir entre nodos, tras la conmutación por fallo, al recrear el espacio, restaurar datos y sustituir proveedores. Incluir un operador autorizado como control. Comparar el comportamiento estándar con Kubernetes oficial y probar por separado las reglas más estrictas. Marcar como bloqueadas las combinaciones incompatibles. Los [resultados de seguridad](14-security-status.md) dejan pendiente validar las redes externas y la doble pila.

## Código y pruebas

[`src/kube/rbac.rs`](../../../src/kube/rbac.rs) · [`src/kube/podsecurity.rs`](../../../src/kube/podsecurity.rs) · [`src/kube/node_authz.rs`](../../../src/kube/node_authz.rs) · [`src/kube/agent/netpol.rs`](../../../src/kube/agent/netpol.rs) · [`tests/kube_apiserver.rs`](../../../tests/kube_apiserver.rs)
