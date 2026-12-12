# Rendimiento de las integraciones de Kubernetes

Las mediciones iniciales comparan los binarios de la versión de producción del árbol de trabajo de la especificación 11 del 30 de noviembre de 2026 con la línea base `392bf1c` (litek8s 0.2.26). Cada par utiliza la misma plataforma y compilador. Las mediciones identifican los binarios a continuación. La instantánea Linux precedió a los cambios de calificación kube-router posteriores.

## Nodo Linux predeterminado

Ubuntu 24.04.5 arm64, kernel 6.8.0-147-generic, en QEMU 11.1.1 con HVF, cuatro vCPUs y 4 GiB de RAM de invitado. Ambos binarios fueron compilados con Rust 1.90.0 y `cargo build --release --locked` en el invitado para `aarch64-unknown-linux-gnu`. WAL, selección automática de runtime con crun 1.14.1, red integrada, nodo local y observabilidad predeterminada activas. El cluster inactivo tenía una carga de trabajo vacía.

| Medición | Referencia | Versión de la especificación 11 |
| --- | ---: | ---: |
| Binario del perfil release, bytes | 52,793,624 | 56,048,672 |
| Tiempo hasta que la API está lista, mediana en ms | 65.7 | 53.2 |
| CPU en reposo, porcentaje de un núcleo. | 0.04372 | 0.03819 |
| Listar 100 ConfigMaps, p50 ms | 0.170 | 0.169 |
| Listar 100 ConfigMaps, p99 ms | 0.229 | 0.236 |
| Desde crear un ConfigMap hasta recibir el evento de watch, p50 en ms | 0.109 | 0.131 |
| Desde crear un ConfigMap hasta recibir el evento de watch, p99 en ms | 0.152 | 0.270 |
| Tiempo hasta que el nodo está listo, mediana en ms | 68.0 | 55.0 |
| PSS sumado en estado de inactividad, MiB | 24.31 | 27.51 |
| Memoria del cgroup de servicio inactivo, MiB | 6.09 | 4.47 |

El binario creció un 6,17%. El PSS actual al final de la ventana era de 27,51 MiB, por debajo del objetivo de memoria inactiva de 65 MiB. Ambos procesos de construcción excedieron el objetivo inactivo del 0,01% para un núcleo de CPU en este ámbito de nodo completo. El tiempo de creación de Linux, p99, aumentó en 0,118 ms en esta muestra.

El servidor API y el agente local se ejecutaban en un único servicio de systemd, incluyendo cualquier proceso auxiliar de corta duración dentro del cgroup de ese servicio. La suma de PSS se realiza para todos los procesos del servicio. La columna de memoria del cgroup representa la carga del kernel `memory.current` y refleja la propiedad de la caché de páginas, por lo que las lecturas pueden ser menores que PSS cuando las páginas mapeadas se han cargado en otros lugares.

## Plano de control predeterminado en macOS

Apple M4 Max, arm64 macOS 27.2.1, Rust 1.99.0. Se habilitaron WAL y la observabilidad. El servidor de API independiente se utilizó con `--no-node --no-cluster-dns --in-cluster-port 0`. Los datos de RSS, la huella física y el uso de CPU del usuario + sistema se obtuvieron de `proc_pid_rusage`.

| Medición | Referencia | Versión de la especificación 11 |
| --- | ---: | ---: |
| Binario del perfil release, bytes | 49,255,344 | 52,406,816 |
| Tiempo hasta que la API está lista, mediana en ms | 22.3 | 13.8 |
| CPU en reposo, porcentaje de un núcleo. | 0.00016 | 0.00014 |
| Listar 100 ConfigMaps, p50 ms | 0.263 | 0.247 |
| Listar 100 ConfigMaps, p99 ms | 0.343 | 0.317 |
| Desde crear un ConfigMap hasta recibir el evento de watch, p50 en ms | 0.121 | 0.119 |
| Desde crear un ConfigMap hasta recibir el evento de watch, p99 en ms | 0.156 | 0.145 |
| RSS inactivo, MiB | 19.58 | 20.41 |
| Huella física inactiva, MiB | 5.61 | 5.80 |

