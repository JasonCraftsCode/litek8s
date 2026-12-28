# Especificación 16f · Actualizaciones graduales

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16d](16d-release-compatibility.md), [16e](16e-recovery.md)

La [prueba de actualización](../spec16-qualification.md) comprueba la identidad del contenedor y la adopción del monitor tras sustituir el binario. El controlador del líder ahora se detiene con su servidor. Otra [prueba del nodo de trabajo](../../../bench/spec16-worker-reboot.sh) comprueba el bloqueo del desalojo, la disponibilidad de los reemplazos, el reinicio real de la máquina virtual y la reanudación del mismo plan de mantenimiento.

## Primero el mantenimiento de nodos

**Actualizar nodos y sistemas operativos.** Probar primero el reemplazo del agente sin cambiar los identificadores de contenedor. Para reiniciar el host, impedir nuevas asignaciones, comprobar datos locales y capacidad de reemplazo, usar la [API de desalojo](https://kubernetes.io/docs/concepts/workloads/pods/disruptions/), respetar los presupuestos de interrupción y esperar a las réplicas sanas. La [API](../../../src/kube/server.rs) ya comprueba los presupuestos al desalojar. Pausar ante un rechazo. La [retirada de nodos de trabajo](../../../src/cluster.rs) también usa el desalojo y después desinstala el agente. Durante el mantenimiento ordinario, conservar la pertenencia al clúster y verificar el nuevo arranque y el runtime antes de restablecer la planificación. Exponer el plan reanudable al [cliente de flota](16q-fleet.md). Mantener en este flujo las decisiones de asignación y la comprobación de presupuestos.

Guardar el estado inicial de asignación, identidad del host, identificador de arranque, fase y versión de destino. Volver a leerlos al reintentar. Detenerse antes de desalojar un escritor local sin réplica ni plan de recuperación. Pausar ante el rechazo por presupuesto de interrupción y nunca sustituir el desalojo por eliminación. Restaurar el estado inicial de asignación tras verificar.

## Relevo planificado

**Actualizar el plano de control.** Aprovechar la [alta disponibilidad integrada y el balanceador de clientes](../ha.md). Comprobar compatibilidad de versiones, formato de almacenamiento, cuórum, copia y capacidad libre. Sustituir un seguidor a la vez. Esperar a que el nuevo miembro sin voto se sincronice antes de cambiar los votantes, mantener el cuórum en cada paso y verificar lecturas y escrituras por la dirección estable. Implementar y probar la transferencia planificada de liderazgo antes de retirar al líder. Impedir que el controlador anterior siga actuando y drenar sus conexiones. Detenerse si falla alguna comprobación. Permitir volver al binario anterior solo si el formato de datos sigue siendo compatible.

Medir por separado la disponibilidad de aplicaciones, interrupciones de escritura de la API, reconexión de suscripciones y flujos prolongados. Un servidor WAL único necesita una ventana de mantenimiento o migrar antes a alta disponibilidad. Las pruebas al detener el líder registraron segundos sin escrituras. Demostrar el relevo planificado con lecturas y escrituras continuas antes de prometer acceso ininterrumpido a la API.

**Prueba final.** Intentar reiniciar con un presupuesto que lo impida, añadir capacidad y reintentar. Probar actualización interrumpida, fallo del aprendiz, cambio de líder y plan obsoleto. Contar por separado escrituras confirmadas perdidas, solicitudes fallidas, interrupción máxima y acciones duplicadas. Exigir cero pérdidas confirmadas y cero efectos duplicados. Detener la actualización ante una sonda fallida y aplicar la [decisión de compatibilidad](16d-release-compatibility.md).

## Código y pruebas

[`src/cluster.rs`](../../../src/cluster.rs) · [`src/kube/server.rs`](../../../src/kube/server.rs) · [`src/kube/ha/mod.rs`](../../../src/kube/ha/mod.rs) · [`tests/ha.rs`](../../../tests/ha.rs)
