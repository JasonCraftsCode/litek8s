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