El binario creció un 6,40%. Los binarios Mach-O utilizaban las mismas nueve bibliotecas y frameworks del sistema. La versión de lanzamiento incluye el código de transporte HTTP/2 y protobuf para las nuevas integraciones. El ámbito de proceso predeterminado era el servidor API, y en Linux, el agente de nodo integrado y su ruta de ejecución incorporada.

Una versión posterior de macOS que incluye soporte para kube-router, alcanzó un tamaño de 52,602,688 bytes, un 6.80% más que la línea de base.

## Método de muestreo

Startup se refiere al tiempo mediano de tres inicios con directorios de datos frescos. El inicio se realiza antes del lanzamiento del proceso en macOS o la invocación de `systemd-run` en Linux, y finaliza cuando `/readyz` tiene éxito. La columna "Linux Node" mide la primera respuesta autenticada que reporta `Ready=True`. Los caches del sistema operativo se calientan a lo largo de los tres inicios. El "baseline" se ejecuta antes del actual.

Una instancia independiente se establece durante 20 segundos antes de cada ventana inactiva. La utilización de la CPU se calcula como el cambio en el tiempo de CPU dividido por la ventana transcurrida de 60 segundos, expresado como un porcentaje de un núcleo. Las tablas muestran la memoria al final de la ventana. El ámbito de Linux utiliza el `cpu.stat` del servicio, mientras que el ámbito de macOS utiliza los contadores de usuario y sistema del proceso del servidor.

Tras la fase de prueba, un cliente HTTPS utilizó el kubeconfig generado para crear 100 ConfigMaps y generar 320 listas secuenciales filtradas por selector. Una operación de observación y una conexión de escritura midieron la creación secuencial de 220 ConfigMaps a través de la recepción del evento `ADDED` correspondiente. Cada medición descartó las primeras 20 operaciones de "calentamiento". Las lecturas de listas incluyeron el cuerpo completo de la respuesta. Las lecturas de observación incluyeron la respuesta de escritura y la entrega del evento. Estas mediciones utilizaron conexiones de "ping" (loopback) y una sola prueba por plataforma.

## Consumo de recursos en Linux con las integraciones opcionales

Ubuntu 24.04.5 arm64, Linux 6.8.0-147-generic, QEMU 11.1.1 con HVF, dos vCPUs y 2 GiB de RAM de invitado. El mismo binario de Linux actual se ejecutó con HPA integrado y la política de rollout habilitada, etcd 3.6.5 con un prefijo dedicado y mTLS, containerd 2.1.6 y runc 1.3.4. Se utilizó una CNI de propiedad del runtime con puente, host-local y portmap, provenientes de los plugins CNI 1.8.0 con un proveedor de políticas `none`. Se utilizó el driver hostpath de la CNI v1.15.0, node-driver-registrar v2.13.0, external-provisioner v5.2.0 y external-attacher v4.8.0. Los drivers Pod y CSINode de registro estaban listos.

Los servicios se establecieron durante 20 segundos después del registro del controlador, y luego se ejecutaron durante 120 segundos, utilizando únicamente el Pod del controlador. Las cgroups medidas incluían los servicios litek8s, etcd y containerd systemd, además del slice Pod. Los plugins de CNI son ejecutables de corta duración. La carga de memoria de containerd incluye la memoria utilizada para almacenar en caché las imágenes de prueba al descargar e instalar las imágenes.

| Alcance | PSS al final, MiB | Memoria del cgroup al final, MiB | CPU, porcentaje de un núcleo |
| --- | ---: | ---: | ---: |
| Servidor y agente de litek8s. | 37.490 | 11.141 | 0.089 |
| etcd | 34.457 | 13.312 | 0.290 |
| containerd y shim | 69.639 | 377.531 | 0.128 |
| CSI: Conductor de Pod y Sandbox | 120.918 | 28.480 | 0.072 |
| Total | **262.504** | **430.465** | **0.579** |

