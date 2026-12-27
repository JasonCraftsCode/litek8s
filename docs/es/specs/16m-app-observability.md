# Especificación 16m · Salud del despliegue de una aplicación

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16a](16a-capacity-benchmarks.md), [16c](16c-namespace-isolation.md)

## ¿La nueva revisión ha provocado fallos en la aplicación?

Los Pods de un Deployment pueden estar Ready y devolver errores HTTP 500. Mostrar al responsable el resultado, las pruebas que lo justifican y cómo consultar los Pods afectados. Permitir que cada Deployment active esta comprobación.

**Hoy.** El [controlador de despliegues](../rollout-policy.md) comprueba el progreso, la preparación y la disponibilidad. Tras comprobar la disponibilidad, las políticas también pueden muestrear métricas instantáneas de aplicación, cocientes de contadores y colas de histogramas. Consulta [observabilidad](../observability.md) para ver métricas de recursos y buscar registros. Un límite opcional compara la tasa de fallos con la de la última revisión sana.

La [prueba mixta ARM64](../spec16-core.md) ejecuta dos despliegues y una tercera aplicación sin métricas en un nodo. Una política omite el intervalo y usa 30 segundos. La otra usa 45 segundos. La prueba comprueba tanto una recuperación verificada como el fallo de verificación de una reversión sin tráfico.

## Qué comprobar

Usar el estado de preparación, los reinicios, las terminaciones por falta de memoria, la CPU, la memoria y los eventos para explicar el resultado. Recoger solo las señales de aplicación seleccionadas en la política.

| Pregunta | Datos de la nueva revisión |
| --- | --- |
| ¿Recibió suficiente tráfico? | Contar las solicitudes durante la ventana. Exigir un mínimo elegido por el operador antes de evaluar tasas o latencia. |
| ¿Devolvió errores? | Dividir las solicitudes fallidas entre el total de solicitudes. Usar HTTP 5xx para los errores del servidor. |
| ¿Se volvió más lenta? | Calcular la proporción que supera la latencia fijada a partir del intervalo correspondiente del histograma y el recuento total. |
| ¿Se siguen procesando los trabajos? | Permitir una comprobación propia de la carga, como la proporción de trabajos fallidos entre los finalizados o un límite de longitud de la cola. |

Calcular los incrementos de los contadores de cada Pod antes de sumarlos entre réplicas. Tener en cuenta los reinicios de contadores y exigir pares de muestras recientes. Nunca promediar porcentajes de Pods. Comparar con límites configurados o con un resumen conservado de la última revisión sana con los mismos criterios y tráfico suficiente. Usar límites absolutos para establecer la primera referencia.

## Recoger datos solo durante la ventana de observación

1. Configurar el muestreo de métricas de aplicación para cada Deployment en su `RolloutPolicy`. Si se activan estas métricas, tomar muestras cada **30 segundos** por defecto durante la ventana de observación tras alcanzar la disponibilidad. Para cambiar el intervalo solo en esa aplicación, asignar un entero positivo a `spec.observation.applicationMetrics.intervalSeconds`. Mantener el intervalo configurado para las métricas de contenedores (10 segundos por defecto) y conservar `samplePeriodSeconds` para las comprobaciones actuales de una sola métrica instantánea.
2. Elegir una fuente por señal. Elegir métricas de [Agentgateway](16i-egress.md) solo cuando distingan de forma fiable la revisión candidata. Para la recogida directa, permitir que el agente del nodo consulte un punto de acceso Prometheus autorizado expresamente en cada Pod seleccionado. Rechazar totales de Service que mezclen revisiones, redirecciones y URL arbitrarias. La pasarela es opcional.
3. Usar un solo planificador de muestreo por nodo para determinar cuándo corresponde tomar muestras de cada aplicación. Escalonar las solicitudes entre Pods y reutilizar el [analizador de texto](../../../src/obs/expo.rs), el transporte de métricas y el almacén integrado. Limitar concurrencia, tiempos de espera y bytes en cola para que un destino lento no retrase las muestras de los contenedores ni el escalado automático. Evaluar la vigencia de las muestras según el intervalo de la aplicación. Si la ventana no aporta suficientes muestras para calcular el incremento de un contador, indicar `Inconclusive`.
4. Proponer límites iniciales de 64 KiB por respuesta y 100 series seleccionadas por Pod. Separar los nombres y etiquetas de métricas de aplicación de los de las métricas de recursos de confianza. Acotar el tamaño de las etiquetas, la rotación de series y el consumo total de las aplicaciones por espacio de nombres y clúster. Reservar capacidad para las métricas de plataforma. Informar de los descartes y considerar ausentes los datos obligatorios incompletos.
5. Detener los sondeos cuando la observación se complete, se cancele, venza o se sustituya. Liberar el estado de los destinos y conservar un resumen acotado por revisión para comparar. Sin una política activa, no añadir tareas, temporizadores ni suscripciones de recogida. Delegar la monitorización general de aplicaciones, las trazas distribuidas, la indexación de registros y la conservación prolongada de telemetría a herramientas externas opcionales.

