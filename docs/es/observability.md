# Observabilidad: métricas, logs y alertas, integradas

Un cluster doméstico o de edge quiere saber cuánto cuestan sus pods, encontrar
el error en los logs de anoche y recibir un mensaje cuando un disco se llena o
un pod entra en crash loop. La respuesta habitual, kube-prometheus-stack más
Loki, cuesta más que el propio litek8s (ver [las mediciones](#mediciones)).
litek8s lo trae integrado:

- **Métricas**: cada agente de nodo muestrea su máquina y cada contenedor
  (cgroup v2: CPU, memoria dividida en anónima y page cache, I/O, OOM kills,
  throttling; la red del pod en su veth; el uso de volúmenes persistentes)
  cada 10 s; el API server agrega el estado de los objetos (con los nombres de
  kube-state-metrics) y sus propias métricas de peticiones. Todo va a un
  almacén de series temporales embebido: chunks con compresión Gorilla, un
  write-ahead log, tres niveles de resolución (10 s durante 6 h, 1 min durante
  7 d, 10 min durante 90 d por defecto) y un presupuesto de memoria estricto.
- **Una API compatible con Prometheus** con un subconjunto práctico de PromQL,
  así que Grafana usa litek8s directamente como data source de Prometheus, y
  los dashboards escritos para cAdvisor, node-exporter y kube-state-metrics
  funcionan en parte sin cambios. `/metrics` sigue como estaba para un
  Prometheus real, y `/prometheus/federate` exporta todo.
- **Logs**: búsqueda y seguimiento en todos los pods y nodos (también de
  contenedores que ya no existen) a partir de los archivos de log de CRI que
  los nodos ya escriben; sin almacén de logs, sin shipper.
- **Alertas**: reglas integradas (crash loops, OOM kills, bucles de reinicio,
  nodos no listos, presión en nodos, discos y volúmenes llenos, poca memoria),
  las tuyas como objetos `AlertRule` en sintaxis de reglas de Prometheus,
  notificaciones a un webhook (el payload de Alertmanager), ntfy o Telegram,
  silences y acks.
- **`kubectl top` y `litek8s top`** leen la API de métricas de recursos
  (`metrics.k8s.io/v1beta1`) que el API server sirve desde el mismo almacén:
  sin metrics-server ([más abajo](#api-de-métricas-de-recursos-kubectl-top)).
- **`litek8s ui`** lo muestra todo en su vista Observe (9).

Todo está activado por defecto en `litek8s apiserver` y `litek8s dev`;
`--no-observability` lo desactiva.

## Inicio rápido

```bash
litek8s logs -l app=web --since 1h --grep 'ERROR|panic'   # todos los pods de app=web, todos los nodos
litek8s logs -n shop -f                                    # seguir un namespace
litek8s query 'topk(5, sum by (namespace, pod) (rate(container_cpu_usage_seconds_total[5m])))'
litek8s alerts                                             # qué está disparándose
litek8s alerts ack KubePodCrashLooping                     # silenciar hasta que se resuelva
litek8s top                                                # nodos y pods, en vivo
kubectl top pods -A --containers                           # sin necesidad de metrics-server
```

En Grafana configura una fuente Prometheus con
`https://<servidor>:6443/prometheus`, la CA del cluster y credenciales
autorizadas. Solo para clientes locales, `--prometheus-listen 127.0.0.1:9090`
sirve `http://127.0.0.1:9090` sin autenticación.
Comprobado con Grafana 12.2: el health check del data source ("Successfully
queried the Prometheus API"), las consultas de rango (GET o POST), el
explorador de métricas y los valores de labels. Los dashboards construidos
sobre las series crudas de cAdvisor, kube-state-metrics y node-exporter
funcionan (los selectores `job`, `image!=""`, `container!=""` que usan
coinciden); los dashboards de kubernetes-mixin que trae kube-prometheus-stack
leen sus recording rules (`node_namespace_pod_container:…`), que litek8s no
tiene.

La CLI encuentra el API server como `litek8s ui`: `--context`, si no el
contexto actual de `$KUBECONFIG`, si no el cluster de desarrollo local.

## Métricas

### Qué se recolecta

Cada serie lleva las labels `job` e `instance` como lo harían los scrape jobs
habituales de Prometheus, así que los selectores de los dashboards coinciden.

| job | dónde | series (labels) |
|---|---|---|
| `kubelet`, `metrics_path="/metrics/cadvisor"` | cada agente de nodo, cada contenedor (crun: su cgroup; runtime de Docker: solo CPU y working set) | `container_cpu_usage_seconds_total`, `container_cpu_user_seconds_total`, `container_cpu_system_seconds_total`, `container_cpu_cfs_periods_total`, `container_cpu_cfs_throttled_periods_total`, `container_cpu_cfs_throttled_seconds_total`, `container_memory_working_set_bytes`, `container_memory_usage_bytes`, `container_memory_rss` (anónima), `container_memory_cache` (page cache), `container_spec_memory_limit_bytes`, `container_oom_events_total`, `container_fs_reads_bytes_total`, `container_fs_writes_bytes_total` (`namespace`, `pod`, `container`, `image`, `node`); por pod: `container_network_{receive,transmit}_{bytes,packets}_total`, `..._packets_dropped_total` (`interface="eth0"`) |
| `kubelet`, `metrics_path="/metrics"` | cada agente de nodo, cada PVC de sistema de archivos montado | `kubelet_volume_stats_used_bytes`, `_capacity_bytes`, `_available_bytes`, `_inodes`, `_inodes_free`, `_inodes_used` (`namespace`, `persistentvolumeclaim`) |
| `kubelet`, `metrics_path="/metrics"` | cada agente de nodo, cada PVC de bloque publicado por CSI | `kubelet_volume_stats_capacity_bytes` (`namespace`, `persistentvolumeclaim`) |
| `kubelet`, `metrics_path="/metrics"` | cada agente de nodo, destinos publicados por controlador CSI | `volume_manager_total_volumes` (`plugin_name="kubernetes.io/csi:<driver>"`, `state="actual_state_of_world"`) |
| `node-exporter` | cada agente de nodo | `node_cpu_seconds_total{mode}`, `node_memory_{MemTotal,MemAvailable,MemFree,Cached,Buffers,SwapTotal,SwapFree}_bytes`, `node_load{1,5,15}`, `node_filesystem_{size,free,avail}_bytes` (el directorio de datos del nodo), `node_network_{receive,transmit}_{bytes,packets,errs}_total{device}`, `node_disk_{read,written}_bytes_total`, `node_disk_io_time_seconds_total`, `machine_cpu_cores`, `up` |
| `litek8s` | cada agente de nodo | a dónde van los recursos del nodo, tal como los explica Home en `litek8s ui`: `litek8s_node_memory_bytes{owner="litek8s|pods|cache"}`, `litek8s_node_cpu_seconds_total{owner="litek8s|pods"}`, `litek8s_node_disk_bytes{category}` (cada 15 min) |
| `kube-state-metrics` | el API server, desde su almacén de objetos | `kube_pod_info`, `kube_pod_status_phase`, `kube_pod_status_ready`, `kube_pod_status_scheduled`, `kube_pod_container_info`, `kube_pod_container_status_{restarts_total,ready,running,waiting,terminated}`, `..._waiting_reason`, `..._terminated_reason`, `..._last_terminated_reason`, `..._last_terminated_exitcode`, `kube_pod_container_resource_{requests,limits}`, `kube_node_info`, `kube_node_status_condition`, `kube_node_status_{capacity,allocatable}`, `kube_node_spec_unschedulable`, `kube_deployment_*`, `kube_statefulset_*`, `kube_daemonset_*`, `kube_job_status_*`, `kube_job_failed`, `kube_cronjob_*`, `kube_persistentvolumeclaim_*`, `kube_persistentvolume_*`, `kube_namespace_status_phase` |
| `apiserver` | el API server | su `/metrics`: `apiserver_request_total`, `apiserver_longrunning_requests` (los nombres y labels de kube-apiserver), `litek8s_apiserver_request_duration_seconds` (histograma), `litek8s_store_*`, …; `process_resident_memory_bytes`, `process_cpu_seconds_total`, `up` |
| `litek8s` | el API server | la salud del propio almacén: `litek8s_tsdb_{series,head_bytes,index_bytes,disk_bytes,wal_bytes,blocks}`, `..._series_{created,refused,removed}_total`, `..._samples_{appended,out_of_order}_total` |
| – | el evaluador de alertas | `ALERTS{alertname, alertstate="pending|firing", …}` tal como lo escribe Prometheus |

El muestreo está alineado al intervalo (10 s por defecto: la resolución del
primer nivel), así que las marcas de tiempo son regulares. Una serie que se
detiene (la de un pod borrado, la de un nodo que se desconecta) recibe un
staleness marker, como en Prometheus: sale de las consultas instantáneas de
inmediato en lugar de quedarse 5 minutos.

### El almacén

`src/obs/tsdb/`, datos en `<data dir>/obs/`:

- **Las series** son conjuntos de labels internados con un índice invertido
  (par de labels → series) en memoria; sus definiciones se agregan al final de
  `series.log`.
- **Las muestras** van primero a `wal.log` (con fsync en cada intervalo) y
  luego al **head chunk** en memoria de la serie: compresión Gorilla, marcas de
  tiempo delta-of-delta (una muestra regular cuesta un bit) y valores con XOR
  (un valor sin cambios, un bit). Cada 20 minutos (o a las 120 muestras) los
  heads se cortan al archivo de **bloque** de la ventana actual y el WAL se
  trunca.
- **Los bloques** son un archivo por nivel y ventana de tiempo (2 h para el
  nivel crudo). Un bloque abierto es de solo agregar, con un CRC por chunk; una
  escritura incompleta al final (un crash a mitad de una escritura) se recorta
  cuando se vuelve a abrir. Cuando la ventana termina, se **sella**: se
  reescribe ordenado por serie con un índice al final y luego se renombra a su
  lugar (de forma atómica).
- **Niveles y downsampling.** Sellar una ventana también la reduce
  (downsampling) al siguiente nivel: los contadores (`*_total`, `*_count`,
  `*_sum`, `*_bucket`, o con tipo counter) conservan el último valor de cada
  bucket, los gauges el promedio; los buckets se marcan con su inicio. Cada
  nivel borra los bloques más antiguos que su retención una vez que se
  reducieron. Una consulta lee el nivel más grueso cuya resolución sea como
  mucho su step (y como mucho un tercio de su ventana de `rate` más corta) entre
  aquellos cuya retención cubre su inicio, y completa la parte que el nivel más
  grueso todavía no ha recibido con la del más fino, reducida al vuelo. Las
  consultas instantáneas leen el nivel más fino que las cubre.
- **Seguridad ante crashes.** Todo lo confirmado está en el WAL; el replay
  omite lo que ya llegó a un bloque; un sellado o un downsampling interrumpido
  por un crash deja el archivo viejo o el nuevo, y las muestras duplicadas se
  descartan al leer. Tests: `survives_restart_through_wal_and_blocks`,
  `torn_wal_tail_is_ignored`, `open_append_reopen_seal_query`.
- **Presupuesto de memoria.** Solo el índice de labels y un head chunk por
  serie están en memoria; los bloques se leen por consulta. `--obs-memory`
  (24 MiB; 8 MiB en un cluster de `litek8s dev`) fija el límite de series (dos
  tercios del presupuesto a ~900 bytes por serie: 18 000 series por defecto);
  las series nuevas por encima de él se rechazan y se cuentan
  (`litek8s_tsdb_series_refused_total`, y la alerta integrada
  `Litek8sMetricsSeriesRefused`). Una consulta carga como mucho 1 millón de
  muestras (16 MB mientras corre). Las series cuyos datos ya salieron de todos
  los niveles se quitan del índice (y `series.log` se compacta).

Flags de `litek8s apiserver`:

| flag | por defecto | |
|---|---|---|
| `--no-observability` | | sin métricas, búsqueda de logs ni alertas |
| `--obs-retention` | `10s:6h,1m:7d,10m:90d` | niveles, `<resolution>:<retention>`; la primera resolución es el intervalo de muestreo; cada resolución es múltiplo de la anterior |
| `--obs-memory` | `24Mi` | memoria para series y heads |
| `--obs-log-retention` | `7d` | cuánto tiempo guarda cada nodo los logs de contenedores eliminados |
| `--obs-log-max-size` | `512Mi` | lo máximo que guarda cada nodo de ellos |
| `--no-builtin-alerts` | | solo tus propias reglas |
| `--prometheus-listen` | | API HTTP sin autenticación, solo en loopback |

### Consultas: el subconjunto de PromQL

Soportado:

- selectores con `=`, `!=`, `=~`, `!~` (regexes ancladas, como en
  Prometheus), `{__name__=~"..."}`, selectores de rango `[5m]`, `offset`;
- `rate`, `irate`, `increase` (extrapolados como en Prometheus, con manejo de
  reinicios de contadores), `delta`, `idelta`, `changes`, `resets`, `deriv`,
  `predict_linear`, `{avg,sum,min,max,count,last,stddev,stdvar,quantile,present,absent}_over_time`;
- `sum`, `avg`, `min`, `max`, `count`, `group`, `stddev`, `stdvar`, `topk`,
  `bottomk`, `quantile`, `count_values`, con `by (…)` / `without (…)`
  antes o después;
- `+ - * / % ^ atan2`, comparaciones con y sin `bool`, `and`, `or`,
  `unless`, vector matching con `on`/`ignoring` y
  `group_left`/`group_right` (con labels adicionales), menos unario;
- `histogram_quantile`, `label_replace`, `label_join`, `abs`, `ceil`,
  `floor`, `round`, `exp`, `ln`, `log2`, `log10`, `sqrt`, `sgn`, `clamp`,
  `clamp_min`, `clamp_max`, `time`, `timestamp` (el momento de evaluación),
  `vector`, `scalar`, `absent`, `sort`, `sort_desc`, `day_of_week`,
  `day_of_month`, `days_in_month`, `hour`, `minute`, `month`, `year`.

No soportado: subconsultas (`x[1h:5m]`), el modificador `@`, histogramas
nativos, recording rules, exemplars (siempre vacíos).

### API HTTP

Bajo `/prometheus` en el puerto de la API (y en la raíz de
`--prometheus-listen`), GET o POST (form-encoded), con el formato de respuesta
de Prometheus:

| ruta | |
|---|---|
| `/api/v1/query` | `query`, `time` |
| `/api/v1/query_range` | `query`, `start`, `end`, `step` (11 000 puntos como máximo) |
| `/api/v1/series` | `match[]`, `start`, `end` |
| `/api/v1/labels`, `/api/v1/label/<name>/values` | `match[]`, `start`, `end` |
| `/api/v1/metadata` | tipos y ayuda de las métricas propias del API server |
| `/api/v1/rules`, `/api/v1/alerts` | las reglas de alerta y las alertas activas |
| `/api/v1/status/buildinfo` | informa Prometheus 2.53 (Grafana elige sus funciones según eso) |
| `/federate` | `match[]`: la última muestra de cada serie que coincide, en formato de texto |

### Observaciones de salud del servidor API

La URL ajena a recursos `GET /metrics/slis` ofrece texto de Prometheus
por separado de `/metrics`. Publica `process_start_time_seconds` y usa
la hora de inicio de las métricas si faltan datos del proceso.
Tras las sondas, `kubernetes_healthcheck` indica el último resultado
(1 o 0) y `kubernetes_healthchecks_total` cuenta los éxitos y errores por
comprobación y ruta. El servidor integrado registra ping para healthz
y livez, la disponibilidad del almacenamiento para readyz y la del líder
cuando hay alta disponibilidad. Solo se registran las comprobaciones
que se ejecutaron.

### API de métricas de recursos (`kubectl top`)

El API server sirve `metrics.k8s.io/v1beta1`, lo que sirve metrics-server,
desde el almacén: `NodeMetrics` y `PodMetrics`, get y list, selectores de
labels y de campos, por namespace o en todos, y una tabla para
`kubectl get pods.metrics.k8s.io`. Así que `kubectl top nodes`, `kubectl top
pods -A [--containers]` y otros clientes de metrics-server funcionan sin nada
instalado. El controlador HPA integrado está activo por defecto y usa estas métricas.
Las cifras siguen las definiciones de metrics-server. [Configurar HPA](kubernetes-integrations.md#controladores-de-cargas-de-trabajo)

| | CPU | memoria |
|---|---|---|
| contenedor | tasa de `container_cpu_usage_seconds_total` entre sus dos últimas muestras (la `window`, 10 s por defecto) | último `container_memory_working_set_bytes` |
| nodo | tasa de `node_cpu_usage_seconds_total` | último `node_memory_working_set_bytes` |

### Autenticación para recopilar métricas

El servicio compatible con kubelet usa HTTPS en el puerto 10250. El
ConfigMap `kube-system/litek8s-kubelet-ca` publica la CA del servidor. Usa
un nombre de host del Node incluido en el certificado o una IP del Node
verificada en la conexión de su agente. Para acceder a `/metrics/resource`
y `/metrics`, concede al recolector el permiso `get` sobre `nodes/metrics`.
La segunda ruta ofrece los indicadores `kubelet_node_name` y
`kubelet_running_pods`, a partir de la identidad del nodo y los entornos
activos de los Pods del agente. También ofrece los indicadores de volumen
de la tabla una vez por cada PVC montado. Para sistemas de archivos CSI
publicados, el agente consulta cada minuto a los controladores que anuncian
`GET_VOLUME_STATS`. La última respuesta válida se usa durante dos minutos
como máximo. Si hay un error o no hay muestra, el cálculo de bytes usados
recorre hasta 200 000 entradas de directorio y se guarda en caché un minuto.
Cuando el controlador omite los recuentos de inodos, se usan los del
sistema de archivos subyacente. La capacidad
de bloque procede del tamaño del dispositivo en Linux o, si no está
disponible, de la capacidad del PV enlazado al publicar el volumen.
Usa GET para recopilar métricas. Como en
Kubernetes 1.37, el autorizador de kubelet deja vacío el verbo para HEAD,
así que un permiso limitado a `get` devuelve 403 para HEAD.

Tras la primera terminación confirmada de un contenedor, `/metrics` también
expone `kubelet_terminated_containers_total` por `container_type`, `exit_code`
y `reason`. Cada intento se cuenta una vez, incluidos los reinicios y los
contenedores de inicio y efímeros. El contador vuelve a cero cuando se
reinicia el agente del nodo. Se usa el código de salida del entorno de
ejecución. El código 139 por sí solo no permite distinguir un `exit 139`
explícito de una terminación por la señal SIGSEGV.

Para `/pods`
se requiere `get` sobre `nodes/pods` o `nodes/proxy`. Las sondas de
`/healthz` en el puerto 10250 necesitan un token de portador con permiso
`get` sobre `nodes/healthz` o `nodes/proxy` para ese nodo. Usa `nodes/healthz`
para una sonda que solo comprueba el estado. Las comprobaciones de estado
del servidor de API son independientes.

El servidor de API admite rutas fijas de solo lectura al agente conectado al nodo.

- `GET /api/v1/nodes/<nodo>/proxy/metrics` devuelve los indicadores y contadores de terminaciones de kubelet.
- `GET /api/v1/nodes/<nodo>/proxy/metrics/resource` devuelve muestras de CPU
  y memoria del nodo, los Pods y los contenedores en formato de texto de Prometheus.
- `GET /api/v1/nodes/<nodo>/proxy/pods` indica el nombre, espacio de nombres,
  UID, IP y fase de cada Pod del agente, incluidos los que aún ejecutan un hook preStop.

El mismo proxy de nodos admite los siguientes sufijos. Para acceder por
HTTPS directo usa la ruta desde la barra inicial y el permiso indicado
para ese nodo.

| Ruta | Permiso GET directo | Datos |
| --- | --- | --- |
| `/runningpods/` | `nodes/pods` o `nodes/proxy` | Identidades y fases de los Pods cuyo sandbox está en ejecución según el runtime |
| `/stats/summary` | `nodes/stats` | Sistema de archivos del nodo, CPU acumulada y memoria activa, y CPU y memoria activa de Pods y contenedores cuando hay muestras |
| `/metrics/cadvisor` | `nodes/metrics` | Muestras disponibles de la máquina, cgroups de contenedores y red de los Pods en formato Prometheus |
| `/metrics/probes` | `nodes/metrics` | `prober_probe_total` por UID de Pod, contenedor, tipo de sonda y resultado. Los contadores se borran al eliminar el Pod o reiniciar el agente |
| `/logs/?query=litek8s-agent&tailLines=200` | `nodes/log` | Consulta opcional y limitada del registro de Linux |

Todas las rutas del proxy requieren `get` sobre `nodes/proxy`. También puedes usar
`<nodo>:10250`. Si restringes el acceso mediante `resourceNames`, el nombre
debe coincidir exactamente, incluido el puerto si se especifica. No se admiten
otras rutas ni puertos del proxy de nodos. El proxy devuelve HTTP 503 si el
agente no está disponible, no admite la operación, tarda más de cinco segundos
o devuelve más de 4 MiB de métricas.

Los endpoints de Prometheus del servidor de API usan el mismo TLS y la
misma autorización que la API. `--prometheus-listen 127.0.0.1:PORT` abre un
puerto sin cifrar solo en loopback para la recolección local.

Las dos series de nodo llevan los nombres de `/metrics/resource` del kubelet
(`job="kubelet"`, `metrics_path="/metrics/resource"`). Un agente las muestrea
del propio cgroup del nodo cuando tiene uno (cada nodo de un cluster de
`litek8s dev` es una celda con su propio cgroup; un agente en un contenedor),
si no, de la máquina: los modos ocupados de `/proc/stat` y
`MemTotal - MemAvailable`. Leer `/proc` en la VM de dev de macOS contaría el
balloon de memoria como usado y le daría a cada nodo la VM entera. Los nodos
con agentes anteriores a estas series recurren a las de node-exporter
(`node_cpu_seconds_total` sin `idle`, `iowait`, `steal`;
`MemTotal - MemAvailable`), y un nodo sin ninguna serie de nodo (el runtime de
Docker en macOS no tiene `/proc`) informa la suma de sus contenedores.

Un pod aparece un intervalo de muestreo después de arrancar (se necesitan dos
muestras de CPU), y una serie con más de tres intervalos de antigüedad no está
vigente (un nodo que dejó de informar desaparece, `kubectl top nodes` muestra
`<unknown>`).

El grupo está integrado (litek8s no registra objetos APIService para sus
grupos integrados), y aparece en el descubrimiento (también el agregado v2)
mientras la observabilidad está activa. Para usar metrics-server en su lugar,
instálalo como siempre (su chart de Helm o `components.yaml`): su APIService
`v1beta1.metrics.k8s.io` apunta a su Service y toma el grupo, a partir de
entonces toda petición bajo `/apis/metrics.k8s.io/v1beta1` va a
metrics-server, y desinstalarlo le devuelve el grupo al almacén. (Un objeto
APIService Local, como los que kube-apiserver mantiene para sus propios
grupos, haría fallar `helm install metrics-server`: Helm no adopta objetos que
no creó.)

Monta el ConfigMap con la CA del kubelet y apunta
`--kubelet-certificate-authority` a su `ca.crt`. Para verificar la agregación,
configura un certificado de servidor para el nombre DNS del Service de
Metrics Server y asigna su CA emisora a `spec.caBundle` en el APIService.

`litek8s top` muestra los nodos (uso frente a allocatable) y los pods del
contexto de kube actual (o de `--context`), los más ocupados primero,
actualizados cada `--interval-secs` en una terminal e impresos una sola vez
cuando se redirige la salida o con `--once`; `-n`, `-l`, `--containers` y
`--sort-by cpu|memory|name` lo acotan y ordenan. Solo lee la API de métricas,
así que también funciona contra cualquier cluster con metrics-server.

### Interfaces opcionales del agente Linux

El proceso del agente tiene estas opciones desactivadas de forma predeterminada.
Para consultar el registro, configura `LITEK8S_NODE_LOG_UNIT=litek8s-agent`
con el nombre real del servicio de systemd sin `.service`. Solo se admite ese
servicio exacto en `/logs/`. El agente ejecuta `/usr/bin/journalctl` para el
arranque actual con límites de cuatro segundos, 1 MiB y entre 1 y 1000 líneas
(100 por defecto). Rechaza rutas, varios servicios, patrones y parámetros
adicionales. Antes de activarlo, restringe `nodes/log` y `nodes/proxy` a
lectores de confianza porque las entradas pueden contener datos confidenciales.

Para las herramientas gRPC locales, un agente que se ejecute como root
puede usar una o ambas opciones. Un ejemplo de configuración adicional
del servicio de systemd del agente es

```ini
[Service]
RuntimeDirectory=litek8s-api
RuntimeDirectoryMode=0700
Environment=LITEK8S_POD_RESOURCES_SOCKET=/run/litek8s-api/podresources.sock
Environment=LITEK8S_INSPECTION_SOCKET=/run/litek8s-api/cri.sock
```

Usa rutas absolutas `.sock` distintas bajo un directorio privado de root
ya existente y sin enlaces simbólicos. El agente comprueba las credenciales
del cliente, crea sockets con modo 0600 y guarda un registro de propiedad
junto a cada socket para recuperarlo al reiniciar. Si no puede abrir el
socket, falla el arranque. Evita exponer estos sockets a Pods que no sean
de confianza. Ninguno de los servicios está disponible en el proxy del nodo.

* PodResources v1 implementa `List`, `Get` y `GetAllocatableResources`.
  Informa de asignaciones de plugins de dispositivos, inventario en buen
  estado y dispositivos DRA preparados. Los límites compartidos de CPU y
  memoria no asignan identificadores exclusivos ni reservas NUMA.
  El [esquema](../../proto/podresources/api.proto) procede de
  `k8s.io/kubelet` v0.37.3.
* El socket de inspección requiere crun nativo. Ofrece versión y estado
  CRI v1, listas y estado de sandboxes y contenedores, estadísticas de
  contenedores y `StopContainer`. También ofrece `ImageFsInfo`, `ListImages`
  e `ImageStatus` de solo lectura. `crictl` consulta el espacio del almacén
  de imágenes incluso para listar contenedores. La primera consulta mide el
  directorio del almacén y las siguientes reutilizan la medición en caché.
  Usa el ID completo del contenedor gestionado
  y un plazo de 0 a 60 segundos. La parada puede interrumpir el servicio.
  Rige la política de reinicio del Pod. Este socket informa de
  `InspectionOnly` y no permite iniciar Pods, descargar imágenes, ejecutar
  comandos ni eliminar contenedores. Los agentes con CRI externo usan el
  socket de su runtime. No hace falta otro proceso ni otro shim.

Para ver los intentos actuales en el nodo como root, ejecuta

```sh
crictl --runtime-endpoint unix:///run/litek8s-api/cri.sock ps
crictl --runtime-endpoint unix:///run/litek8s-api/cri.sock stats
```

## Logs

No hay almacén de logs: una búsqueda va a cada nodo, y cada agente de nodo
lee los archivos de log de CRI que ya escribe (`<time> <stream> <F|P> <text>`,
rotados a los 10 MiB). El agente filtra (namespace, selector de labels de
pods, regex del nombre del pod, contenedor, rango de tiempo, una regex sobre
el texto), se queda con las `limit` coincidencias más recientes y las envía
en streaming; el API server las combina por tiempo. `--follow` sigue leyendo
el final (y toma los contenedores que arrancan después).

Los logs sobreviven a su contenedor: cuando el runtime crun elimina uno (su
pod se borró, o se reinició dos veces), sus archivos se mueven al archivo
histórico del nodo,
`<node dir>/logs/<namespace>/<pod>/<container>.<attempt>.<uid>.log` con las
labels del pod junto a ellos, y también se buscan, hasta que
`--obs-log-retention` (7 días) o `--obs-log-max-size` (512 MiB por nodo,
los más antiguos primero) los eliminan. `--live-only` los omite.

```bash
litek8s logs -l app=web --since 1h --grep 'ERROR|panic'
litek8s logs api- -n prod -f                      # pods cuyo nombre coincide con api-
litek8s logs --grep '(?i)timeout' --since 2026-10-19T08:00:00Z --until 30m --json
```

API: `GET /litek8s/v1/logs?namespace=&selector=&pod=&container=&since=&until=&grep=&limit=&follow=&node=&liveOnly=`
responde con líneas JSON (`ts`, `namespace`, `pod`, `container`, `node`,
`stream`, `line`); un nodo que no puede responder agrega
`{"node": …, "error": …}`. `since`/`until` son una duración hacia atrás desde
ahora (`1h`) o RFC 3339.

En el runtime de Docker (macOS sin VM de dev) el agente lee los logs a través
de Docker en lugar de archivos, y no hay archivo histórico.

## Alertas

El API server evalúa las reglas cada 30 s. Una alerta está *pending* hasta
que pasa su `for`, luego *firing*; se *resuelve* cuando la expresión deja de
devolverla (las alertas resueltas siguen en la lista 15 minutos). El estado se
guarda en `<data dir>/obs/alerts.json`: un reinicio ni olvida una alerta ni la
notifica dos veces.

### Reglas integradas

| alerta | expresión | for | severidad |
|---|---|---|---|
| `KubePodCrashLooping` | `max_over_time(kube_pod_container_status_waiting_reason{reason="CrashLoopBackOff"}[5m]) >= 1` | 1m | warning |
| `KubeContainerOOMKilled` | última terminación `OOMKilled` y un reinicio en los últimos 10 m | – | warning |
| `KubePodRestartLoop` | `increase(kube_pod_container_status_restarts_total[15m]) > 3` | – | warning |
| `KubePodNotReady` | Pending o Unknown | 15m | warning |
| `KubeNodeNotReady` | `kube_node_status_condition{condition="Ready",status="true"} == 0` | 2m | critical |
| `KubeNodePressure` | condición de presión de Disk/Memory/PID | 2m | warning |
| `NodeFilesystemAlmostFull` | < 10 % libre en el sistema de archivos del directorio de datos | 5m | warning |
| `NodeMemoryLow` | < 10 % de memoria disponible | 5m | warning |
| `KubePersistentVolumeFillingUp` | < 15 % libre en un volumen | 2m | warning |
| `Litek8sMetricsSeriesRefused` | el almacén rechazó series (presupuesto) | – | warning |

`--no-builtin-alerts` las desactiva; mejor silencia las que no quieras una por
una.

### Tus reglas: `AlertRule`

El spec es el de un `PrometheusRule`: grupos de reglas con `alert`, `expr`,
`for`, `labels`, `annotations` (`{{ $labels.x }}`, `{{ $value }}`,
`| humanize`, `| humanizePercentage`, `| humanize1024`). Los objetos
`PrometheusRule` de `monitoring.coreos.com/v1` existentes también se leen
cuando ese CRD está instalado. Los errores aparecen en `litek8s alerts` y en
`/api/v1/rules`.

```yaml
apiVersion: observability.litek8s.dev/v1
kind: AlertRule
metadata: {name: web, namespace: shop}
spec:
  groups:
    - name: web
      rules:
        - alert: WebErrorsHigh
          expr: sum(rate(http_errors_total{app="web"}[5m])) > 1
          for: 5m
          labels: {severity: critical, team: web}
          annotations: {summary: "web serves {{ $value | humanize }} errors/s"}
```

(Las métricas de tus propias aplicaciones necesitan una fuente; litek8s
todavía no hace scraping de pods, ver Límites.)

### A dónde van las notificaciones: `AlertReceiver`

Objetos a nivel de cluster; cada receiver recibe todas las alertas con las
que coinciden sus `matchers` (todos ellos; sin matchers: todo), agrupadas por
evaluación, de nuevo cada `repeatInterval` (4h) mientras siguen disparándose,
y una vez al resolverse (`sendResolved`, por defecto true). Un receiver que
falla se reintenta con backoff (de 30 s a 10 min).

```yaml
apiVersion: observability.litek8s.dev/v1
kind: AlertReceiver
metadata: {name: phone}
spec:
  ntfy: {topic: my-cluster-alerts}            # url por defecto es https://ntfy.sh; tokenSecretRef para autenticación
  matchers: [{name: severity, value: critical}]
---
apiVersion: observability.litek8s.dev/v1
kind: AlertReceiver
metadata: {name: telegram}
spec:
  telegram:
    chatId: "123456789"
    botTokenSecretRef: {namespace: kube-system, name: telegram-bot, key: token}
---
apiVersion: observability.litek8s.dev/v1
kind: AlertReceiver
metadata: {name: hook}
spec:
  webhook: {url: "http://alert-handler.ops.svc:8080/alerts"}   # el JSON de webhook de Alertmanager (versión 4)
  repeatInterval: 1h
```

### Silences y acks

Un `Silence` silencia las alertas con las que coinciden sus matchers (`name`,
`value`, `isRegex`, `isEqual`) entre `startsAt` y `endsAt`. Un *ack* es un
silence sobre todas las labels de una alerta, marcado con
`observability.litek8s.dev/until-resolved`: el servidor lo borra cuando la
alerta se resuelve.

```bash
litek8s alerts silence alertname=KubePodCrashLooping namespace=dev --for 4h --comment deploying
litek8s alerts ack 3f2a9c1d04b7e6a1          # un fingerprint, o un nombre de alerta (todas sus alertas)
litek8s alerts silences
litek8s alerts unsilence silence-x7k2p
kubectl get alertrules -A; kubectl get alertreceivers,silences
```

## En `litek8s ui`

La vista Observe (9) muestra las alertas activas y los pods por CPU o memoria
(`s`), cada uno frente al límite del pod (o su request), con sparklines de los
últimos 30 minutos; `l` abre todos los logs del pod seleccionado (incluidos
los de contenedores que ya no existen), `L` busca por regex en los logs de
todos los pods de la última hora, `a` reconoce (ack) las alertas del pod
seleccionado, `A` todas ellas. Muestrea cada 10 s mientras está en pantalla y
nada en absoluto en caso contrario (ver [ui.md](ui.md#ligera-para-la-máquina)).

## Con varios API servers

En un cluster Raft, cada API server mantiene su propio almacén
(`<data dir>/obs`) con las muestras de los agentes conectados, sus propias
métricas (`instance` es el nombre del servidor) y el estado de los objetos
del almacén replicado. Al responder a una consulta de Prometheus, de
`metrics.k8s.io` (`kubectl top`, `litek8s top`) o de una regla de alerta,
el servidor solicita las series a los demás y las combina con las suyas.
La petición `POST /apis/server.litek8s.dev/v1/obs/select` se autentica
mediante mTLS entre servidores o con el secreto del cluster en modo de
compatibilidad. Para el estado de los objetos (`job="kube-state-metrics"`)
solo se usa la copia local. Si un servidor no responde en 5 s, se registra
el fallo y se omite ese servidor durante 15 s. Si responde con un error,
se vuelve a consultar en la siguiente petición.

Solo el líder evalúa las reglas, envía notificaciones y escribe `ALERTS`.
Los demás le reenvían las solicitudes de `/litek8s/v1/alerts` y
`/prometheus/api/v1/{rules,alerts}`. Las consultas de `series`, `labels` y
valores de etiquetas de Grafana siguen usando el almacén local.

## Límites

- Todavía no se hace scraping de los endpoints `/metrics` de las aplicaciones
  (anotaciones o ServiceMonitors): las series son las de la propia plataforma.
- Sin recording rules, subconsultas ni `@`; los niveles reducidos conservan un
  valor por bucket (el último en los contadores, la media en los gauges), así
  que `max_over_time` sobre datos antiguos ve promedios.
- La búsqueda de logs lee archivos: cada archivo se biseca hasta el inicio del
  rango de tiempo, pero un rango largo sobre un cluster muy verboso se lee
  completo (todos los nodos en paralelo); no hay índice.
- Un solo API server evalúa alertas y almacena métricas (ver arriba).

## Mediciones

En un guest de 2 vCPU / 3 GiB con la misma carga pequeña, frente a k3s con
kube-prometheus-stack (Grafana desactivado), Loki y Alloy
([bench/RESULTS.md](../../bench/RESULTS.md), "Observability: built in vs
kube-prometheus-stack + Loki"):

| | k3s + kube-prometheus-stack + Loki | litek8s |
|---|---|---|
| memoria | 1.4 GiB | +1.8 MiB |
| CPU, % de una vCPU | 4.2 % | +0.03 % |
| imágenes a instalar | 2.1 GiB | – (+2.1 MiB de binario) |
| series guardadas | 69.7 k | 342 (un conjunto seleccionado, ver arriba) |
| métricas en disco | 2.0–4.1 GB para 10 días | ≈ 10 MB para 90 días (1.6 bytes/muestra) |
| logs en disco además de los archivos de CRI | ≈ 52 MiB/día | 0 |
| consultas | < 2 ms métricas, 15–50 ms logs | < 5 ms métricas, 11–27 ms logs |

El almacén por sí solo, en un cluster simulado de 3 nodos con 240 contenedores
(5,560 series, 6 horas de muestras cada 10 s; `cargo test --release --lib
tsdb_memory_for_a_home_cluster -- --ignored --nocapture`): ingiere 4 millones
de muestras/s, mantiene un índice de 1 MiB y 1.8 MiB de head chunks (RSS +6.4
MiB), y responde un select de una hora de 240 series en 6 ms. Después de todo
el corpus de compatibilidad (119 casos, 47 charts de Helm instalados y
eliminados), el almacén tenía 4,839 series en 1.4 MB de memoria y 2.5 MB en
disco.

La vista Observe de `litek8s ui` en reposo usa 0.00 % de CPU y 0.4
despertares/s mientras muestrea (cada 10 s), 4.4 MiB de RSS.
