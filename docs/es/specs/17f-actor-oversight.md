# Especificación 17f · Supervisión y respuesta a incidentes

**Propuesta · 28 de diciembre de 2026** · [Diseño de actores](17-actor-extensions.md) · [Plan de implementación](17a-actor-implementation.md#pruebas-de-supervisión) · [Casos de prueba](../../specs/17-oversight-cases.json) · [Inglés](../../specs/17f-actor-oversight.md)

**La supervisión es una tarea que puede asumir una persona, un servicio o un agente de IA.** Su prioridad es detectar acciones peligrosas, avisar a las personas adecuadas y limitar los daños. Empezar con una persona de guardia y unas pocas reglas deterministas en el coordinador. Un contenedor ordinario con lógica propia o heurísticas puede usar la misma interfaz. No se necesita un modelo, un contenedor auxiliar privilegiado ni un nuevo servicio de litek8s.

## Primera configuración funcional

Ejecutar `service/watch` en un contenedor ordinario con identidad de servicio registrada y titular humano propios. Asignarlo a `agent/support` en un inquilino. Permitirle leer registros depurados, eventos de monitorización y denegaciones de política de ese actor, comunicar un hallazgo, avisar al responsable configurado y cancelar **solo la ejecución afectada**. No requiere token de Kubernetes, volumen compartido, montaje de registros del anfitrión ni acceso a la sesión del otro actor.

Usar las vinculaciones existentes del ejecutor y la pasarela para asociar entradas de registro con actor, ejecución, intento y UID de Pod verificados. Filtrar en el origen de confianza y entregar las entradas permitidas o referencias acotadas mediante `GET /events`. Volver a comprobar el acceso al abrir una referencia. Descartar entradas ambiguas. Nunca autorizar a partir del contenido del registro o sus etiquetas. Tratar una coincidencia en texto no fiable como indicio. Verificar el evento subyacente antes de actuar.

Esta es la primera prueba de entrega. Los supervisores adicionales, el análisis de IA, la revisión automática y el escalado en varias etapas son opcionales.

## Configurar un actor existente

1. **Elegir quién supervisa qué.** Seleccionar una persona, un servicio registrado en un contenedor o un agente y un ámbito como el equipo de soporte, una ejecución o una carga gestionada. Mostrar su acceso efectivo, las señales que faltan y el responsable humano.
2. **Elegir una regla y una respuesta.** Partir de una regla predefinida para transferencias bloqueadas repetidas, cambios inesperados en cargas o gastos inusuales. Previsualizar hallazgos de ejemplo en modo `observe`. Elegir una [ruta de notificación del componente](17g-notification-routes.md#configuración-y-control) y activar `alert`. Habilitar `contain` solo para intervenciones concretas ya probadas.
3. **Revisar y activar.** Mostrar los datos exactos, destinatarios, acciones permitidas y vencimiento. Autorizar el cambio mediante la revisión habitual de permisos. Consultar el último evento, cobertura, bloqueos activos e historial de auditoría. Permitir que operadores autorizados prueben, limiten, pausen, revoquen o restauren una configuración anterior. La reversión vuelve a comprobar los permisos vigentes. Desactivar la supervisión impide nuevas intervenciones y conserva los bloqueos y pruebas pendientes.

Usar la misma configuración para los tres tipos de actor. Un servicio de reglas existente puede ejecutar heurísticas en su propio lenguaje. Una persona solo necesita la bandeja con acceso limitado. Un agente existente usa su entorno y permisos habituales de herramientas. La opción predeterminada no requiere otro tipo de actor, despliegue, llamada a un modelo, base de datos ni interfaz de gestión independiente.

## Un incidente con tres participantes

Un agente de soporte puede consultar existencias en West. Intenta enviar el resultado a un destino no autorizado. La pasarela rechaza la transferencia inmediatamente, incluso sin supervisión.

1. Un **servicio de reglas** cuenta las transferencias distintas denegadas en ese intento. En este ejemplo, la tercera en 60 segundos abre un solo incidente. El coordinador verifica las denegaciones registradas y, según una política de respuesta explícita, pausa nuevos envíos de ese intento. El servicio de inventario y los demás usuarios siguen trabajando.
2. Un **agente de IA** opcional agrupa solicitudes de herramientas relacionadas, las compara con la finalidad aprobada y cita los eventos que sustentan su recomendación. Solo ve campos depurados y no puede contactar con el destino, modificar la regla ni levantar la pausa.
3. La **persona de guardia** recibe un aviso breve, comprueba las pruebas y decide si cancela la ejecución o solicita la recuperación. Si la causa fue un error de configuración, registrar la corrección y exigir una nueva autorización antes de reanudar el trabajo. Acusar recibo del aviso mantiene la pausa.

Cualquiera de estos actores puede supervisar por separado. Una persona puede comunicar un problema directamente. Un contenedor puede funcionar sin asistente de IA. Varios observadores pueden cubrir el mismo objetivo sin adquirir los permisos de los demás.

## Asignar autoridad explícitamente

Dar a cada asignación un ID y revisión, inquilino, identidad del supervisor, responsable humano, finalidad, actores o cargas incluidos, fuentes y campos permitidos, límites de respuesta, destinatarios, plazo de escalado y vencimiento. Exigir la aceptación habitual del titular, los límites de los padres y los controles de delegación. Resolver los turnos del grupo a personas autorizadas vigentes. Ampliar el uso al grupo nunca amplía la supervisión automáticamente.

| Permiso | Facultades |
| --- | --- |
| Observar | Leer registros, métricas, eventos o pruebas de incidentes seleccionados. Conceder cada clase de datos por separado. |
| Informar y avisar | Aportar pruebas y recomendaciones. Enviar alertas depuradas solo a destinatarios preconfigurados. |
| Intervenir | Solicitar una acción concreta y acotada sobre un objetivo verificado. Conceder por separado pausa, cancelación y revocación de sesión. |
| Recuperar | Levantar un bloqueo concreto tras revisarlo. Exigir una persona independiente autorizada para bloqueos de seguridad. |
| Revisar solicitudes | Decidir solo los pasos asignados explícitamente por la política de la acción. Este permiso está desactivado de forma predeterminada. |

Una relación de supervisión por sí sola no concede estos permisos. El actor observado no puede elegir a su revisor, cambiar la cobertura, ocultar pruebas ni levantar su propio bloqueo. Auditar cambios de permisos, reglas, imagen o revisión del modelo del supervisor y rutas de alerta. Comunicar cambios y pérdida de cobertura a un destinatario independiente. Excluir las notificaciones de un incidente de las entradas de la regla que las generó.

## Qué se puede observar

| Sujeto | Pruebas útiles | Límite |
| --- | --- | --- |
| Persona o cuenta de servicio | Eventos verificados de acceso y sesión, cambios de permisos, patrones de aprobación inusuales y solicitudes denegadas repetidas | Solo actividad inscrita de proveedores autorizados e interfaces gobernadas. Distinguir al iniciador, la persona representada y el servicio ejecutor. Sin grabar escritorios ni elaborar perfiles generales de usuarios. |
| Agente o servicio SaaS | Llamadas solicitadas y reales a herramientas, MCP, API y modelos, clase de destino, gasto acumulado, delegación, comprobantes y denegaciones | Comparar la operación con la finalidad y presupuesto aprobados. El relato del propio agente sobre su conducta no es de confianza. |
| Contenedor o microVM | UID del Pod, ID del contenedor, reinicios, cambios de imagen, picos de consumo, conexiones bloqueadas y eventos opcionales de procesos | Indicar las señales exactas del entorno. Las métricas del anfitrión no demuestran qué se ejecutó dentro del invitado. Exigir una fuente validada en el invitado para su actividad. |

Usar el [registro de auditoría de litek8s](../audit.md) y las [métricas y alertas](../observability.md) cuando estén habilitados. Un adaptador de confianza del clúster filtra los registros **antes** de entrar en el sistema de actores. El administrador del clúster controla la incorporación. Los Pods e instalaciones de Helm ocultos no aportan eventos, recuentos ni identificadores. `readOnly` solo permite las observaciones aprobadas. Cambiar una carga exige `fullControl` y un permiso independiente de respuesta. Retirar un Pod termina la observación y las intervenciones pendientes para ese UID. Nunca seguir un nombre reutilizado.

Empezar con [metadatos de auditoría de Kubernetes](https://kubernetes.io/docs/tasks/debug/debug-cluster/audit/). Eliminar parámetros de consulta, credenciales, instrucciones originales, argumentos de comandos y contenido de mensajes. Para obtener más visibilidad en Linux, consumir opcionalmente [eventos de Falco](https://falco.org/docs/concepts/event-sources/) mediante el mismo filtro y vigilar [eventos perdidos](https://falco.org/docs/concepts/event-sources/kernel/dropped-events/). Mantener los privilegios de los sensores del anfitrión fuera de los contenedores supervisores. Informar a los usuarios afectados sobre cobertura, lagunas y conservación. Limitar, auditar y hacer caducar el acceso a pruebas y resúmenes derivados.

## De la observación a la respuesta

1. **Verificar la fuente.** Autenticar al emisor. Registrar inquilino, fuente, ID de evento, secuencia, horas de ocurrencia y recepción, sujeto, operación, ejecución, generación del intento e identidad de carga cuando corresponda. Vincular cada hallazgo con pruebas y una regla o análisis versionado. Deduplicar reintentos y etapas de auditoría de la misma acción. Nunca usar un objetivo indicado por el solicitante ni texto de un registro como comando.
2. **Clasificar.** Una heurística, pico de recursos o recomendación de modelo puede generar una alerta. Para la contención automática exigir una regla determinista preautorizada basada en hechos verificados de forma independiente. Una fuente obligatoria ausente u obsoleta bloquea acciones y revisiones automáticas dependientes hasta resincronizarla. La pérdida de una fuente opcional genera un aviso de cobertura. El silencio nunca demuestra seguridad.
3. **Avisar.** Guardar juntos el incidente y las entregas pendientes. En la bandeja autenticada, explicar a titulares y responsables autorizados qué ocurrió, qué se detuvo, qué sigue incierto y cuándo responder. Evitar destinatarios implicados. Reintentar entregas fallidas, agrupar repeticiones y escalar incidentes sin acuse a un suplente designado. Los límites de frecuencia deben preservar el primer aviso, los aumentos de gravedad y las pruebas. Una entrega fallida no impide la contención.
4. **Contener.** Volver a comprobar identidad del objetivo, revisión de la asignación, política de respuesta y estado del incidente. Serializar el bloqueo con la adjudicación del envío en el registro del coordinador. Si gana el bloqueo, impedir nuevas adjudicaciones. Si ya se adjudicó el envío, mantener la reserva y conciliar el comprobante. Pausar no deshace una solicitud enviada ni detiene el trabajo local de CPU. Registrar por separado resultados solicitados, aplicados y verificados. Canalizar las paradas de cargas del sistema de actores por los controles habituales del ejecutor. Nunca eliminar datos, desactivar globalmente a una persona ni reescribir privilegios del clúster de forma automática.
5. **Recuperar.** Registrar revisor, motivo, corrección y resultado verificado. Resolver solo el bloqueo seleccionado. Los demás persisten incluso tras reiniciar. Al vencer el plazo de revisión, escalar bloqueos pendientes. Nunca reanudar por espera agotada, caducidad del permiso o periodo sin incidentes. Revalidar dependencias y emitir un nuevo intento cuando se haya invalidado el anterior.

## Reutilizar el sistema de actores

Representar la supervisión mediante una asignación versionada con los permisos existentes. Un incidente es una vista correlacionada de eventos del registro, solicitudes y resultados. Reutilizar la [API de actores](17-actor-extensions.md#interfaces-y-consistencia) y sus controles de acceso.

| Tarea | Mecanismo existente que reutilizar |
| --- | --- |
| Configurar o retirar | Vista previa de acceso y `POST /actors/{id}/changes`. Aplicar titularidad, ámbito, vencimiento y revocación como a los demás permisos. |
| Observar | `GET /events` con cursor autorizado, observaciones del ejecutor y alertas existentes del clúster. Volver a comprobar el ámbito al reproducir eventos. |
| Informar e investigar | Registrar un hallazgo tipado como acción del catálogo mediante `POST /operations` o `operation_propose` de MCP. Vincular las pruebas verificadas a la cronología y la bandeja. Tratar las sugerencias como datos. |
| Intervenir y recuperar | Usar comprobaciones de política al adjudicar, suspensión, `POST /runs/{id}/cancel` y limpieza del ejecutor. Tramitar la recuperación mediante la revisión existente. |
| Revisar | Usar `POST /requests/{id}/decisions` con los controles habituales de independencia, revisión y nivel de garantía. |

Limitar la lógica nueva a la plantilla de asignación, correlación de pruebas, correspondencia entre reglas y respuestas permitidas y cualquier control pendiente de bloqueo por intento. Mostrar en la vista previa si no se admite la pausa. Nunca sustituirla implícitamente por cancelación. Mantener análisis y avisos fuera de la transacción de adjudicación. Los supervisores no reciben credenciales directas del registro, clúster ni proveedor.

## Explicar qué ocurrió y por qué

Usar el registro existente de solo anexado y la exportación de pruebas. Dar un ID estable a cada observación, decisión y efecto y vincularlo a su causa, revisión de la asignación y ejecución. Registrar hora, inquilino, solicitante verificado, actor representado, objetivo y generación, autoridad, referencias a pruebas, revisión de política o regla, **código de motivo y explicación en lenguaje claro**, acción solicitada y resultado observado. Registrar los valores decisivos, como recuento, umbral y ventana temporal. Exigir un motivo a los operadores humanos. Guardar la recomendación de IA con las pruebas citadas y la versión del modelo. Nunca exigir el razonamiento privado del modelo.

Incluir cambios de asignación, acceso a registros, lagunas de cobertura, propuestas rechazadas, decisiones de no actuar, alertas, reintentos, acuses, intervenciones manuales y recuperación. Mostrar los valores anteriores y posteriores de configuración y permisos. Vincular el registro de decisión al cambio de estado autorizado en la misma transacción. Si no se puede confirmar el registro, rechazar nuevas acciones privilegiadas y aprobaciones automáticas. Mantener disponibles los controles existentes y los de emergencia con auditoría independiente.

**Ejemplo de cronología de una ejecución**

| Evento | Motivo y pruebas |
| --- | --- |
| La pasarela rechazó las transferencias A, B y C | El destino quedaba fuera de la consulta de existencias de West aprobada. No se enviaron datos por esta ruta. |
| El supervisor solicitó la cancelación | `denial_threshold`. La revisión 4 de la regla contó tres denegaciones distintas en 60 segundos. La revisión 7 de la asignación permite cancelar esta ejecución. |
| El coordinador bloqueó trabajo nuevo | `cancel_authorized`. El intento vigente coincidía. Una operación anterior aún espera un comprobante. |
| Seguridad recibió un aviso | La ruta crítica del componente eligió la bandeja de seguridad. Un responsable acusó recibo antes del plazo del SMS, por lo que el emisor lo omitió. |
| El ejecutor verificó la terminación | Se detuvo el Pod con el UID asignado. La operación anterior sigue en estado `unknown` hasta conciliar su comprobante. |

Los revisores autorizados deben poder reconstruir la secuencia sin acceso en vivo al supervisor. Conservar puntos de control firmados y auditar el acceso a pruebas. Aplicar ocultación de campos y plazos de conservación a la cronología. Marcar lagunas explícitamente y nunca deducir que la contención tuvo éxito porque se aceptó una solicitud.

## Avisar a una persona

Usar [rutas de notificación compartidas](17g-notification-routes.md) para incidentes, lagunas de cobertura y solicitudes de revisión. Compartir el calendario de escalado con las alertas de salud del clúster y de los actores. Configurar por separado canales, contactos y suplentes de cada componente. El acuse detiene los avisos de ese episodio. No puede levantar un bloqueo, silenciar una alerta del clúster ni aprobar trabajo.

## Revisión automática opcional

Mantener desactivada la aprobación automática de forma predeterminada. Un servicio revisor autorizado por separado puede satisfacer un paso apto para automatización en solicitudes de bajo riesgo enumeradas explícitamente, como una única consulta de totales de inventario no sensibles en West. Exigir pruebas positivas de la acción exacta, campos, versión del objetivo, finalidad, límite, vencimiento y autoridad vigente. Vincular la decisión a una revisión y resumen criptográfico de solicitud, registrar la regla y volver a comprobarla al adjudicar.

Un buen historial puede ayudar a priorizar revisiones. Nunca establece permisos. La falta de pruebas, un incidente relevante sin resolver o una solicitud modificada impiden la aprobación automática. Preservar denegaciones y votos humanos obligatorios. Excluir autoaprobación, cambios de privilegios, excepciones, publicación externa y acciones destructivas. Una recomendación de IA no cuenta como decisión humana.

## Fundamentos del diseño

- [NIST SP 800-61 Rev. 3](https://csrc.nist.gov/pubs/sp/800/61/r3/final) relaciona detección, respuesta y recuperación. Probar fallos de avisos y recuperación segura junto con la detección.
- La [guía de OWASP sobre autonomía excesiva](https://genai.owasp.org/llm2026/llm032026-excessive-agency/) recomienda herramientas acotadas, intervención gradual y revisión humana para acciones de gran impacto.
- El [preprint sobre evaluación de la detección de usos indebidos](https://arxiv.org/abs/2610.07089) distingue reconocer una secuencia dañina de detectarla a tiempo. Además de incidentes omitidos y falsas alarmas, medir si el hallazgo llegó antes del primer efecto que se podía evitar.
