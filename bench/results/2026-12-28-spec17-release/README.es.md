# Especificación 17 · Pruebas con versiones optimizadas

[English](README.md) · [Linux arm64](linux-arm64/README.es.md) · [Fedora x86_64 · 512 MiB](linux-amd64/small/README.es.md) · [Fedora x86_64 · Jobs](linux-amd64/jobs/README.es.md)

Los [objetivos de la especificación 17a](../../../docs/es/specs/17a-actor-implementation.md) asignan 64 MiB al coordinador, el ejecutor, el conector y la puerta de enlace completa. El despliegue protegido también requiere un puente de firma y un verificador independiente. Para dimensionar la extensión se usa la cifra de seis procesos y, si se incluye el inventario sintético, la de siete. Agentgateway se cuenta una sola vez.

Todas las mediciones exigen compilaciones de distribución optimizadas. La revisión `0abdafee602187344a9c127e8ed54c764b5a95d2` tiene el árbol de actores `264c961c522f17e162e479be269002688750abf3`. Se excluye la muestra anterior que mezclaba compilaciones. Ninguna medición sin optimizar forma parte del informe.

## Una vCPU y 512 MiB

**El despliegue protegido superó 64 MiB en ambos equipos.** Los cuatro servicios cumplieron el objetivo propuesto en arm64. Los dos procesos adicionales que exige el perfil elevaron la mediana a 66,76 MiB en arm64 y 98,58 MiB en x86_64. Para bajar de 64 MiB habría que reducir la mediana en más de 2,76 y 34,58 MiB respectivamente. Se necesita margen adicional para la actividad.

| Medición | Linux arm64 | Fedora x86_64 |
| --- | ---: | ---: |
| Coordinador y ejecutor en reposo, MiB | 11,63 | 16,88 |
| Cuatro servicios en reposo, MiB | 48,21 | 73,68 |
| Extensión de seis procesos en reposo, MiB | **66,76** | **98,58** |
| Siete con inventario en reposo, MiB | 69,34 | 104,70 |
| Extensión de seis procesos tras la limpieza, MiB | 66,50 | 107,97 |
| Siete tras la limpieza, MiB | 70,40 | 114,83 |
| CPU de la extensión en reposo, % de un núcleo | 0,297 | 0,487 |
| Instalación hasta disponibilidad, segundos | 38,79 | 40,29 |

| PSS en reposo por proceso, MiB | Linux arm64 | Fedora x86_64 |
| --- | ---: | ---: |
| Agentgateway 1.8.1 | 32,60 | 50,43 |
| Puente de firma | 10,01 | 14,43 |
| Verificador del sitio | 8,54 | 10,47 |
| Coordinador | 7,30 | 10,18 |
| Ejecutor | 4,32 | 6,73 |
| Conector | 4,01 | 6,64 |
| Inventario | 2,49 | 6,12 |

Las seis instalaciones pequeñas completaron oleadas de 1, 5 y 20 tareas simultáneas de propuesta y lectura, cancelaron las 156 propuestas y ejecutaron por separado seis Jobs revisados. Cada uno liquidó tres unidades con un recibo y una limpieza verificada. El coordinador se reinició entre ventanas para renovar la verificación del revisor. Difieren el sistema operativo, el núcleo, la virtualización y el hardware. Las mediciones no permiten aislar el efecto del conjunto de instrucciones.

La [prueba independiente de Jobs simultáneos](linux-amd64/jobs/README.es.md) encontró límites de memoria al programar los Pods en el equipo pequeño. Con cuatro vCPU y 2 GiB la extensión usó 141,88 MiB en reposo y 147,97 MiB con el inventario. Solo 7 de los 78 lanzamientos tuvieron éxito, 47 fallaron y 24 se bloquearon. Reutilizar la entrada fija del trabajador podía provocar conflictos entre intentos. Se observaron como máximo 14 trabajadores simultáneos. El perfil sigue siendo experimental.

## Pruebas independientes de carga de cinco minutos

| Entorno y operación | p95 ms | p99 ms | p95 inventario directo, ms | CPU ms |
| --- | ---: | ---: | ---: | ---: |
| arm64 Agentgateway | 19,499 | 22,584 | 2,859 | 21,850 |
| arm64 receptor de prueba en Rust | 40,435 | 78,757 | 6,739 | 21,943 |
| arm64 autorización con confirmación | 4,457 | 6,402 | 2,580 | 1,433 |
| x86_64 Agentgateway | 44,978 | 59,042 | 6,393 | 60,100 |
| x86_64 receptor de prueba en Rust | 46,649 | 60,494 | 7,428 | 59,350 |
| x86_64 autorización con confirmación | 3,839 | 10,742 | 1,697 | 1,860 |

La [máquina de carga arm64](linux-arm64/load/) y el [equipo Fedora](linux-amd64/load/) completaron tres rondas por ruta a unas 10 operaciones/s, con 9000 liquidaciones por ruta y cero fallos en las rondas completas. Ambos cumplieron los objetivos de p95 de 50 ms para escrituras protegidas y 25 ms para autorizaciones en estos entornos. La CPU cubre el par de solicitudes protegida y de control junto con la generación de carga para los receptores, o una autorización correcta para la contabilidad. En las seis rondas de contabilidad se rechazaron los diez intentos posteriores a la revocación confirmada y al reinicio.

Un [intento incompleto en Rust para x86_64](linux-amd64/load/direct-rust-failed.txt) devolvió HTTP 202. Se desconoce si esa solicitud se liquidó. La repetición se ejecutó en un entorno nuevo. El diagnóstico adicional en arm64 también queda fuera de las medianas. La latencia de solicitud excluye el retraso de programación. Agentgateway tuvo 58 inicios con al menos 100 ms de retraso en x86_64 y ninguno en arm64. Los informes individuales detallan los retrasos en las rutas comparativas. Estas pruebas se ejecutaron por separado de los sitios de 512 MiB.

## Interpretación

La memoria corresponde al tamaño proporcional residente (PSS). En cada ensayo se suman los procesos en cada instante y se toma la mediana de las 301 sumas. Las tablas muestran la mediana de las tres medianas de ensayo. Las medianas por función pueden sumar una cantidad diferente. La CPU incluye los procesos hijos terminados y se expresa como porcentaje de un núcleo. Cada instalación tiene dos ventanas de cinco minutos separadas por la carga y la limpieza. La segunda conserva los servicios instalados.

Las pruebas de carga se ejecutan por separado. Cada ronda programada de cinco minutos envía 3000 operaciones a 10/s. Cada percentil es la mediana de los tres percentiles por ensayo. Un cliente independiente de inventario mide el coste de la aplicación. El receptor directo en Rust solo se usa en las pruebas comparativas. La prueba de contabilidad mide autorizaciones y confirmaciones locales de SQLite. Ninguna de estas pruebas mide la latencia del arranque de un Job.

## Comprobación de resultados

Desde la raíz del repositorio con Python 3 y la biblioteca estándar, ejecutar el siguiente comando.

```sh
python3 -IB bench/results/2026-12-28-spec17-release/verify.py
```

El [verificador sin conexión](verify.py) comprueba el [inventario de archivos](SHA256SUMS) y vuelve a calcular los resultados. La comprobación de las muestras guardadas no requiere credenciales ni un clúster en marcha. Las comprobaciones confirman la coherencia interna. No pueden recrear de forma independiente el entorno original ni calcular las huellas de ejecutables que ya no están en ejecución.
