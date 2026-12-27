# Especificación 16d · Compatibilidad entre versiones

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — Sin requisitos previos de la especificación 16.

La [prueba de compatibilidad](../release-compatibility.md) compila 0.2.28 a partir de su commit fijado y sustituye un votante mientras los otros dos aceptan escrituras.

## Contrato de compatibilidad

Las [limitaciones](../limitations.md) actuales permiten formatos incompatibles en 0.x y la [política de seguridad](../../../SECURITY.md) cubre la versión más reciente. Antes de designar una versión de producción, publicar versiones de origen y destino admitidas, fechas de mantenimiento de seguridad, avisos de fin de soporte y procedimientos de parches urgentes y recuperación de claves. Empezar validando dos versiones consecutivas. Considerar sin verificar los saltos de versiones hasta probarlos.

1. Inventariar versiones de API y CRD, funciones del protocolo del agente, estado de monitores, recursos del invitado, WAL, entradas e instantáneas de Raft, valores de etcd, diarios CSI y claves. Definir versiones de lectura, versión de escritura, migración y límite de reversión para cada formato.
2. Preparar primero lectores compatibles. Negociar capacidades entre votantes, aprendices y nodos de trabajo antes de activar escrituras nuevas. Bloquear incorporaciones y retrocesos incompatibles antes de modificar datos. Guardar el progreso para reanudar tras un reinicio sin duplicar cambios.

**Prueba final.** Usar datos de binarios publicados. Probar agente anterior con servidor nuevo, plano mixto, reinicio durante la conversión, reversión previa a la activación e intento posterior de retroceso. Verificar datos e identidades tras restaurar en aislamiento una copia anterior. Publicar el último paso reversible de cada versión.

## Código y pruebas

[`src/kube/agent/protocol.rs`](../../../src/kube/agent/protocol.rs) · [`src/kube/ha/types.rs`](../../../src/kube/ha/types.rs) · [`src/kube/store.rs`](../../../src/kube/store.rs) · [`dev/release/package.sh`](../../../dev/release/package.sh)
