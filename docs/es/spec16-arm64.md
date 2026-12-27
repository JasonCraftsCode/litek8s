# Especificación 16 en ARM64 · 26 de diciembre de 2026

El principal riesgo de memoria está en el plano de control tras un período de escrituras intensivas. El líder candidato empezó por debajo del límite propuesto de 30 MiB en reposo y lo superó en **5,98 MiB** en los 30 segundos posteriores a la saturación. El uso de CPU volvió a bajar del 1 % de un núcleo. La versión anterior también superó el límite de memoria tras la carga. La [matriz de pruebas](spec16-qualification.md) detalla el alcance de cada comprobación.

## Tres votantes bajo carga

Cada flecha va de la compilación anterior a la que compara revisiones del despliegue. Cada votante tenía una vCPU, 512 MiB de RAM, sin intercambio y discos independientes de 8 GiB para sistema y datos. Las máquinas Ubuntu ARM64 usaron virtualización por hardware en Apple silicon. El agente integrado se cuenta una sola vez. Las cifras incluyen el servidor y sus monitores de contenedores de litek8s. Se excluyen las aplicaciones, los clientes de prueba, los hipervisores, el registro, OpenBao, etcd, Agentgateway y los gestores externos.

| Fase del líder | Segundos | Mediana de PSS (MiB) | CPU (% de un núcleo) | Escrituras/s |
| --- | ---: | ---: | ---: | ---: |
| Antes | 15 | 23,45 → 23,75 | 0,28 → 0,16 | — |
| 1 escritor | 30 | 33,70 → 33,57 | 37,22 → 39,03 | 845 → 771 |
| 2 escritores | 30 | 35,30 → 35,35 | 52,31 → 48,10 | 976 → 945 |
| 4 escritores | 30 | 36,12 → 36,43 | 62,51 → 56,03 | 1760 → 1325 |
| 4 escritores | 120 | 36,78 → 36,85 | 58,77 → 58,92 | 1074 → 1305 |
| Después | 30 | 36,97 → 35,98 | 0,16 → 0,17 | — |

Cuatro escritores actualizaron 128 ConfigMaps en un namespace. El líder candidato alcanzó un máximo de 38,03 MiB de PSS en la ráfaga larga. Los seguidores usaron medianas de 33,18 y 32,84 MiB de PSS y un 29,61 % y un 29,31 % de CPU. Un Pod de otro namespace llegó a Ready en 263 ms. No hubo errores de lectura ni nuevas descargas de listas completas. El percentil 99 de las consultas de listas de Pods pasó de 61,78 ms a 3,73 ms. Solo se ejecutó una serie por compilación con otras tareas activas en el host. La variabilidad de las escrituras y de la latencia impide estimar una mejora de velocidad.

Tras la limpieza solo quedó el proceso principal en cada votante. En el líder candidato, la PSS anónima pasó de 4,21 a 12,30 MiB y la respaldada por archivos de 19,54 a 23,68 MiB. El historial del almacén representaba 1,57 MiB de datos lógicos al acabar la saturación. Ese contador por sí solo no explica el cambio de memoria residente ni demuestra una fuga.

## Igual número de escrituras

Cuatro clientes enviaron 40 actualizaciones por segundo cada uno durante 30 segundos, tres veces por compilación. La prueba comprobó el número de escrituras y los valores finales de cada cliente, borró ambos namespaces entre ráfagas y verificó que no quedaran monitores tras la limpieza. La CPU por escritura incluye los tres votantes, las lecturas y comprobaciones de disponibilidad concurrentes y los dos segundos que rodean a cada ráfaga. Mide el coste de esta combinación.

