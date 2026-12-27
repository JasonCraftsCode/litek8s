# Especificación 16u · Autoservicio y mantenimiento de aplicaciones

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16j](16j-agent-runs.md), [16m](16m-app-observability.md), [16p](16p-delivery.md)

La [vista previa sin conexión](../spec16-qualification.md) reproduce el fallo de fin de mes y separa la solicitud de diseño. El ejemplo muestra el cambio propuesto y aplica a los ajustes locales privados una decisión vigente firmada por el responsable. No puede aprobar cambios de código, publicar imágenes ni enviar correo.

## Empezar por quien usa la aplicación

Una contable informa de que el informe mensual omite el último día y solicita una nueva columna de totales. El agente abre dos casos vinculados. Reproduce el error de fechas en la revisión desplegada con facturas sintéticas, incluido un 29 de febrero. También genera una vista previa privada de la columna solicitada. La contable puede probar ambos cambios y ver qué mensajes se habrían enviado. Ningún cliente recibe correo.

Si la aplicación ya admite la columna, una persona autorizada puede guardar el diseño del informe sin esperar a un desarrollador. Si corregir el error de fechas requiere cambiar código, el agente entrega a un desarrollador una prueba que falla y una propuesta de corrección. La contable puede seguir usando el nuevo diseño aunque se rechace el parche. Registrar cada resultado por separado.

**Primera entrega.** Ejecutar este ejemplo en una sede desconectada desde una incidencia local hasta una vista previa con caducidad. Incluir un registro de acciones, una comparación con el resultado actual y un traspaso al desarrollador. Empezar con un agente programado mediante un guion y un servicio de correo simulado. Añadir en pruebas separadas un modelo local y un flujo real de entrega.

## Qué ofrece una aplicación

Distribuir un ejemplo versionado junto con la aplicación. Identificar revisión de origen y digest de imagen, ajustes admitidos, restricciones de entrada, roles permitidos, generador de datos de prueba, comandos de arranque y pruebas, servicios simulados, comprobaciones de salud y pasos de recuperación. Describir el alcance, los efectos previstos y la reversibilidad de cada acción. Asociar la versión aprobada con la desplegada. Una propuesta no puede redefinir los permisos o las pruebas que se usan para evaluarla.

Usar las interfaces públicas del gestor de incidencias, el servicio Git, la CI, el controlador de entrega y el almacén de telemetría existentes. Todos pueden alojarse en la propia sede. Permitir sustituir el flujo de trabajo y el modelo. Ejecutar Jobs aislados bajo demanda, liberar los recursos de ejecución inactivos y medir por separado inferencia, compilaciones y vistas previas. litek8s puede funcionar sin modelo ni base de datos de casos. Los despliegues ordinarios y la recuperación manual deben seguir funcionando si falla el agente.

## Quién puede autorizar un cambio

| Solicitud | Autorización predeterminada | Límite |
| --- | --- | --- |
| Explicar un fallo, reproducirlo o probar una función | Automática dentro de los permisos delegados del solicitante | Solo evidencias depuradas, datos sintéticos, vista previa privada y acciones simuladas. |
| Guardar un ajuste admitido | Usuario con el permiso correspondiente de la aplicación | Mostrar la diferencia exacta y los usuarios afectados. Validar mediante la API habitual de la aplicación y conservar el valor anterior para deshacer el cambio. |
| Instalar una actualización de seguridad aprobada | Controlador de actualizaciones existente según una política de mantenimiento publicada | Verificar origen, digest, destino y compatibilidad. Probar en un grupo piloto y detenerse si faltan indicadores de salud o empeoran. |
| Modificar código o añadir una función no admitida | Revisión del desarrollador por defecto, seguida de autorización de publicación | Una identidad de entrega independiente promueve el artefacto probado. Permitir correcciones automáticas solo bajo una política explícita, aplicada de forma independiente y limitada a una clase concreta de cambios. |
| Cambiar accesos, mover datos reales, alterar esquemas o ejecutar acciones irreversibles | Responsables designados de los sistemas y datos afectados | Detenerse para obtener una decisión aparte y un plan de recuperación. Denegar las operaciones no admitidas. |