Una carga de trabajo separada se utilizó en el invitado que optó por participar, empleando kubectl v1.33.13 y las mismas integraciones. Un despliegue de BusyBox asignó una solicitud CSI de 64 MiB provisionada dinámicamente. La carga de CPU escaló la operación de un único réplica a dos. La política de despliegue registró la revisión 2 como saludable después de una actualización de imagen de BusyBox 1.36.1 a 1.37.0. Los pods reemplazados pudieron leer un archivo escrito por la primera revisión. Al eliminar la carga de CPU, el despliegue volvió a una única réplica y generó el segundo evento `SuccessfulRescale`.

## Compatibilidad

`compat/run.sh --tiers L0,L1` pasó todas las 57 pruebas contra el sistema de control macOS aislado con kubectl v1.33.13 upstream. L0 pasó 7/7 y L1 pasó 50/50 en las versiones macOS 11.

| Verificación del repositorio | Resultado |
| --- | --- |
| `cargo nextest run`, cargo-nextest 0.9.140 | 813 completados, 6 omitidos. |
| `cargo fmt --check` | Ambas revisiones presentan diferencias de formato en archivos existentes. Cada nuevo archivo de Rust se formatea correctamente con rustfmt. |
| `cargo clippy --all-targets -- -D warnings`, Clippy 0.1.99 | Ambas revisiones fallan. La línea de base reportó 272 diagnósticos de biblioteca y 290 diagnósticos de prueba de biblioteca. Actualmente se reportan 271 y 289, sin agregar nuevos diagnósticos al comparar por ruta y mensaje. |
| `git diff --check` y ShellCheck 0.11.0 | Superadas |

## Conformidad con Kubernetes v1.33.13

La ejecución oficial de conformidad v1.33.13 de Linux arm64 utiliza un cluster crun predeterminado con dos nodos Ready. El intento inicial con un solo nodo infringía el requisito de upstream de tener al menos dos nodos.

Un primer intento de dos nodos falló al utilizar una resolución DNS solo a través de LAN, y no logró resolver los casos de ClusterIP-a-NombreExterno y NodePort durante la resolución DNS. Los Pods de prueba utilizaron `10.42.0.1` como servidor de resolución, mientras que la configuración había vinculado el servidor DNS a su dirección de LAN. Al restaurar la vinculación DNS predeterminada, el servidor escuchó en la gateway del Pod y ambos casos oficiales pasaron.

La ejecución corregida completó 417 de 419 casos de conformidad en 33 minutos y 2 segundos. Utilizó cuatro trabajadores en paralelo, seguidos de una fase serial, dentro de un plazo exterior de 45 minutos.

| Fase | Superadas | Fallidas | Casos de cumplimiento omitidos |
| --- | ---: | ---: | ---: |
| Paralelo | 388 | 2 | 0 |
| Serie | 29 | 0 | 0 |
| Total | **417** | **2** | **0** |

Una verificación separada, que replicaba el fallo de ExternalName en la línea base `392bf1c`, mostró el mismo problema de DNS con solo LAN. El caso oficial de ExternalName fue exitoso en la línea base y en la versión 11 posterior, cuando ambos utilizaron la vinculación predeterminada.

El trabajador del “run” corregido perdió su conexión LAN de prueba entre las 19:39:03 y las 19:40:50 UTC cuando la limpieza de una VM compartida detuvo el switch de la LAN. Ambos nodos volvieron a “Ready” después de restaurar el switch. La suite continuó sin registrar ningún fallo en ese período. A las 19:50:44 UTC, el caso “v1.17 Sample API Server Aggregator” expiró al esperar la `wardle` APIService. A las 19:51:40 UTC, el caso de ciclo de vida HTTP “preStop” expiró al esperar que el manejador HTTP registrara la llamada de retorno.

El caso del Agregador enfocado reprodujo el tiempo de espera en la línea base `392bf1c` después de 93 segundos. Ambos contenedores estaban listos y el descubrimiento de backend devolvió un HTTP 403. El caso de preStop HTTP enfocado pasó en la línea base y en la versión posterior 11.

