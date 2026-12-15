# Especificación 16j · Ejecuciones aisladas de agentes

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Cliente opcional** · Las [instrucciones de CLI y MCP](../agents.md#ejecuciones-aisladas-de-agentes) cubren los Jobs OCI de confianza con límites y la simulación de aprobación, reintentos y presupuestos del proveedor. La ejecución de código sin confianza y los permisos reales de proveedor siguen desactivados.

**Antes de integrar** — [16b](16b-node-resources.md), [16c](16c-namespace-isolation.md), [16h](16h-artifact-trust.md), [16i](16i-egress.md) y [VM dedicadas de la especificación 15](15-bundled-microvm-pods.md).

## Primera ejecución

Usar un Job estándar con ServiceAccount propia, sin token predeterminado de la API, límites de CPU, memoria y espacio temporal, `activeDeadlineSeconds` y `ttlSecondsAfterFinished`. Entregar al solicitante un identificador de ejecución, estado, registros sin datos sensibles, cancelación y exportación explícita de artefactos. Exponer las mismas operaciones por [MCP](../agents.md) con autorización por espacio de nombres. Excluir sockets y rutas del host, modo privilegiado y credenciales del clúster. Revocar el acceso al cancelar o vencer el plazo aunque se retrase la limpieza. Probar por separado el [ejemplo de escritorio](../../../examples/agent-desktop/desktop.yaml) porque los perfiles del navegador pueden conservar credenciales.

La [especificación 15](15-bundled-microvm-pods.md) define el runtime de VM dedicada y sus recursos. Empezar con un runtime simulado para probar el ciclo de vida. Exigir un backend dedicado validado y controles de host comprobados para ejecuciones sin confianza. Usar perfiles explícitos para aplicaciones OCI de confianza, Pods reforzados, gVisor validado aparte, VM dedicadas y nodos dedicados. Mostrar el runtime efectivo y la causa de los rechazos.

Generar un Job a partir de una plantilla de Pod aprobada. Crear un espacio de trabajo nuevo o conectar un PVC autorizado expresamente. Mostrar los estados en cola, en ejecución, a la espera de aprobación, en cancelación y finales con el mismo identificador en CLI y MCP. Guardar el resultado final y el manifiesto de artefactos antes de que expire el Job. Registrar la limpieza por separado para evitar que una ejecución cancelada aparezca activa o recupere permisos al reiniciar.

## Reintentos, aprobación y presupuestos

1. Guardar un identificador estable de ejecución y otro por intento, usuario inicial, permisos delegados, plazo, retención del espacio de trabajo y concesión vigente. Tratar los [reintentos de Jobs](https://kubernetes.io/docs/concepts/workloads/controllers/job/) como posibles ejecuciones duplicadas. Impedir el acceso del intento vencido en la pasarela y el almacenamiento antes de iniciar otro.
2. Conservar un identificador de operación entre reintentos de la misma acción externa. Vincular la aprobación humana requerida al solicitante, acción, argumentos y vencimiento. Si se pierde la respuesta, consultar al proveedor con ese identificador. Pausar para revisión si el resultado es incierto y no hay reintento seguro.
3. Limitar CPU, memoria, espacio temporal, tiempo y concurrencia en el nodo. Reservar coste, tokens, solicitudes y bytes de salida del presupuesto compartido antes del envío. Conciliar el consumo y liberar reservas sobrantes. Mantener el presupuesto original al reintentar. Rechazar límites estrictos que el proveedor no pueda aplicar.

## Aislamiento mediante VM

1. Establecer una referencia en nodos Linux KVM dedicados con containerd, [RuntimeClass](https://kubernetes.io/docs/concepts/containers/runtime-class/) y [Kata](https://github.com/kata-containers/kata-containers/blob/main/docs/design/architecture/README.md). El [agente de nodo](../../../src/kube/agent/pod.rs) ya pasa el controlador de ejecución a containerd. Falta validar esta combinación. La [protección para cargas sin confianza](../networking.md#namespaces-no-confiables) requiere IPv4 integrado y crun. La prueba con CRI por sí sola no acredita la seguridad de esos Jobs.
2. Comparar con Dragonball, candidato de la especificación 15, bajo la misma carga. Conservar la reconciliación de Kubernetes, la caché de imágenes, las políticas y la asignación de direcciones en el host. Dentro de la VM ejecutar solo init, un supervisor por un canal vsock privado y el runtime de contenedores. Excluir kubeconfig, identidad de Node y un segundo plano de control. Empezar con el modo de invitado del mismo ejecutable. Comparar con un auxiliar reducido en latencia de arranque, páginas residentes, tamaño del paquete y complejidad de actualización. Un único proceso fijo puede arrancar como init, pero un Pod general necesita gestionar el ciclo de vida, los flujos y los montajes.
3. Usar un Pod por VM para agentes. Agrupar primero los contenedores estrechamente relacionados en un Pod. Solo para servidores de confianza, usar el grupo compartido de la especificación 15 vinculado a **un UID de espacio de nombres, un grupo aprobado por el administrador y un nodo**. Cada Pod debe tener su propia IP, montajes, cgroup y política, incluso entre Pods del mismo invitado. Verificar la pertenencia en el nodo, reservar capacidad para réplicas temporales y separar en distintas VM las réplicas que deban sobrevivir a la pérdida de una VM. Rechazar la reutilización del nombre de un espacio eliminado. Habilitar el uso compartido solo si mejora la densidad.

El [planificador](../../../src/kube/controllers/scheduler.rs) ya incluye la sobrecarga del Pod en las solicitudes de CPU y memoria. Medir el coste fijo y probar admisión, capacidad, cuotas, desalojo por prioridad y recuperación tras un reinicio. Verificar identificadores de arranque distintos, rechazo de asignaciones directas a nodos incompatibles, recuperación tras reiniciar el agente y limpieza tras perder la VM. Para agentes interactivos inactivos, comparar [suspender y reanudar con Substrate](../substrate.md) con destruir la VM y restaurar solo el espacio de trabajo autorizado.

**Prueba final.** Perder la respuesta de una acción, aislar el nodo y cancelar el Job. Comprobar un único efecto en el proveedor, ausencia de cobro duplicado, rechazo del intento anterior y limpieza final de volúmenes temporales, red y credenciales. Para una prueba posterior de pausa y reanudación, restaurar solo puntos autorizados y renovar identidad y presupuesto antes de continuar. Nunca reutilizar un invitado con datos de otro solicitante.

## Código y pruebas

[`src/kube/controllers/job.rs`](../../../src/kube/controllers/job.rs) · [`src/kube/agent/runtime.rs`](../../../src/kube/agent/runtime.rs) · [`src/mcp/tools.rs`](../../../src/mcp/tools.rs) · [`tests/mcp.rs`](../../../tests/mcp.rs)
