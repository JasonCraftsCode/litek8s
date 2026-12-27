# Especificación 16a · Pruebas de capacidad y escalabilidad

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — Sin requisitos previos de la especificación 16.

## Qué medir

Publicar por nodo el consumo de CPU y memoria proporcional residente (PSS) en reposo y bajo carga. Separar las siguientes mediciones.

- **Núcleo.** Contar una sola vez el servidor con su agente integrado, o el agente independiente del nodo de trabajo. Proponer un objetivo de 20 MiB de PSS en reposo, un máximo de 30 MiB y menos del 1 % de un núcleo de CPU en reposo.
- **Todos los procesos de litek8s.** Sumar los auxiliares y monitores activos de litek8s, detallando cada función. Desglosar la PSS anónima y la respaldada por archivos. Indicar aparte los procesos de litek8s del invitado cuando las cifras del monitor de VM del host incluyan su memoria. Evitar contar dos veces las mismas páginas.
- **Dimensionamiento de la máquina.** Mostrar por separado las cargas, los procesos de terceros y la presión total del host. Excluir de los totales de litek8s a Agentgateway, registros de imágenes, almacenes de secretos, enrutadores externos, recolectores y gestores de flotas, incluso si se instalan con una receta incluida. Contar el trabajo que sus solicitudes generan dentro de litek8s. Verificar la identidad de los procesos antes de atribuir la CPU o la memoria de un cgroup mixto.

El [estudio pareado en Linux ARM64](../../../bench/results/2026-12-04-spec14-leader-pgo/measurements.md) midió una compilación con perfiles de optimización renovados y un Pod residente por nodo. El [resumen de CPU y memoria](../../../bench/results/2026-12-04-spec14-leader-pgo/summary.csv) permite contrastar dos objetivos iniciales para el núcleo en reposo, 30 MiB y menos del 1 % de un núcleo de CPU.

| Proceso | Mediana de PSS en reposo | Mediana de CPU en reposo (% de un núcleo) |
| --- | ---: | ---: |
| Servidor único | 18,45 MiB | 0,07 % |
| Líder de Raft | 26,57 MiB | 0,67 % |
| Seguidor de Raft | 22,27 MiB | 0,33 % |
| Nodo de trabajo | 15,98 MiB | 0,13 % |
| Monitor de crun en servidor único | 0,93 MiB | 0,00 % |

La mediana de CPU del monitor quedó por debajo de la resolución de la medición. El líder de la compilación original alcanzó 31,10 MiB en reposo.

En las pruebas de la versión del 16 de diciembre, la mediana de PSS del líder en reposo fue de 28,51 MiB en [ARM64](../../../bench/results/2026-12-16-release-pgo/arm64.md) y 35,53 MiB en [AMD64](../../../bench/results/2026-12-16-release-pgo/amd64/paired.md). El servidor único en AMD64 también superó el máximo propuesto con 31,41 MiB. En ambos líderes, la mediana de uso de CPU en muestras de 15 segundos en reposo fue inferior al 0,5 % de un núcleo. Cada resultado corresponde a su propio entorno y compilación. Usar pruebas pareadas para estimar el coste de las funciones nuevas.

Las [pruebas nativas del 26 de diciembre](../../../bench/results/2026-12-26-native-pgo/README.md) comparan perfiles sobre el mismo código. La medición en ARM64 incluye la CPU por solicitud LIST, el consumo al pasar de 1 a 5 y 20 Pods y la memoria conjunta de seis nodos con sus monitores. El límite de 30 MiB se aplica al núcleo en reposo.

Tras corregir el cierre en HA, la mediana de PSS del líder en reposo fue de 28,74 MiB en ARM64 y 35,77 MiB en [Fedora x86_64](../../../bench/results/2026-12-26-native-pgo/amd64/README.md). En la comparación anterior a esa corrección, el servidor único x86_64 usó 31,45 MiB con el perfil nuevo de nivel 3. Tanto el líder como el servidor único x86_64 superan el límite propuesto. Solo se repitió la prueba del líder en x86_64 tras la corrección.

