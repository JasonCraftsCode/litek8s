# Evidencia, acuse y conservación

[English](AUDIT.md) · [Despliegue](deploy/README.es.md) · [Pruebas de fallos](tests/common/witness.rs)

La evidencia esencial siempre está activa. El coordinador enlaza eventos por organización, posición y resumen. Conserva decisiones, revisiones, saldos y referencias de recibos. Los cambios de gobierno guardan resúmenes de los motivos de texto libre y de las políticas sustituidas. Protege el diario, la base de identidad, el historial de inventario, la réplica y las claves. Conserva el historial esencial mientras sea necesario para impedir repeticiones, liquidar o recuperar.

## Testigo independiente

En el coordinador, configura `auditKey` con la clave pública Ed25519 en hexadecimal. Fija un cliente mTLS separado como `service/auditor` con el rol `auditor`. Solo puede leer evidencia y acusar recibo de reservas. Al inscribirse, la clave pública queda fijada en el diario. El reinicio falla si se retira o sustituye. Aloja la réplica en una máquina con administración independiente. Solo esa máquina tiene la semilla de firma dedicada de 32 bytes, codificada en 64 dígitos hexadecimales en un archivo restringido. Su configuración se parece a la siguiente.

```json
{"tenant":"shop-8","database":"mirror.db","signingKey":"witness.hex",
 "coordinator":{"url":"https://coordinator.actors-system.svc:8443","ca":"actor-ca.pem","identity":"auditor.pem"}}
```

Ejecuta `litek8s-actors witness --config witness.json` periódicamente bajo el supervisor del custodio. Cada ciclo lee hasta 256 entradas, comprueba la cadena desde la última posición firmada, confirma el punto de control y la cola de salida y envía los acuses. Tras una interrupción se reintentan solo las entregas pendientes. Vigila el retraso, los fallos y las respuestas obsoletas. Programa los ciclos con margen dentro de los cinco minutos de revisión. Usa `--export` para verificar y exportar la cadena local sin conexión. Protege las exportaciones como la réplica.

El trabajador espera la firma independiente antes de enviar la continuación. El coordinador comprueba otra vez el intento, la autoridad, la revisión y las retenciones vigentes en la transacción de emisión. Sin firma no hay permiso de envío. La cancelación o el vencimiento pueden liberar una reserva sin emitir. Una vez emitida, una respuesta perdida exige conciliación con el proveedor. Un prefijo firmado por sí solo no demuestra la ausencia de eventos posteriores ni autoriza la conmutación. Custodia el punto final de recuperación de forma independiente.

Deriva la clave pública en el host del testigo con `litek8s-actors witness-key --signing-key witness.hex`. La salida contiene solo `publicKey`. Comprueba su valor por un canal independiente antes de registrarla en el coordinador.

## Captura opcional

Configura una base de datos privada separada y una clave aleatoria AES-256 dedicada codificada en 64 dígitos hexadecimales. Añade el objeto `capture` al coordinador. La prueba de inventario permite el siguiente ámbito exacto con selección de West o East, sujeto, lectores, dirección y conservación de hasta 30 días.

```json
{"database":"private/captures.db","encryptionKey":"private/capture.hex",
 "policy":{"tenant":"shop-8","level":"forensic","purpose":"inventoryDispute",
 "readers":["user/lee"],"retentionSeconds":3600,"required":true,"subject":"user/ana",
 "order":"R-17","sku":"SKU-42","warehouse":"West","inputs":true,"outputs":true}}
```

La política forma parte del resumen de la propuesta. El revisor ve el ámbito antes de aprobar. El nivel detallado (`detailed`) registra acción, fase, revisión y estado. El nivel forense añade pedido, almacén, SKU y cantidad revisados en la entrada y unidades liquidadas y coste en la salida. El único propósito admitido en la propuesta es `fulfil-R-17`. La proyección excluye datos sin procesar, claves de solicitud, credenciales, razonamiento del modelo y texto libre. AES-GCM vincula cada entrada a la política, operación, intención, referencia y vencimiento. El diario solo recibe referencias opacas y eventos de acceso.

Un fallo en una captura de entrada obligatoria impide la emisión. Las omisiones opcionales generan eventos. Un fallo al conservar la salida no puede revertir un efecto del proveedor ni impedir su liquidación. Lee mediante `GET /v1alpha1/operations/{id}/evidence` con un propietario o revisor designado y vigente y verificación reciente. El acceso caduca al vencer el plazo. La purga se ejecuta al usar el diario y cada cinco segundos mientras esté activa. Mantén la limpieza durante la retirada y elimina las copias de respaldo por separado al vencer. Nunca reutilices la clave para otra organización, diario, firma o respaldo. Comprueba las [pruebas de aislamiento, redacción y vencimiento](src/store/capture.rs) antes de habilitar el perfil.

## Reenviar una exportación firmada

