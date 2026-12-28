# Especificación 16c · Aislamiento de espacios de nombres

**Implementación y validación** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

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

## Perfil implementado y comprobaciones

El perfil opcional admite espacios de nombres aislados nuevos con crun en Linux integrado, IPv4, redes de Pods, políticas, rutas y reenvío de Services integrados y RBAC obligatorio. Los espacios ordinarios y `untrusted` existentes conservan sus políticas. Previsualice el cambio con el kubeconfig del operador para el clúster elegido.

```sh
kubectl create namespace isolated-app --dry-run=client -o yaml |
  kubectl label --local -f - litek8s.dev/isolation=isolated -o yaml > isolated-app.yaml
kubectl create --dry-run=server -f isolated-app.yaml
kubectl create -f isolated-app.yaml
kubectl annotate namespace isolated-app litek8s.dev/allowed-images=busybox:1.36.1
kubectl -n isolated-app create quota budget --hard=pods=5,requests.cpu=2,requests.memory=512Mi,limits.cpu=5,limits.memory=3Gi
```

El servidor rechaza la activación si no hay nodos o si alguno carece de una de las dos protecciones negociadas. Se requiere un administrador de `system:masters` o `system:litek8s:administrators` con permiso RBAC. La etiqueta de aislamiento es inmutable. **Mientras haya espacios aislados, los usuarios que no sean operadores deben consultar los recursos por espacio de nombres.** El autorizador de nodos permite a cada trabajador observar sus asignaciones.

* Cree una ServiceAccount local y emita su token de API con `kubectl -n isolated-app create token client`. Otorgue acceso mediante un RoleBinding en ese espacio. Un permiso comodín no autoriza delegar privilegios, crear credenciales, modificar políticas, salir del espacio ni abrir flujos de ejecución, registros, proxy, métricas, extensiones o API personalizadas. Las suscripciones vuelven a comprobar los permisos y la identidad del espacio al entregar eventos. Los administradores conservan el acceso privilegiado.
* Las cargas usan Pod Security Restricted, la cuenta predeterminada sin token y límites de recursos. Añada cuotas de objetos para los controladores y sus hijos, por ejemplo `count/deployments.apps` y `count/replicasets.apps`. Se comprueban las plantillas y los Pods efectivos. Solo los operadores pueden asignar Pods directamente. Se bloquean contenedores efímeros, runtimes externos, credenciales de descarga, almacenamiento persistente, instantáneas, pasarelas e integraciones personalizadas.
* La lista de imágenes del administrador, separada por comas, autoriza referencias exactas, incluidas copias en caché. Use referencias públicas inmutables. El perfil no verifica credenciales de registros privados. Para permitir que **todas las cargas de ese espacio** usen un Secret Opaque o ConfigMap, anote el objeto con `litek8s.dev/workload-input=true`. Retirar la aprobación bloquea futuras lecturas. Drene los procesos existentes para retirar datos ya entregados. También se admiten volúmenes locales emptyDir y downwardAPI.
* El tráfico se deniega en ambas direcciones por defecto. Los administradores pueden conceder acceso a Pods concretos en puertos numéricos individuales mediante NetworkPolicy. Entre espacios, autorice ambas direcciones con las etiquetas del espacio remoto `kubernetes.io/metadata.name` y `litek8s.dev/namespace-uid` y etiquetas explícitas de Pod. La excepción DNS exige `kube-system`, `k8s-app=kube-dns` y TCP o UDP 53. Al eliminar cualquiera de los permisos se bloquea el sentido original del tráfico cuando los agentes aplican las reglas. Al recrear el espacio cambia su UID. El servidor también comprueba el UID de kube-system y el del espacio durante la restauración.

Para revertir, anote el espacio con `litek8s.dev/pause-admission=true`, elimine los controladores y los Pods, espere a que terminen y elimine el espacio antes de cambiar proveedores o volver a una versión anterior. Ejecute la [prueba con dos identidades](../../../bench/spec16-isolation.sh) en un `BENCH_WORK` integrado nuevo del [entorno de hosts pequeños](../../../CONTRIBUTING.md#small-host-fixture).

```sh
dev/cargo test --lib --test kube_apiserver isolated_
bench/spec12-cluster.sh up
SPEC16_STANDARD=1 bench/spec16-isolation.sh
SPEC16_RESTORE=1 bench/spec16-isolation.sh
SPEC16_SAME_NODE=1 bench/spec16-isolation.sh
bench/spec12-cluster.sh down
```

Use una ruta absoluta y exclusiva en `BENCH_WORK` y defina `LITEK8S_BIN` con la ruta al binario de Linux que se va a probar. La prueba de restauración detiene el servidor independiente, copia sus datos sin conexión, comprueba que una segunda copia no pueda arrancar sin aplicar políticas y reinicia desde la primera copia. Para usar tres votantes, exporte `SPEC12_BUNDLED_HA=1` antes de crear otro entorno nuevo. Ejecute la prueba de dos identidades sin `SPEC16_RESTORE` para reiniciar el líder y exigir otro líder antes de volver a comprobar la autorización.

Para comparar con Kubernetes oficial, use otro directorio, quite `SPEC12_BUNDLED_HA` del entorno y ejecute [la prueba de Kubernetes](../../../bench/spec12-upstream.sh).

```sh
export SPEC12_UPSTREAM_PROFILE=v1.37.3
bench/spec12-upstream.sh up
PATH="$BENCH_WORK/spec12-upstream/bin:$PATH" SPEC16_STANDARD=1 bench/spec16-isolation.sh
bench/spec12-upstream.sh down
```

Los espacios ordinarios de ambos sistemas deben permitir el tráfico inicial, respetar un RoleBinding explícito entre espacios y aplicar NetworkPolicy bilateral tras denegar el tráfico por defecto. El perfil aislado debe rechazar ese mismo permiso y empezar con el tráfico bloqueado. Ambas pruebas cubren las IP de Pod y Service, el acceso del operador, la revocación de API y red y la recreación del espacio. La prueba de restauración cubre el directorio de datos del servidor independiente en el mismo host. Quedan fuera de este perfil los proveedores externos de políticas, la doble pila, las credenciales de imágenes privadas y la recuperación de volúmenes persistentes.

## Código y pruebas

[`src/kube/isolation.rs`](../../../src/kube/isolation.rs) · [`src/kube/rbac.rs`](../../../src/kube/rbac.rs) · [`src/kube/podsecurity.rs`](../../../src/kube/podsecurity.rs) · [`src/kube/node_authz.rs`](../../../src/kube/node_authz.rs) · [`src/kube/agent/netpol.rs`](../../../src/kube/agent/netpol.rs) · [`tests/kube_apiserver.rs`](../../../tests/kube_apiserver.rs)
