# Especificación 17 · Llamadas locales del coordinador y PGO de actores

[English](README.md) · [Resumen](summary.json) · [Evidencia](signing.tar.xz) · [Perfil AMD64](../../../pgo/litek8s-actors-x86_64-unknown-linux-musl.profdata.gz) · [Perfil ARM64](../../../pgo/litek8s-actors-aarch64-unknown-linux-musl.profdata.gz)

## Entrenamiento por arquitectura

El espacio de trabajo de actores usa perfiles separados para los lanzamientos de Linux con musl en AMD64 y ARM64. Cada entrenamiento incluyó tandas de 1, 5 y 20 propuestas simultáneas y un Job con aprobación independiente. Se combinaron los contadores del coordinador, el inventario y el trabajador de cada arquitectura. Ambos perfiles registran actividad en las mismas diez funciones de producción comprobadas, incluidas la vinculación de solicitudes, la ejecución local y la finalización del trabajador.

El [registro de ARM64](arm64.json) documenta el ensayo posterior en un equipo Apple Silicon. Rust 1.99.0 generó el binario de Linux mediante compilación cruzada desde macOS. El binario instrumentado se ejecutó en Ubuntu 24.04.5 ARM64 con QEMU y HVF. La VM usó la configuración de equipo pequeño y los tres [paquetes de nftables](../2026-12-28-spec17-release/linux-arm64/environment.json) del ensayo anterior de ARM64. Se usó el mismo código temporal de volcado de contadores de `signing/build/instrument.py` que en AMD64. La prueba seleccionó imágenes ARM64 y la versión fijada de Agentgateway para ARM64. LLVM 23.1.1 conservó 6250 funciones tras la combinación con `--sparse`.

Una segunda VM ARM64 nueva ejecutó la misma carga funcional con la versión de lanzamiento sin instrumentación compilada con el perfil verificado. Los binarios del servidor, el shim, Agentgateway y el servicio de eco coincidieron en ambas ejecuciones. Las comprobaciones de ARM64 solo cubren la funcionalidad y la selección del perfil. Todas las cifras de rendimiento siguientes proceden de la comparación original en AMD64.

## Comparación en AMD64

El 28 de diciembre de 2026 probamos tres compilaciones de lanzamiento optimizadas del coordinador combinado en Fedora x86_64. La primera firmaba las solicitudes internas. La segunda pasó un valor privado de Rust por las mismas comprobaciones de autorización y registro. Ambas usaron el perfil del servidor. La tercera cambió solo el perfil de actores y usó contadores de una prueba breve de despliegue. Los seis Jobs medidos y el Job independiente de entrenamiento terminaron correctamente.

Al eliminar las firmas internas se quitaron dos archivos de claves y la mediana de las solicitudes pendientes repetidas bajó 6 ms en esta muestra. La diferencia adicional de 0,5 ms con PGO de actores es pequeña frente a la resolución de un milisegundo. En comparación con el control local, el PGO de actores redujo el PSS del coordinador en reposo en 0,80 MiB, lo aumentó en 0,68 MiB tras la limpieza y añadió 1,13 MiB al ejecutable. No observamos una mejora sistemática de la latencia de extremo a extremo.

## Memoria y CPU

Cada par indica reposo / después de la limpieza. La memoria se expresa en MiB y corresponde a la mediana salvo donde se indica el pico. Cada intervalo tiene 301 observaciones en 300 segundos. Los totales de PSS se suman por muestra antes de calcular la mediana. El sitio incluye los dos procesos de la extensión, el servidor nativo, el inventario y cinco shims. Se excluyen las dos aplicaciones de eco. La CPU incluye los procesos hijos ya recogidos y el 100 % corresponde a un núcleo.

| Medición | Firma + PGO servidor | Local + PGO servidor | Local + PGO actores |
| --- | ---: | ---: | ---: |
| Coordinador | 13,41 / 14,13 | 13,21 / 14,18 | 12,40 / 14,85 |
| Agentgateway | 39,52 / 41,96 | 39,88 / 42,13 | 39,05 / 41,25 |
| **Los dos Pods de la extensión** | 52,93 / 56,11 | 53,09 / 56,33 | 51,45 / 56,11 |
| Pico de ambos Pods | 53,15 / 56,44 | 53,30 / 56,62 | 51,53 / 56,40 |
| Servidor nativo | 38,79 / 39,46 | 38,89 / 40,31 | 38,76 / 39,80 |
| Inventario | 7,16 / 8,92 | 7,18 / 8,90 | 7,35 / 8,13 |
| Shims del entorno | 1,01 / 1,01 | 1,01 / 1,01 | 1,01 / 1,02 |
| **PSS del sitio** | 99,88 / 105,50 | 100,17 / 106,56 | 98,57 / 105,07 |
| Memoria de cgroups del sitio | 151,70 / 147,80 | 168,19 / 205,69 | 168,75 / 209,04 |
| Páginas de archivos | 121,53 / 114,20 | 137,39 / 170,43 | 137,97 / 173,73 |
| Páginas anónimas | 22,06 / 25,25 | 22,10 / 25,36 | 21,95 / 25,18 |
| Uso en la VM | 129,11 / 132,35 | 129,16 / 132,50 | 128,89 / 133,01 |
| Ambos Pods, % CPU | 0,330 / 0,307 | 0,327 / 0,317 | 0,293 / 0,267 |
| Sitio, % CPU | 0,863 / 0,820 | 0,867 / 0,853 | 0,817 / 0,730 |

