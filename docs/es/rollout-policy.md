# Políticas de despliegue para Deployments

Inicie el servidor de API con `--enable-rollout-policy` para instalar la API `RolloutPolicy` y comenzar su controlador. Cada política se aplica a un único Deployment en el mismo namespace. El Deployment hace referencia a la política utilizando la anotación `rollouts.litek8s.dev/policy`.

```yaml
apiVersion: rollouts.litek8s.dev/v1alpha1
kind: RolloutPolicy
metadata:
  name: web
spec:
  deploymentName: web
  mode: Observe
```

```bash
kubectl apply -f rollout-policy.yaml
kubectl annotate deployment web rollouts.litek8s.dev/policy=web
kubectl get rolloutpolicy web -o yaml
kubectl describe deployment web
```

La política utiliza el DeploymentCorriente de `observedGeneration`, fecha límite de progreso y recuentos de réplicas disponibles, listos y actualizados. Un despliegue listo proporciona una línea de base saludable cuando hay al menos una réplica. El controlador Deployment continúa gestionando los plazos de progreso, ReplicaSets y los presupuestos de disponibilidad y aumento.

Utilice `Observe` para cargas de trabajo cuya recuperación es gestionada por Helm o un controlador GitOps. Este es el modo predeterminado. Establezca `mode: AutomaticRollback` para permitir que litek8s restaure la última plantilla de Pod saludable registrada después de una falla. Mantenga un límite de `revisionHistoryLimit` positivo y un ReplicaSet conservado para esa plantilla saludable. El estado `NoKnownGood` indica que falta una base o que su ReplicaSet ha desaparecido. `RecoveryFailed` significa que la versión restaurada no pudo ser verificada o que la escritura fue fallida.

La política guarda la intención de retroceso antes de modificar el despliegue. Verifica que la revisión fallida y el UID del despliegue sean actuales y escribe con una condición de versión de recurso. Esto preserva los cambios de escalado concurrentes. Un nuevo modelo de Pod reemplaza la intención. Un reinicio se recupera a partir del estado de la política y verifica un modelo restaurado contra el estado del despliegue. El retroceso modifica el modelo de Pod. Los servicios, el contenido de los PVC, las migraciones de esquema y otros objetos siguen los procedimientos de la herramienta de lanzamiento y la recuperación de la aplicación.

## Ventana de métricas opcional

Establece `spec.observation` para verificar un indicador después de que todas las réplicas estén disponibles, utilizando las observaciones integradas de litek8s.

```yaml
observation:
  windowSeconds: 60
  samplePeriodSeconds: 10
  maxSampleAgeSeconds: 30
  metric: container_memory_working_set_bytes
  comparison: AtMost
  threshold: 134217728
  onMissing: Inconclusive
```

Utilice `AtMost` o `AtLeast` y especifique el umbral en las unidades nativas de la métrica. Cada serie elegible debe pasar. Todas las réplicas deseadas deben estar "Ready", y cada Pod "Ready" del ReplicaSet actual debe tener una muestra finita y fresca para la cobertura. El controlador utiliza etiquetas `namespace` y `pod` junto con marcas de tiempo para delimitar la verificación a los Pods de la revisión. La verificación admite hasta 128 Pods. La ventana puede ejecutarse durante 1 a 3,600 segundos, y los periodos de muestreo van de 1 a 60 segundos.

El incumplimiento de un umbral detiene el despliegue. La falta, la información obsoleta o la cantidad insuficiente de telemetría resultan en un resultado `Inconclusive` por defecto. Establecer `onMissing: Fail` permite explícitamente que la falta de telemetría detenga el despliegue, incluyendo las lagunas en la muestra después de un reinicio. Un cambio en los criterios de observación restablece la línea de base saludable. El estado contiene las identidades de revisión, el progreso de la ventana y la razón del fallo. Los eventos reportan las transiciones en el Despliegue, y `litek8s_rollout_policies{phase="…"}` reportan la cantidad de políticas por fase.