## Resultado y actuación del operador

Vincular las observaciones a los UID verificados del espacio de nombres, Deployment, ReplicaSet y Pod. Comprobar la pertenencia al recoger los datos y rechazar muestras obsoletas tras sustituir recursos o reutilizar nombres. Las etiquetas de la aplicación no acreditan la identidad. Autorizar el acceso antes de consultar o abrir un flujo. Mostrar en la CLI, la interfaz y MCP el mismo resultado autorizado, ventana de observación, intervalo de muestreo efectivo, recuentos, motivo, eventos y enlaces a los registros locales correspondientes. Reservar las consultas globales y la gestión de alertas del clúster a los operadores.

- **Healthy** exige cobertura suficiente y comprobaciones satisfactorias durante toda la ventana.
- **Failed** exige superar un límite de forma confirmada o un fallo de despliegue ya reconocido, como agotar el plazo de progreso.
- **Inconclusive** indica tráfico insuficiente, falta de referencia cuando se exige una comparación o datos de aplicación ausentes, obsoletos o ambiguos. Conservar la última revisión sana y pausar la promoción. Distinguir la ausencia de solicitudes de la falta de instrumentación.

Usar `Observe` por defecto. Solo la selección expresa de `AutomaticRollback` permite recuperar una plantilla de Pod sana conocida tras confirmar un fallo. Dejar la reversión en manos de Helm o GitOps cuando gestione la recuperación. Conservar el comportamiento de `onMissing` para las políticas actuales de una sola métrica.

## Pruebas de aceptación

- Desplegar dos aplicaciones llamadas `web` en espacios de nombres distintos. Mantener sana la revisión anterior mientras la nueva devuelve errores 500 o se ralentiza. Verificar el resultado, el aislamiento de registros y la ausencia de reversiones duplicadas tras una conmutación. Repetir con una actualización sana y un procesador de colas.
- Observar dos aplicaciones en un mismo nodo. Omitir el intervalo en una y configurar `intervalSeconds: 45` en la otra. Verificar que se toman muestras de forma independiente cada 30 y 45 segundos y que las métricas de contenedores se siguen recogiendo cada 10 segundos. Cancelar un despliegue y comprobar que el otro mantiene su ritmo. Rechazar intervalos de cero segundos o negativos.
- Probar tráfico escaso o nulo, reinicios de contadores, intervalos de histograma ausentes, revisiones mezcladas, sustitución de un Pod, un destino bloqueado y exceso de etiquetas. Verificar cobertura, memoria acotada, puntualidad de las muestras de recursos y funcionamiento del HPA.
- Comparar las ejecuciones con la función desactivada, en reposo, durante la observación y al terminar según [16a](16a-capacity-benchmarks.md). Comprobar que cesan los sondeos y publicar la CPU y memoria adicionales de litek8s por separado de las cargas y recolectores externos.

[Controlador de despliegues](../../../src/kube/controllers/rollout.rs) · [Muestreo en el nodo](../../../src/kube/agent/obs.rs) · [Pruebas de observabilidad](../../../tests/obs_api.rs) · [Prueba de despliegue](../../../bench/rollout-policy-e2e.sh)
