# Especificación 16 en Fedora x86_64 · 26 de diciembre de 2026

Las 15 pruebas del [informe nativo](../../bench/results/2026-12-26-spec16-amd64/summary.json) superaron las comprobaciones funcionales. **Sigue pendiente el objetivo de memoria en reposo.** Tras 14 400 escrituras, la PSS del líder candidato se estabilizó en 42,36 MiB. Los seguidores usaron 37,96 y 38,05 MiB. El límite propuesto es de 30 MiB por servidor. Los tres usaron menos del 1 % de un núcleo durante los últimos 90 segundos.

## Prueba con igual número de escrituras

Tres huéspedes KVM con Ubuntu 24.04 en [Fedora 45](../../bench/results/2026-12-26-spec16-amd64/qualification/host.txt) dispusieron cada uno de una vCPU, 512 MiB de RAM, sin intercambio y discos separados de 8 GiB para sistema y datos. Cuatro clientes actualizaron 128 ConfigMaps a un ritmo conjunto de 160 escrituras/s en tres ráfagas de 30 segundos. Un segundo espacio de nombres debía seguir avanzando. La prueba eliminó ambos espacios tras cada ráfaga.

| Medida | Versión anterior de alta disponibilidad | Versión con comparación de despliegues |
| --- | ---: | ---: |
| PSS inicial del líder en reposo | 30,27 MiB | 29,34 MiB |
| PSS del líder durante las escrituras, mediana de las medianas por ráfaga | 43,53 MiB | 42,98 MiB |
| CPU del clúster durante las ventanas de escritura | 49,758 s | 48,238 s |
| CPU del clúster por escritura | 3,455 ms | 3,350 ms |
| Mediana de los p99 de LIST de Pods | 14,29 ms | 12,88 ms |
| PSS final del líder en reposo | 43,13 MiB | 42,36 MiB |
| CPU final del líder en reposo | 0,393 % | 0,374 % |

El servidor incluye una sola vez el agente integrado. Las ventanas de escritura incluyen los monitores, las consultas de lectura y dos segundos alrededor de cada ráfaga. La CPU procede de los grupos de control del servicio y los monitores. Se excluyen las aplicaciones, los clientes de prueba, las máquinas virtuales, el registro, OpenBao, etcd, Agentgateway y los gestores de flota. La reducción del 3,05 % en la CPU total se observó en una ejecución por versión. En la prueba sin límite el candidato completó 283,13 escrituras/s frente a 225,78, mientras que el p99 de LIST pasó de 17,57 a 26,26 ms. Tras la saturación, el líder candidato usó 43,57 MiB y el anterior 41,41 MiB. La primera ejecución de control sin límite no pudo confirmar la identidad del servicio. Se repitió completa en huéspedes nuevos y superó la prueba. Las diferencias no demuestran una mejora general de velocidad.

### Diferencia de memoria

La comparación usa los 90 segundos finales de reposo tras tres ráfagas iguales en la [compilación ARM64](spec16-arm64.md) y en x86_64. El líder x86_64 usó 27,78 MiB de PSS respaldada por archivos y 14,58 MiB de PSS anónima. En ARM64 fueron 22,56 y 12,77 MiB. Las páginas respaldadas por archivos explican unos 5,22 MiB de los 7,04 MiB de diferencia, aproximadamente el 74 %. Las páginas anónimas explican los 1,82 MiB restantes. La medición no identifica archivos individuales ni separa la arquitectura de la CPU del host, el núcleo y la disposición del código. Solo en ARM64 se realizaron las pruebas adicionales de doce ráfagas y cambio de gestor con firma.

## Memoria retenida en el plano de control

