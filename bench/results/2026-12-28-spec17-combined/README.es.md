# Especificación 17 · Coordinador combinado en x86_64

[English](README.md) · [Evidencias y reproducción](paired.tar.xz) · [Resumen](summary.json) · [Recálculo](summarize.py)

**28 de diciembre de 2026.** La mediana del tamaño proporcional de memoria residente (PSS) en reposo del coordinador combinado y Agentgateway fue de **52,45 MiB**. Quedan 11,55 MiB de margen frente al [objetivo de 64 MiB para la extensión](../../../docs/es/specs/17a-actor-implementation.md). Al incluir el servidor nativo se alcanzan **91,39 MiB**. Este par de pruebas permite comparar las dos configuraciones. La validación exige tres pares por arquitectura.

## Memoria y CPU

Cada configuración ejecutó una reserva aprobada y pasó la comprobación firmada de limpieza. Los intervalos en reposo y tras la limpieza duraron cinco minutos cada uno. Se sumó el PSS de los procesos en cada instante antes de calcular la mediana de las 301 muestras por columna. La memoria se indica en MiB y la CPU como porcentaje de un núcleo.

| Medición | Separados en reposo | Combinado en reposo | Separados tras la limpieza | Combinado tras la limpieza |
| --- | ---: | ---: | ---: | ---: |
| Coordinador | 8,67 | 13,34 | 9,33 | 14,36 |
| Ejecutor | 5,19 | en el coordinador | 6,33 | en el coordinador |
| Conector | 5,92 | en el coordinador | 6,40 | en el coordinador |
| Puente de firma | 13,21 | en el coordinador | 15,88 | en el coordinador |
| Verificador | 7,54 | en el servidor | 7,87 | en el servidor |
| Agentgateway | 62,96 | 39,11 | 63,44 | 41,27 |
| **Extensión** | **103,49** | **52,45** | **109,26** | **55,65** |
| Servidor nativo | 34,61 | 38,95 | 35,45 | 40,27 |
| **Extensión y servidor** | **138,11** | **91,39** | **144,69** | **95,93** |
| Inventario sintético | 5,04 | 7,34 | 5,95 | 9,02 |
| Todos los monitores de contenedores | 1,10 | 1,02 | 1,10 | 1,02 |
| **PSS del sitio** | **144,25** | **99,75** | **151,74** | **105,97** |
| PSS máximo del sitio en el intervalo | 144,54 | 99,85 | 152,06 | 106,58 |
| memory.current de los cgroups del sitio | 113,77 | 153,14 | 134,01 | 154,89 |
| Memoria usada en la VM | 136,93 | 128,83 | 140,37 | 133,13 |
| CPU de la extensión con procesos hijo finalizados | 0,893% | 0,307% | 0,847% | 0,277% |
| CPU del sitio con procesos hijo finalizados | 1,020% | 0,797% | 0,963% | 0,733% |
| CPU de los cgroups del sitio | 1,020% | 0,797% | 0,971% | 0,732% |

La extensión combinada tiene dos Pods. Los permisos para gestionar Jobs, firmar solicitudes y acceder al inventario se concentran ahora en el coordinador. El servidor nativo mantiene la admisión y la verificación independientes. El PSS del sitio incluye el inventario y todos los monitores de contenedores, con 14 procesos antes y 9 después. La VM también ejecuta dos procesos de eco independientes, observadores y un registro privado.

De los 44,50 MiB de reducción del PSS del sitio en reposo, 23,86 MiB corresponden al mismo ejecutable de Agentgateway trasladado del host a un Pod. El ensayo cambió tanto la distribución de procesos como su ubicación, por lo que no permite aislar el ahorro de la consolidación. En reposo, la VM ganó **8,11 MiB** de memoria disponible. La memoria usada se calculó como `MemTotal - MemAvailable`. La suma de la memoria contabilizada en los distintos cgroups del sitio **aumentó 39,36 MiB**. Solo el cgroup del servidor pasó de 44,38 a 129,77 MiB. Los cgroups contabilizan memoria adicional a las páginas de los procesos. Sin datos de `memory.stat` se desconoce la proporción de caché de archivos. Conviene distinguir las tres medidas al dimensionar el host.

