# Revisar los cambios de Support

[English](GOVERNANCE.md) · [Inscripción](../README.es.md) · [Configuración del catálogo](README.es.md) · [Esquemas de solicitudes](../contract/openapi.json) · [Credenciales del emisor](ISSUER.es.md) · [Retirar un inquilino](RETIREMENT.es.md)

Envía cada solicitud a `POST /v1alpha1/actors/support/changes` por el servicio privado de gestión. Usa el certificado registrado de la persona correspondiente. El servicio obtiene el inquilino, la identidad y la función de la conexión. Los cambios requieren verificación humana independiente de menos de cinco minutos. Usa la revisión de permisos vigente, distinta de la revisión de propiedad.

## Inscribir otro inquilino de gestión

Configura `tenant` y `directoryFile` en la configuración del coordinador. La ruta es relativa a ese archivo. Parte del [directorio de ejemplo](directory.example.json) y usa el perfil `management`. Una instalación con directorio propio permite revisar solicitudes de inventario. El envío y las excepciones patrocinadas quedan desactivados. Solo la prueba integrada de `shop-8` permite omitir el directorio.

Asigna a cada inquilino un servicio mTLS privado, su propia CA de actores, huellas de certificados y una base de inscripciones. Usa un certificado distinto para cada función. En `tlsConfig`, asocia cada `id` de persona y cada función declarada con una huella del mismo inquilino. Añade una credencial `operator` distinta. Cada persona usa un identificador estable `user/…`. Los nombres visibles pueden repetirse incluso en un mismo inquilino. Nunca selecciones al revisor por el nombre visible. Un testigo independiente opcional requiere una credencial exclusiva `service/auditor` con la función `auditor`.

El directorio declara un cliente de inventario, un pedido, una revisión, un SKU, un propósito, almacenes permitidos y límites. Proporciona los miembros iniciales de los grupos y los revisores autorizados. No asigna propietarios. Invita al propietario y obtén su aceptación explícita para Support, Stock e Inventory. Comprueba `directoryDigest` y los límites en la verificación previa y en `GET /v1alpha1/integrations`. El registro fija la inscripción al arrancar. Editar el archivo no permite sustituir una instalación inscrita ni revertir un cambio revisado. Usa la ruta de gestión que se describe a continuación para cambiar permisos, miembros y revisores. Adapta los identificadores de prueba de los ejemplos a la instalación inscrita.

## Consultar, proponer y revisar

1. Como operador, propietario de Support o revisor autorizado, envía `{"change":"inspectGovernance"}`. Examina `revision`, `pending`, `standing`, los padres y los revisores vigentes.
2. Como operador o propietario de Support, envía una propuesta. El ejemplo usa la revisión 1. Sustituye la fecha del ejemplo por una marca de tiempo Unix en segundos dentro de los próximos 30 días.

```json
{
  "change": "proposeGovernance",
  "revision": 1,
  "reason": "Cubrir el turno de inventario de West",
  "amendment": {"type":"sharing","group":"group/support","enabled":true,"expiresAt":1900000000}
}
```

3. Examina la respuesta HTTP 202. Incluye el cambio, el resumen, las altas y bajas de acceso con sus rutas alternativas, los descendientes, el trabajo pendiente y emitido, los límites y los destinos. La propuesta no otorga permisos. Solo puede haber una pendiente.
4. Como revisor independiente autorizado por las reglas vigentes, consulta la propuesta almacenada y envía `{"change":"reviewGovernance","revision":1,"digest":"<resumen devuelto>","decision":"approve"}` o usa `refuse`. El autor, el beneficiario y el propietario de Support no pueden aprobar su propio cambio. El plazo es de 300 segundos. Un cambio del resumen, de la autoridad o del impacto exige una revisión nueva.

Para retirar acceso de inmediato, el propietario o el operador puede usar `revokeGovernance` con el motivo, la revisión vigente y una modificación que retire permisos. Esta ruta no permite ampliarlos. Los permisos vencidos se bloquean al usarlos y se eliminan en la siguiente transacción. La retirada y la activación invalidan el trabajo en cola, las reservas y las aprobaciones del árbol. La limpieza y la liquidación son independientes. Los efectos ya emitidos conservan los fondos retenidos hasta conciliarlos.

## Modificaciones

