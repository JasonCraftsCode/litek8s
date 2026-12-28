# Rutas de notificación compartidas en la interfaz local

[English](NOTIFICATIONS.md) · [Especificación 17g](../../docs/es/specs/17g-notification-routes.md) · [Asignaciones de ejemplo](contract/17-notification-route.yaml) · [Supervisión](AUDIT.es.md)

El ejecutable opcional `notify` tiene su propio diario privado. No puede abrir el diario de actores ni conceder una aprobación de negocio. Este perfil usa tres agendas sintéticas independientes y un calendario común de escalado. Quedan sin validar las cuentas reales de Slack, correo, SMS y voz, los gastos reales, los destinos de Internet y la disponibilidad en producción. Los receptores actuales de litek8s conservan su configuración y funcionan sin instalar el emisor.

## Verificar el perfil

Ejecuta desde la raíz del repositorio en Linux o macOS. Las pruebas crean autoridades de certificación y claves privadas temporales, escuchas locales y bases de datos desechables.

```sh
m=extensions/actors/Cargo.toml
dev/cargo run --locked --manifest-path "$m" --bin notify -- trial
dev/cargo test --locked --manifest-path "$m" --lib notifications::
dev/cargo test --locked --release --manifest-path "$m" --test notifications -- --nocapture --test-threads=1
```

El [reloj simulado](src/notifications/trial.rs) exige todos los [casos de aviso](contract/17-oversight-cases.json) hasta el segundo 900. Comprueba el canal, el destinatario y el momento exacto del mensaje serializado. El caso sin respuesta envía siete avisos en los segundos 0, 120, 300, 600 y 900. El fallo de ambos canales iniciales adelanta el SMS al segundo 4. Los demás plazos se mantienen. Contestar una llamada nunca confirma la atención de un episodio.

Las [pruebas de procesos](tests/notifications.rs) inician receptores independientes por CLI en un socket Unix privado y un extremo HTTPS con autenticación mutua. Verifican la entrega del clúster sin el servicio de actores, el cambio exclusivo de la asignación del ejecutor, la retirada de acceso, la repetición de confirmaciones, el historial enmascarado y el reinicio. Ninguna prueba contacta con servicios públicos.

## Ejecutar un emisor aislado

Usa rutas absolutas dentro de un directorio privado con modo `0700`. Prepara una CA de clientes dedicada y un certificado TLS de servidor con la IP de escucha en los nombres alternativos. Registra certificados de cliente distintos. Cada huella es el SHA-256 hexadecimal en minúscula del certificado final en DER. Sustituye los marcadores e incluye solo los publicadores y operadores de esta instancia. Separa los procesos y almacenes de dominios de confianza independientes.

```json
{
  "listen": "127.0.0.1:9450",
  "db": "/private/trial/sender.db",
  "ca": "/private/trial/clients.pem",
  "cert": "/private/trial/server.pem",
  "key": "/private/trial/server.key",
  "receiver": "/private/trial/sock",
  "publishers": {
    "cluster-west": "<cluster pin>",
    "actors-shop-8": "<health pin>",
    "oversight-shop-8": "<oversight pin>"
  },
  "principals": [
    {"subject":"ops","component":"runner-health","role":"admin","pin":"<admin pin>"},
    {"subject":"duty","component":"runner-health","role":"responder","pin":"<human pin>"},
    {"subject":"adapter","component":"runner-health","role":"provider","pin":"<provider pin>"},
    {"subject":"probe","component":"runner-health","role":"monitor","pin":"<monitor pin>"}
  ]
}
```

Inicia el receptor y el emisor en terminales independientes. Usa una ruta nueva de socket en cada prueba. Mantén separadas las bases de datos. El servicio rechaza una base existente con otro identificador de aplicación o un resumen de ruta distinto. Para rotar un certificado o retirar un publicador, reinicia la escucha con la configuración revisada. Deshabilita primero el componente para detener los avisos en cola.

```sh
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml --bin notify -- \
  receiver --socket /private/trial/sock --db /private/trial/sink.db
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml --bin notify -- \
  serve --config /private/trial/sender.json
```

Para HTTPS sustituye `receiver` del emisor por `{"address":"127.0.0.1:9451","ca":"/private/trial/receiver-ca.pem","identity":"/private/trial/delivery.pem"}`. El archivo de identidad combina el certificado saliente y la clave. Ejecuta `notify webhook --config /private/trial/webhook.json` en el terminal del receptor. Esa configuración requiere `listen`, `ca`, `cert`, `key`, `db` y `sender`, la huella del certificado saliente independiente. El emisor siempre publica en `/v1/deliver`. No usa redirecciones, proxies, raíces del sistema ni reintentos HTTP automáticos. El receptor registra un mensaje por identificador y solo confirma la aceptación local del proveedor.

### Instalar un plan de rutas revisado

Por defecto cada uno de los [tres componentes](contract/17-notification-route.yaml) tiene un publicador independiente. Para revisar otro calendario, copia el YAML y aumenta `route.revision`. Conserva los nombres y el orden de las etapas. Establece plazos estrictamente crecientes desde cero hasta `ackDeadlineSeconds` dentro de un día. Para asignar ambos componentes de actores a un publicador, cambia explícitamente `publisher` a `actors-shop-8` en la asignación de `transfer-oversight`, aumenta su `revision` y elimina la huella del publicador sin uso en la configuración del emisor. El permiso cubre exactamente dos tipos distintos en el mismo inquilino. La credencial del clúster se mantiene separada. Revisa los cambios de destinatarios con la agenda sintética del componente y aumenta la revisión de la asignación.

