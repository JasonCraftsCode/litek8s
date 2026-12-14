# Especificación 16t · Gestión de varias flotas

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16c](16c-namespace-isolation.md), [16q](16q-fleet.md)

## Empezar por una decisión del operador

Un operador quiere ejecutar una tarea cerca de sus datos, asignar una máquina aislada a un agente y mantener un servicio disponible durante las actualizaciones. Mostrar un plan con sedes aptas, máquinas excluidas y motivos, cargas afectadas, orden de despliegue y opciones de recuperación. Usar el mismo plan en CLI, interfaz de terminal y MCP. Empezar en modo de solo lectura con dos [inventarios de clústeres](../clusters.md) existentes.

Una flota agrupa máquinas y clústeres bajo una política administrativa. Una sede puede seguir trabajando de forma autónoma durante un corte de red. Mantener una identidad estable por flota, sede, clúster y máquina. Limitar permisos y autoridad de firma por flota. Seleccionar varias flotas exige autorización en cada una. Las etiquetas restringen el conjunto autorizado. No conceden pertenencia ni privilegios. Cada máquina tiene un único responsable de mantenimiento aunque la seleccionen varias políticas. Mostrar conflictos antes de ejecutar.

## Primera integración

Leer el inventario de una sede mediante la API de Kubernetes y el de otra mediante una exportación fechada de un gestor de máquinas. Dar a cada fuente su propio adaptador. Para la misma máquina, comparar los mismos datos fiables por ambas vías. La falta de pruebas de aislamiento debe excluir la máquina de una ejecución aislada aunque la fuente la marque como disponible.

Entregar al planificador solo el inventario autorizado y los requisitos de la carga. Su resultado indica la revisión de origen, los destinos aptos y los motivos de exclusión. No necesita credenciales de despliegue. Sustituir una fuente sin variar esos datos. Comprobar que se eligen los mismos destinos sin reiniciar ninguna sede ni cambiar la carga.

Para la entrega, permitir que un flujo GitOps existente o un cliente directo de Kubernetes consuma un plan aprobado. Dejar el mantenimiento del sistema al [gestor de máquinas](16q-fleet.md) de la sede. El planificador puede funcionar sin base de datos de flota ni agente específico de litek8s. Probar el [traspaso entre gestores](16r-migration.md) por separado de la sustitución de un clúster.

## Asignación y ejecución

1. Informar de funciones admitidas, sistema operativo, arquitectura, recursos disponibles, dispositivos, aislamiento, conectividad, ubicación de datos y último contacto. Distinguir una máquina gestionada de un [nodo de trabajo validado](16s-platforms.md). Exigir aprobación del operador para atributos que determinen la confianza. Una máquina puede participar en el inventario y recibir actualizaciones sin aceptar Pods.
2. Filtrar por permisos, aislamiento exigido, ubicación, compatibilidad de artefactos y capacidad antes de considerar coste o proximidad. Respetar horarios y límites de recursos definidos por el propietario de cada máquina personal. Explicar los requisitos incumplidos. Volver a comprobarlos localmente antes de iniciar la carga.
3. Elegir la sede y enviarle una revisión firmada y de alcance limitado. Dejar que el planificador actual asigne los Pods. Asignar cada tarea puntual a una sola sede, vincular cada [ejecución de agente](16j-agent-runs.md) a su intento y presupuesto, y declarar las réplicas del servicio por sede. Nunca repetir una tarea en otro lugar solo porque su sede deje de informar.

## Mantenimiento automático

Definir por flota un canal de versiones, ventanas de mantenimiento, máximo de interrupciones simultáneas por sede, comprobaciones de salud y condiciones de pausa. Seguir por separado el sistema operativo, litek8s, el runtime y los recursos de VM, los complementos y las aplicaciones. Elegir la última versión aprobada compatible con cada destino. Preparar artefactos verificados, actualizar un grupo piloto representativo por plataforma afectada y observar la salud del servicio antes de ampliar el despliegue. Reutilizar el [mantenimiento de nodos](16f-rolling-upgrades.md) y la [verificación de artefactos](16h-artifact-trust.md).

Usar conexiones salientes autenticadas a través de NAT o de un proxy aprobado. La gestión no requiere una red de Pods compartida. Admitir [paquetes firmados sin conexión](16k-service-lifecycle.md) para sedes desconectadas. Limitar cada autorización por generación, ámbito y caducidad. Una orden de parada impide que el coordinador lance nuevas tandas de inmediato. Mostrar su entrega pendiente en sedes inaccesibles. Cada sede solo podrá terminar el trabajo ya autorizado dentro de sus límites. Pausar ante informes de salud desactualizados o versiones incompatibles y revertir solo si el componente lo permite.

## Operación y escala

Mostrar revisiones deseadas y observadas, último contacto satisfactorio, tiempo sin actualizar, comprobaciones fallidas y próxima acción. Distinguir estados sin conexión, desconocido, bloqueado y fallido. Permitir navegar desde la flota hasta la sede, la carga y la [telemetría de la aplicación](16m-app-observability.md) según los permisos del solicitante. Auditar quién aprobó una política, qué revisión aplicó cada sede y por qué se detuvo. Enviar resúmenes acotados y cambios. Consultar registros detallados bajo demanda.

**Prueba final.** Usar dos flotas con operadores distintos, nodos Linux amd64 y arm64, un host exclusivo de gestión y una sede detrás de NAT. Denegar un cambio no autorizado entre flotas y rechazar un agente donde falte KVM. Interrumpir una actualización piloto, dejar caducar su autorización y sustituir el plan durante la desconexión. Verificar que no se dupliquen ejecuciones, que el despliegue no avance con datos de salud obsoletos y que los servicios locales sanos sigan funcionando sin el coordinador. Reconectar y verificar la convergencia a la revisión aprobada. Medir memoria del coordinador, tráfico por sede y tiempo de sincronización al aumentar el número de flotas, y verificar el coste autónomo con la gestión de flotas desactivada.

## Código y pruebas

[`src/cluster.rs`](../../../src/cluster.rs) · [`src/remote.rs`](../../../src/remote.rs) · [`src/mcp/tools.rs`](../../../src/mcp/tools.rs) · [`tests/mcp.rs`](../../../tests/mcp.rs)