## Comprobar las métricas de la aplicación

Añade la anotación `rollouts.litek8s.dev/metrics: "true"` a la plantilla de Pods del Deployment y declara un único puerto TCP llamado `metrics`. Sirve texto de Prometheus en `GET /metrics` en la interfaz de bucle local del Pod. Añade esta observación a `spec` de la política para tolerar hasta un 5 % de solicitudes fallidas.

```yaml
observation:
  windowSeconds: 90
  metric: failed_total
  comparison: AtMost
  threshold: 0.05
  applicationMetrics:
    intervalSeconds: 30
    totalMetric: requests_total
    minimumRequests: 100
```

Omite `intervalSeconds` para usar 30 segundos o selecciona un valor de 1 a 3600 por aplicación. Deja al menos un intervalo completo para obtener dos muestras de contadores. Se conservan los 10 segundos predeterminados para las métricas de contenedores y el valor de `samplePeriodSeconds` de la métrica integrada. Los contadores no admiten etiquetas. El controlador suma las diferencias por Pod antes de dividir. Para medir latencia, usa un intervalo del histograma como `metric`, su recuento como `totalMetric` y, por ejemplo, `bucketLe: "0.5"` para calcular la fracción que supera medio segundo. Solo se permite la etiqueta `le`. Para una métrica instantánea sin etiquetas, omite el denominador y el intervalo del histograma.

Configura `applicationMetrics.maxFailureRateIncrease: 0.02` para permitir un aumento de hasta dos puntos porcentuales respecto de la última ventana sana. Esta comprobación opcional se aplica a cocientes de contadores y colas de histogramas con `AtMost`. La primera revisión sana debe cumplir el umbral absoluto. Las siguientes deben respetar ambos límites y alcanzar `minimumRequests`. La política conserva solo los dos recuentos en `status.lastHealthyCounts` junto a la identidad de la revisión. Cambiar los ajustes de observación o sustituir el Deployment borra la referencia. Si faltan recuentos comparables de una revisión conocida, el resultado es `Inconclusive`. La reversión también requiere una ventana sana nueva. Un tráfico insuficiente durante la recuperación da lugar a `RecoveryFailed`.

El nodo usa el entorno aislado vigente y rechaza la red del host, URL arbitrarias y redirecciones. Los límites son 32 Pods por observación, 64 KiB por respuesta y 100 series seleccionadas por Pod. Una muestra ausente o ambigua, un worker sin esta función o tráfico insuficiente dan lugar a `Inconclusive` incluso con `onMissing: Fail`. Consulta `status.observation` para ver los recuentos y el intervalo. La recogida termina con la observación. Ninguna serie de aplicación entra en el almacén de métricas de contenedores.

## Prueba de integración

Ejecuta `HELM=/path/to/helm bench/rollout-policy-e2e.sh <isolated-kubeconfig>` con Helm v4.0.0, `kubectl` y Python 3. El cluster aislado requiere un nodo listo y la opción `--enable-rollout-policy`. El fixture instala `nginx:1.28.0-alpine` con Helm y ejecuta solicitudes HTTP desde `busybox:1.36.1` durante una actualización gradual. Posteriormente, verifica la reversión de una Helm release tras una comprobación de disponibilidad fallida y la reversión del template litek8s tras una imagen incorrecta.

La prueba se ejecutó en un sistema invitado Ubuntu 24.04.5 aarch64 con Linux 6.8.0-147, crun 1.14.1, almacenamiento WAL, Helm v4.0.0 y kubectl v1.36.1. La actualización exitosa realizó 32 comprobaciones HTTP con un único intento de reintento por comprobación y cero comprobaciones fallidas. Las pruebas L2 existentes para la preparación de despliegue, escalado, deshacer manual, fechas límite de progreso y preparación HTTP también fueron exitosas. El flujo de integración de Kubernetes, que se dispuso manualmente, ejecuta la prueba con Helm y kubectl fijados en un entorno de ejecución Ubuntu.
