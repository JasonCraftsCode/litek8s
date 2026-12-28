# Especificación 16t · Gestión de varias flotas

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16c](16c-namespace-isolation.md), [16q](16q-fleet.md)

El [ejemplo de gestor externo](../spec16-qualification.md) guarda la acción actual antes de invocar un adaptador. Si se pierde la respuesta, consulta el resultado. Para reintentar exige un informe reciente que confirme que la acción no tuvo efecto y que ya no puede ejecutarse. La prueba usa un almacén de gestión y dos clústeres independientes. Varios gestores en sedes desconectadas aún necesitan coordinación.

Los clientes que comparten el diario de una sede pueden leer la revisión con `--status` y exigirla mediante `--expect`. Si llega una orden de una revisión anterior, se rechaza antes de llamar al adaptador. La revisión sirve para detectar cambios. Las decisiones de acceso siguen en manos del operador.

El [cambio de gestor en una sede](../spec16-qualification.md#cambio-de-gestor-en-una-sede) usa firmas distintas por gestor y una autoridad local por máquina. La sede rechaza órdenes vencidas o de propietarios anteriores. Conserva las acciones sin confirmar para que el siguiente gestor consulte su resultado. Aún falta probar la pérdida del diario de la sede y la recuperación con varias sedes desconectadas.

## Empezar por el inventario de máquinas

Mostrar al operador una fila por [máquina gestionada](16q-fleet.md), incluidos los hosts sin clúster. Prever un traslado de A a B o una ventana de mantenimiento que abarque ambos clústeres y nodos autónomos. Mostrar en la CLI, la interfaz de terminal y MCP la pertenencia actual y deseada, cargas afectadas, impedimentos, orden de operaciones y opciones de recuperación. Empezar en modo de solo lectura. Reutilizar el inventario para asignar cargas más adelante.

Una flota agrupa máquinas y clústeres bajo una política administrativa. Una sede puede seguir trabajando de forma autónoma durante un corte de red. Mantener una identidad estable por flota, sede, clúster y máquina. Limitar permisos y autoridad de firma por flota. Seleccionar varias flotas exige autorización en cada una. Las etiquetas restringen el conjunto autorizado. No conceden pertenencia ni privilegios. Cada máquina tiene un único responsable de mantenimiento aunque la seleccionen varias políticas. Mostrar conflictos antes de ejecutar.

## Dónde se ejecutan los gestores de flotas

Un gestor puede atender a varios clústeres y máquinas autónomas. Varios gestores pueden atender a flotas distintas o compartir un inventario con permisos independientes. Los operadores pueden ejecutar los gestores en hosts dedicados, en un clúster de gestión aparte o en un nodo del plano de control de un clúster gestionado. El gestor no necesita participar en el cuórum de los clústeres gestionados ni acceder a los archivos locales del líder.

Registrar el identificador de cada clúster, la dirección estable de su API autenticada, las operaciones admitidas y la última lista verificada de miembros. En litek8s, usar el [reenvío de solicitudes en alta disponibilidad](../ha.md) para llegar al líder actual incluso tras una elección. Acceder a cada máquina por su canal de gestión autorizado.

Mantener la identidad de la flota, el inventario y los puntos de control de operaciones independientes del líder de cualquier clúster gestionado. Elegir otro líder no cambia al responsable de mantenimiento. Cambiar de gestor no altera el liderazgo del clúster. Si un gestor deja de estar disponible, pausar solo las acciones nuevas que requieran su autoridad. Los servicios y la recuperación locales siguen funcionando. Si falla la API de un clúster, seguir gestionando los hosts autónomos independientes y aplazar los cambios que requieran la aprobación de ese clúster.

## Primera integración

Leer un inventario fechado de un gestor de máquinas y completarlo con datos de Node de la [API del clúster](../clusters.md). Usar un adaptador por fuente y relacionar las identidades verificadas de las máquinas entre ellas. La ausencia de un Node no demuestra que una máquina sea autónoma. Mostrar las discrepancias y bloquear las acciones afectadas hasta resolverlas. La falta de pruebas de aislamiento debe excluir la máquina de una ejecución aislada aunque el host esté sano.

El [adaptador experimental de Fleet](../spec16-qualification.md) consulta su API pública de solo lectura y verifica el ID del host, su UUID y la asignación de flota. La pertenencia al clúster sigue en el inventario de confianza. Se probaron respuestas sintéticas sobre HTTPS. Comprobar una instalación real, el estado de mantenimiento y la continuidad de la identidad al cambiar de clúster antes de elegir un proveedor.

Entregar al planificador solo el inventario autorizado, la operación solicitada y sus requisitos. Su resultado indica la revisión de origen, los destinos aptos y los motivos de exclusión. No necesita credenciales de incorporación, despliegue ni reinicio. Sustituir una fuente sin variar esos datos. Comprobar que se eligen los mismos destinos sin reiniciar ninguna sede ni cambiar la carga.

Tras la vista previa de solo lectura, usar un cliente con autorización independiente para solicitar incorporaciones, retiradas y mantenimiento. Exigir al adaptador que devuelva la [decisión del clúster](16q-fleet.md#cómo-responde-el-clúster) para cada operación. Si el adaptador no puede hacerlo, limitar esa operación a la consulta del inventario. Nunca eludir un rechazo del clúster mediante una orden al host.

Seguir la operación activa mediante un watch de la API para que el clúster pueda enviar advertencias, avances y el resultado final. Mostrar el clúster, el nodo afectado, el motivo y la siguiente acción en la CLI, la TUI y MCP. Tras una desconexión, consultar el último estado por identificador de operación antes de reanudar. Cerrar el watch al terminar. Evitar un proceso de flota residente o un bucle de sondeo en cada nodo.

Para la entrega, permitir que un flujo GitOps existente o un cliente directo de Kubernetes consuma un plan aprobado. Dejar el mantenimiento del sistema al [gestor de máquinas](16q-fleet.md) de la sede. El planificador puede funcionar sin base de datos de flota ni agente específico de litek8s. Probar el [traspaso entre gestores](16r-migration.md) por separado de la sustitución de un clúster.

## Asignación y ejecución

1. Informar de funciones admitidas, sistema operativo, arquitectura, recursos disponibles, dispositivos, aislamiento, conectividad, ubicación de datos y último contacto. Distinguir una máquina gestionada de un [nodo de trabajo validado](16s-platforms.md). Exigir aprobación del operador para atributos que determinen la confianza. Una máquina puede participar en el inventario y recibir actualizaciones sin aceptar Pods.
2. Filtrar por permisos, aislamiento exigido, ubicación, compatibilidad de artefactos y capacidad antes de considerar coste o proximidad. Respetar horarios y límites de recursos definidos por el propietario de cada máquina personal. Explicar los requisitos incumplidos. Volver a comprobarlos localmente antes de iniciar la carga.
3. Elegir la sede y enviarle una revisión firmada y de alcance limitado. Dejar que el planificador actual asigne los Pods. Asignar cada tarea puntual a una sola sede, vincular cada [ejecución de agente](16j-agent-runs.md) a su intento y presupuesto, y declarar las réplicas del servicio por sede. Nunca repetir una tarea en otro lugar solo porque su sede deje de informar.

## Mantenimiento automático

Definir por flota un canal de versiones, ventanas de mantenimiento, máximo de interrupciones simultáneas por sede, comprobaciones de salud y condiciones de pausa. Seguir por separado el sistema operativo, litek8s, el runtime y los recursos de VM, los complementos y las aplicaciones. Elegir la última versión aprobada compatible con cada destino. Preparar artefactos verificados, actualizar un grupo piloto representativo por plataforma afectada y observar la salud del servicio antes de ampliar el despliegue. Reutilizar el [mantenimiento de nodos](16f-rolling-upgrades.md) y la [verificación de artefactos](16h-artifact-trust.md).

Usar conexiones salientes autenticadas a través de NAT o de un proxy aprobado. La gestión no requiere una red de Pods compartida. Admitir [paquetes firmados sin conexión](16k-service-lifecycle.md) para sedes desconectadas. Limitar cada autorización por generación, ámbito y caducidad. Una orden de parada impide que el coordinador lance nuevas tandas de inmediato. Mostrar su entrega pendiente en sedes inaccesibles. Cada sede solo podrá terminar el trabajo ya autorizado dentro de sus límites. Pausar ante informes de salud desactualizados o versiones incompatibles y revertir solo si el componente lo permite.

## Operación y escala

Mostrar revisiones deseadas y observadas, último contacto satisfactorio, tiempo sin actualizar, comprobaciones fallidas y próxima acción. Distinguir estados sin conexión, desconocido, bloqueado y fallido. Permitir navegar desde la flota hasta la sede, la carga y la [salud del despliegue](16m-app-observability.md) según los permisos del solicitante. Auditar quién aprobó una política, qué revisión aplicó cada sede y por qué se detuvo. Enviar resúmenes acotados y cambios. Consultar registros detallados bajo demanda.

Conservar el inventario y el historial de operaciones a largo plazo en el gestor de flotas. Limitar por clúster las solicitudes simultáneas, las actualizaciones de estado y los resultados conservados. Compartir las consultas de inventario dentro de cada tanda. Al reconectar, reanudar desde la última revisión cuando sea posible y escalonar los reintentos. Conservar suficiente estado para rechazar órdenes obsoletas tras caducar los resultados detallados.

## Pruebas de aceptación

- Situar un gestor fuera de ambos clústeres. Cambiar el líder de A mientras un drenaje está bloqueado. Reconectar por la dirección estable y verificar que la misma operación sigue informando del bloqueo. Resolverlo y completar el traslado una sola vez. Desconectar la API de A y comprobar que el gestor aún puede aplicar parches a un host autónomo independiente. Restablecer A y detener el gestor mientras ambos clústeres atienden cargas. Verificar la recuperación local y que un segundo gestor no pueda iniciar un traslado o reinicio incompatible. Traspasar la autoridad de forma explícita y rechazar órdenes tardías del gestor anterior.
- Usar dos flotas con operadores distintos, nodos Linux amd64 y arm64, un host exclusivo de gestión y una sede detrás de NAT. Denegar un cambio no autorizado entre flotas y rechazar un agente donde falte KVM. Interrumpir una actualización piloto, dejar caducar su autorización y sustituir el plan durante la desconexión. Verificar que no se dupliquen ejecuciones, que el despliegue no avance con datos de salud obsoletos y que los servicios locales sanos sigan funcionando sin el coordinador. Reconectar y verificar la convergencia a la revisión aprobada. Medir memoria del coordinador, tráfico por sede y tiempo de sincronización al aumentar el número de flotas, y verificar el coste autónomo con la gestión de flotas desactivada.
- [Medir los procesos de litek8s](16a-capacity-benchmarks.md) con la gestión de flotas desactivada, tras la inscripción en reposo, al actualizar el inventario, al incorporar y drenar nodos por tandas, durante un bloqueo y al reconectar tras una elección. Registrar por separado del gestor la CPU del líder y los nodos de trabajo, la PSS máxima y estabilizada, las solicitudes a la API y los watches activos. Verificar que un drenaje bloqueado no provoque reintentos continuos y que las operaciones terminadas no dejen watches activos.

## Código y pruebas

[`src/cluster.rs`](../../../src/cluster.rs) · [`src/remote.rs`](../../../src/remote.rs) · [`src/mcp/tools.rs`](../../../src/mcp/tools.rs) · [`tests/mcp.rs`](../../../tests/mcp.rs)
