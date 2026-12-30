# Especificación 17j · Registro y retención de eventos y métricas

**Propuesta · 29 de diciembre de 2026** · [Panel](17h-actor-dashboard.md) · [Plan de entrega](17i-dashboard-implementation.md) · [Observabilidad actual](../observability.md) · [Inglés](../../specs/17j-telemetry-retention.md)

**Conservar información útil sobre fallos recientes aunque se dispare el volumen de depuración.** Ofrecer los mismos controles administrativos para litek8s y litek8s-actors. Cada sistema aplica su política con el panel cerrado. Las cifras son propuestas iniciales para pruebas en equipos pequeños. Las instalaciones existentes conservan sus ajustes hasta que un administrador revise y active una política.

## Qué registrar

En **Capacidad → Registros y métricas**, elegir sede, ubicación de almacenamiento y componente. Separar los ajustes de las fuentes del clúster y de los actores. Ofrecer la misma política en la interfaz administrativa del sistema responsable. Exigir el permiso correspondiente para cada destino. El permiso para configurar una fuente no da acceso a sus datos. Un clúster sin actores debe funcionar de forma independiente.

1. **Elegir fuente y ámbito.** Por ejemplo, nodo, espacio de nombres, carga, coordinador, ejecutor o ruta registrada de la pasarela. Ofrecer solo identificadores verificados, señales admitidas y campos permitidos. Respetar la asignación de la sede y el ámbito del inquilino.
2. **Elegir el disparador.** Admitir registro continuo, gravedad, resultado, tipo de evento, umbral de una métrica durante un plazo y activación manual con caducidad. Configurar la ventana, pausa entre activaciones, tasa y límite de bytes. La repetición del disparador no puede prolongar indefinidamente la captura intensiva. Antes de guardar, mostrar qué regla se aplica a un evento de prueba.
3. **Elegir el detalle.** Para registros seleccionar campos, gravedad y muestreo. Para métricas, series, etiquetas permitidas, intervalo y agregaciones. Limitar cantidad y renovación de series. Un disparador puede activar una regla de registros y otra de métricas con caducidades distintas. Capturar solo detalle futuro salvo que se active expresamente un búfer previo acotado y contabilizado.
4. **Fijar antigüedad máxima y almacenamiento máximo** por regla, incluido cada nivel de métricas, y por separado para el conjunto de registros y el de métricas. Admitir días o periodos menores y límites en MiB o GiB. Aplicar el vencimiento más próximo y todos los topes de bytes superiores. La retención es un máximo. Mostrar cobertura real y lagunas.

### Valores iniciales propuestos

Partir de máximos de 7 días para registros y 90 días para métricas. Los porcentajes dividen la asignación de registros o métricas de cada componente. Mostrar los bytes calculados junto a cada porcentaje. Permitir sustituir porcentajes por topes absolutos, fijar prioridades y desactivar reglas opcionales. Rechazar reservas que en conjunto excedan el presupuesto superior.

| Disparador de registros | Detalle predeterminado | Antigüedad máx. | Máx. de registros |
| --- | --- | ---: | ---: |
| Error, operación fallida o tiempo de espera agotado | Cada caso dentro del límite de tasa, con hora, fuente, estado, motivo, duración y referencia autorizada de correlación | 7 días | 50% |
| Advertencia | Los mismos campos depurados | 3 días | 20% |
| Actividad ordinaria | Resúmenes del ciclo de vida y muestra del 1% de llamadas gestionadas correctas | 1 día | 20% |
| Depuración | Desactivada hasta habilitarla para un destino concreto, 15 min por activación | 6 horas | 10% |

| Regla de métricas | Registro predeterminado | Antigüedad máx. | Máx. de métricas |
| --- | --- | ---: | ---: |
| Actual | Series seleccionadas de recursos y estado cada 10 s | 6 horas | 40% |
| Reciente | Agregaciones de 1 min | 7 días | 30% |
| Largo plazo | Agregaciones de 10 min | 90 días | 20% |
| Incidente | Desactivada hasta configurarla, por ejemplo, medir indicadores del ejecutor cada 5 s durante 10 min tras agotarse el tiempo de espera | 6 horas | 10% |

**Ejemplo.** Si se agota el tiempo de espera del ejecutor, conservar el resumen del fallo hasta siete días. El administrador también puede activar 15 minutos de depuración de esa ejecución con límites de 6 horas y 8 MiB, y las métricas de incidente anteriores con límites de 1 día y 4 MiB. La depuración termina automáticamente aunque se repita el fallo. El muestreo básico continúa.

