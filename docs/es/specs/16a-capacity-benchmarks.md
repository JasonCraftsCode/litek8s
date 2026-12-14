# Especificación 16a · Pruebas de capacidad y escalabilidad

**Borrador** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — Sin requisitos previos de la especificación 16.

## Qué medir

Proponer un límite de **30 MiB de memoria proporcional residente (PSS) en reposo por nodo para el núcleo**, con un objetivo de 20 MiB. Contar juntos el servidor y el agente local, o solo el agente de un nodo de trabajo. Publicar también la suma de todos los procesos de orquestación del nodo, incluidos monitores y servicios opcionales. Medir la presión total de memoria del host con las cargas y las VM. El dimensionamiento requiere las tres cifras.

El [estudio pareado en Linux ARM64](../../../bench/results/2026-12-04-spec14-leader-pgo/measurements.md) midió una compilación con perfiles de optimización renovados y un Pod residente por nodo. El [resumen de CPU y memoria](../../../bench/results/2026-12-04-spec14-leader-pgo/summary.csv) permite contrastar dos objetivos iniciales para el núcleo en reposo, 30 MiB y menos del 1 % de un núcleo de CPU.

| Proceso | Mediana de PSS en reposo | Mediana de CPU en reposo (% de un núcleo) |
| --- | ---: | ---: |
| Servidor único | 18,45 MiB | 0,07 % |
| Líder de Raft | 26,57 MiB | 0,67 % |
| Seguidor de Raft | 22,27 MiB | 0,33 % |
| Nodo de trabajo | 15,98 MiB | 0,13 % |
| Monitor de crun en servidor único | 0,93 MiB | 0,00 % |

La mediana de CPU del monitor quedó por debajo de la resolución de la medición. El líder de la compilación original alcanzó 31,10 MiB en reposo. Estas medidas históricas dependen de la compilación y de la carga. Queda por medir la versión actual y el coste de cada VM y pasarela.

Antes de integrar cambios, comparar compilaciones equivalentes de publicación con cada función desactivada y activada. Repetir en máquinas pequeñas amd64 y arm64 en reposo, con 1/5/20 Pods, reinicios, creación y eliminación continuas y actualizaciones. Registrar PSS, memoria de los cgroups, memoria disponible del host, CPU en reposo por núcleo, CPU por solicitud, p95 del tiempo hasta Ready, p99 de la API y fallos. Evitar contar dos veces las páginas del invitado y del monitor de la VM en el host. Investigar las variaciones que superen la dispersión entre ensayos con la función desactivada. Publicar el coste por réplica de cada servicio permanente en reposo y bajo carga, incluidas las dependencias. Admitir servicios remotos en hosts pequeños.

**Prueba de escalabilidad.** Variar de forma independiente los nodos, espacios de nombres, Pods, series activas, volumen de registros y funciones activadas, y luego combinarlos. Publicar el coste fijo de arranque, la memoria y CPU adicionales por unidad y el punto en que la latencia o las cuotas limitan el rendimiento. Duplicar una entrada cada vez y señalar el crecimiento sostenido superior al lineal con carga comparable por unidad. Verificar que los espacios inactivos no añadan procesos dedicados y que los recursos se liberen tras eliminar las cargas y finalizar el plazo de retención documentado.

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

`report.md` muestra la mayor carga probada que cumple todos los límites en cada ronda en frío y en caliente. `summary.json` incluye diferencias pareadas, costes adicionales por paso, tiempos de cola y reconciliación, nuevos listados, bytes retenidos, CPU por solicitud completada de la carga, tasa de transmisión de la malla y resúmenes de cada ensayo. La versión anterior puede carecer de los contadores de controladores. Son obligatorios en la candidata. Los archivos de cada fase conservan por separado latencias individuales, memoria y CPU del cgroup del servicio, PSS del núcleo y de toda la orquestación incluidos los monitores de crun, MemAvailable del invitado y mediciones de memoria del host. Nunca sumar las cifras de la VM y del invitado. Los servicios externos opcionales y sus dependencias requieren mediciones separadas por réplica.

La falta de datos, los fallos de convergencia y las ventanas incompletas hacen fallar la prueba. Un informe con código de salida distinto de cero requiere revisar los límites en reposo, aumentos con las opciones desactivadas que superan el rango anterior en todas las rondas o dos duplicaciones seguidas con un crecimiento superior a 2,1×. Los resultados solo califican las opciones, compilaciones, equipos y cargas probados. Este procedimiento no aporta nuevas mediciones de publicación.