## SHA-256 de los artefactos

| Plataforma y revisión | SHA-256 |
| --- | --- |
| macOS: nivel base | `3ba3dca9b3bc37fe15cd78090c2ff9715c6813332fd1ca76d332f7f308073de6` |
| macOS versión 11 – instantánea | `42aea926e669c06bfdb41f242a02440f7860294dbaf9af3b1b38fd02376052a8` |
| macOS, versión posterior 11 | `8c37f11782d36c5e78d34ef603fd1049fa544f8f890e81b9081b078b5419a07b` |
| Linux base | `69ca6c4dbb73190077309cbcb18b942b281e1a42793560292d3940d2a67e9d22` |
| Linux, versión 11 (instantánea) | `b59dbd528425c484daec25eaeb7e66b2df56279365bc587f235fbfeabd7cfaa0` |
| Versión de previsualización de la próxima versión de Linux. | `7842654710a50c1977ff6addacdb21a261b82a139ba3f4a9d560804ec9ce43ed` |

## Mediciones en Linux tras la revisión

La ejecución del 1 de diciembre en UTC utilizó compilaciones de Rust 1.90.0 con el perfil de lanzamiento en los mismos invitados QEMU de Ubuntu 24.04.5 arm64. La carga de trabajo y los procedimientos de muestreo corresponden a los ámbitos mencionados anteriormente. La instantánea de lanzamiento post-revisión incluye las correcciones de ejecución, almacenamiento y controlador. Posteriormente, la formattación y la eliminación de un inicializador de struct de Rust redundante no alteran esas rutas.

### WAL y crun por defecto

Los binarios de referencia y revisados se ejecutaron secuencialmente en el mismo huésped de cuatro vCPU, 4 GiB, con directorios de datos nuevos y sin cargas de trabajo. Cada muestra inactiva funcionó durante 60 segundos después de un asentamiento de 20 segundos. El muestreador de memoria omitió los procesos que salían entre la lectura de la lista de PID de cgroup y la apertura de sus contadores de memoria.

| Medición | Baseline `392bf1c` | Post-revisión Especificación 11 |
| --- | ---: | ---: |
| Binario del perfil release, bytes | 52,793,624 | 56,248,336 |
| Tiempo hasta que la API está lista, mediana en ms | 56.45 | 56.77 |
| Tiempo hasta que el nodo está listo, mediana en ms | 58.23 | 58.70 |
| PSS inactivo, MiB | 25.04 | 27.93 |
| Memoria del cgroup de servicio inactivo, MiB | 3.73 | 4.64 |
| CPU en reposo, porcentaje de un núcleo. | 0.07167 | 0.07362 |
| Listar 100 ConfigMaps, p50 ms | 0.179 | 0.178 |
| Listar 100 ConfigMaps, p99 ms | 0.228 | 0.258 |
| Desde crear un ConfigMap hasta recibir el evento de watch, p50 en ms | 0.108 | 0.109 |
| Desde crear un ConfigMap hasta recibir el evento de watch, p99 en ms | 0.138 | 0.148 |

El binario creció un 6,54%, y el uso de memoria inactiva (PSS) aumentó en 2,88 MiB. La versión revisada cumplió con el objetivo de 65 MiB de memoria inactiva. Ambos binarios superaron el objetivo del 0,01% de uso de CPU en reposo. La latencia y las lecturas de CPU describen esta prueba combinada.

### Componentes opcionales

La máquina virtual de dos vCPU ejecutaba etcd 3.6.5, containerd 2.1.6 con runc 1.3.4 y plugins CNI 1.8.0, así como el mismo controlador hostpath CSI y las sidecars que se utilizaron en la ejecución anterior. Las políticas de HPA y rollout estaban habilitadas. El servidor API y el agente local adoptaron el controlador Pod existente tras el reinicio. El controlador fue la única carga de trabajo durante la ventana de inactividad de 120 segundos, que siguió a un período de asentamiento de 20 segundos. La columna de memoria del cgroup incluye los cargos de caché de la máquina virtual de prueba.

