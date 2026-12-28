# Asignar la supervisión de Soporte

La supervisión está desactivada por defecto. Un certificado distinto identifica a cada supervisor en la interfaz privada de gestión. El registro limita lo que puede proponer el propietario. La observación y la intervención solo se habilitan tras una revisión independiente.

## Registrar a los participantes

Parte del sitio habitual de actores, con propietarios aceptados para Soporte, Existencias e Inventario y un revisor independiente. El ejemplo usa `shop-8`, la propietaria `user/mira` y el revisor `user/lee`. El perfil de gestión permite probar el registro y las lecturas limitadas. El perfil HTTP de confianza también permite proponer medidas de contención sujetas a comprobaciones de la carga y la fuente activas. Quedan fuera de este perfil el gobierno personal, la revisión mediante emisor y la exigencia de varios revisores.

En las identidades TLS, configura para cada supervisor el SHA-256 de su propio certificado final, el inquilino del sitio y el rol `supervisor`. Las máquinas permitidas son `service/watch` y `agent/watch`. Una persona como `user/ben` debe ser una identidad canónica del inquilino y tener un `verifiedAt` verificado de forma independiente. Un directorio personalizado debe incluir `supervisor` entre sus roles. El propietario, el revisor y el operador administrativo usan sus propios certificados y una verificación humana reciente. Un supervisor no puede aprobar su asignación. Separa el entorno del supervisor de la carga supervisada. Entrega al supervisor solo sus propias credenciales de cliente de actores, sin credenciales del clúster, espacio compartido ni montaje de registros del anfitrión.

Añade un objeto `oversight` a la configuración del coordinador. Antes de desplegar, sustituye la revisión de ejemplo por el resumen medido de la versión exacta.

```json
{
  "oversight": {
    "route": "critical-on-call",
    "supervisors": [
      {
        "id": "service/watch",
        "owner": "user/mira",
        "revision": "sha256:<64 dígitos hexadecimales en minúscula>",
        "permissions": ["report", "notify", "pause", "cancel"]
      }
    ]
  }
}
```

Usa `human` como revisión de una persona. Para una máquina fija la versión del modelo o servicio. El registro conserva el valor fijado por el operador. No certifica la imagen en ejecución. Un agente de IA solo puede recibir `report` y `notify`. Omitir los permisos no autoriza ninguna respuesta. Todos los supervisores usan los mismos controles. Cada uno tiene una revisión de asignación independiente. Rotar su certificado, el del propietario, la versión o los límites de respuesta invalida su asignación activa y la revisión pendiente al iniciar el servicio.

## Previsualizar, revisar y activar

Las rutas siguientes usan `/v1alpha1`. Como propietario, revisor u operador, envía este cuerpo por POST a `/access/preview`. Sustituye la caducidad por un entero Unix dentro de las próximas 24 horas. Añade un identificador `run` de una ejecución activa para limitar el alcance u omítelo para cubrir Soporte. El cliente no puede indicar otro actor, destinatario, umbral ni autoridad.

```json
{
  "change": "proposeOversight",
  "supervisor": "service/watch",
  "revision": 0,
  "reason": "Detectar transferencias de existencias denegadas repetidas",
  "mode": "contain",
  "sources": ["logs", "monitoring", "denials"],
  "fields": ["marker", "reason"],
  "permissions": ["report", "notify", "pause", "cancel"],
  "expiresAt": 1900000000,
  "escalationSeconds": 300
}
```

- `observe` permite las señales filtradas seleccionadas y, opcionalmente, informar. `alert` requiere denegaciones y permiso de notificación. `contain` requiere monitorización, denegaciones y un permiso explícito de pausa o cancelación. Las intervenciones no son intercambiables. El plazo de escalado debe estar entre 30 y 900 segundos.
- El ejemplo describe tres transferencias distintas denegadas en 60 segundos. La vista previa no inicia una respuesta. Revisa las señales ausentes, los campos, la caducidad, los límites de respuesta y las [referencias del componente](../contract/17-notification-route.yaml). Si falta la vinculación del inquilino se deniega la autorización para notificar. Verifica por separado el remitente y sus contactos activos. La vista previa no certifica la entrega ni la cobertura en ejecución.
- El propietario actual de Soporte envía el mismo cuerpo por POST a `/actors/support/changes`. Esto acepta la responsabilidad humana y devuelve un resumen pendiente. Un revisor distinto consulta el alcance pendiente con `{"change":"inspectOversight"}` en esa ruta. En un plazo de cinco minutos envía `{"change":"reviewOversight","supervisor":"service/watch","revision":0,"digest":"<resumen pendiente>","decision":"approve","reason":"Alcance y límites verificados"}`. Usa `refuse` para descartar la propuesta. La aprobación vuelve a comprobar la política activa, el registro, la autoridad actual, la generación y la caducidad.
- Con el certificado del supervisor envía `{"profile":"oversight"}` por POST a `/access/preview` y consulta `GET /events`. No se concede acceso a toda la auditoría del actor ni derecho de voto. Un permiso no genera señales ni autoriza por sí mismo a modificar una carga.

## Cambiar o interrumpir el acceso

Usa la revisión actual de asignación para cada cambio. Propón un alcance menor mediante la misma revisión. Para suspender la cobertura inmediatamente, el operador o propietario envía por POST `{"change":"pauseOversight","supervisor":"service/watch","revision":1,"reason":"Investigación de pérdida de señal"}` a la ruta de cambios. Usa `revokeOversight` para eliminar el permiso y la configuración anterior. Ninguna de las dos acciones levanta bloqueos. El propietario puede proponer `restoreOversight` con el motivo y la revisión actual para volver a autorizar el alcance anterior aún válido después de una pausa o edición. La restauración siempre exige otra revisión independiente. La caducidad nunca elimina un bloqueo.

Ejecuta `dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --test tenants oversight::` desde la raíz del repositorio. Estas pruebas cubren mTLS privado, los tres tipos de supervisor y ciclos de autorización independientes. No certifican una imagen de producción, un productor de señales, la entrega externa ni el aislamiento del clúster.