El agente puede proponer un cambio y solicitar revisión. Un servicio independiente verifica la autoridad de quien aprueba y vincula cada decisión al caso, acción, argumentos, destino, revisión de partida, digest o configuración propuestos, versión de la política y caducidad. Comprobar de nuevo al ejecutar y rechazar cambios, revocaciones o reutilizaciones. El [indicador de confirmación de MCP](../../../src/mcp/guard.rs) es un argumento que proporciona quien llama. No acredita consentimiento humano. Aceptar una vista previa no concede permisos de producción.

## Del aviso al resultado verificado

1. **Recepción.** Aceptar comentarios, alertas de aplicaciones y hallazgos de seguridad. Autenticar el origen, eliminar duplicados y vincular cada caso a la aplicación, UID del espacio de nombres, informante y revisión observada. Tratar informes, adjuntos, contenido del repositorio, registros y resultados del modelo como entradas sin confianza. Restringir el acceso a hallazgos sensibles. Limitar reintentos y gasto por caso, incluidas las alertas que genere el propio agente.
2. **Reproducción.** Entregar a un entorno aislado nuevo solo las entradas autorizadas. Usar datos generados por defecto. Exigir permiso aparte, minimización y plazos de borrado para una muestra depurada. Sustituir correo, pagos y webhooks por servicios simulados que registren las acciones. Denegar destinos y credenciales reales aunque falle la simulación. Identificar las simulaciones y registrar lo que queda sin probar.
3. **Verificación.** Demostrar el fallo en la revisión original y su corrección en la candidata. Para una función nueva, acordar ejemplos y comprobar el comportamiento existente. Ejecutar pruebas protegidas con independencia de las ediciones propuestas. Ofrecer una vista previa privada con efectos previstos, limitaciones y opción de rechazo. Derivar a una persona los requisitos ambiguos, fallos sin reproducir, presupuestos agotados o garantías ausentes.
4. **Colaboración.** Conservar bajo un identificador de caso el ejemplo mínimo reproducible, evidencias depuradas, rama, diferencias, resultados de pruebas, dudas pendientes y próxima decisión solicitada. Un desarrollador puede asumir la responsabilidad, editar o trabajar con el agente. Revocar el permiso de escritura anterior antes del traspaso. Repetir pruebas y renovar aprobaciones si hay cambios. Liberar el entorno aislado durante la espera.
5. **Entrega y observación.** Usar [artefactos verificados](16h-artifact-trust.md) y el flujo de publicación actual. Comparar el despliegue piloto con la revisión anterior mediante el [resultado de salud del despliegue](16m-app-observability.md) y comprobaciones independientes de la aplicación. Pausar la promoción ante pruebas no concluyentes, incluido el tráfico insuficiente. Revertir solo si es seguro y, en caso contrario, avisar al responsable. Comunicar el resultado real al solicitante por el canal autorizado del caso. Conservar un registro de auditoría fuera del alcance de escritura del agente.

Para vigilar la seguridad, comparar avisos aprobados con los componentes y versiones desplegados. Mostrar las sedes afectadas, la evidencia disponible y los destinos sin verificar. Tras aplicar el parche, comprobar la versión realmente activa y repetir la comprobación original antes de cerrar el caso.

Delegar los parches del sistema en el [responsable de mantenimiento de máquinas](16q-fleet.md). Una sede desconectada puede usar artefactos aprobados sin conexión e inferencia local. Mostrar la antigüedad de las fuentes de avisos de seguridad y bloquear actualizaciones que requieran datos más recientes. Nunca enviar de forma implícita código, instrucciones o datos de clientes a un modelo externo.

**Prueba final.** Ejecutar el ejemplo sin acceso a la red pública. Verificar que la persona autorizada solo pueda cambiar el diseño permitido, el correo simulado permanezca en la sede y otro espacio de nombres no pueda leer la vista previa. Incluir una solicitud de permisos de despliegue en un informe y comprobar su denegación. Modificar el parche después de la aprobación y rechazar el permiso anterior. Probar el traspaso al desarrollador, un despliegue correcto, un piloto fallido y una vista previa caducada. Reiniciar el flujo a mitad de publicación y verificar un despliegue por operación aprobada. Sustituir el agente sin perder el historial del caso ni repetir efectos.

## Código y pruebas

[Herramientas de agentes](../agents.md) · [Pruebas de MCP](../../../tests/mcp.rs) · [Pruebas de observabilidad](../../../tests/obs_api.rs) · [Ejemplo de entrega](../../../examples/platform/README.md)
