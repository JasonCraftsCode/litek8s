# Especificación 17g · Rutas de notificación compartidas

**Propuesta · 28 de diciembre de 2026** · [Alertas del clúster](../observability.md) · [Supervisión de actores](17f-actor-oversight.md) · [Ruta de ejemplo](../../specs/17-notification-route.yaml) · [Inglés](../../specs/17g-notification-routes.md)

**Compartir la lógica de encaminamiento y configurar la entrega por componente.** Una caída de nodo, un ejecutor de actores bloqueado y un incidente de seguridad pueden seguir el mismo calendario de escalado y llegar a distintas personas por canales diferentes. Cada fuente conserva sus propias pruebas, permisos y estado del incidente. Compartir una ruta nunca da al servicio de actores acceso al flujo de alertas del clúster.

## Configuración y control

**Reutilizar la entrega existente de forma predeterminada.** Mantener [`AlertRule` y `AlertReceiver`](../observability.md) para las alertas del clúster. Permitir que la monitorización de actores y la supervisión publiquen mediante el registro y la exportación de eventos del coordinador al mismo sistema de notificación aprobado con credenciales independientes. Reutilizar su agenda, turnos, reintentos y acuses cuando se admitan. Ese sistema puede asumir la función de encaminamiento. La instalación básica no añade servicio de encaminamiento, base de datos ni interfaz gráfica.

1. **Elegir** un componente, evento y receptor o ruta existente. Para un destino único, ofrecer una plantilla de una etapa. Si ya están seleccionados componente y evento, el operador solo indica la referencia al destino autorizado.
2. **Previsualizar** la coincidencia efectiva, destinatarios enmascarados, alternativas, capacidades ausentes y cambios respecto a la revisión activa. No enviar nada. Ofrecer una prueba sintética independiente para esa vinculación.
3. **Activar** la revisión comprobada. Mostrar última entrega, próximo escalado y fallos. Permitir que operadores autorizados silencien con vencimiento, cambien contactos, desactiven o reviertan un componente sin editar el calendario compartido. Auditar cada cambio. Silenciar las notificaciones mantiene activos la detección y los controles.

Usar la API del sistema responsable para los cambios, con los mismos controles en cualquier CLI. Reservar la administración de receptores del clúster a su administrador. Un webhook sencillo puede ser válido para entregas sin admitir acuses humanos. Ofrecer solo capacidades verificadas. Añadir un adaptador ligero para una capacidad ausente antes de considerar un emisor independiente.

## Una ruta con emisores independientes

El operador publica una ruta reutilizable con etapas identificadas, plazos y reglas de acuse. La [configuración de ejemplo](../../specs/17-notification-route.yaml) vincula tres componentes a `critical-on-call`. Ilustra el sistema de encaminamiento propuesto y no puede aplicarse a Kubernetes.

| Componente | Aviso inicial | Seguimiento a los 2 y 5 minutos |
| --- | --- | --- |
| `node-health` | Correo de guardia de infraestructura | SMS y después llamada al responsable de infraestructura |
| `runner-health` | Canal de Slack de operaciones | Correo de operaciones y después SMS |
| `transfer-oversight` | Correo y canal privado de Slack de seguridad | SMS y después llamada al responsable de seguridad |

**Ajustes del componente.** Un administrador autorizado vincula emisor, ámbito, componente, tipo de evento y gravedad a una ruta. Para cada etapa, incluidos suplentes y escalado final, elegir los canales y referencias exactas de destino. Cada referencia se resuelve en la agenda del componente a un correo verificado, número de SMS, número de voz, espacio de trabajo y canal de Slack o destino aprobado. Guardar las credenciales del proveedor por separado. Varios componentes de un emisor pueden tener vinculaciones distintas.

Validar todas las etapas obligatorias y rechazar coincidencias ambiguas. No hay contactos globales implícitos. Reutilizar un grupo de contactos solo mediante concesión explícita. Si falta un destino o se revoca, mostrar el fallo de entrega y usar solo la alternativa autorizada de ese componente. Nunca tomar destinatarios de otro componente. Previsualizar, probar, modificar y revertir una vinculación sin cambiar las demás.

