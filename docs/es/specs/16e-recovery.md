# Especificación 16e · Copias, restauración y CSI

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16d](16d-release-compatibility.md)

Las [pruebas ARM64](../spec16-qualification.md) cubren WAL y Raft, una instantánea CSI hostpath y la exportación de etcd cifrado con identidad del servidor y Secret. La [prueba con dos volúmenes](../spec16-core.md) aísla el origen antes de restaurar los datos, un recibo y una base SQLite fuera de línea. El destino lee los datos confirmados y confirma otra transacción. Quedan sin probar las bases activas con varios escritores y las instantáneas entre proveedores.

## Primer simulacro de recuperación

**Copia integral de recuperación.** Empezar con el procedimiento documentado de [WAL](../wal-encryption.md) con el servidor detenido y un [volumen local](../local-volumes.md) sin escrituras en un nodo. Añadir una exportación consistente del estado confirmado de [Raft](../raft-encryption.md) con nuevos miembros al restaurar y una vía separada para instantáneas de [etcd externo](../etcd-encryption.md). Incluir PKI, versión, configuración, referencias a claves, correspondencia de volúmenes y solicitudes, y sumas de verificación. Coordinar copias de bases de datos, blobs del registro, repositorios e instantáneas de OpenBao. Cifrar las copias fuera del nodo y guardar las claves por separado. Restaurar en un clúster vacío y aislado con escrituras externas deshabilitadas. Verificar un Secret, una suma de datos, una descarga de imagen y una solicitud real a la aplicación antes de transferir el servicio. Registrar tiempo de recuperación y pérdida de datos. Probar claves ausentes y datos corruptos.

Empezar con un inventario y una exportación sin conexión que se pueda verificar sin API activa. Registrar punto de consistencia, formato, orden de restauración y lector requerido de cada componente. Reutilizar las exportaciones verificadas de instantáneas de litek8s cuando sea posible. Reanudar cargas interrumpidas y publicar al final el manifiesto completo. Marcar el resultado como incompleto si falta un volumen, no se puede leer una clave o se omite una base de datos.

## Responsabilidades de almacenamiento

Conservar local-path para un nodo autónomo y [CSI y StorageClasses](../kubernetes-integrations.md#csi-y-storageclasses-locales) para otros sistemas. Usar las operaciones de aprovisionamiento, conexión, instantáneas, restauración y ampliación que admita el controlador. Documentar qué fallos soporta realmente el almacenamiento. Cambiar la clase predeterminada afecta a las solicitudes nuevas. Para los datos existentes, verificar la restauración compatible o la copia a una nueva solicitud antes de transferir las escrituras. Probar la recuperación tras perder el nodo de origen y el acceso a sus discos. Una instantánea en esos discos por sí sola no supera esa prueba.

Publicar una matriz para almacenamiento temporal, local persistente, compartido, replicado y de nube con topología, ampliación, instantáneas, clones, cifrado, retención y dominios de fallo. Delegar estas funciones en controladores y herramientas de copia. Automatizar simulacros periódicos de restauración. Conservar el conjunto anterior y sus lectores hasta validar el sustituto.

**Prueba final.** Restaurar una secuencia de escrituras conocida y comparar la última escritura recuperada y el tiempo transcurrido con los objetivos del operador. Repetir tras una carga parcial y sin el host original. Impedir escritores simultáneos al volver a los datos originales.

## Código y pruebas

[`src/kube/controllers/csi.rs`](../../../src/kube/controllers/csi.rs) · [`src/kube/agent/csi/mod.rs`](../../../src/kube/agent/csi/mod.rs) · [`bench/csi-snapshot-restore-e2e.sh`](../../../bench/csi-snapshot-restore-e2e.sh)
