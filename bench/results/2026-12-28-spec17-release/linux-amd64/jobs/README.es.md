# Fedora x86_64 · Jobs simultáneos de trabajadores

[English](README.md) · [Todas las mediciones](../../README.es.md) · [Compilaciones](../builds/builds-proof.json) · [Resultados detallados](summary.json) · [Piloto](pilot2.tar.xz) · [Ensayo 1](trial1.tar.xz) · [Ensayo 2](trial2.tar.xz) · [Ensayo 3](trial3.tar.xz)

**La extensión usó 141,88 MiB en reposo. Siete de los 78 lanzamientos tuvieron éxito.** La prueba mide memoria y limpieza con intentos simultáneos. No valida 20 operaciones correctas a la vez.

## Capacidad

El piloto de una vCPU y 512 MiB disponía de 429 465 600 bytes asignables. Al principio no se pudieron programar tres de los cinco Jobs por falta de memoria. El piloto de 20 recibió cinco respuestas HTTP 429 antes de confirmar las revisiones. Se excluyen los tiempos del piloto y un intento anterior en el que solo el propietario podía ejecutar el programa de eco.

Cada ensayo medido usó cuatro vCPU, 2 GiB de RAM, sin intercambio, un disco de sistema de 8 GiB y un disco de datos cifrado de 8 GiB. Las máquinas Fedora 45 usaron KVM con QEMU 11.1.3 y el núcleo 7.3.9-300.fc45.x86_64. Carecían de interfaz externa. Cada una tenía dos Pods de eco independientes y una puerta de enlace propia. Cada trabajador solicitó 128 MiB y 250m de CPU. Veinte solicitudes simultáneas requerirían por sí solas 2560 MiB y cinco núcleos. El máximo observado fue de 14 trabajadores simultáneos en cada oleada de 20, con seis avisos de programación por memoria en cada ensayo.

## Procesos residentes

| Función o grupo | PSS en reposo, MiB | PSS tras la limpieza, MiB |
| --- | ---: | ---: |
| Agentgateway 1.8.1 | 79,95 | 80,36 |
| Puente de firma | 26,91 | 28,41 |
| Verificador del sitio | 11,72 | 12,47 |
| Coordinador | 9,93 | 11,53 |
| Ejecutor | 6,74 | 8,29 |
| Conector | 6,63 | 7,34 |
| Inventario | 6,10 | 6,86 |
| Coordinador y ejecutor | 16,66 | 19,99 |
| Cuatro servicios | 103,24 | 107,68 |
| Extensión con puente y verificador | 141,88 | 148,59 |
| Siete procesos con inventario | 147,97 | 155,45 |

Solo Agentgateway ya superó el presupuesto de 64 MiB en este entorno. La CPU en reposo fue del 0,627 % de un núcleo para la extensión y del 0,630 % con el inventario. La mediana hasta la disponibilidad fue de 49,71 s desde el arranque o 40,37 s desde la instalación, una vez creadas las imágenes. La mediana del PSS en reposo fue de 35,81 MiB para el servidor y de 1,10 MiB para los shims. El uso total de memoria del sistema fue de 304,14 MiB en reposo y 340,12 MiB tras la limpieza. Estas cifras incluyen la instrumentación y las cargas independientes.

El [manifiesto de 258 archivos](../builds/manifest.sha256) coincide con el código de actores en `0abdafee`. Rust 1.99.0 generó binarios de distribución x86_64 musl con nivel de optimización 3 para los actores. El núcleo y el shim se tomaron sin cambios de `3ca9ac32`. El núcleo usó el perfil PGO verificado con la ordenación de enlace de LLVM desactivada por falta de las herramientas opcionales sin conexión. El shim usó su perfil de tamaño basado en la versión de distribución. Los [registros de instalación](../builds/verified.json) incluyen tamaños, optimizaciones y huellas de los ejecutables.

## Resultados de ejecución

| Lanzamientos aprobados por oleada | Total aprobado | Correctos | Fallidos | Bloqueados |
| --- | ---: | ---: | ---: | ---: |
| 1 | 3 | 3 | 0 | 0 |
| 5 | 15 | 3 | 12 | 0 |
| 20 | 60 | 1 | 35 | 24 |

Cada uno de los 78 lanzamientos tenía una clave de solicitud única y exigía una identidad revisora distinta por mTLS. El solicitante no podía aprobar su propia solicitud. Cada oleada usó una imagen revisada con una única consulta fija. Reutilizar la consulta en otros intentos puede generar conflictos. Hubo una lectura autorizada de existencias por oleada, sin reservas ni recibos de liquidación. Nueve trabajadores salieron con código cero y siete intentos registraron un éxito firmado. Los datos no atribuyen todos los fallos y bloqueos a una sola causa.

Se retiraron los trabajadores, los Jobs y la evidencia activa antes de desinstalar. Renovar la verificación del revisor tras el reposo exigió reiniciar el coordinador. Entre oleadas el operador cambió la imagen del trabajador y volvió a desplegar todos los servicios salvo el inventario, sin asignaciones activas. Ningún proceso residente cambió en las ventanas de 300 segundos. La diferencia del PSS entre el reposo y la limpieza no demuestra una fuga de memoria.

Los archivos contienen las mediciones de siete procesos, las observaciones del sistema y de los cgroups, la cronología, los eventos de programación, los resultados de ejecución, las muestras originales y sus sumas de comprobación. Se verificaron los instantes de inicio y las huellas de los ejecutables antes y después de cada ventana completa. Las observaciones dinámicas de las oleadas se tomaron aproximadamente cada segundo y pueden omitir procesos breves.