| Fase | Segundos | Mediana de PSS del líder (MiB) | CPU del líder (% de un núcleo) | CPU del clúster (µs/escritura) |
| --- | ---: | ---: | ---: | ---: |
| Antes | 15 | 23,04 → 23,56 | 0,46 → 0,12 | — |
| Ráfaga 1 | 30 | 32,00 → 32,17 | 11,00 → 8,55 | 1312 → 1024 |
| Reposo | 20 | 33,23 → 33,17 | 0,51 → 0,25 | — |
| Ráfaga 2 | 30 | 35,06 → 34,73 | 10,72 → 8,30 | 1281 → 999 |
| Reposo | 20 | 34,57 → 34,11 | 0,27 → 0,25 | — |
| Ráfaga 3 | 30 | 36,30 → 36,19 | 7,82 → 8,35 | 953 → 1005 |
| Reposo | 90 | 36,71 → 35,32 | 0,39 → 0,40 | — |

Cada compilación completó 14 400 actualizaciones. La mediana de CPU de las ráfagas fue de 1281 → 1005 µs por escritura entre los tres nodos. La CPU varió entre ráfagas y en la tercera se invirtió el orden. No se puede generalizar la diferencia de las medianas. En la última ventana de reposo, el líder candidato usó 12,77 MiB de PSS anónima y 22,56 MiB respaldados por archivos. La PSS total pasó de 35,64 a 35,34 MiB entre las primeras y últimas diez muestras. El siguiente ensayo amplía la medición a doce ráfagas. Una edición del script interrumpió la copia del resultado candidato tras las siete fases. Se recuperaron todas las muestras del archivo temporal y se verificó cada campo original al repetir el análisis.

## Doce ráfagas con la misma compilación candidata

Los tres votantes completaron [57.600 escrituras](../../bench/results/2026-12-26-spec16-arm64/paced-extended.json.gz) en una prueba de 14 minutos y 52 segundos, incluida la limpieza. No hubo reinicios, cambios de líder, errores de lectura ni nuevas listas de los controladores. La PSS mediana del líder en reposo fue de 23,50 MiB inicialmente, 35,61 tras la tercera ráfaga y 37,05 durante los 90 segundos finales. En los últimos seis periodos de reposo osciló entre 36,97 y 37,84 MiB. Los seguidores terminaron en 32,27 y 32,45 MiB. Los tres superaron los 30 MiB propuestos. La CPU final fue del 0,51 %, 0,35 % y 0,36 % de un núcleo, respectivamente. La PSS máxima del líder con sus monitores fue de 39,58 MiB.

Los [mapas del líder](../../bench/results/2026-12-26-spec16-arm64/leader-maps.json) muestran 4,35 MiB más de páginas de código ejecutable y 9,23 MiB más de PSS anónima entre el inicio y el reposo final. La PSS de los segmentos de datos del ejecutable no varió. El historial lógico del almacén se mantuvo entre 1,57 y 1,60 MiB al final de cada ráfaga. La prueba no identifica qué asignaciones siguen activas ni permite descartar una fuga lenta. Queda pendiente una prueba de varias horas.

Se descartó un primer intento porque no se pudo confirmar la identidad del servicio en la octava ráfaga. Esta ejecución usa los contadores de proceso del servidor a 100 Hz y el grupo de monitores. La mediana fue de 1.409 µs de CPU por escritura entre los tres votantes, incluidas las lecturas y comprobaciones de disponibilidad. El contador del servidor excluye el tiempo de los procesos hijos, a diferencia de los ensayos de tres ráfagas. Las comprobaciones de identidad siguen siendo obligatorias.

## Memoria retenida en el plano de control

El historial de watch ahora elimina la entrada más antigua antes de añadir otra cuando se alcanza un límite. Reutiliza las claves de actualizaciones repetidas cuando coincide la revisión anterior. Mantiene los límites de 4096 entradas y 16 MiB de datos serializados. El índice de Raft en memoria agrupa hasta 256 entradas consecutivas con el mismo líder y segmento de registro. Cada entrada conserva su posición, longitud y generación de compatibilidad. Se mantienen el formato en disco, el intervalo entre instantáneas y la política de purga.

Tres clústeres se ejecutaron a la vez en el mismo Apple M4 Max. Cada compilación completó seis ráfagas de 4800 escrituras. La referencia usó el servidor de la prueba de doce ráfagas. Todas las compilaciones usaron el mismo perfil PGO de nivel 3 para ARM64 y monitores idénticos. LLVM indicó coincidencias parciales del perfil. La comparación se limita a estas compilaciones en un solo equipo.