Ejecuta `litek8s-actors witness --config witness.json --export > snapshot.json` con la cuenta del custodio. Transfiere el historial firmado completo a un servicio restringido. Solo necesita la clave pública del testigo. Separa la base de datos, las credenciales TLS y el destino privado por inquilino y canal.

```json
{"tenant":"shop-8","channel":"billing","database":"usage-outbox.db",
 "witnessKey":"<64 dígitos hexadecimales>","destination":{"url":"https://billing.internal",
 "ca":"billing-ca.pem","identity":"usage-client.pem"}}
```

Ejecuta `litek8s-actors relay --config usage.json --evidence snapshot.json`. Cada ciclo verifica hasta 16 MiB de historial completo e intenta hasta 64 entregas pendientes. La base fija el inquilino, canal, origen de destino, raíces de confianza, certificado cliente y clave pública del testigo. Se rechazan bifurcaciones, retrocesos, cambios de vinculación y redirecciones. Antes de cambiar de destino drena el anterior y concilia los recibos. Protege la base y la instantánea como evidencia.

El canal `billing` envía las unidades finales y millonésimas enteras a `/v1alpha1/billing/usage`. Un canal `inbox` separado envía solo un aviso de cambio y el inquilino a `/v1alpha1/inbox/changed`. Vuelve a consultar las solicitudes autorizadas antes de mostrar detalles. Ninguno acepta destinos indicados por la tarea ni concede permisos de revisión. El receptor debe deduplicar `deliveryId` atómicamente, rechazar un `digest` distinto y devolver HTTP 200 con exactamente `{"deliveryId":"…","digest":"…","accepted":true}`. Al perder una respuesta se repite la misma entrega. Conserva el registro de deduplicación mientras pueda repetirse. Consulta la [prueba del receptor](tests/common/relay.rs).

### Avisos de supervisión y cobertura

Usa dos bases y dos certificados de cliente distintos para [el emisor privado](NOTIFICATIONS.es.md). El canal `oversight` publica el inicio y cierre de incidentes autorizados como `oversight.incident`. El canal `health` envía cambios y vencimientos de permisos de supervisión, pérdidas y recuperaciones de cobertura y revisiones vencidas como `actors.alert` al responsable independiente. El emisor resuelve el destino a partir del certificado y el plan aprobado. El relé omite los datos de la carga, el texto de los registros y los datos de contacto.

```json
{"tenant":"shop-8","channel":"oversight","database":"incidents.db",
 "witnessKey":"<64 hex digits>","destination":{"url":"https://127.0.0.1:19447",
 "ca":"sender-ca.pem","identity":"oversight-publisher.pem"}}
```

El relé envía los avisos a `POST /v1/events` y guarda el `deliveryRef` devuelto en la tabla `receipts`. El comprobante confirma la aceptación del emisor. Comprueba por separado la entrega y el acuse humano en el historial del emisor. El canal conserva los envíos pendientes si hay un fallo. Ejecuta el testigo y ambos relés con un intervalo inferior al plazo de revisión más corto y supervisa el retraso desde fuera. La consulta periódica del testigo o de la bandeja autorizada detecta los vencimientos. Un aviso pendiente o un acuse nunca levanta una retención.

## Restaurar el diario SQLite

Usa estos comandos sin conexión solo con el proveedor sintético. Protege por separado la copia, el directorio vigente, el libro de inventario y el punto de control final. Usa una semilla y una clave pública Ed25519 independientes, en archivos de 64 dígitos hexadecimales. El archivo vigente es un objeto [Authority](src/domain/mod.rs) obtenido de una fuente independiente de confianza. Un diario antiguo no sirve como fuente.

```sh
umask 077
litek8s-actors custody snapshot --journal "$SOURCE" --output "$BACKUP"
# Antes del cambio detén los envíos, drena trabajadores y verifica la generación del origen y el proveedor.
litek8s-actors custody seal --tenant "$TENANT" --generation "$GENERATION" --journal "$SOURCE" \
  --inventory "$INVENTORY" --custody "$CUSTODY" --signing-key "$SEED"
litek8s-actors custody recover --tenant "$TENANT" --backup "$BACKUP" --inventory "$INVENTORY" \
  --custody "$CUSTODY" --public-key "$PUBLIC" --live-authority "$CURRENT"
```

La instantánea bloquea a todos los inquilinos en un archivo nuevo. **El sellado retira el origen drenado** y avanza la generación. La recuperación modifica la copia bloqueada. Conserva un original protegido. Comprueba la generación resultante, saldos, conciliación de respuestas perdidas y revocaciones antes de reactivar los envíos por separado. Si hay lagunas, mantén el bloqueo y recupera las pruebas independientes. Consulta las [pruebas de interrupción](tests/boundaries.rs) y los [límites de PostgreSQL](POSTGRES.es.md).
