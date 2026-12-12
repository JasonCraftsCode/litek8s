# Especificación 12, pieza 16 · Adaptadores de métricas de HPA

El control predefinido es `9957e58db63f89eb5461bc0b66014456870ce702`. El control basado en dependencias es `278fda43840f8df650ae528bc85b45f73368adee`. Aplica el delta "Piece 15" `d1bde8ed521dc82b9edebd91cd4d987a96cdbe58..655bbe845ac1b1ce3afee3b239d93d8d7020d191` a "Piece 3" en `d9bf827b5612338ca62c596c0fdccc7a94381bdc`. La superposición corresponde a la resolución objetivo de HPA. El requisito previo utiliza descubrimiento y preserva la muestreo de recursos y el cálculo de réplicas provenientes de "Piece 3".

## Configuración del controlador y del adaptador

Con `--hpa-controller=builtin`, registre el adaptador de métricas con un certificado de servicio verificado y su CA en el APIService. El controlador admite métricas `Pods` (AverageValue), `Object` (Value y AverageValue) y `External` (Value y AverageValue) junto con CPU y memoria. Las métricas personalizadas utilizan la prioridad más alta registrada APIService entre v1beta1 y v1beta2, con v1beta2 ganando un empate. Las métricas externas usan v1beta1. El adaptador recibe el selector de carga de trabajo para las métricas Pod y el selector de métricas para cada fuente de métricas.

Ejecuta el servidor con `--authorization-mode=RBAC --kubernetes-authentication` para el perfil de autenticación delegado. Otorga al adaptador el rol `extension-apiserver-authentication-reader` en `kube-system` y la ClusterRole `system:auth-delegator`, además de acceso a los objetos que asocia con métricas personalizadas. litek8s utiliza un CA de cliente separado para enviar identidades autenticadas a los APIServices de métricas personalizadas y externas verificadas. El escalador automático integrado utiliza una ServiceAccount con acceso de lectura a esos grupos de métricas. Configura las reglas del adaptador para asociar las muestras únicamente con el namespace y la carga de trabajo deseados.

Las solicitudes de adaptación tienen un plazo de cinco segundos y se ejecutan simultáneamente. El controlador verifica el RBAC de su ServiceAccount antes de contactar al adaptador. Marca los resultados no disponibles o vacíos, así como muestras malformadas para los Pods seleccionados, como fallidas. Las muestras faltantes utilizan los pesos conservadores de upstream, incluso cuando una muestra es anterior al Pod actual. Las muestras con más de 60 segundos de antigüedad o con más de cinco segundos en el futuro fallan la validación. Una métrica fallida bloquea una reducción. Otras métricas válidas aún pueden justificar un aumento. La mínima de una réplica sigue aplicándose. Un adaptador seleccionado mantiene su función mientras está inactivo.

Para la propiedad externa, inicie litek8s con `--hpa-controller=disabled` y despliegue el controlador seleccionado con la reconciliación HPA habilitada. Utilice un propietario por cada objetivo. Durante una transición, detenga el propietario anterior antes de iniciar el nuevo. Una falla del controlador externo mantiene el último recuento de réplicas. El fixture utiliza el kube-controller-manager sin modificaciones, con solo `horizontalpodautoscaling` habilitado. Para el comportamiento estándar, consulte la versión seleccionada de [métricas personalizadas](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/metrics/pkg/client/custom_metrics/discovery.go).
[clientes métricos](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/podautoscaler/metrics/client.go),
[réplica de calculadora](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/podautoscaler/replica_calculator.go)
y [controlador](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/podautoscaler/horizontal.go).

## Validación en vivo

Ejecute el dispositivo una vez para cada perfil utilizando un cluster desechable separado, un kubeconfig dedicado y un contexto explícito. Utilice kubectl v1.33.13. El accesorio instala Prometheus Adapter v0.12.0, Prometheus v3.5.0 y una cola y consumidor Python 3.13.3 Alpine. Los dos clusters litek8s necesitan redes Service funcionales, DNS y tokens ServiceAccount proyectados. El perfil ascendente utiliza el [existencias kubeadm arnés](../../../bench/spec12-upstream.sh) existente y verifica la confirmación de liberación del servidor v1.33.13 API.

```sh
# Use bench/spec12-cluster.sh with the candidate Linux release binary.
# Pass the following options as SPEC12_BUNDLED_OPTIONS for each litek8s run:
#   --authorization-mode=RBAC --kubernetes-authentication --hpa-controller=builtin
#   --authorization-mode=RBAC --kubernetes-authentication --hpa-controller=disabled
bench/spec12-hpa-adapter.sh "$builtin_config" "$builtin_context" builtin
bench/spec12-hpa-adapter.sh "$external_config" "$external_context" external
bench/spec12-hpa-adapter.sh "$upstream_config" "$upstream_context" upstream
```