| Compilación | PSS inicial | PSS final | PSS anónima final | CPU final | µs del clúster por escritura |
| --- | ---: | ---: | ---: | ---: | ---: |
| Referencia | 23,73 | 37,71 | 13,07 | 0,40 % | 1075 |
| Historial de watch | 23,80 | 35,70 | 11,88 | 0,41 % | 1036 |
| Historial e índice de Raft | 23,36 | 34,05 | 10,36 | 0,39 % | 1024 |

Las cifras de PSS son medianas del líder en MiB. La CPU final es el porcentaje de un núcleo que usó el líder en los 90 segundos tras la limpieza. La CPU por escritura se obtiene al dividir el tiempo total de CPU de servidores y monitores de los tres votantes en las seis ventanas de carga entre 28 800. Incluye las consultas simultáneas de comprobación. Se excluyen los procesos de terceros.

El líder con ambos cambios retuvo **3,65 MiB menos** que el de referencia tras la limpieza. La PSS anónima explica 2,71 MiB de la diferencia y la respaldada por archivos, 0,94 MiB. El aumento respecto al punto de partida de cada líder pasó de 13,98 a 10,70 MiB. Los seguidores terminaron con 30,07 y 30,21 MiB. Los tres votantes aún superaron el límite propuesto de 30 MiB.

Cada compilación conservó las 4096 entradas del historial al final de cada ráfaga. En el reposo final, el archivo `raft/log/purged.json` de cada votante indicó el índice 18 000. Durante las ráfagas no hubo reinicios, cambios de líder, fallos de lectura ni nuevos listados del controlador. Con ambos cambios se usó un 4,7 % menos de CPU por escritura en total. El consumo superó al de referencia en dos de las seis ráfagas, por lo que la magnitud del ahorro de CPU sigue siendo incierta.

El [resumen](../../bench/results/2026-12-26-control-plane-arm64/summary.json) identifica las compilaciones y recoge cada intervalo de reposo. Verifica las muestras de [referencia](../../bench/results/2026-12-26-control-plane-arm64/control.json.gz), [watch](../../bench/results/2026-12-26-control-plane-arm64/watch-only.json.gz) y [ambos cambios](../../bench/results/2026-12-26-control-plane-arm64/combined-index.json.gz) con `python3 bench/spec16-churn.py --paced --bursts 6 ARCHIVO.json.gz`.

## Decisiones de despliegue y actualizaciones

- **Salud de la aplicación.** Dos Deployments en estado Ready en namespaces distintos usaron intervalos de cuatro segundos y ventanas de ocho para acelerar la prueba. El valor predeterminado sigue siendo de 30 segundos por aplicación. Cada despliegue estableció una ventana sana. Las versiones nuevas fallaron en cerca de la mitad de las peticiones HTTP, con 78 errores en total. Cumplían el límite absoluto del 90 % y superaban el aumento opcional de cinco puntos porcentuales respecto a la revisión sana. Ambas se revirtieron. El controlador confirmó `RolledBack` con 75 peticiones nuevas en un namespace y registró `RecoveryFailed` con `InsufficientTraffic` en el otro. Sin política activa no se programan muestras de la aplicación.
- **Coste.** El servidor y los monitores observados usaron una mediana de 28,72 MiB de PSS y un 0,47 % de CPU durante 8,50 segundos en la fase sana. La inyección del fallo, el reemplazo de Pods y la verificación de la reversión consumieron 30,00 MiB y un 0,78 % durante 16,60 segundos. La comparación cubre todo el despliegue y no permite aislar el coste del muestreo.
- **Sustitución en vivo.** Se conservaron los UID de cuatro Pods, los identificadores de sus contenedores y los procesos de sus monitores en una actualización, una reversión y una segunda actualización. HTTP respondió en 0,22 segundos o menos tras cada cambio. Las dos últimas ventanas de 20 segundos en reposo midieron 24,41 y 24,74 MiB con un 0,05 % y un 0,10 % de CPU.
- **Presión.** Señales privadas de memoria y PID y un sistema de archivos limitado mantuvieron la presión en el nodo durante 120 segundos. Pasaron la expulsión, el bloqueo de nuevas asignaciones, el progreso de la API, la renovación del Lease y la recuperación estabilizada. El servidor integrado usó 31,37 MiB y un 0,08 % durante 118,19 segundos de muestras. Falta probar el agotamiento físico.

