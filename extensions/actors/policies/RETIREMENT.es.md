# Retirar un inquilino local de SQLite

[English](RETIREMENT.md) · [Inscripción](GOVERNANCE.es.md) · [Pruebas sin conexión](../tests/retirement.rs) · [Prueba del servicio activo](../tests/tenants.rs)

La retirada inhabilita de forma permanente el identificador del inquilino en este diario. Elimina sus registros modificables y conserva una marca de retirada bloqueada y la cadena esencial de auditoría. Es un **borrado lógico**. Los demás inquilinos conservan sus datos aunque compartan identificadores de operaciones, claves de solicitud o nombres visibles. Este comando no permite retirar inquilinos de PostgreSQL ni borrar datos de un proveedor externo.

## Configurar la custodia independiente

Antes del primer arranque de un inquilino nuevo, asigna a `retirementKey` en la configuración del coordinador la clave pública Ed25519 de 32 bytes en hexadecimal. Mantén la clave privada fuera del coordinador y de sus copias de seguridad. Usa una clave distinta de `auditKey` y `departureKey`. La inscripción inicial registra la clave pública y un identificador aleatorio en el primer evento de auditoría del inquilino. El reinicio no puede añadir, sustituir ni quitar esta clave. Un inquilino antiguo sin custodio inscrito queda excluido. La comprobación previa muestra `retirementEnabled` según la configuración. Comprueba el diario real mediante el comando de estado sin conexión.

## Detener, revisar y aplicar

1. Revoca la admisión de trabajo nuevo. Envía `{"change":"suspend","revision":N}` mediante `POST /v1alpha1/actors/support/changes` con la revisión de propiedad vigente y la identidad del operador autorizado o del responsable asignado. Completa la limpieza de todos los Jobs, resuelve las solicitudes pendientes y concilia las reservas y los recibos. Detén los servicios y procesos de escritura de ese inquilino. Conserva los demás inquilinos y las rutas compartidas.
2. Usa un directorio protegido del operador y un diario existente dedicado a actores. Comprueba el inquilino y pide un plan.

   ```sh
   litek8s-actors retirement status --journal "$JOURNAL" --tenant "$TENANT"
   litek8s-actors retirement plan --journal "$JOURNAL" --tenant "$TENANT" > plan.json
   ```

   No se puede retirar un inquilino sin suspender ni una copia de recuperación bloqueada. La planificación también rechaza operaciones sin resolver, Jobs sin limpiar, reservas activas de actores hijos, saldos, recibos, contabilidad de hijos e historial financiero auditado, incluso si ya se liquidó. Conserva esos registros bajo custodia. Nunca borres filas contables ni de auditoría para conseguir que se acepte el plan.

3. El custodio independiente debe contrastar `request` con el inquilino vigente y las pruebas bajo su control. Comprueba el inquilino, el identificador de inscripción, la generación, el digest de autoridad, la posición y el último digest de auditoría, los recuentos de filas, su digest y el plazo de validez. Vuelve a calcular el JSON canónico (JCS) de la matriz `["litek8s/actors/retire-sqlite-tenant/v1", request]` y confirma que sus bytes UTF-8 coincidan con la cadena descodificada de `signingInput`. Firma esos bytes exactos con Ed25519, sin salto de línea. El archivo `authorization.json` devuelto solo debe contener `request` sin modificar y `signature`, la firma separada de 64 bytes en hexadecimal. [La prueba](../tests/retirement.rs) demuestra el protocolo con claves desechables.
4. Aplica el plan dentro de los cinco minutos siguientes a su preparación. Cualquier cambio en el estado firmado exige otra revisión. Si se pierde la respuesta, comprueba el estado antes de hacer nada más.

   ```sh
   litek8s-actors retirement apply --journal "$JOURNAL" --tenant "$TENANT" --authorization authorization.json
   litek8s-actors retirement status --journal "$JOURNAL" --tenant "$TENANT"
   ```

El bloqueo de escritura cubre la verificación, el evento final de auditoría, el borrado de las filas del inquilino, el aumento de la generación y la marca de retirada. La consulta de estado verifica la firma conservada, la continuidad de la auditoría, el evento final y la ausencia de filas activas. Un servicio desactualizado no puede emitir ni aceptar invitaciones, servir el catálogo MCP ni consultar operaciones del inquilino retirado. Se rechaza la reutilización de la misma autorización firmada.

## Completar las tareas de custodia por separado

Registra la posición final de auditoría y su digest fuera del diario. La cadena conservada puede incluir identificadores personales, aprobaciones y pruebas contables. Limita el acceso y aplica la política de conservación aprobada. El informe mantiene `physicalErasureVerified` en falso y enumera las tareas en `pendingCustody`. Revisa cada elemento aplicable por separado.

- Revoca inscripciones, certificados de cliente, permisos del emisor, cuentas del proveedor, credenciales del ejecutor, RBAC y rutas dedicadas.
- Aplica las políticas correspondientes a los almacenes de capturas, claves de cifrado, archivos independientes de pruebas, copias de facturación, réplicas y copias de seguridad. Una copia anterior a la retirada carece de la marca. Bloquea las copias antiguas y verifica el registro vigente de revocaciones antes de cualquier restauración.
- Aplica la política de saneamiento del almacenamiento a las páginas de SQLite, los archivos WAL y los soportes físicos. Conserva los archivos y las claves compartidos que otros inquilinos aún necesiten.

Ejecuta las pruebas aisladas con `dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --test retirement --test tenants`.