Para cada fuente, la cola de tareas genera 90 trabajos, espera a que un trabajador alcance tres, y elimina la serie seleccionada, manteniendo una serie no relacionada visible. Restaura la serie y luego pone el adaptador offline mientras múltiples trabajadores procesan las tareas en cola. Verifica que la HPA reporte la caída y que el número y la generación de réplicas del objetivo se mantengan a medida que la cola se vacía. Después de que el adaptador se reinicie, verifica la reducción a una, e identifica el administrador de `/scale`. El perfil externo también establece un nuevo mínimo con ambos controladores inactivos y observa una escala y un estado HPA sin cambios durante dos intervalos de reconciliación. Una observación desde la versión de recursos inicial del worker sigue su Deployment a través de la reducción, la caída del adaptador, la reducción y el reinicio del controlador. Cada transición de réplica debe avanzar la generación y mostrar la propiedad de `spec.replicas` del controlador principal en `/scale`. La prueba de fixture verifica la secuencia completa de transición y rechaza cualquier administrador de escala en competencia observado en la observación. La limpieza de salida elimina el espacio de nombres de la fixture, los registros de APIService y los vínculos de RBAC nombrados.

Ejecuta la pieza 15 `bench/spec12-hpa-scale.sh` y la pieza 3 `bench/spec11-hpa.sh` para los perfiles de litek8s afectados, conservando las transcripciones originales y candidatas, los IDs de imágenes de componentes y los SHAs de las versiones. Ejecuta los corpus L0-L3, la suite de Rust y ambas revisiones independientes contra la candidata de integración antes de fusionar.

## Rendimiento y consumo de recursos en hardware nativo

Ejecutar en un host Linux tranquilo o una máquina virtual Linux dedicada dentro de la arquitectura de despliegue. Crear binarios de lanzamiento fijos, con dependencias únicamente y binarios candidatos, utilizando la misma herramienta Rust, objetivo, nivel de optimización, LTO, banderas de lanzamiento y configuración de PGO. Registrar los comandos de construcción exactos y los conteos de bytes de los binarios. Mantener todos los resultados y objetivos de Cargo en el directorio "scratch" de la pieza. Medir la función `main` actual como control de integración cuando difiera del conjunto de dependencias. Primero, realizar una comparación A/A de binarios fijos si la máquina de prueba ha cambiado desde la pieza 1.

```sh
fixed=9957e58db63f89eb5461bc0b66014456870ce702
deps=278fda43840f8df650ae528bc85b45f73368adee
export CARGO_TARGET_DIR="$PWD/target/piece16-api"
export PERF_WORK="$PWD/target/piece16-perf"
bench/perf-compare.sh --pairs 3 "$fixed"
bench/perf-compare.sh --pairs 3 "$deps"
```

Utilice [el par existente de ejecutor de Pod](../../../bench/PGO.md) dos veces, con el candidato como `head` y cada control en su turno como `base` (y `stock` para calentar la imagen). Ejecute al menos tres pares en un orden alterno. Utilice directorios de datos frescos, una caché de imágenes consistentemente cálida y el mismo tamaño de invitado, número de nodos, tiempo de ejecución y carga de trabajo. Compare la disponibilidad de la API y los nodos, el PSS en estado de inactividad y pico, la memoria actual y máxima de cgroup, el porcentaje de uso de un solo núcleo de CPU, el rendimiento de la API y el p99, y la latencia de escritura-observación. Utilice las bandas de fluctuación de Piece 1 y los umbrales de CI actuales.

Repita la comparación de las huellas con HPA deshabilitado y cero objetos HPA, y luego integrado con cero objetos. Para el perfil de adaptador completo, mida las fases inactivas y activas durante los mismos periodos de tiempo. Incluya Prometheus, el adaptador, la cola y el controlador externo en el grupo de control de carga de trabajo, y reporte su costo por separado de lite8s.  Una construcción de dependencia que no puede completar el escenario del adaptador, aún proporciona las mismas funciones de control de API ordinarias y HPA, así como los controles de recursos. Registre un escenario de adaptador no soportado de esta manera.  Mida el tiempo transcurrido para cada escalado y desescalado de la cola, la recuperación después del reinicio del adaptador, y el rendimiento (throughput) de las tareas provenientes del intervalo de drenaje de la cola. Repita el registro, la interrupción y la limpieza para verificar que los sockets, las tareas y la memoria se estabilicen.  Reporte las medianas, las desviaciones y las diferencias absolutas para cada par, y revise las diferencias repetidas fuera de los rangos establecidos.