### Entradas

| Emisor | Entrada al sistema de encaminamiento | Fuente de verdad |
| --- | --- | --- |
| Monitorización del clúster | [Webhook de `AlertReceiver`](../observability.md) acotado con JSON de Alertmanager v4, por ejemplo `KubeNodeNotReady` | litek8s evalúa reglas, silencios y resolución. Las cargas ajenas a la gestión de actores permanecen en el dominio administrativo del clúster. |
| Monitorización general de `litek8s-actors` | Ejecutor no disponible, registro lleno, pasarela en mal estado, costes excesivos o flujo de eventos obsoleto | El monitor autorizado del sitio o inquilino controla la alerta. Una comprobación externa al despliegue de actores detecta una caída completa. |
| [Supervisión](17f-actor-oversight.md) | Apertura, escalado o resolución de un incidente con referencia opaca | El coordinador controla pruebas, bloqueos y recuperación. Una aprobación pendiente puede usar otra ruta menos intrusiva. |

**Despliegue.** Conservar la autonomía de las alertas del clúster. Los receptores actuales de webhook, ntfy y Telegram siguen funcionando. Para entregas compartidas usar un servicio de guardia existente o un pequeño emisor opcional con cola persistente, independiente del coordinador de actores. Usar uno por dominio de confianza, con almacenamiento o instancias separados cuando los administradores no puedan compartir la custodia. No se exige contenedor auxiliar por carga ni cambios en litek8s. Mantener una alternativa independiente si falla el encaminamiento y una comprobación de actividad externa para caídas del sitio.

**Acceso.** Autenticar a cada emisor por separado. Obtener ámbito y componente de la vinculación autenticada y las correspondencias aprobadas en origen. Ignorar cambios de ruta enviados por el solicitante. Rechazar tipos, destinos y gravedades sin vincular. Un administrador de actores solo puede elegir una ruta ofrecida explícitamente al inquilino. Nunca conceder acceso a objetos receptores del clúster, secretos del proveedor, tráfico de otros emisores ni una agenda compartida. Auditar cambios de ruta y envíos en sus propios ámbitos. Revocar una vinculación sin afectar a las demás fuentes.

## Ejemplo de escalado

Para un incidente crítico de `transfer-oversight`, la [ruta de ejemplo](../../specs/17-notification-route.yaml) usa estos plazos configurables. Resolver titular y suplente a contactos verificados que hayan aceptado recibir avisos. Comprobar que la audiencia de un canal compartido esté autorizada. Omitir a un responsable implicado. Los avisos ordinarios pueden respetar horarios de descanso. Las rutas críticas necesitan cobertura continua.

| Tiempo sin acuse | Acción |
| --- | --- |
| Inmediatamente | Enviar correo al responsable principal y publicar en el canal privado de Slack aprobado. |
| 2 minutos | Enviar un SMS al responsable principal. |
| 5 minutos | Llamar al responsable principal con un mensaje grabado breve. |
| 10 minutos | Llamar y enviar correo al suplente. |
| 15 minutos | Marcar el episodio sin acuse y contactar una vez con un operador por una ruta independiente. Evitar bucles de encaminamiento. |

Adelantar la etapa siguiente si todos los canales de una etapa fallan definitivamente. Un reintento, aviso repetido o reinicio nunca pone el reloj a cero. Cancelar los avisos pendientes tras un acuse autorizado o resolución verificada. Un aumento de gravedad inicia un nuevo escalado con la nueva gravedad. Un fallo de entrega nunca impide la contención inmediata.

