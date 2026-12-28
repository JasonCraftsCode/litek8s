# Exigir una revisión firmada para una consulta de existencias en West

Esta prueba opcional añade una decisión automática al inicio de una ejecución que ya cuenta con aprobación humana independiente. Si se omite `stockReview`, siguen vigentes los controles habituales de inicio y lectura. Al activarlo, las consultas se limitan al único caso sintético que se muestra a continuación. La decisión no permite iniciar trabajo, contar como voto humano, aprobar excepciones, autorizar escrituras ni anular una denegación. El Job y el conector siguen necesitando sus credenciales habituales y la prueba vigente de gestión del Pod.

## Registrar el servicio revisor

Use el perfil `trusted-http` en `shop-8` con responsables que hayan aceptado Support, Stock e Inventory. [Asigne la supervisión](OVERSIGHT.es.md) a `service/watch` para esta ejecución o para todo Support. Incluya tanto `monitoring` como `denials`. El revisor es un servicio independiente. Su responsable debe ser la persona titular actual de Stock, con identidad canónica y certificado de titular registrado. Debe ser una persona distinta de quien posee Support, de quien solicita el trabajo y de quien aprueba su inicio.

Añada el siguiente bloque a la configuración del coordinador. Proporcione una clave pública Ed25519 exclusiva de 64 dígitos hexadecimales. No se admiten las claves de auditoría, salida de responsables o retirada de inquilinos. Mantenga la clave privada fuera del sitio y de sus cargas de trabajo. Cree `stock-decisions.json` junto a la configuración del coordinador con el contenido inicial `{}`. Manténgalo separado del archivo de pruebas del verificador de Pods. Permita solo al revisor publicarlo mediante sustitución atómica. Use un archivo normal de 128 KiB como máximo, sin claves JSON duplicadas.

```json
{
  "stockReview": {
    "reviewer": "service/stock-review",
    "owner": "user/sam",
    "publicKey": "<64 hex digits>",
    "decisionsFile": "stock-decisions.json"
  }
}
```

Revise la regla, la clave pública, los límites y los datos de entrada en la solicitud antes de aprobar el inicio. Eliminar esta configuración o cambiar la clave no permite eludir la revisión para esa ejecución. Cada nueva ejecución necesita una nueva decisión.

## Publicar la decisión exacta

Verifique de forma independiente la aprobación de inicio, la solicitud, la autoridad vigente, la ubicación y la observación de buen estado antes de firmar. El archivo siguiente es ilustrativo. Sustituya los marcadores y los valores de ejemplo por los del intento activo. Conserve la clave de solicitud original. Use segundos Unix para las horas. Firme con Ed25519 la codificación UTF-8 según JSON Canonicalization Scheme (JCS) del arreglo `["litek8s-actors/stock-review/v1", statement]`. Use el objeto de la declaración como segundo elemento.

```json
{
  "<attempt>": {
    "statement": {
      "decision": "approve", "rule": "west-stock-totals@1",
      "reviewer": "service/stock-review", "owner": "user/sam",
      "tenant": "shop-8", "actor": "agent/support", "initiator": "user/ana",
      "runId": "<run>", "requestRevision": 2, "requestDigest": "<approved launch digest>",
      "request": {
        "action": "inventory.lookup@1", "requestKey": "<request key>",
        "target": {"order": "R-17", "revision": 6, "warehouse": "West"},
        "arguments": {"sku": "SKU-42", "quantity": 1},
        "purpose": {"id": "fulfil-R-17", "revision": 1}
      },
      "destination": "service/inventory",
      "fields": ["order", "revision", "sku", "warehouse", "available"],
      "maximumReads": 1, "maximumMicros": 0,
      "policyRevision": 27, "authorityDigest": "<SHA-256 hex of JCS launch.intent.authority>",
      "generation": 1, "attempt": "<attempt>", "attemptGeneration": 1,
      "podUid": "<Pod UID>", "grantRevision": 4, "healthEvidence": "<observation eventId>",
      "issuedAt": 1900000000, "expiresAt": 1900000010
    },
    "signature": "<128 hex digits>"
  }
}
```

Use la revisión de inicio posterior a la aprobación humana y su resumen. El objeto `request` debe coincidir con `approvedInput` del inicio. Use la generación del escritor, la generación real del intento y la revisión vigente del permiso sobre el Pod. La última observación de monitorización de la asignación actual debe ser `workerHealthy` de `service/verifier`, para el mismo intento, Pod y permiso, y posterior a cualquier resincronización. Use el identificador de evento proyectado de esa observación. Debe tener como máximo 30 segundos de antigüedad al usarla y ser anterior o simultánea a la emisión. La decisión firmada caduca en un máximo de 30 segundos desde la emisión y a más tardar cuando venza el primero de los plazos de inicio, de carga de trabajo y de supervisión.

## Denegación y recuperación

- Un perfil no válido, la falta de registro del responsable o del supervisor, una clave no utilizable, un archivo mal formado o compartido con el verificador impiden el arranque. Al leer, la falta o alteración de campos, una firma incorrecta, la caducidad y las pruebas ausentes o incompatibles impiden la autorización. Una denegación firmada no concede derechos.
- El coordinador vuelve a comprobar la autoridad vigente, la aprobación humana, la cobertura, la asignación, el Pod activo y la operación antes de registrar la lectura del catálogo. Un sitio suspendido, una política obsoleta, un cambio de destino, una cancelación, un permiso revocado, una interrupción de la fuente o un bloqueo impiden la aprobación. Todo hallazgo, aviso, bloqueo o indicador adverso previo para este intento también impide la revisión automática. Resuelva el incidente con el procedimiento humano habitual e inicie otro intento.
- Si falla la comprobación automática, se devuelve 403 y se registra `stockReviewRefused` con el motivo `stock_review_unverified`. Los controles previos de transporte, carga de trabajo o política pueden denegar la solicitud antes de la revisión automática. El servicio conserva sus errores habituales de falta de disponibilidad.
- Si se autoriza, el diario confirma en una transacción `stockReview` (regla, resumen de la declaración firmada, vínculos con la solicitud y la operación), la fuente del catálogo y `stockRead`. La reversión no deja ninguna autorización. Tras la confirmación, se deniega un segundo uso incluso si se reinicia el servicio o se pierde la respuesta. El conector solo puede devolver los cinco campos de existencias indicados. No se reserva una ejecución de efectos ni se genera un cargo o recibo.

Ejecute `dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --lib stock_review::` desde la raíz del repositorio. Las pruebas usan una clave de firma temporal, observaciones sintéticas de la carga de trabajo y un diario local real. Cubren el verificador y el control de lectura. Quedan pendientes el despliegue de un servicio de firma independiente, la entrega de pruebas al mismo y una prueba en un clúster activo.