| Alcance | PSS al final, MiB | Memoria del cgroup al final, MiB | CPU, porcentaje de un núcleo |
| --- | ---: | ---: | ---: |
| Servidor y agente de litek8s. | 31.81 | 6.02 | 0.155 |
| etcd | 36.92 | 40.11 | 0.462 |
| containerd y shim | 66.23 | 76.14 | 0.269 |
| CSI: Conductor de Pod y Sandbox | 122.44 | 146.07 | 0.123 |
| Total | **257.41** | **268.34** | **1.009** |

### Verificación tras la revisión

Nextest pasó 819 pruebas y omitió seis. Tanto el WAL como etcd real pasaron
los 57 casos L0/L1 con kubectl v1.33.13. El perfil crun integrado pasó los
28 casos L2/L3 y montó un volumen trasladado por una versión anterior con
un PVC previamente vinculado. La prueba de etcd verificó la paginación
entre namespaces con revisión fija, el borrado durante una alarma de
espacio del backend y la recuperación cuando la conexión del watch original
seguía abierta pero ya no entregaba actualizaciones. El driver CSI real de
referencia transfirió el uso exclusivo del PVC mientras aún existía el
objeto del primer Pod terminado. La prueba de CRI confirmó el arranque
con una imagen en caché y política `Never`, el error `ErrImageNeverPull`
con una imagen ausente y la visibilidad tanto del grupo primario solicitado
como de la salida archivada del contenedor eliminado.

La revisión usó la versión fijada de la implementación en Go para aclarar
dos aspectos de HPA. Al calcular el recuento inicial de réplicas de una
política, Kubernetes tiene en cuenta los cambios recientes en ambas
direcciones. Un fallo parcial de las métricas bloquea una reducción de
réplicas propuesta. litek8s conserva ambos cálculos, emite un evento Warning
si hay fallos parciales y sigue informando de las métricas válidas. [Controlador HPA de Kubernetes v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/podautoscaler/horizontal.go)

Strict Clippy siguió reportando el mismo perfil de diagnóstico heredado como el árbol pre-revisión "Spec 11", con 271 diagnósticos de biblioteca y 289 diagnósticos de prueba de biblioteca, sin agregar nuevos diagnósticos basados en la ruta y el mensaje contra `392bf1c`. La formattación a nivel de repositorio aún reporta diferencias en los archivos existentes. La puntuación de conformidad en la versión anterior describe la instantánea de la versión anterior.

## Consumo de recursos de la especificación 12 y versión pública

