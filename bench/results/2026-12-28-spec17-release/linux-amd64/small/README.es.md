# Fedora x86_64 · Una vCPU y 512 MiB

[English](README.md) · [Todos los resultados](../../README.es.md) · [Compilaciones](builds-proof.json) · [Huellas de instalación](staged.sha256) · [Resumen](summary.json) · [Ensayo 1](small1.tar.xz) · [Ensayo 2](small2.tar.xz) · [Ensayo 3](small3.tar.xz)

**Se completaron las tres instalaciones.** Cada una procesó 26 tareas de propuesta y lectura en oleadas de 1, 5 y 20 tareas simultáneas. Cada tarea comprobó la huella y el estado pendiente. Se cancelaron todas las propuestas antes de ejecutar por separado un Job de reserva revisado. Los tres Jobs registraron una limpieza firmada, tres unidades y un recibo cada uno. No hubo avisos de programación. En las oleadas de 20 se reintentaron 14, 15 y 16 respuestas explícitas HTTP 429 por saturación. Ninguna propuesta se contó dos veces.

El [experimento de Jobs simultáneos](../jobs/README.es.md) usó los mismos ejecutables verificados en una máquina virtual mayor. La comparación evidencia que la memoria residente varía según el entorno, sin aislar una causa concreta.

| Ensayo | Instalación hasta disponibilidad, s | PSS en reposo, cuatro / seis / siete procesos, MiB | PSS tras la limpieza, seis, MiB | Job hasta la limpieza, s |
| --- | ---: | ---: | ---: | ---: |
| 1 | 40,29 | 72,94 / 97,75 / 103,71 | 105,61 | 18,366 |
| 2 | 40,74 | 74,83 / 99,73 / 105,90 | 108,08 | 20,609 |
| 3 | 40,14 | 73,68 / 98,58 / 104,70 | 107,97 | 20,212 |

La mediana de CPU en reposo de los siete procesos fue del 0,49 % de un núcleo. La mediana del PSS del servidor en reposo fue de 34,48 MiB y los shims usaron 1,10 MiB. La memoria usada por el sistema fue de 137,18 MiB en reposo y 141,17 MiB tras la limpieza. El PSS máximo observado del trabajador fue de 13,38 MiB.

Los ensayos reprodujeron la [carga de ARM](../../linux-arm64/README.es.md) con los mismos recursos. Cada máquina virtual nueva usó Fedora 45 con núcleo 7.3.9-300.fc45.x86_64, QEMU/KVM, crun, sin intercambio, un disco de sistema de 8 GiB, otro de datos cifrado de 8 GiB y sin interfaz externa. Se incluyeron el verificador activo, la red restringida, el registro privado y dos Pods de eco independientes. Tras la ventana de reposo solo se reinició el coordinador para renovar la verificación del revisor. Los ejecutables residentes y sus instantes de inicio permanecieron estables dentro de cada ventana de cinco minutos. Después se verificaron la limpieza, la retirada y la salud del clúster original.

Las [pruebas de carga independientes](../load/) se ejecutaron en el equipo Fedora tras apagar las máquinas virtuales, en espacios de nombres de red aislados con bucle local. Ambos receptores usaron la misma prueba de integración del conector con nivel de optimización 3, cuatro hilos de trabajo de Tokio y un control independiente de inventario directo. El [intento fallido en Rust](../load/direct-rust-failed.txt) terminó en la muestra 2060 con HTTP 202 y liquidación desconocida. Se completó una nueva ejecución en un entorno limpio sin reenviar esa solicitud. En las tres rondas completas, Agentgateway inició 17, 41 y 0 solicitudes con al menos 100 ms de retraso. El receptor de prueba en Rust inició 2, 150 y 168 con ese retraso, con un máximo de 5,05 segundos. Los percentiles de solicitud excluyen este tiempo. La prueba de contabilidad incumplió 5, 0 y 18 plazos de operaciones gestionadas.