Guardar una copia del evento por destino. Aplicar primero los permisos de campo más restrictivos. Conservar el resumen de mayor prioridad y separar los campos adicionales de menor duración bajo su propia regla. Eliminar muestras de métricas duplicadas. Resolver empates por orden configurado. La depuración nunca debe prolongar la conservación de detalles sensibles al asociarlos a un error. Excluir credenciales, cabeceras sensibles, instrucciones al modelo y cuerpos de los ajustes iniciales. Evitar identificadores de llamadas individuales en etiquetas de métricas.

## Espacio disponible para diagnóstico

Contabilizar una sola vez cada sistema de archivos físico, aunque lo compartan un agente de nodo, un servidor de API y un despliegue de actores. Comprobar también límites inferiores de volumen o cuota. Una autoridad de la sede distribuye presupuestos de bytes sin solapamiento entre los escritores. Si no se verifica la capacidad compartida, exigir asignaciones explícitas acotadas antes del crecimiento automático. Ningún escritor puede apropiarse por su cuenta del saldo de otro.

| Cantidad | Significado |
| --- | --- |
| F | Bytes disponibles para el escritor según los límites del sistema de archivos y de cuota |
| U | Bytes ya asignados a los registros y métricas gestionados de este conjunto, incluidos segmentos activos, índices y registro de escritura anticipada de métricas |
| R | Espacio libre protegido. Usar el mayor entre el 10% de la capacidad utilizable y el mínimo de espacio libre o de desalojo de la sede. Añadir compromisos de almacenamiento de Pods y otros componentes de este conjunto aún sin consumir ni cubrir. |
| W | Espacio de trabajo pendiente para el máximo de escrituras, rotaciones, puntos de control y compactaciones simultáneos permitidos. Acotar la concurrencia y determinar la necesidad antes de habilitar el escritor. |

Calcular la **capacidad segura** como `S = max(0, F + U − R − W)`. Sumar U evita que el diagnóstico existente reduzca repetidamente su propio presupuesto. Contar una sola vez cada reserva compartida. Cuando los archivos temporales ocupen espacio, reducir F y W en esa cantidad. Excluir esos archivos de U. Evaluar cada cuota por separado con sus valores correspondientes de F, U, R y W.

- **Automático** usa `min(S, máximo configurado, max(mínimo preferido, floor(S / 10)))`. Partir de un mínimo preferido de 32 MiB y un máximo de 1 GiB por conjunto. El espacio protegido tiene prioridad sobre el mínimo, incluso si hay que reducirlo a cero.
- **Fijo** usa `min(S, máximo configurado)`. Ambos modos respetan las señales de presión y asignaciones en curso. Rechazar límites negativos, niveles incompatibles y configuraciones sin límite.
- Dividir inicialmente el presupuesto a partes iguales entre componentes activos y después entre registros y métricas activos de cada componente. Distribuir cada parte entre sus escritores en la sede. Permitir asignaciones explícitas. Dejar sin usar el resto del redondeo. Indicar espacio insuficiente si no cabe un segmento utilizable o un punto de control seguro.
- Recalcular al cambiar almacenamiento o reservas y durante el mantenimiento existente. Reducir de inmediato. Ampliar solo tras un minuto de recuperación estable. Acotar las comprobaciones entre observaciones. Bloquear el crecimiento con información obsoleta o ausente. Detener escrituras opcionales cuando no se pueda comprobar la seguridad.

**Ejemplo en MiB.** Con F = 5000, U = 200, R = 1000 y W = 104, S = 4096. Redondeado hacia abajo a MiB enteros para este ejemplo, el límite automático es de 409 MiB. Si un Pod nuevo necesita otros 3072 MiB de almacenamiento aún sin consumir, S baja a 1024 y el límite a 102 MiB. Los 200 MiB almacenados superan ya el límite. Recuperar espacio antes de admitir más datos. Reducir el compromiso pendiente a medida que el Pod consuma la reserva.

## Prioridad de escritura

Aplicar estos umbrales a cada presupuesto superior. Contar los bytes comprometidos con escritores concurrentes antes de admitir otro lote. Proteger R y el espacio pendiente de mantenimiento incluso en modo fijo.

| Estado | Acción |
| --- | --- |
| Por debajo del 80% | Priorizar nuevas escrituras. Retirar registros caducados en lotes acotados en segundo plano. |
| Al 80% | Iniciar limpieza en segundo plano hasta alcanzar el 70%. Ceder el paso a escrituras mientras quepa el siguiente lote. El 20% restante absorbe llegadas durante la limpieza. Nunca reutilizar para ello el espacio de trabajo protegido. |
| Al 95%, o antes si el siguiente lote vulneraría un límite o el espacio protegido | Priorizar la limpieza. Pausar primero depuración, muestreo de éxitos y capturas intensivas de incidentes. Volver a la prioridad normal por debajo del 80% una vez recuperados el espacio libre y los inodos. |
| Sin espacio seguro, sin inodos o con fallos de limpieza | Rechazar lotes que no quepan. Contar descartes por regla y motivo, mostrar lagunas y emitir una señal de estado con tasa limitada fuera del almacén lleno. Nunca bloquear cargas por diagnóstico opcional. |