Medido el 3 de diciembre de 2026 en Ubuntu 24.04.5 ARM64 invitados con dos vCPUs y 2 GiB de RAM cada uno. El binario público es el artefacto v0.2.26 Linux aarch64 verificado por suma de comprobación de la etiqueta en `d4c8481`. La construcción pública utiliza enlaces estáticos y se elimina. Especificaciones 12 simples y PGO usan enlaces GNU en `5e3332fc440edd86df1f4e0ffa89d8fee2098add`. El archivo binario pre-Spec 12 PGO también utiliza enlaces GNU. Las diferencias con el artefacto público incluyen la vinculación y las diferencias de construcción. [Liberación pública](https://github.com/jairoFernandez/litek8s/releases/tag/v0.2.26)

### Nodo único con WAL y crun

Tres ejecuciones por binario en una instancia, con nodo integrado, DNS predeterminado, estado del cluster fresco y caché de imágenes cálido. Esta carga de trabajo despliega, implementa, escala y reemplaza los Pods HTTP de BusyBox. Se muestrea el uso máximo de memoria durante esta carga de trabajo. PSS es la proporción de memoria residente del proceso litek8s. Las mediciones de memoria del cgroup de servicio miden una carga del kernel separada.

| Mediana | Public v0.2.26 | Spec 12 sin adornos | Spec 12 PGO |
| --- | ---: | ---: | ---: |
| Proceso inactivo (MiB) | 27.86 | 37.99 | 25.96 |
| Archivos inactivos respaldados en memoria (MiB) | 22.25 | 28.80 | 16.37 |
| PSS anónimo en reposo (MiB) | 5.61 | 9.18 | 9.47 |
| Proceso de pico muestreado, PSS (MiB) | 29.36 | 41.32 | 29.78 |
| Memoria del cgroup de servicio inactivo (MiB) | 6.14 | 9.78 | 10.07 |
| Memoria del cgroup de servicio máxima (MiB) | 12.20 | 26.91 | 26.31 |
| Uso del CPU de un servicio inactivo (% de un núcleo) | 0.150 | 0.109 | 0.101 |
| Pod LIST p99 (ms) | 1.812 | 1.254 | 1.690 |
| Pod eliminación y recuperación de servicios (s) | 1.180 | 2.185 | 2.194 |

[Resultados de un solo nodo](../../bench/results/2026-12-03-spec12-arm64/single-node/comparison.md) · [Suma de comprobación binaria](../../bench/results/2026-12-03-spec12-arm64/single-node/binaries.sha256) · [Somas de comprobación originales de las pruebas](../../bench/results/2026-12-03-spec12-arm64/single-node/observations.sha256)

La comparación independiente y precisa de la fuente reconstruyó la línea de base pre-Especificación 12 (`9957e58`) y la versión estándar integrada, utilizando el mismo entorno de herramientas GNU y las mismas banderas. El uso de PSS aumentó de 32,57 a 38,17 MiB. El rendimiento de LIST aumentó de 6.586 a 10.062 solicitudes/s, mientras que el rendimiento de GET disminuyó de 291.884 a 242.606 solicitudes/s.

### Tres servidores Raft dedicados y dos nodos que solo ejecutan cargas de trabajo

Tres ejecuciones por construcción utilizaron el mismo host, la imagen de invitado fijada, el fixture y el ciclo de vida del Pod. La publicación pública se ejecutó en lotes posteriores. Las dos construcciones de PGO reutilizaron los seis ensayos completados. Los votantes utilizaron `--no-node` y los workers alojaron todos los Pods. La verificación de estado verifica el despliegue, la implementación, la escalabilidad y el reemplazo. El uso inactivo del CPU se midió durante más de 15 segundos. Los nodos seguidores y trabajadores combinaron ambos nodos en las tres ejecuciones.

| Rol y métrica | Public v0.2.26 | Pre-Especificación 12 PGO | Spec 12 PGO |
| --- | ---: | ---: | ---: |
| Líder de Raft, proceso inactivo PSS (MiB) | 24.26 | 24.97 | 29.78 |
| Líder de Raft, PSS máximo del proceso (MiB) | 31.68 | 32.04 | 37.55 |
| Líder de Raft, CPU de servicio inactivo (% de un núcleo) | 0.682 | 0.577 | 0.553 |
| Seguidor, proceso inactivo (PSS) (MiB) | 22.95 | 22.98 | 26.22 |
| Seguidor, PSS máximo del proceso (MiB) | 23.81 | 23.78 | 27.28 |
| Procesador (uso de un solo núcleo) de un servicio en segundo plano. | 0.305 | 0.295 | 0.293 |
| Agente exclusivo para trabajadores, proceso inactivo PSS (MiB) | 17.53 | 14.83 | 17.13 |
| Agente exclusivo para trabajadores, PSS máximo del proceso (MiB). | 20.04 | 16.02 | 19.21 |
| Agente exclusivo para trabajadores, servicio inactivo (uso de CPU de un solo núcleo) | 0.116 | 0.122 | 0.112 |
| Todos los cinco procesos de litek8s, PSS inactivo (MiB) | 105.22 | 100.55 | 116.41 |

[Resultados completos de cinco nodos](../../bench/results/2026-12-03-spec12-arm64/dedicated-ha/comparison.md) · [Orígenes de la prueba](../../bench/results/2026-12-03-spec12-arm64/dedicated-ha/provenance.json) · [Sumas de comprobación de los binarios](../../bench/results/2026-12-03-spec12-arm64/dedicated-ha/input-binaries.sha256) · [Sumas de comprobación de los binarios originales](../../bench/results/2026-12-03-spec12-arm64/dedicated-ha/observations.sha256)

### Mediciones históricas con PGO

Las pruebas del 1 y 3 de diciembre utilizaron Linux ARM64 nativo y cargas de trabajo reales. La topología histórica de Raft incluía agentes integrados en sus votantes. Cada fila muestra la memoria promedio del proceso PGO en tres pruebas.

| Experimento | Rol | PSS en reposo (MiB) | Pico de PSS (MiB) |
| --- | --- | ---: | ---: |
| Primera ejecución de PGO | Nodo único | 23.28 | 25.26 |
| Primera ejecución de PGO | Líder de Raft | 28.67 | 31.57 |
| Primera ejecución PGO ponderada por roles | Worker | 13.73 | 14.61 |
| Primera ejecución PGO ponderada por roles | Nodo único | 22.32 | 25.29 |
| Primera ejecución PGO ponderada por roles | Líder de Raft | 28.22 | 31.58 |
| Especificación PGO 12 (renovado) | Worker | 16.26 | 18.17 |
| Especificación PGO 12 (renovado) | Nodo único | 25.66 | 29.67 |
| Especificación PGO 12 (renovado) | Líder de Raft | 33.03 | 37.20 |

[Comparaciones históricas y tamaños de ejecuciones](../../bench/results/2026-12-03-spec12-arm64/historical-pgo/historical-comparison.md) · [Somas de comprobación originales de las pruebas](../../bench/results/2026-12-03-spec12-arm64/historical-pgo/SHA256SUMS)

Las combinaciones de gráficos de memoria de un solo nodo y HA muestran los valores de pico PSS en reposo y muestreado en un eje MiB compartido para cada construcción y rol. Cada fase continúa mostrando el mínimo, la media aritmética, la mediana y el máximo a partir de las observaciones retenidas. Las primeras mediciones PGO se registran en la tabla histórica y en el archivo CSV de estadísticas. [Gráfico](../../bench/results/2026-12-03-spec12-arm64/memory-by-topology.html) · [Gráfico vectorial](../../bench/results/2026-12-03-spec12-arm64/memory-by-topology.svg) · [CSV de estadísticas](../../bench/results/2026-12-03-spec12-arm64/memory-by-topology.csv)

### Experimento con PGO en el shim de crun

La misma revisión de Spec 12 y la cadena de herramientas Rust 1.90.0 GNU ARM64 produjeron ambos binarios. El binario experimental agrega ocho perfiles de cuña a los perfiles de trabajador, nodo único y líder existentes. Los tres pesos del núcleo son idénticos en las dos construcciones. Los contadores LLVM confirman que la cuña separada ejecutó sus trayectorias de bombeo de troncos y manejo de salidas durante el entrenamiento. [Procedimiento de referencia](../../bench/PGO.md#separate-build-comparisons)

Cada instancia ejecutó tres pruebas en la misma máquina virtual Ubuntu de 2 vCPU y 2 GiB, con una caché de imagen BusyBox precalentada. La prueba muestreo los shims desconectados después de verificar la salida estándar y la salida de error, primero con un Pod en ejecución y luego con ocho. Los valores de PSS reportados cubren los procesos de los shims. Cada prueba también verificó que los shims terminaran después de eliminar sus Pods.

| Mediana de tres ejecuciones | Core PGO | Core + shim PGO | Cambio |
| --- | ---: | ---: | ---: |
| Un shim PSS (KiB) | 2,953 | 2,349 | −604 (−20.5%) |
| Un archivo de shim para PSS (KiB) | 1,336 | 729 | −607 |
| Un shim anónimo PSS (KiB) | 1,620 | 1,620 | 0 |
| Ocho shims, un total de PSS (KiB). | 15,088 | 14,372 | −716 (−4.7%) |
| Ocho shims, con PSS de respaldo de archivo (KiB). | 2,136 | 1,408 | −728 |
| Ocho shims, combinados con PSS anónimo (KiB). | 12,952 | 12,964 | +12 |
| Ocho shims, con un promedio de PSS por shim (KiB). | 1,886.0 | 1,796.5 | −89.5 |
| Tamaño ejecutable (MiB) | 59.248 | 59.118 | −0.130 |

Las páginas respaldadas por archivos son las responsables de los ahorros medidos. PSS distribuye las páginas compartidas entre los shims, de modo que el ahorro específico de un único shim no se multiplique por ocho. El rendimiento de la API central y del agente con el nuevo perfil y la compilación de lanzamiento público de musl permanecen sin medir.
[Comparación de Shim](../../bench/results/2026-12-03-spec12-arm64/shim-pgo/comparison.md) · [Gráfico](../../bench/results/2026-12-03-spec12-arm64/shim-pgo/shim-memory.html) · [Estadísticas en formato CSV](../../bench/results/2026-12-03-spec12-arm64/shim-pgo/shim-memory.csv) · [Somas de verificación binarias y de prueba](../../bench/results/2026-12-03-spec12-arm64/shim-pgo/observations.sha256)

### Pruebas básicas de cinco perfiles de VM

Los binarios simples y optimizados de GNU ARM64 vinieron de Spec 12 revisión `5e3332fc` y corrieron la misma carga de trabajo en máquinas virtuales en un solo host. Los tres Raft votantes también corrieron Pods. El binario optimizado utiliza los cinco perfiles de rol en el orden y proporciones descritos en el [Guía PGO](../../bench/PGO.md#what-runs).

La prueba de humo ejecutó cada binario una vez por rol. Los valores a continuación representan el PSS de inactividad respaldado por el archivo, con la suma de los ocho shims en el caso de los shims. La comparación dedicada-HA mencionada anteriormente utilizó una topología diferente y tres ejecuciones por construcción.

| Rol | Sencillo (MiB) | Cinco perfiles PGO (MiB) |
| --- | ---: | ---: |
| Ocho shims crun. | 1.93 | 1.27 |
| Worker independiente | 23.16 | 14.47 |
| Seguidor de Raft | 31.22 | 18.54 |
| Nodo único | 28.82 | 16.94 |
| Líder de Raft | 31.72 | 20.54 |

[Resultados de memoria](../../bench/results/2026-12-03-spec12-arm64/five-profile-smoke/memory.csv)
[Somas de bits](../../bench/results/2026-12-03-spec12-arm64/five-profile-smoke/binaries.sha256)

### Diagnóstico de memoria anónima

Una ejecución separada de GNU ARM64 para diagnóstico reprodujo las cargas de trabajo de Raft-líder, tanto en un solo nodo como en nodos co-localizados, una vez por cada construcción PGO, utilizando el archivo binario pre-Especificación 12 y el archivo binario de Especificación 12 con cinco perfiles. La ejecución analizó las asignaciones de pila y las estadísticas del asignador de la instancia de proceso medida. La memoria residente anónima (RSS) y la PSS coincidieron en cada muestra, sin intercambio (swap).

En el líder, el espacio no utilizado y anónimo de PSS aumentó en 1.76 MiB, incluyendo 0.91 MiB de páginas de pila residentes y 0.71 MiB en arenas del asignador. La mayor parte del aumento en la pila se debió a los principales trabajadores de Tokio. Los dos hilos dedicados de Raft utilizaron la misma cantidad total combinada en las diferentes compilaciones. Después de la limpieza de la carga de trabajo, una llamada de diagnóstico a `malloc_trim(0)` liberó 0.98 MiB en el líder de Spec 12 y 0.82 MiB en el nodo único de Spec 12, mientras que glibc reportó bytes de asignación en uso sin cambios. La traza de la memoria no capturó las pilas de llamadas, por lo que la atribución específica de las características sigue siendo incierta.
[Muestras de memoria anónimas](../../bench/results/2026-12-03-spec12-arm64/anonymous-memory.csv)
