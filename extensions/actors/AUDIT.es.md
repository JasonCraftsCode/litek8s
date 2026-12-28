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