Esta comparación usa las [mismas tres variantes del código que en ARM64](spec16-arm64.md#memoria-retenida-en-el-plano-de-control). La referencia es el servidor con comparación de despliegues de la prueba anterior. La segunda compilación reutiliza claves en el historial de watch y elimina entradas antes de que crezca el búfer. La tercera también agrupa posiciones consecutivas del registro de Raft. Los [datos de compilación](../../bench/results/2026-12-26-control-plane-amd64/builds.json) identifican el perfil PGO nativo de nivel 3 para x86_64, las coincidencias parciales del perfil en LLVM y el monitor idéntico en todas las pruebas.

Cada compilación completó seis ráfagas de 4800 escrituras por ronda. Cada una usó tres máquinas virtuales desechables con Ubuntu y los mismos recursos que en la prueba anterior. La PSS es la mediana del líder durante los 15 segundos iniciales y los 90 segundos finales tras la limpieza. La CPU por escritura se obtiene al dividir el tiempo de CPU de los tres servidores y sus monitores en las seis ventanas de carga entre 28 800. Se miden los contadores de proceso del servidor y los grupos de control de los monitores. Se excluyen los procesos hijos, los clientes, las aplicaciones y los servicios de terceros. La prueba anterior de tres ráfagas usó otros contadores de CPU.

En la [ronda 1](../../bench/results/2026-12-26-control-plane-amd64/round-1/summary.json), QEMU no pudo abrir un puerto SSH para la compilación con ambos cambios. La preparación se interrumpió antes de tomar muestras. Ese grupo volvió a iniciarse en máquinas nuevas 126 segundos después. En la [ronda 2](../../bench/results/2026-12-26-control-plane-amd64/round-2/summary.json) se usaron los mismos binarios y los tres grupos se iniciaron a la vez.

| Ronda | Compilación | PSS inicial (MiB) | PSS final (MiB) | PSS anónima final (MiB) | CPU final del líder | µs del clúster por escritura |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 1 | Referencia | 29,56 | 45,00 | 14,85 | 0,304 % | 3039 |
| 1 | Historial de watch | 30,34 | 42,99 | 13,66 | 0,293 % | 2989 |
| 1 | Historial e índice de Raft | 30,22 | 42,67 | 12,25 | 0,272 % | 2854 |
| 2 | Referencia | 29,67 | 35,97 | 14,63 | 0,283 % | 3064 |
| 2 | Historial de watch | 30,23 | 43,27 | 13,83 | 0,272 % | 3072 |
| 2 | Historial e índice de Raft | 30,37 | 41,68 | 12,13 | 0,293 % | 3042 |

En el conjunto de los tres votantes, la compilación con ambos cambios usó **7,07 MiB menos de PSS anónima en la ronda 1 y 6,98 MiB menos en la ronda 2**. Solo en el líder, las diferencias fueron de 2,60 y 2,50 MiB. Se completaron las 172 800 actualizaciones. Las 36 ráfagas terminaron con 4096 entradas de historial, sin nuevos listados del controlador ni fallos en las consultas de lectura. Cada votante purgó hasta el índice 17 999 o 18 001.

**El consumo total de memoria varió.** La suma de las tres medianas finales de PSS bajó de 123,73 a 117,79 MiB en la ronda 1 y subió de 114,04 a 115,37 MiB en la ronda 2. Durante la quinta ráfaga de la [segunda prueba de referencia](../../bench/results/2026-12-26-control-plane-amd64/round-2/control.json.gz), la PSS del líder respaldada por archivos bajó 7,48 MiB entre dos muestras consecutivas. La PSS anónima solo cambió 8 KiB. El proceso siguió siendo el mismo. Las muestras no permiten determinar por qué esas páginas dejaron de contribuir a la PSS. El líder con ambos cambios superó el límite propuesto de 30 MiB en las dos rondas.

La CPU por escritura bajó un 6,09 % en la ronda 1 y un 0,71 % en la ronda 2. En la [segunda ronda](../../bench/results/2026-12-26-control-plane-amd64/round-2/alignment.json) los grupos se iniciaron con una diferencia de 2 ms y las ráfagas correspondientes empezaron con una separación máxima de 3,44 segundos. En ninguna ronda aumentó la CPU total por escritura con ambos cambios. La magnitud del ahorro sigue siendo incierta.

Para verificar cualquiera de los tres archivos de datos de cada ronda, usa `python3 bench/spec16-churn.py --paced --bursts 6 ARCHIVO.json.gz`. Los archivos son `control.json.gz`, `watch-only.json.gz` y `combined-index.json.gz`. Consulta las [instrucciones de la prueba](spec16-qualification.md#repetir-una-prueba) para repetir la carga con `SPEC16_BURSTS=6`.

## Grupos funcionales

Las pruebas cortas indican la PSS del servidor y de los monitores observados. El porcentaje de CPU se refiere a un núcleo. Las mediciones en dos momentos indican los segundos de CPU entre observaciones del mismo proceso. Los contadores de proceso a 100 Hz pueden omitir tareas breves.

| Prueba | Coste observado | Resultado |
| --- | --- | --- |
| Actualización y reversión en vivo | Mediana final de 29,98 MiB y 0,20 % de CPU | Cuatro Pods y sus monitores sobrevivieron a tres cambios. HTTP se recuperó en menos de 0,85 s. |
| Salud del despliegue | Estado sano de 34,12 MiB y 1,51 % de CPU. Fallo y recuperación de 36,08 MiB y 2,64 % de CPU | Reversión verificada con tráfico y fallo de verificación sin él. El coste incluye la sustitución de Pods. |
| Presión sostenida | 37,46 MiB y 0,24 % de CPU | La API y la renovación del Lease continuaron con señales simuladas. |
| Pérdida del sitio | 36,33 MiB al reanudar escrituras | Lectura restaurada en 1,96 s y escritura a los 6,11 s de aislar el origen. |
| Puerta de enlace | 40,55 MiB y 2,62 % de CPU durante 7,25 s | Se denegaron el acceso directo y las conexiones nuevas tras la revocación. |
| Servicios y acceso a imágenes | Servicios con 30,85 MiB y 0,05 s de CPU. Permisos con 30,71 MiB más 0,62 MiB del monitor y 0,17 s de CPU | Se verificaron autenticación del registro, restauración de instantáneas, revocación de imágenes y recreación del espacio de nombres. |
| Descarga privada | Trabajador con 28,63 MiB más 0,55 MiB del monitor y 0,15 s de CPU | Se denegó el acceso anónimo. El arranque en frío autorizado llegó a Ready en 0,78 s. |
| Traslados | Servidores con 39,79 y 30,73 MiB y 0,44 y 0,13 s de CPU | Se comprobaron el presupuesto de interrupción, el reemplazo, la revocación de credenciales y 15 solicitudes obsoletas. |
| Enrutamiento | Ingress con 34,08 MiB y 0,33 s de CPU. Servidor de retransmisión con 39,17 MiB y 0,28 s de CPU | Se verificaron DNS, flujo y propiedad. Los fallos forzados de WireGuard interrumpieron HTTP durante 40,38 s. |

## Compilación y reproducción

El [registro](../../bench/results/2026-12-26-spec16-amd64/qualification/receipt.json) corresponde a la revisión `fe9723ca`, con las mismas entradas de compilación que ARM64. Rust 1.100.1 y LLVM 23.1.5 nativos reutilizaron el perfil de nivel 3 existente. Una compilación independiente reprodujo el servidor de 56 837 912 bytes. El monitor coincidió byte a byte con el anterior. LLD verificó el orden de 9980 funciones. Ambas sondas de LLVM registraron valores positivos. Los [contadores ausentes o incompatibles](../../bench/results/2026-12-26-spec16-amd64/qualification/lookups.txt) indican cobertura parcial. Pasaron las [19 pruebas de despliegue](../../bench/results/2026-12-26-spec16-amd64/qualification/rollout.json) y las [10 de alta disponibilidad](../../bench/results/2026-12-26-spec16-amd64/qualification/ha.json) sin indicios de pánico.

La primera descarga privada se detuvo al preparar la imagen. La capa amd64 excedía el límite de 4 MiB por respuesta. El [cliente de prueba](../../bench/node/platform-services.py) ahora verifica rangos acotados de bytes y el resumen completo. La nueva descarga pasó. Las [instrucciones de reproducción](spec16-qualification.md#repetir-una-prueba) indican las imágenes y los servicios necesarios.

```sh
python3 bench/spec16-report.py bench/results/2026-12-26-spec16-amd64 --target x86_64-unknown-linux-musl
```