## Carga y fallos

| Observación | Separados | Combinado |
| --- | ---: | ---: |
| Desde el arranque hasta la disponibilidad, s | 47,89 | 50,74 |
| Desde la instalación hasta la disponibilidad, s | 40,35 | 40,89 |
| Mediana de propuesta y lectura con 1 / 5 / 20 clientes, ms | 32,89 / 76,25 / 342,60 | 33,40 / 77,05 / 296,22 |
| Reintentos por HTTP 429 con 20 clientes | 14 | 13 |
| Job aprobado hasta la limpieza, s | 18,55 | 18,46 |
| PSS máximo observado del trabajador, MiB | 12,66 | 11,85 |
| PSS máximo observado del sitio con el trabajador, MiB | 164,80 | 117,82 |

Cada configuración canceló las 26 propuestas y después ejecutó **un** Job aprobado de forma independiente. Estas tandas miden la API de gestión. Queda pendiente repetir la prueba anterior de 78 lanzamientos de Jobs. Los dos trabajadores terminaron con código 0, un recibo por tres unidades y verificación de la eliminación del espacio de trabajo. No se observaron avisos de planificación, uso de intercambio ni procesos terminados por falta de memoria. El diario combinado registró un bloqueo temporal antes de la confirmación firmada del éxito. Ambas máquinas conservaron el estado cifrado y superaron las comprobaciones de la API y los servicios de eco tras retirar la aplicación.

El primer intento combinado falló antes de reservar. Agentgateway 1.8.1 reenvió el nombre del Service sin el puerto y el puente devolvió HTTP 403. El cambio `32eb21d3` fija el nombre exacto observado. La traza fallida está en `failures/combined1`. Solo se comparan `separate1` y la nueva ejecución corregida `combined2`. Se excluyeron los diagnósticos y los ensayos preliminares.

## Reproducción

Cada VM aislada de Fedora 45 con QEMU/KVM usó una vCPU, 512 MiB de RAM, un disco de sistema de 8 GiB, otro cifrado de datos de 8 GiB y crun. No había intercambio ni interfaz de red externa. La referencia fue `23316d78` con el único ajuste del perfil de lanzamiento de los actores para coincidir con litek8s. La versión combinada incluyó los cambios hasta `b62ab9ef` y la corrección de Host de `32eb21d3`. La eliminación posterior del punto de entrada del verificador independiente, la documentación, la integración continua y las pruebas unitarias adicionales quedaron fuera del código medido. Las sumas del código y los binarios identifican las versiones exactas.

Ambas configuraciones usaron Rust 1.99.0, `x86_64-unknown-linux-musl`, `dev/cargo build --release --locked --offline`, `opt-level = "s"`, `codegen-units = 1` y los valores predeterminados de Cargo para LTO y eliminación de símbolos. Se aplicó el mismo [perfil PGO verificado](../../../pgo/x86_64-unknown-linux-musl.profdata.sha256) al servidor y a los actores. Ambas usaron `LITEK8S_PGO_ORDER=off` para coincidir con el entorno de referencia. El monitor mantuvo su perfil propio. Las sumas del monitor y de Agentgateway 1.8.1 coincidieron entre pruebas. La VM comprobó los ejecutables instalados y los muestreadores verificaron la identidad de los procesos.

Desde este directorio, usa Python 3.10 o posterior para comprobar el archivo y regenerar los resultados sin extraerlo.

```sh
python3 -IB summarize.py > /tmp/spec17-paired-summary.json &&
cmp summary.json /tmp/spec17-paired-summary.json
```

El archivo incluye `paired/REPLAY.md`, `METHOD.md`, `NOTES.md`, pruebas de compilación, muestras por segundo, registros de carga, `comparison.json` y las herramientas de la VM. La reproducción sin conexión reconstruye ambos resúmenes y la comparación completa. Ejecuta la preparación del sistema invitado solo en una VM desechable. La [guía de despliegue](../../../extensions/actors/deploy/README.es.md) describe las compilaciones y credenciales actuales.