Un responsable autenticado puede acusar recibo de un episodio en el sistema de encaminamiento o mediante una integración autorizada del origen. Registrar quién, cuándo y para qué revisión. Una llamada contestada puede haber llegado al buzón de voz. El éxito del proveedor, una respuesta de chat o la vista previa de un enlace no confirman un acuse humano. El acuse solo detiene avisos. Un [silencio del clúster](../observability.md#silences-y-acks), la resolución de un incidente, el levantamiento de un bloqueo y una aprobación de negocio requieren cada uno su propia autoridad en el sistema responsable.

## Contrato de entrega

1. **Normalizar al recibir.** Procesar por separado cada alerta de un [lote del webhook del clúster](../../../src/obs/notify.rs). Usar emisor, ámbito, componente, `fingerprint` y `startsAt` para distinguir episodios. Para alertas de actores usar emisor, inquilino, componente, tipo de evento e ID estable de episodio con revisión monótona. Agrupar repeticiones dentro de esa identidad. Ignorar reaperturas obsoletas y resoluciones tardías de episodios anteriores. Nunca agrupar solo por nombre de alerta.
2. **Proteger el contenido.** Los webhooks del clúster pueden incluir etiquetas y anotaciones. Recibirlos en un filtro de confianza del clúster cuando el sistema de encaminamiento quede fuera de ese ámbito. Reenviar solo campos aprobados. Usar plantillas fijas con gravedad, referencia opaca e instrucciones para abrir el origen autenticado. Omitir detalles sensibles de asuntos, canales, pantallas bloqueadas y buzón de voz. Los emisores no pueden indicar URL, contactos ni mensajes arbitrarios.
3. **Programar de forma persistente.** Guardar episodio, revisiones de ruta y vinculación del componente, etapa, referencia del destinatario y envíos pendientes antes de confirmar la recepción. Los emisores de actores registran el evento saliente junto al cambio de origen. Mantener ID de entrega estables, reintentos limitados con espera creciente y cuotas independientes por emisor, incluido el gasto de SMS y llamadas. Volver a comprobar vinculaciones, elegibilidad y estado del episodio antes de cada envío. Conciliar entregas inciertas cuando se admita. Mostrar la incertidumbre y evitar reintentos de pago a ciegas.
4. **Informar de resultados.** Distinguir en cola, aceptado por el proveedor, entregado si se conoce, fallido, incierto, con acuse humano y resuelto en origen. Autenticar [las devoluciones de llamada del proveedor](https://www.twilio.com/docs/usage/webhooks/webhooks-security), rechazar repeticiones y vincularlas a la entrega. Mostrar presupuestos agotados o proveedores no disponibles por una vía independiente. Ofrecer simulación con canales y plazos permitidos. Las pruebas explícitas de entrega usan datos sintéticos y un contacto designado para pruebas.

**Auditoría de entregas.** Vincular cada intento con el evento de origen. Registrar componente, regla coincidente, revisiones de ruta y vinculación, destino enmascarado, hora, referencia del proveedor, resultado y motivo del envío, supresión, reintento o escalado. Registrar quién cambió la ruta o acusó recibo del episodio y por qué. Devolver al origen solo una referencia de entrega acotada. Conservar [la cronología de supervisión](17f-actor-oversight.md#explicar-qué-ocurrió-y-por-qué) sin exportar detalles ajenos del clúster.

## Adaptadores y validación

Reutilizar [webhooks HTTPS autenticados](../observability.md) o [envío de correo con TLS](https://www.rfc-editor.org/rfc/rfc8314.html). Añadir [Slack](https://docs.slack.dev/messaging/sending-messages-using-incoming-webhooks/), [SMS](https://www.twilio.com/docs/messaging/guides/track-outbound-message-status) y [voz](https://www.twilio.com/docs/voice/api/call-resource) mediante adaptadores intercambiables o un servicio de guardia existente. Mantener los secretos en el emisor. Un [Alertmanager](https://prometheus.io/docs/alerting/latest/alertmanager/) compartido puede agrupar y encaminar alertas. Asignar un solo sistema responsable de cada calendario de escalado.

Ejecutar las [pruebas de integración](17a-actor-implementation.md#pruebas-de-supervisión) con reloj simulado y receptores locales. Demostrar la entrega del clúster con el servicio de actores detenido, verificar acuses independientes entre emisores y probar alternativas antes de activar canales de pago.
