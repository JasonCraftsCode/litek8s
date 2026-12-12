# Referencia de flujos de trabajo y rendimiento de la especificación 12

> Los enlaces en la carpeta `target/` se refieren a los artefactos locales en el host de calificación.
> Consulte [los resultados de las pruebas publicados](../../../bench/results/) para informes verificados.

El catálogo de flujos de trabajo define los pesos, los flujos de trabajo requeridos y los casos individuales. La frecuencia e impacto para los clusters de desarrollo local, borde y producción pequeña guían la asignación de pesos. Un flujo de trabajo obtiene su peso completo solo cuando todos los casos listados son completados. La prueba agrupada requiere 80 puntos y todos los flujos de trabajo requeridos. La prueba de referencia requiere que todos los casos sean completados. [Catálogo de flujos de trabajo](../../../compat/workflows.json) · [Especificación 12](12-kubernetes-workflow-coverage.md)

## Reproducir la prueba de cobertura

Utilice un cluster desechable con tres nodos Linux "Ready", sin reasignación, con etiquetas de nombre únicas y sin "taints" definidos. El caso de PVC reinicia un trabajador y el servidor API. Mantenga un kubeconfig dedicado y pase el ejecutable que controla esas reinicias. El "harness" de la VM proporciona ambos.

| Componente | Versión o configuración |
| --- | --- |
| kubectl | `v1.33.13` |
| Helm | `v3.18.6` |
| Grupo compacto | Versión de lanzamiento con crun, configuración local, red integrada y la configuración predeterminada del controlador. |
| Referencia | kubeadm, kube-apiserver y kubelet `v1.33.13`, junto con kube-proxy y CoreDNS de kubeadm. |
| Tiempo de ejecución de referencia | Ubuntu containerd `2.2.1-0ubuntu1~24.04.4` |
| Referencias a la red, PVCs y métricas. | Calico VXLAN `v3.30.7`, Proveedor de Ruta Local `v0.0.32`, y Servidor de Métricas `v0.8.1` |
| Construcción de Linux | Cargo y Rust `1.90.0`, perfil de lanzamiento, PGO deshabilitado |