Antes de integrar cambios, probar cada función desactivada y activada en máquinas pequeñas amd64 y arm64. Medir en reposo, con 1, 5 y 20 Pods, durante reinicios, creación y eliminación continuas y despliegues. Registrar PSS, memoria de los cgroups, memoria disponible del host, CPU en reposo por núcleo, CPU por solicitud, p95 del tiempo hasta Ready, p99 de la API y fallos. Publicar por separado el coste por réplica de cada servicio permanente y sus dependencias en reposo y bajo carga. Admitir servicios remotos en hosts pequeños.

Comparar compilaciones equivalentes de publicación con perfiles recién entrenados y verificar el orden de funciones cuando sea compatible. Comparar la función desactivada con la versión anterior y la función activa con la desactivada. Tras la limpieza, verificar que cesan las tareas, temporizadores y suscripciones añadidos y que las cachés vuelven a sus límites documentados. Investigar las variaciones que superen la dispersión entre ensayos.

**Prueba de escalabilidad.** Variar de forma independiente los nodos, espacios de nombres, Pods, series activas, volumen de registros y funciones activadas, y luego combinarlos. Publicar el coste fijo de arranque, la memoria y CPU adicionales por unidad y el punto en que la latencia o las cuotas limitan el rendimiento. Duplicar una entrada cada vez y señalar el crecimiento sostenido superior al lineal con carga comparable por unidad. Verificar que los espacios inactivos no añadan procesos dedicados y que los recursos se liberen tras eliminar las cargas y finalizar el plazo de retención documentado.

La [prueba ARM64 de escrituras](../spec16-arm64.md) incluye saturación y ráfagas con un número fijo de escrituras. El líder supera los 30 MiB en reposo tras la saturación en ambas compilaciones. Tras tres ráfagas de 4800 escrituras, el líder candidato quedó en 35,32 MiB en ARM64 y 42,36 MiB en [Fedora x86_64](../spec16-amd64.md). En ARM64 también se midieron 37,05 MiB tras doce ráfagas.