La extensión se mantuvo por debajo de 64 MiB de PSS en ambos intervalos. El sitio completo superó esa cifra. Con el perfil del servidor, al quitar las firmas la memoria de cgroups tras la limpieza subió 57,89 MiB. Las páginas de archivos aumentaron 56,23 MiB y la memoria anónima 0,11 MiB. La categoría de archivos incluye caché y memoria compartida. Estos contadores se solapan con otras categorías y ya se contabilizan en `memory.current`. El uso de la VM es `MemTotal - MemAvailable`. Las tres pruebas conservaron la misma distribución de contenedores. La [comparación anterior con procesos separados](../2026-12-28-spec17-combined/README.es.md) carece de `memory.stat`, por lo que este desglose no permite aislar el coste de los contenedores.

## Qué se midió

| Medición | Firma + PGO servidor | Local + PGO servidor | Local + PGO actores |
| --- | ---: | ---: | ---: |
| Arranque hasta disponibilidad, s | 50,91 | 53,65 | 49,98 |
| Propuesta y lectura con 1 / 5 / 20 clientes, ms | 33,58 / 67,77 / 287,25 | 33,55 / 75,50 / 299,10 | 32,74 / 77,40 / 274,78 |
| Reintentos por HTTP 429 con 20 clientes | 8 | 11 | 9 |
| Job principal hasta la limpieza, s | 18,58 | 16,46 | 20,23 |
| Pico de PSS del trabajador, MiB | 12,14 | 12,44 | 11,81 |
| Pico de PSS del sitio con trabajador, MiB | 117,50 | 119,32 | 117,53 |
| Llamadas HTTP 202 repetidas | 14 | 14 | 15 |
| Mediana de repeticiones, ms | 19,5 | 13,5 | 13,0 |
| CPU del cgroup del coordinador durante la espera, % | 1,984 | 1,437 | 1,289 |
| Único envío final, ms | 97 | 107 | 112 |
| Ejecutable de actores, bytes | 34289248 | 34286160 | 35473296 |

Cada VM principal aceptó y canceló 26 propuestas de gestión y ejecutó un Job con aprobaciones independientes para el lanzamiento y la reserva. Cada trabajador terminó con código 0, un único recibo de tres unidades y limpieza verificada. Las tandas de propuestas miden solicitudes de gestión. No evalúan lanzamientos simultáneos de Jobs.

Cada VM suplementaria retrasó la aprobación de la reserva al menos 15 segundos. Agentgateway registró los tiempos del trabajador sin modificaciones. La primera respuesta HTTP 202 crea la operación pendiente. Solo se tienen en cuenta las respuestas 202 posteriores para calcular la mediana de las repeticiones. El envío final se observó una vez en cada VM. El trabajador consulta el estado aproximadamente una vez por segundo. Este experimento no permite determinar la capacidad de procesamiento ni demostrar una mejora repetible.

## Compilación, entrenamiento y reproducción

Cada VM nueva de Fedora 45 con QEMU/KVM tenía una vCPU, 512 MiB configurados, sin espacio de intercambio, un disco de sistema de 8 GiB, un disco de datos cifrado de 8 GiB, crun y ninguna interfaz de red externa. La VM con el perfil específico indicó 4 KiB menos de memoria utilizable. Parte de las dos primeras pruebas coincidió con compilaciones de baja prioridad en el anfitrión. Las VM se ejecutaron en serie, con una prueba principal y otra suplementaria por variante.

La versión con firmas reutilizó los [artefactos combinados anteriores](../2026-12-28-spec17-combined/README.es.md). Las versiones locales aplicaron a esa base los cambios de ejecución y generación de configuración de `4a2224f8`. El archivo contiene los resúmenes de las fuentes y los ejecutables medidos. Todas usaron Rust 1.99.0, `x86_64-unknown-linux-musl`, `dev/cargo build --release --locked --offline`, `opt-level = "s"`, `codegen-units = 1`, los valores de lanzamiento predeterminados de Cargo para LTO y eliminación de símbolos y `LITEK8S_PGO_ORDER=off`. El servidor, el shim y Agentgateway 1.8.1 fueron idénticos byte por byte. El sitio mantuvo mTLS, la verificación del token proyectado y la evidencia firmada por el verificador independiente. Los despliegues HTTP locales carecían de ambos archivos de firma de la pasarela. Esta prueba no cubrió MCP.

La compilación exclusiva de entrenamiento usó `-Cprofile-generate=/workspace` y código temporal para volcar los contadores. Se esperaron cinco segundos antes y después de las propuestas, la reserva y la limpieza. LLVM 23.1.1 combinó los contadores del coordinador, el inventario y el trabajador con `llvm-profdata merge --sparse --failure-mode=any`. El [perfil verificado](../../../pgo/litek8s-actors-x86_64-unknown-linux-musl.profdata.sha256) contiene 6310 funciones. Para medirlo se usó únicamente la recompilación de lanzamiento sin instrumentación. Consulta las [instrucciones de compilación](../../../extensions/actors/deploy/README.es.md#actor-pgo) para aplicarlo.

En este directorio, usa Python 3.10 o posterior para verificar el archivo, los binarios comunes y el perfil y volver a generar el resumen. Dentro del archivo, `signing/REPLAY.md` explica cómo recalcular los resultados sin conexión a partir de las muestras, preparar las VM aisladas y entrenar el perfil. Su total `actors` incluye el inventario. Usa `extension` en este resumen para los dos Pods.

```sh
python3 -IB summarize.py | cmp summary.json -
```