## Recuperación y límites de los servicios

**Pérdida de un sitio.** La prueba transfirió una exportación lógica verificada de etcd, el estado del servidor, un Secret y datos de un PVC local. Las claves viajaron por separado. Se aisló la máquina de origen antes de restaurar en el segundo host. Se rechazaron una clave incorrecta y la ausencia de la política de cifrado. Un lector nuevo sirvió los bytes confirmados en 0,75 segundos desde el inicio de la restauración. Otro Pod añadió datos persistentes en 4,49 segundos desde el inicio del aislamiento. Se excluye el tiempo de transferencia. La PSS del servidor y el monitor fue de 29,93 MiB para el escritor original, 28,79 MiB para el lector y 29,30 MiB al reanudar las escrituras. La prueba cubre un volumen local sin escrituras concurrentes y una carga confirmada.

**Tráfico del agente.** Un Job OCI de confianza accedió a servicios sintéticos de API, MCP y chat a través de Agentgateway 1.8.1. Se denegaron el acceso directo y las conexiones nuevas tras retirar la ruta. El servidor y los monitores usaron 34,63 MiB y un 1,21 % durante 4,97 segundos. Queda por verificar el cierre de sesiones establecidas y la cancelación en el proveedor.

Las cifras siguientes indican la PSS final y los segundos de CPU acumulados entre dos muestras del mismo proceso. Son pruebas funcionales breves. La memoria de los monitores se indica por separado cuando está disponible.

| Prueba | Proceso | PSS final (MiB) | Segundos de CPU |
| --- | --- | ---: | ---: |
| Registro y OpenBao | Servidor | 26,48 | 0,02 |
| Permisos de imágenes en caché | Servidor | 25,89 | 0,05 |
| Descarga TLS sin caché | Servidor | 24,95 | 0,02 |
| Descarga TLS sin caché | Trabajador | 23,51 | 0,04 |
| Acceso privado | Servidor | 28,42 | 0,10 |
| Traslados del trabajador | Servidor del clúster A | 33,26 | 0,10 |
| Traslados del trabajador | Servidor del clúster B | 25,66 | 0,04 |
| WireGuard | Servidor y retransmisor | 33,47 | 0,08 |
| WireGuard | Primer trabajador y monitor | 18,79 | 0,05 |
| WireGuard | Segundo trabajador y monitor | 18,60 | 0,05 |
| WireGuard | Otro retransmisor | 17,06 | 0,02 |