Calcular la caducidad a partir de la hora fiable de registro, incluso tras reinicios. Ocultar de inmediato los registros caducados. Liberar primero segmentos vencidos y después los más antiguos de la regla admisible de menor prioridad dentro del presupuesto afectado. Proteger resúmenes de errores y métricas básicas frente a depuración y capturas intensivas. El espacio de depuración lleno no permite eliminar errores de otra regla. Bajo presión sostenida retirar errores antiguos para admitir nuevos. Acotar colas y reintentos. Si un presupuesto baja del uso actual, mantener el nuevo límite y mostrar el exceso hasta que la limpieza lo elimine. Reconocer espacio liberado solo tras confirmarlo, teniendo en cuenta lectores abiertos y borrados fallidos.

## Responsabilidad del almacenamiento y despliegue

- **Registros de litek8s.** La [limpieza actual del archivo](../../../src/obs/logs.rs) se aplica a archivos completos de contenedores eliminados. Conservar rotación CRI activa y acceso ordinario a registros. Mantener los límites de archivos sin clasificar y contabilizar el espacio. Usar segmentos acotados separados para registros de diagnóstico seleccionados con distinta retención. Evitar deducir la gravedad de stderr, duplicar flujos completos o prometer borrado por línea en archivos mixtos.
- **Métricas.** Ampliar el [mantenimiento por niveles](../../../src/obs/tsdb/mod.rs) con cómputo de bytes y limpieza bajo presión. Conservar límites de memoria y series. Agrupar datos con reglas de retención compatibles. Sellar y agregar de forma segura antes de eliminar bloques originales. Proteger archivos de recuperación. Si el mantenimiento no puede avanzar, indicar pérdida de cobertura y conservar las entradas actuales necesarias para planificación, escalado automático y alertas.
- **Actores.** Aplicar la política solo al diagnóstico opcional y la telemetría admitida de la pasarela. Mantener decisiones, aprobaciones, retenciones de saldo, comprobantes, capturas obligatorias, historial de auditoría y registros de recuperación bajo sus propias reglas. Conservar controles de evidencia obligatoria. Proteger el espacio comprometido para ellos. Nunca borrar archivos de otro componente.
- **Administración.** Previsualizar la política efectiva, uso actual, eliminaciones previstas y límite determinante por destino. Exigir confirmación sobre la revisión vigente. Auditar cambios, mostrar revisiones aplicadas y señalar fallos parciales. Reducir un tope puede descartar historial definitivamente. Revertir solo cambia los registros futuros.

## Comprobaciones de aceptación

Usar reloj fijo y simular disco, cuotas e inodos antes de probar en una sede desechable. Repetir con cada componente por separado, ambos compartiendo disco y volúmenes separados.

1. Agotar el tiempo de espera durante la depuración. Verificar un único error depurado, caducidad separada de detalles y límites de métricas independientes. Reiniciar a mitad del periodo. Comprobar que los disparadores duplicados respetan el plazo y la pausa originales.
2. Alcanzar primero la antigüedad y después, en otra prueba, los bytes para registros y cada nivel de métricas. Comprobar caducidad inmediata en consultas, limpieza física acotada y datos agregados intactos. Conservar un archivo CRI mixto y una evidencia de auditoría obligatoria.
3. Con 100 MiB de presupuesto probar 79, 80 y 95 MiB y después enviar dos lotes simultáneos de 4 MiB al llegar a 94 MiB. Nunca admitir ambos sin liberar espacio. Probar un lector abierto, un fallo de borrado, disco lleno, compactación interrumpida y recuperación sin bucle de reintentos.
4. Reproducir el ejemplo del Pod. Fijar S en 200, 12 y 0 MiB y comprobar topes de 32, 12 y 0 MiB. Verificar tope fijo, cuota menor, escritores compartidos y recuperación sostenida. El clúster aplica su política sin instalar actores ni abrir el navegador.
5. Rechazar una edición obsoleta y el acceso entre inquilinos sin permiso. Medir latencia de escritura, velocidad de limpieza, máximos de disco y memoria, muestras descartadas e impacto en Pods bajo carga antes de adoptar los ajustes.
