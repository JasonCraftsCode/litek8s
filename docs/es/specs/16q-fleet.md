# Especificación 16q · Flota y operación sin conexión

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16f](16f-rolling-upgrades.md), [16h](16h-artifact-trust.md)

## Cliente de flota

Reutilizar el instalador y el [plan de mantenimiento](16f-rolling-upgrades.md). Permitir que las máquinas descarguen planes firmados durante ventanas de mantenimiento. Empezar con un grupo piloto y permitir detener el proceso en toda la flota. Mantener MeshCentral como opción de acceso interactivo. Inscribir cada máquina con identidad revocable. Aceptar versiones deseadas y ventanas de mantenimiento firmadas con caducidad. Conservar la mayor generación aceptada y el estado de ejecución. Rechazar repeticiones, responsables simultáneos de reinicio y planes fuera del conjunto autorizado. Empezar con hosts Linux con systemd y un actualizador del sistema.

## Usar un gestor de máquinas existente

Permitir que el agente de gestión de la sede ejecute los mismos pasos sin instalar otro cliente residente. El clúster controla el desalojo e informa de si el nodo se ha vaciado. El gestor obtiene un permiso temporal de mantenimiento para esa máquina y operación, invoca una sola vez al actualizador elegido e informa del identificador de arranque y la versión observados. El clúster comprueba la disponibilidad antes de reincorporar el nodo. Leer el inventario no requiere permisos de reinicio ni acceso a una consola.

Probar el mismo plan de mantenimiento por separado con el cliente de referencia y un gestor externo. Perder la respuesta del actualizador y reiniciar el gestor. Exigir que compruebe el estado real de arranque antes de reintentar. Bloquear actualizaciones automáticas si la integración no puede respetar el resultado del desalojo o garantizar un único responsable de reinicio.

## Comportamiento durante una partición

| Carga | Decisión local | Antes de reanudar |
| --- | --- | --- |
| Servicio local existente | Continuar donde la política permita usar dependencias verificadas en caché. | Conciliar la revisión deseada y retirar rutas obsoletas. |
| Agente con autoridad delegada | Limitar la ejecución al plazo y concesión restantes. Denegar acciones privilegiadas nuevas sin autorización vigente. | Validar identidad, titularidad del intento, presupuesto y punto de control. |
| Escritor exclusivo | Detener escrituras al vencer la concesión de almacenamiento. Impedir el reemplazo hasta aislar al escritor anterior. | Comprobar la exclusividad con el sistema de almacenamiento. |

Acotar en disco las colas de telemetría. Tras reconectar, conciliar el estado actual, descartar órdenes obsoletas y reanudar una sola vez las operaciones interrumpidas. Preferir clústeres independientes si una sede necesita planificar durante cortes prolongados. Coordinar revisiones entre clústeres sin compartir el cuórum por un enlace inestable.

**Prueba final.** Desconectar una sede durante una actualización piloto del sistema, dejar vencer un permiso y cambiar el plan central. Comprobar que no haya reinicio duplicado ni escritores simultáneos y que el consumo de disco esté acotado. Detener la siguiente tanda ante fallos. Verificar recuperación local sin servicio de flota.

## Código y pruebas

[`src/cluster.rs`](../../../src/cluster.rs) · [`src/remote.rs`](../../../src/remote.rs) · [`src/kube/controllers/node_lifecycle.rs`](../../../src/kube/controllers/node_lifecycle.rs) · [`src/kube/agent/mod.rs`](../../../src/kube/agent/mod.rs)