- **Servicios.** Dos registros autenticados intercambiaron manifiestos OCI verificados en ambos sentidos. OpenBao restauró la instantánea y se probaron la autenticación en Kubernetes, la rotación y la revocación. La prueba con imágenes en caché denegó el acceso desde otro namespace, tras la revocación y al reutilizar un namespace recreado. El contenedor autorizado siguió en ejecución y su monitor usó 0,57 MiB.
- **Descarga sin caché.** Distribution 3.1.5 denegó la descarga anónima. Con la CA privada y un Secret del Pod, el trabajador descargó el mismo digest y el Pod llegó a Ready en 0,26 segundos. La caché del runtime, inicialmente vacía, acabó con ese único manifiesto. El trabajador partió de 17,15 MiB y el monitor terminó con 0,56 MiB.
- **Acceso privado.** Ambos orígenes sirvieron HTTP, con 81 respuestas correctas y ningún fallo. Se comprobaron DNS, un flujo abierto, el rechazo de un permiso obsoleto y el estado del Service gestionado por otro controlador. La ruta y los destinos del Service eran privados.
- **Flota.** Un gestor independiente trasladó un trabajador autónomo a A, luego a B, de vuelta a A y finalmente fuera de los clústeres. Respetó el presupuesto de interrupciones, exigió un reemplazo sano, inspeccionó una incorporación iniciada antes de una interrupción y verificó el rechazo de credenciales anteriores. La PSS del trabajador al incorporarse osciló entre 15,83 y 15,89 MiB. Otro cliente consultó el diario compartido tras la pérdida de respuestas. El gestor rechazó 15 órdenes retrasadas antes de invocar al adaptador. Cada incorporación tuvo su propio proceso.
- **Cambio de gestor.** La [segunda prueba de cuatro huéspedes](../../bench/results/2026-12-26-spec16-arm64/handoff.json) usó dos claves y un diario en la sede. Tras perder cada respuesta de alta, la sede cambió de responsable y rechazó la orden pendiente del gestor anterior. El nuevo responsable inspeccionó el alta sin repetirla. Se verificaron 15 órdenes firmadas, tres rechazos del propietario anterior y 15 rechazos de revisiones antiguas. La PSS final fue de 33,30 MiB en A y 25,22 MiB en B. Los servidores consumieron 0,11 y 0,03 segundos de CPU durante la prueba. El trabajador usó entre 15,77 y 15,84 MiB en las altas. Las claves, firmas y el diario quedaron fuera de los procesos medidos.
- **Malla.** Las reglas de cortafuegos forzaron el paso de una ruta directa por dos retransmisores sucesivos y de nuevo a la ruta directa. Se conservó la IP de origen en ambos sentidos. Cada dirección entregó 111 de 289 sondas incluidas las interrupciones deliberadas. La mayor pausa de HTTP fue de **43,23 segundos** con una ventana de recepción de 40 segundos. Las aplicaciones deben tolerar una interrupción visible.

## Reproducción e interpretación

Consulta el [procedimiento y los requisitos](spec16-qualification.md#repetir-una-prueba). El [resumen](../../bench/results/2026-12-26-spec16-arm64/summary.json) detalla cada nodo, el proceso principal y los monitores, el consumo del cgroup y la memoria disponible en cada huésped durante las series. Ejecuta las [comprobaciones](../../bench/spec16-report.py) desde la raíz del repositorio.

Guarda los resultados de `churn` como `control.json.gz` y `candidate.json.gz`, y los de `paced` como `paced-control.json.gz` y `paced-candidate.json.gz`. Para el candidato, usa `pressure.txt` y el nombre del grupo con extensión `.json` para los demás resultados. El analizador también acepta JSON comprimido con gzip. Incluye el registro de la compilación candidata y los archivos de verificación en `qualification/`.

```sh
python3 bench/spec16-report.py bench/results/2026-12-26-spec16-arm64
```

La PSS reparte las páginas físicas compartidas entre procesos. La CPU de ambas series procede de los contadores acumulados de los cgroups del servicio y los monitores durante el intervalo real de muestreo. Las otras pruebas usan contadores de procesos a 100 Hz. La resolución es limitada en ventanas cortas y pueden faltar procesos que terminen entre muestras. La memoria del cgroup incluye otros cargos y debe mantenerse separada de la PSS.

El [registro de compilación](../../bench/results/2026-12-26-spec16-arm64/qualification/receipt.json) identifica una instantánea local del código y una repetición nativa con Rust 1.100.1 y LLVM 23.1.5. El servidor creció 9152 bytes hasta 47 112 696 bytes. Se reutilizaron el perfil de nivel 3 y el orden de funciones. LLVM aceptó recuentos positivos en ambas sondas y notificó discrepancias de perfil. La cobertura es parcial. La repetición reprodujo el servidor. La comparación automática del monitor apuntaba a una compilación de prueba anterior. Una comparación independiente byte por byte confirmó que el monitor recompilado coincide con el usado en ambas versiones. Se excluyen las pruebas previas con monitores distintos. Estos resultados solo corresponden a ARM64.