En una [comparación de seis ráfagas en ARM64](../spec16-arm64.md#memoria-retenida-en-el-plano-de-control), la reutilización de claves del historial de watch y la compactación del índice de Raft redujeron la PSS final del líder en reposo de 37,71 a 34,05 MiB. En [dos rondas en Fedora x86_64](../spec16-amd64.md#memoria-retenida-en-el-plano-de-control), los cambios ahorraron unos 7 MiB de PSS anónima entre los tres votantes en cada ronda. La PSS respaldada por archivos varió lo suficiente para invertir el resultado de la comparación de memoria total. La CPU por escritura bajó un 6,09 % y un 0,71 %. El líder con ambos cambios superó los 30 MiB en las dos arquitecturas.

El [estudio de páginas ejecutables](../spec16-core.md) conserva ambos cambios. Compara el orden original del enlazador con el basado en la carga usando los mismos archivos objeto ARM64. Distinguir la PSS ejecutable de la anónima e indicar los fallos de página mayores, la CPU por escritura correcta y la latencia de cola.

## Implementación y comprobación de publicación

Para cada versión, registrar hardware, hash de compilación, perfil, funciones de los nodos y semilla de carga. Ejecutar pruebas pareadas en frío y en caliente frente a la versión anterior y la candidata con la función desactivada. Incluir un nodo pequeño y un clúster de tres votantes con nodos de trabajo. Publicar por topología la mayor carga probada dentro de los límites declarados de latencia y memoria.

El almacén mantiene objetos compactos en memoria y el bucle de control consume un flujo compartido de cambios. Medir antigüedad de la cola, nuevos listados, bytes retenidos y tiempo de reconciliación bajo cambios continuos. Añadir índices solo para consultas costosas medidas. Acotar el trabajo agrupando claves, resincronizar tras un desbordamiento y mantener la reconciliación incremental. Medir el tráfico de pares por separado del coste de los Pods.

**Prueba final.** Saturar un espacio de nombres y detener la emisión de eventos. Otro espacio debe seguir avanzando y ambos deben converger al estado deseado. Comparar el conjunto final de objetos con un listado completo nuevo. Revertir optimizaciones que pierdan cambios o empeoren el consumo en reposo por encima del ruido medido.

## Código y pruebas

[`bench/perf-compare.sh`](../../../bench/perf-compare.sh) · [`bench/soak.sh`](../../../bench/soak.sh) · [`src/kube/store.rs`](../../../src/kube/store.rs) · [`src/kube/controllers/mod.rs`](../../../src/kube/controllers/mod.rs)

## Ejecución de las pruebas de publicación

[El programa de capacidad](../../../bench/capacity.py) usa máquinas virtuales nuevas de Ubuntu en Apple silicon con HVF o Linux amd64 con KVM. Ejecutarlo en cada arquitectura con binarios de publicación optimizados equivalentes para Linux, QEMU, las herramientas de imágenes de [vm.sh](../../../bench/vm.sh), acceso a Internet para crun, iptables y la imagen fija de BusyBox, y un directorio de salida nuevo. Asignar a `BENCH_IMAGE_SHA256` el SHA-256 verificado de la imagen de nube de Ubuntu 24.04 para esa arquitectura. Los límites siguientes son ejemplos.

```bash
python3 bench/test-capacity.py
python3 bench/capacity.py run target/capacity PREVIOUS CANDIDATE \
  --feature=--pod-security-baseline --seed 16 \
  --ready-ms 10000 --api-ms 100 --floor-mib 64
python3 bench/capacity.py report target/capacity
```

Ejecutar una vez por opción de servidor que se desee activar y luego repetir `--feature` en una misma ejecución para probar la combinación. Usar opciones sin secretos. RBAC, TLS y la observabilidad permanecen activados. Tres rondas alternan la versión anterior, la candidata con los valores predeterminados y la candidata con las opciones. Cada una usa un solo nodo y después tres votantes con 1, 2 o 4 nodos de trabajo. Cada VM dispone de una vCPU, 512 MiB y dos discos de 8 GiB. La serie completa tarda horas y reserva los puertos SSH 22550–22556 y la LAN privada de pruebas. Nunca se lee el kubeconfig del host.

Cada prueba en frío crea un Deployment y lo actualiza hasta alcanzar sucesivamente 1, 2, 4, 5 y 20 Pods. La prueba en caliente sigue al reinicio del servicio con las imágenes en caché. Se mide desde el envío hasta observar cada Pod en estado Ready. La prueba de cambios continuos sobrescribe 32 ConfigMaps mientras otro espacio debe conseguir un Pod Ready y compara las últimas escrituras con un listado nuevo. Otras etapas duplican espacios vacíos (8), Deployments sin réplicas (8, cada uno aporta ocho series), bytes de registro por segundo por Pod (512) y luego los tres a la vez con el número de Pods. Las series incluyen el coste de los objetos de origen. La prueba de registros configura 30 s de retención y espera el intervalo de limpieza de 10 min. La comprobación final abarca objetos eliminados, procesos y registros archivados. El historial de la TSDB y la caché de imágenes mantienen sus propios plazos.

`report.md` muestra la mayor carga probada que cumple todos los límites en cada ronda en frío y en caliente. `summary.json` incluye diferencias pareadas, costes adicionales por paso, tiempos de cola y reconciliación, nuevos listados, bytes retenidos, CPU por solicitud completada de la carga, tasa de transmisión de la malla y resúmenes de cada ensayo. La versión anterior puede carecer de los contadores de controladores. Son obligatorios en la candidata. Los archivos de cada fase conservan por separado latencias individuales, memoria y CPU del cgroup del servicio, PSS del núcleo y de toda la orquestación incluidos los monitores de crun, MemAvailable del invitado y mediciones de memoria del host. Nunca sumar las cifras de la VM y del invitado. La prueba informa de la CPU del cgroup del servicio y de la memoria total del grupo de procesos. Para perfiles con auxiliares fuera de esos grupos o con procesos de terceros en ellos, complementar la prueba con mediciones de CPU y PSS por proceso. Marcar las mediciones ausentes como no verificadas.

La falta de datos, los fallos de convergencia y las ventanas incompletas hacen fallar la prueba. Un informe con código de salida distinto de cero requiere revisar los límites en reposo, aumentos con las opciones desactivadas que superan el rango anterior en todas las rondas o dos duplicaciones seguidas con un crecimiento superior a 2,1×. Los resultados solo califican las opciones, compilaciones, equipos y cargas probados. Este procedimiento no aporta nuevas mediciones de publicación.