| Tipo | Campos y efecto |
| --- | --- |
| `membership` | Indica `group`, `human` y `enabled`. Solo se admiten personas inscritas y grupos conocidos. |
| `sharing` | Indica `group` y `enabled`. Compartir permite usar Support. El historial privado, las credenciales y los permisos de ejecución siguen separados. |
| `reviewer` | Indica `human` y `enabled`. Una asignación permanente no cuenta como voto. |
| `grant` | Indica `principal`, `right` y `enabled`. Los permisos humanos son `mayInvoke`, `representedSubjectMayPerform` y `representedSubjectMayDelegate`. Solo Support puede recibir `agentMayPerform`. Siguen vigentes las restricciones de la acción y del objeto de inventario. |
| `parents` | Sustituye `parents` por una lista de `{id,role,duties}`. Usa `restrictive`, `delegating` o `supervising`. Mantén Stock como restrictivo. Solo un supervisor puede recibir `pause` o `revoke`. Un cambio de padres retira el permiso de ejecución y exige revisar su sustitución por separado. |
| `mandate` | Consulta el ejemplo de grupo. Retíralo con `{"type":"endMandate","group":"group/support"}`. |
| `organizational` | Convierte una instalación personal mediante su regla de inscripción. |
| `catalog` | Incluye todo el catálogo nativo en el campo `catalog`. Consulta las restricciones más abajo. |

Para `sharing`, `reviewer` y `grant`, incluye `expiresAt` al activar o renovar y omítelo al desactivar. El supervisor usa su credencial de solicitante y envía `{"change":"oversight","revision":2,"duty":"pause"}` o `revoke` solo si tiene ese cometido. La respuesta omite los detalles del trabajo.

## Representar a un grupo de forma explícita

Primero comparte el actor con el grupo. Su propietario humano propone el mandato como responsable y designa a un miembro inscrito para iniciarlo. El ejemplo limita la reserva de inventario a West y a dos unidades con el mismo saldo del pagador.

```json
{"type":"mandate","group":"group/support","manager":"user/mira","trigger":"user/ben","warehouse":"West","units":2,"ceiling":100,"expiresAt":1900000000}
```

Tras la revisión independiente, el solicitante designado envía `{"change":"invokeMandate","group":"group/support","proposal":{...}}` con la propuesta de inventario completa. Se crea una solicitud de gestión pendiente de revisión. La intención revisada identifica tanto a la persona como al grupo. Los cambios de miembros retiran el mandato. Las solicitudes personales nunca recurren a él. La ruta de Jobs no ejecuta mandatos de grupo.

## Inscripción personal

En un diario de gestión nuevo sin permisos de creación de hijos, añade este campo a la configuración del coordinador.

```json
{"governance":{"profile":"personal","owner":"user/ana","allowOwnerConfirmation":true,"transitionReviewer":"user/lee","organizationalReviewers":["user/pat"]}}
```

Usa credenciales distintas para las funciones de Ana como propietaria y como solicitante. Debe aceptar la propiedad de cada uno de los tres actores. Si se habilita de forma explícita, una sesión de propietaria con verificación reciente puede enviar `confirm` a la ruta de decisiones. La auditoría registra `owner_confirmation` con cero votos independientes. Compartir y patrocinar siguen deshabilitados.

Solo la persona propietaria puede proponer `{"type":"organizational"}`. Solo el revisor de transición inscrito puede consultar y aprobar esa propuesta como revisor. No recibe permisos de revisión continuos. Los revisores de la organización designados adquieren su función cuando se confirma el cambio. Mantén la configuración inicial al reiniciar. Sustituirla no permite cambiar de perfil.

## Cambiar un catálogo nativo

Inscribe primero una [policyConfig](README.es.md) local explícita. Solo el operador puede proponer un catálogo nuevo. Avanza la revisión del catálogo y todas sus asignaciones al siguiente número del catálogo. Conserva al menos un revisor de catálogo autorizado. Esta ruta no añade revisores de catálogo ni cambia proveedores externos.

Examina las 228 pruebas sintéticas y las entradas de política reconstruidas para un máximo de 16 operaciones recientes. Un resultado no disponible o una ampliación observada de permisos bloquea la activación. La comparación solo aporta pruebas para las entradas examinadas. Un revisor independiente autorizado por el catálogo vigente debe aprobar el resumen exacto. Una reversión requiere otra revisión con las mismas reglas. El archivo inicial permanece fijado. El diario almacena el catálogo aprobado y el coordinador lo vuelve a compilar al reiniciar. Comprueba la revisión y los resúmenes vigentes en `GET /v1alpha1/integrations`.