Calcula la huella de los bytes finales del YAML con `shasum -a 256 /private/trial/route.yaml` o `sha256sum`. Instala el archivo revisado y configura `"routePlan":{"path":"/private/trial/route.yaml","sha256":"<hexadecimal en minúsculas>"}` en la raíz de la configuración del emisor y dentro de la [configuración de supervisión](policies/OVERSIGHT.es.md) del coordinador. Conserva el plan original para los episodios activos. Un plan diferente exige otro diario. Concilia el trabajo pendiente antes de retirar la instancia anterior.

El emisor comprueba el resumen revisado al recibir un incidente nuevo y antes de cada entrega. Sustituir o restaurar los contactos detiene los avisos de supervisión aún sin enviar. Volver a habilitar la asignación no los reproduce. Revisa los permisos afectados con la nueva revisión de destinatarios. Los silencios, exclusiones, saltos del responsable principal y cuotas solo afectan a los contactos revisados. El control `bypassPrimary` bloquea también la confirmación del responsable principal. Usa un responsable de reserva registrado por separado con `"backup":true` para confirmar durante la exclusión. Cada publicador comparte una cuota diaria entre sus propios componentes. Cada operador solo puede consultar el consumo de su componente.

### API de publicación y respuesta

Envía solicitudes POST con TLS 1.3, autenticación mutua y `Content-Type: application/json`. El registro del certificado determina el componente y el inquilino. El cliente no puede elegir su propio ámbito, URL, cuerpo del mensaje ni contactos.

| Ruta | Operación autorizada |
| --- | --- |
| `/v1/events` | La monitorización usa `{"kind":"actors.alert","severity":"critical","episode":"e-41","revision":1,"state":"open"}`. La supervisión usa `oversight.incident`, el certificado registrado y el valor exacto de `bindingDigest` del evento de origen firmado. Envía `resolved` con una revisión superior. La respuesta contiene solo `deliveryRef`. |
| `/v1/alerts` | La integración de confianza del clúster envía un lote de Alertmanager v4. Cada entrada necesita huella, hora de inicio RFC 3339, estado y etiqueta de gravedad. Las demás etiquetas, anotaciones, URL e indicaciones del receptor se descartan aquí. Un receptor limitado a autenticación de portador necesita un adaptador mTLS de confianza en el clúster. |
| `/v1/ack` | El responsable envía `{"deliveryRef":"<ref>","revision":1,"reason":"triaged"}`. Solo detiene avisos futuros. |
| `/v1/callback` | El proveedor indica `id`, `providerRef`, un `event` único y un `outcome` de `delivered`, `failed` o `answered` para voz. El emisor verifica la asignación, el envío y el identificador del recibo. |
| `/v1/health` | Un monitor independiente envía `{}` para consultar el número de envíos en cola, fallidos e inciertos y el siguiente plazo. Supervisa el extremo desde fuera del despliegue. Mantén una ruta independiente ante fallos del emisor o del sitio. |

### Administración de componentes

El administrador envía `{"action":"preset","target":"operations/runner-secondary"}` a `/v1/preview`. La respuesta compara las revisiones activa y propuesta con destinatarios enmascarados, plazos, cuotas, elegibilidad y capacidades ausentes. La vista previa no envía avisos. Para activar el cambio, envía `{"change":{"action":"preset","target":"operations/runner-secondary"},"review":"<digest>","reason":"shift-change"}` a `/v1/apply`. Las revisiones obsoletas fallan. El ajuste cambia solo el destino inicial. Usa `replace` con `stage`, `channel` y `target` para un contacto. Cada destino debe pertenecer ya a la agenda del componente.

El mismo proceso de vista previa y aplicación admite `mute` con `until` como hora Unix hasta un día después, `disable` con `disabled`, `exclude` con `target` y `excluded`, `bypassPrimary` con `implicated`, `quota` con unidades diarias de `sms`, `voice` y `total`, y `offerWarning` con `enabled`. Elevar una advertencia admitida a crítica inicia un calendario nuevo. Restaura destinatarios con `rollback` y `revision`. Se conservan las exclusiones y los presupuestos. La prueba explícita `/v1/test` con `{}` solo llega al contacto de prueba designado. Lee `/v1/status` con `{}` o `{"after":100}` para obtener hasta 100 entradas de auditoría del componente, la asignación actual, las unidades gastadas y el último envío.

El emisor registra la reserva antes de acceder a la red. Solo un rechazo definitivo permite reintentos tras 5 y 15 segundos. Un envío incierto conserva sus unidades y exige una confirmación coincidente. El administrador puede consultar envíos pendientes, fallidos e inciertos sin acceder a las pruebas de otro componente.

## Una medición local de la compilación optimizada

La [prueba registrada en macOS arm64](trials/notify-macos-arm64.json) presentó 25 eventos en cada modo. Ambos procesos permanecieron desplegados. Deshabilitar la asignación impidió el ingreso. Habilitarla produjo 25 entregas aceptadas y 100 avisos de seguimiento pendientes. Cada entrega consumió una unidad total sintética. No se usaron unidades de pago.

| Asignación | RSS del emisor en KiB, reposo / ráfaga / final | RSS del receptor en KiB, reposo / ráfaga / final | Base del emisor, antes / después en bytes |
| --- | --- | --- | --- |
| Deshabilitada | 11.728 / 12.000 / 12.320 | 8.256 / 8.256 / 8.256 | 73.728 / 73.728 |
| Habilitada | 11.904 / 12.208 / 13.536 | 8.240 / 8.240 / 8.672 | 73.728 / 270.336 |

Son muestras individuales de una prueba con socket Unix privado. La prueba en Linux también mide PSS. La confirmación real del personal de guardia, la cobertura continua, el consentimiento de los responsables, las tarifas y la resiliencia fuera del host requieren pruebas independientes.