Descargue los clientes para su arquitectura de host y verifique sus sumas de comprobación publicadas. Ponga kubectl y Helm primero en `PATH`. Construye el binario Linux litek8s con `LITEK8S_RELEASE=1 dev/cargo build --locked --release`. El arnés de referencia provee al cluster con Kubernetes binarios. [Lanzamientos de clientes Kubernetes](https://dl.k8s.io/) · [Lanzamiento de Helm](https://github.com/helm/helm/releases/tag/v3.18.6) · [Crear un cluster con kubeadm](https://v1-33.docs.kubernetes.io/docs/setup/production-environment/tools/kubeadm/create-cluster-kubeadm/)

```sh
# Run from the workflow fixture checkout. Use a fresh scratch directory.
export BENCH_WORK="$(mktemp -d)"
report_dir="$(mktemp -d)"
export LITEK8S_BIN=/path/to/linux/litek8s
export SPEC12_BUNDLED_OPTIONS=--hpa-controller=builtin
profile=bundled-hpa
harness=bench/spec12-cluster.sh
# For the upstream reference, use profile=reference and harness=bench/spec12-upstream.sh.
"$harness" up
export KUBECONFIG="$BENCH_WORK/spec12.kubeconfig"
python3 compat/workflow-coverage.py run --profile "$profile" \
  --kubeconfig "$KUBECONFIG" --restart-hook "$harness" \
  --output "$report_dir/workflows"
compat/run.sh --tiers L0,L1,L2,L3 --target "$profile" --out "$report_dir/compat"
"$harness" down
```

Ejecuta `down` después de conservar la evidencia, incluso cuando una verificación falle. Cada sistema utiliza tres superposiciones escasas, 2 vCPUs por VM y un túnel SSH vinculado a la dirección de retorno. Cada VM tiene 3 GiB de RAM, con 4 GiB para el plano de control upstream. Se puede reutilizar una imagen de invitado de solo lectura en un directorio dedicado mediante un enlace simbólico dentro de `images/`.  Sobrescribe `SPEC12_SSH_BASE`, `SPEC12_API_PORT` y `BENCH_LAN_PORT` con puertos no utilizados cuando se ejecutan múltiples pruebas simultáneamente. Realiza pruebas de rendimiento con otros invitados y crea cargas de trabajo en estado de inactividad.

Los registros de las instalaciones que utilizan su directorio de scratch y guardan el UID `kube-system` de la API al inicio. El evaluador utiliza una copia privada y simplificada del contexto de kubeconfig seleccionado para la calificación, los casos, Helm y la limpieza de espacios de nombres. Los hooks de reinicio verifican el UID del cluster a través del mismo contexto antes de llegar a la VM. Al finalizar o cancelar, el evaluador detiene el caso activo y permite que su supervisor solicite la eliminación del espacio de nombres antes de liberar el kubeconfig temporal. Ambos "harness" (herramientas) desactivan los invitados después de un inicio fallido y se recuperan de una conexión SSH de control faltante o inválida. Ejecute `python3 bench/test-spec12-baseline.py` para probar estas verificaciones, la validación y la prueba de rendimiento sin necesidad de iniciar los invitados.

El perfil `bundled-hpa` coincide con la configuración predeterminada del servidor actual. El ejemplo fija la opción para que también funcione con binarios más antiguos. Para reproducir la línea de base con HPA deshabilitado, establezca `SPEC12_BUNDLED_OPTIONS=--hpa-controller=disabled` antes de la configuración y utilice `profile=bundled`. El evaluador verifica el modo del controlador registrado para ambos perfiles. Ambos utilizan las mismas ponderaciones y casos requeridos.

El sistema de verificación en Kubernetes valida los manifiestos de las extensiones mediante SHA-256. Su prueba de "smoke" verifica el tráfico entre nodos, las políticas, el almacenamiento persistente y las mediciones de nodos y Pods antes de la suite de flujos de trabajo. El componente Metrics Server utiliza los certificados de autoseguro de los kubelets a través de la red virtual privada con la verificación TLS deshabilitada para ese scraping. El espejo de paquetes de Ubuntu puede dejar de utilizar la versión de parche de containerd fijada. Al actualizar esta fijación, registre la nueva versión del paquete y vuelva a ejecutar la verificación de referencia. [Sistema de verificación](../../../bench/spec12-upstream.sh) · [Configuración de la extensión](../../../bench/node/spec12-upstream/kustomization.yaml)

`run.json` registra el perfil medido, la confirmación de instalación, los clientes, la versión del servidor, los componentes seleccionados y las sumas de comprobación del catálogo y los resultados del flujo de trabajo. Las ejecuciones agrupadas verifican el almacenamiento WAL, crun en todos los nodos, la política y la red integradas, la ruta local predeterminada StorageClass y el controlador HPA seleccionado por el perfil. Las ejecuciones de referencia verifican el kube-apiserver anclado y la confirmación de liberación kubectl y la versión kubelet en cada nodo. El flujo de trabajo Service comprueba que las direcciones EndpointSlice listas coinciden con ambas Pods listas. `corpus/results.jsonl` y los registros de casos retienen pases, fallos y tiempos de espera. Resaca una ejecución completa con `python3 compat/workflow-coverage.py score "$report_dir/workflows"`. El corpus de compatibilidad y la conformidad Kubernetes tienen resultados separados.

## Reproducir las comparaciones de rendimiento por pares

Las mediciones equivalentes de las versiones de litek8s se realizan utilizando la misma instancia de Linux como invitado. Construya la versión base y la candidata con la misma cadena de herramientas y flags. Para medir la repetibilidad, ejecute la misma versión de litek8s en ambos lados. Ejecute el controlador de API utilizando la ruta absoluta desde el checkout que contiene la versión candidata.

```sh
export PERF_WORK=/absolute/path/to/api-results
export LITEK8S_RELEASE=1
/path/to/fixtures/bench/perf-compare.sh --pairs 3 <base-sha>
```

El controlador verifica los recuentos de muestras positivas, la ausencia de errores en las solicitudes, y la comparación de esquemas antes de utilizar una prueba. El benchmark de despliegue también requiere escrituras de fondo exitosas sin errores. El controlador conserva las pruebas originales y reporta medianas, rangos y cambios nativos para el rendimiento de la API y el p99, incluyendo la latencia de escritura-observación. Conservar los controles del escenario al comparar con estos rangos. [Método de rendimiento de la API](../../../bench/PERF.md)

Utilice el arnés real-Pod para medir un solo plano de control WAL con su propio nodo local crun. Coloque los dos binarios Linux en un directorio de compilación vacío como `base` y `head`, y vincule `stock` a `base` para el calentamiento de la imagen. Para base contra base, ambos nombres pueden referirse a un binario. Cada prueba comienza con directorios de datos frescos y una caché de imágenes cálidas.

```sh
export BENCH_WORK="$(mktemp -d)"
build_dir=/absolute/path/to/binaries-and-results
ln "$build_dir/base" "$build_dir/stock"
bench/pgo-run.sh up single
bench/pgo-run.sh run "$build_dir" warm single warm
bench/pgo-run.sh pair "$build_dir" baseline
python3 bench/pgo-report.py --paired "$build_dir" baseline
bench/pgo-run.sh down
```

El informe utiliza tres pruebas por binario en un orden alterno. PSS mide el proceso litek8s. El uso inactivo de la CPU y el uso inactivo y máximo de la memoria utilizan el sistema cgroup del servidor. El intervalo de CPU es de 15 segundos después de un período de asentamiento de ocho segundos. Los tiempos de preparación son las primeras sondas exitosas, muestreadas a intervalos de hasta 200 ms. Reporte la incertidumbre de la sonda junto con cualquier cambio de inicio menor que ese intervalo. Las mediciones de tráfico, despliegue, escalado, reemplazo y los recuentos de errores de servicio miden la carga de trabajo de los Pod reales. [Método de rendimiento de los Pod reales](../../../bench/PGO.md)

## Mediciones iniciales

La versión base se fusionó en `main` en `613267d9f2cba072f6966588b7be2921f9eb87c6` tras la aprobación de las revisiones independientes requeridas para el mismo commit. En esa revisión, litek8s, en su versión combinada, obtuvo una puntuación de 85/100 con todas las tres tareas requeridas completadas, y kubeadm Kubernetes v1.33.13 obtuvo una puntuación de 100/100. Ambos tests verificaron la eliminación de los namespaces primarios y secundarios. La prueba post-fusión pasó todas las 13 pruebas de fixture y reprodujo ambas tablas de puntuación. Las mediciones de la API y Rust provienen de `774f821`, que contiene el mismo código de producto y de benchmark. [Registro de revisión](../../../target/spec12/review-record.md) · [Ejecución combinada](../../../target/spec12/bundled-peer-cleanup-coverage/coverage.md) · [Ejecución upstream](../../../target/spec12/reference-peer-cleanup-coverage/coverage.md) · [Prueba post-fusión](../../../target/spec12/piece1-merged-smoke.log)

La base de implementación fue `443bb63212035c61f27aa44ff36a53c9ce8d9557`.  Esta actualización avanza la revisión inicial de la especificación `9957e58db63f89eb5461bc0b66014456870ce702` con cambios en la documentación. La prueba en vivo se ejecutó en Ubuntu 24.04.5 LTS arm64 con Linux 6.8.0-147 y QEMU 11.1.1 en Apple Silicon. El SHA-256 de la imagen de invitado fue `50e24e1fb79e89116e939d90aa7738f7af48c442fa1bc2510131e0b39c50348e`. La versión compilada utilizó crun 1.14.1.

El perfil combinado obtuvo una calificación de **85/100**. La implementación, los servicios y DNS pasaron. La verificación del PVC comprobó 32 KiB de datos mediante SHA-256 después de reemplazar el Pod escritor, reiniciar su agente del worker y reiniciar el servidor API. Las métricas faltantes fueron: CPU HPA (5), memoria HPA (3), distribución de la topología de hardware (4) y la necesidad de la afinidad y anti-afinidad de Pod (3).

El corpus combinado L0-L3 pasó todas las 85 pruebas. El fixture combinado post-revisión reprodujo la puntuación ponderada en `9167918`, incluyendo fijaciones de PVC unidas después de cada reinicio y solicitud del cliente para el despliegue.

Kubernetes de referencia obtuvo **100/100**, pasando los 23 casos anotados en la revisión del entorno de prueba `a4af5eef85434059bedb2acfbd148fb28390fb22`, y pasó todos los 85 casos de compatibilidad L0–L3. Tanto el servidor API como el kubectl informaron sobre la confirmación de lanzamiento `c029d48d28322ad0369aabdcf8b656fd3195cd30`. La CPU y la memoria HPAs cada escalado a cabo bajo carga y de nuevo en cuando se detuvo. La suma de comprobación de PVC sobrevivió tanto a un PID kubelet de trabajador cambiado como a un contenedor de servidor API de reemplazo.

Tras los cambios en la propiedad de la instancia, y las ejecuciones agrupadas en `431b066` y la ejecución upstream en `d986d3c`, se replicaron los resultados. Ambos pasaron las dos pruebas de admisión de Pod L1 afectadas. Cada harness rechazó ambas acciones de reinicio cuando su kubeconfig seleccionó el otro cluster en vivo. Ambos clusters fueron eliminados tras la verificación.

La compatibilidad `invalid_job_restart` reprodujo una discrepancia en los mensajes con respecto a la versión anterior. Ambos servidores rechazan la configuración inválida e identifican las políticas permitidas. El caso revisado verifica este comportamiento y la ruta del campo. [Validación de trabajos fijos](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/apis/batch/validation/validation.go#L278-L285)

- `workflow_hpa_cpu` y `workflow_hpa_memory` informaron que el perfil combinado tiene el controlador HPA integrado deshabilitado.
- `workflow_topology` limitó el cuarto Pod, a pesar de que su skew solicitado solo permitía un Pod coincidente por dominio.
- Pods con `workflow_affinity` que deberían haber permanecido en estado pendiente, de acuerdo con las reglas de afinidad y anti-afinidad requeridas, utilizando un selector de namespace.

Todos los 825 pruebas se completaron en la base y en la prueba de componentes utilizando Rust 1.99.0 y `cargo-nextest` 0.9.140 en arm64 macOS. Se omitieron seis pruebas. Las pruebas separadas marcaron la prueba de enlace del token de la cuenta de servicio y la prueba del selector de NetworkPolicy como "leves". Ambas pasaron en ejecuciones aisladas sin esa anotación. El ejecutor de compatibilidad completó ejecuciones inmediatas repetidas y terminó los procesos descendientes en caso de éxito, fallo, tiempo de espera o interrupción en las comprobaciones aisladas. Las comprobaciones de Helm lint, sintaxis de Bash, ShellCheck, compilación de Python y comprobaciones de espacios en blanco de Git pasaron.

### Rendimiento en Linux

El benchmark real-Pod utiliza una máquina virtual Linux de 2 vCPU y 2 GiB. Las dos invocaciones emplearon `bench/pgo-run.sh pair "$build_dir" base-jitter` y `bench/pgo-run.sh pair "$build_dir" candidate`. Ambas revisiones utilizaron las mismas fuentes de Rust y las mismas banderas de lanzamiento. Todas las ejecuciones utilizaron el mismo archivo de lanzamiento de 56,432,104 bytes, con SHA-256 `f91b6bb5c38ccd51100d7ef59e59b107b250268329db21bf5d55b7c3ccfefb76`.

| Medición en un solo nodo | Base vs. base, rango observado | Apto/Aprobado, rango observado. |
| --- | ---: | ---: |
| Listo para la API | 242–249 milímetros | 69–248 ms |
| Listo para funcionar | 276–290 mm | 105–284 ms |
| PSS in estado de inactividad | 32,60–32,90 MiB | 32,66 – 32,88 MiB |
| Carga de trabajo máxima, PSS | 35,61–35,98 MiB | 35,89 – 36,27 MiB |
| Memoria del cgrupo inactivo | 8,75–9,04 MiB | 8,86–9,03 MiB |
| Memoria máxima en cgrupo | 21,14 – 22,04 MiB | 21,83–22,31 MiB |
| CPU in inactividad | 0.026–0.042% de un núcleo. | 0.028–0.069% de un núcleo principal |
| Pod LIST p99 | 0.441 – 0.741 ms | 0.371 – 1.148 ms |
| Implementación | 0.076–0.112 s | 0.075–0.134 s |
| Medir y verificar el tráfico. | 0.695–1.829 s | 0.677–0.736 s |
| Recuperación de Pod | 1.164–1.211 s | 1.186–1.206 s |

Las medianas entre la base y la base fueron 32.69/32.73 MiB en PSS inactivo y 0.029/0.029% en CPU inactivo. El proceso se encuentra dentro del objetivo de 65 MiB en PSS inactivo. El grupo de control (unit cgroup) excede el objetivo de 0.01% en CPU inactivo. La ejecución candidata tuvo cero errores de probe de servicio en 397 solicitudes. La ejecución entre la base y la base tuvo dos errores en 412 solicitudes.

Las mediciones de la API utilizaron un invitado Linux de 8 CPU virtuales separado y tres pares con `PERF_SECS=1 PERF_RUNS=3 PERF_CONC=32 PERF_OBJECTS=1000 PERF_REPLICAS=100` y WAL habilitado. La ejecución base contra base pasó el umbral de regresión de CI. La latencia de escritura (p99) observada fue de 0.150–0.216 ms, y el rendimiento de las peticiones GET fue de 284,155–293,535 operaciones/s.

Las tres comparaciones de API contra la revisión de fixture `a78e71f1` han superado la misma prueba. El rendimiento medio de GET se ha movido de 295,619 a 299,354 operaciones/s y el p99 de 0.184 a 0.183 ms. El p99 medio de escritura a observación se ha movido de 0.173 a 0.162 ms. Las advertencias de la carga incluyen ejecuciones recientes de compilación y pruebas de rendimiento en la máquina virtual de medición. Las muestras representan una estimación inicial de repetibilidad.

Tres pares recientes contra `431b066c872c6a78df2fdcae339635f430046a9a` pasaron con la validación de muestra habilitada. El rendimiento medio de GET se movió de 291,549 a 297,435 operaciones/s, y el p99 medio de escritura a observación pasó de 0.168 a 0.149 ms. Los ensayos brutos y el informe se encuentran en `api-ownership-pairs.tar.gz`.

La evidencia local en `target/spec12/` incluye `bundled-ownership-coverage/` y `reference-ownership-coverage/` con los resultados del flujo de trabajo y los registros, `ownership-context-guard.log` con los resultados de la denegación de reinicio, y las matrices de compatibilidad L0-L3. Las versiones de paquete y componente de referencia se encuentran en `upstream-package-versions.txt` y `upstream-components.json`. Los registros de Nextest, los informes de huella, las pruebas originales en `footprint/results/`, y los archivos de comparación de API se encuentran en el mismo directorio de evidencia.
