# Especificación 16 · Mediciones del núcleo ARM64

Con el código final para ARM64, el nuevo orden de enlace redujo la PSS del líder en reposo en **4.97 MiB** tras seis ráfagas. En la comparación prolongada, ambas versiones consumieron una media de 1.260 µs de CPU por escritura. La versión final aún superó el máximo propuesto de 30 MiB en 102 de 119 pausas.

El [resumen](../../bench/results/2026-12-26-core-arm64/summary.json) identifica los binarios mediante SHA-256. Todas las variantes conservan los [cambios del plano de control](spec16-arm64.md) en el historial y el índice de Raft. El control y la variante de orden usan los mismos archivos objeto y solo difieren en el orden de enlace. El servidor final incluye también los cambios en los puertos, la pasarela, las rutas y las CRD. El monitor es idéntico en todas las pruebas. En dos pruebas por variante en Apple silicon, el código anterior ahorró una media de 6.17 MiB de PSS del líder en reposo. Las páginas ejecutables explican 6.14 MiB de la diferencia. La CPU por escritura bajó de 921 a 878 µs.

## Páginas residentes y CPU

Tres máquinas virtuales Ubuntu ARM64 nativas en HVF tienen cada una una vCPU, 512 MiB, dos discos de 8 GiB y ningún espacio de intercambio. Cuatro clientes escriben cada uno 40 veces por segundo durante 30 segundos sobre 128 ConfigMaps. Cada ráfaga también inicia un Pod en otro namespace, comprueba los últimos valores y limpia la carga. Las pausas duran 20 segundos y la final 90. Se exigen 28.800 escrituras en seis ráfagas y 576.000 escrituras en al menos dos horas para 120 ráfagas.

La PSS cuenta una sola vez el servidor con su agente integrado. La columna de código solo incluye páginas ejecutables con el mismo dispositivo e inodo que el binario en ejecución. Hay otros archivos residentes fuera de las columnas de código y memoria anónima. El reposo muestra medianas de la última ventana y la CPU como porcentaje de un núcleo. La CPU activa suma los tres servidores y los grupos de control de los monitores. El p99 es la mediana de los percentiles 99 de latencia de lectura de la API por ráfaga. El informe incluye los seguidores y los fallos de página mayores observados.

| Prueba | Líder MiB | Código MiB | Anónima MiB | CPU en reposo | µs/escritura | p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [control](../../bench/results/2026-12-26-core-arm64/control.json.gz) | 33.61 | 20.52 | 10.03 | 0.14% | 928 | 3.28 |
| [control-repeat](../../bench/results/2026-12-26-core-arm64/control-repeat.json.gz) | 33.73 | 20.47 | 10.15 | 0.20% | 914 | 2.64 |
| [layout](../../bench/results/2026-12-26-core-arm64/layout.json.gz) | 27.65 | 14.45 | 10.09 | 0.18% | 873 | 2.81 |
| [layout-repeat](../../bench/results/2026-12-26-core-arm64/layout-repeat.json.gz) | 27.36 | 14.26 | 10.04 | 0.15% | 884 | 3.07 |
| [final-profile](../../bench/results/2026-12-26-core-arm64/final-profile.json.gz) | 35.21 | 22.04 | 10.02 | 0.30% | 1014 | 4.38 |
| [final](../../bench/results/2026-12-26-core-arm64/final.json.gz) | 30.24 | 16.79 | 10.29 | 0.17% | 885 | 3.37 |
| [soak](../../bench/results/2026-12-26-core-arm64/soak.json.gz) | 31.96 | 15.24 | 14.18 | 0.54% | 1260 | 4.98 |
| [final-soak](../../bench/results/2026-12-26-core-arm64/final-soak.json.gz) | 30.60 | 14.25 | 14.04 | 0.59% | 1260 | 5.11 |

El código final se compiló con el orden anterior (`final-profile`) y el nuevo (`final`). Tras 28.800 escrituras, el nuevo orden redujo la PSS del código ejecutable en 5.25 MiB. La memoria anónima subió 0.27 MiB y la PSS total del líder en reposo bajó 4.97 MiB. La CPU por escritura de los tres votantes bajó de 1.014 a 885 µs en este único par de pruebas.

La comparación prolongada incluye el orden de enlace y los cambios funcionales. Cada versión se probó durante unas 2 horas y 15 minutos. En las 119 pausas de 20 segundos, la mediana de la PSS del líder fue de **34.02 MiB** en el control y **30.80 MiB** en la versión final. Superaron los 30 MiB en 118 y 102 pausas respectivamente. El código residente del control bajó de 19.83 MiB a 14.54 MiB tras la ráfaga 77. El sistema puede recuperar páginas respaldadas por archivos, por lo que la última ventana puede subestimar el código residente durante la prueba. Cada versión completó 576.000 escrituras. La mediana del p99 de lectura por ráfaga subió de 4.98 a 5.11 ms. Las dos pruebas coincidieron en la misma máquina, por lo que conviene comparar entre sí sus resultados de CPU.

En la prueba prolongada final, la PSS anónima del líder creció 3.45 MiB y la ejecutable bajó 0.80 MiB entre las medianas de las pausas tras las ráfagas 6–8 y 117–119. El líder terminó en reposo 0.60 MiB por encima del máximo propuesto de 30 MiB para el núcleo. Sigue pendiente la meta de 20 MiB. Se excluyeron los intentos iniciales con escrituras pendientes y una prueba piloto con recuperación de páginas por el sistema. Los totales de litek8s excluyen las aplicaciones, los clientes de prueba, los registros, etcd, la pasarela y los almacenes de secretos.

## Pruebas por función

Las filas incluyen el servidor o trabajador y los monitores de litek8s presentes en la ventana. Las filas de monitores solo cuentan los procesos indicados. La CPU por debajo de la resolución de los contadores puede aparecer como cero. Las cargas son distintas y sus costes no se pueden sumar.

| Carga | Mediana MiB | CPU | Segundos |
| --- | ---: | ---: | ---: |
| [Dos inquilinos bajo presión](../../bench/results/2026-12-26-core-arm64/tenants.json.gz) | 30.73 | 0.226% | 83.9 |
| [Revisiones sanas y aplicación vecina](../../bench/results/2026-12-26-core-arm64/mixed.json.gz) | 28.55 | 0.342% | 90.6 |
| [Reversión con tráfico](../../bench/results/2026-12-26-core-arm64/mixed.json.gz) | 29.93 | 0.371% | 180.6 |
| [Job normal en reposo](../../bench/results/2026-12-26-core-arm64/gateway.json.gz) | 29.49 | 0.033% | 60.7 |
| [Job protegido en reposo](../../bench/results/2026-12-26-core-arm64/gateway.json.gz) | 32.71 | 0.066% | 60.9 |
| [Peticiones y revocación](../../bench/results/2026-12-26-core-arm64/gateway.json.gz) | 34.92 | 0.195% | 10.3 |
| [Cuatro contenedores tras volver a actualizar](../../bench/results/2026-12-26-core-arm64/switch.json.gz) | 24.14 | 0.050% | 20.0 |
| [Solo tres monitores independientes](../../bench/results/2026-12-26-core-arm64/monitors.json.gz) | 0.69 | 0.000% | 15.1 |
| [Retransmisión, servidor](../../bench/results/2026-12-26-core-arm64/relay.json.gz) | 32.86 | 0.107% | 65.6 |
| [Concentradores fijos, servidor](../../bench/results/2026-12-26-core-arm64/hub.json.gz) | 32.80 | 0.191% | 68.0 |

**Presión y despliegue.** Dos namespaces usaron volúmenes distintos con el mismo nombre de solicitud. Se denegó a cada lector el acceso a la solicitud ajena antes, durante y después de la presión. Las políticas bloquearon el tráfico entre namespaces. El Pod estable superó 168 comprobaciones HTTP sin reinicios. El Pod BestEffort fue desalojado a los 13.8 s. La presión de memoria, PID y disco desapareció a los 83.9 s. Se limitaron el grupo de control del servicio y un tmpfs dedicado, sin agotar la máquina. En otra prueba, la aplicación con intervalo predeterminado de 30 s se recuperó tras la reversión. La de 45 s indicó tráfico insuficiente. Otra aplicación sin métricas siguió respondiendo.

**Jobs de confianza.** La ruta compartida usó Agentgateway 1.8.1, proveedores sintéticos de HTTP, MCP y chat, un token ligado al intento y una NetworkPolicy permisiva. Se comprobaron la denegación de otra identidad, los límites, el cierre de la conexión del proveedor tras cancelar el cliente, el bloqueo del acceso directo al caer la pasarela, la rotación de la credencial, la revocación con una conexión abierta y la limpieza. Una [prueba del proxy fijo](../../bench/results/2026-12-26-core-arm64/restricted.json.gz) cerró la conexión revocada en 0.22 s. Esa ventana es demasiado corta para medir la CPU estable. Quedan sin demostrar los efectos externos únicos, los presupuestos externos persistentes y el aislamiento de tráfico de VM sin confianza.

**Recuperación y actualizaciones.** Tras aislar el origen, la [recuperación de sede](../../bench/results/2026-12-26-core-arm64/site.json.gz) tardó 4.42 s en confirmar una nueva escritura en el destino. Se restauraron los datos cifrados de etcd, la identidad, un Secret, dos PVC y una base SQLite fuera de línea. Se rechazaron la falta de un volumen o una política y una clave errónea. Cuatro contenedores conservaron sus monitores al actualizar, revertir y volver a actualizar. La prueba de monitores con tres versiones comprobó adopción, rotación, conexión, cambio de tamaño, logs anteriores, salida, falta de memoria, muerte y limpieza.

**WireGuard.** Cuatro nodos intercambiaron tráfico HTTP bidireccional. El paso al concentrador suplente tardó 22.5 s, incluidas las nuevas sondas. Sin concentradores disponibles, los extremos retiraron el prefijo pese a existir un enlace directo. Al retirar las etiquetas se recuperó la ruta directa. Se midió PSS en cada transición y CPU entre las muestras. La interrupción más larga fue de 23.5 s con retransmisores y de 27.4 s con concentradores, incluida la retirada intencionada.

## Compatibilidad y apagado

En macOS ARM64 se superaron 1.634 pruebas Rust de la batería predeterminada, con cinco pruebas ya omitidas anteriormente. Una ejecución aparte aceptó las 32 CRD de Kyverno y Prometheus. En Linux ARM64 se superaron 101 pruebas específicas, incluidas las de CRD y las 11 de alta disponibilidad. Una prueba de regresión mantuvo una conexión TLS abierta durante el apagado. El miembro detenido antes conservaba esa conexión y podía seguir recibiendo solicitudes de Raft. Ahora el proceso de escucha controla sus sesiones. Otras tres pruebas con caída del líder y particiones de red superaron la comprobación de linealizabilidad en Linux.

**Se superaron 132 de 133 casos predeterminados.** La instalación de kube-prometheus-stack 96.11.0 en `helm_kps` quedó lista. Durante la desinstalación de Helm 4.3.0, el operador se detuvo cuando Alertmanager y Prometheus aún tenían su finalizador `monitoring.coreos.com/status-cleanup`. Venció el plazo de Helm. En otra máquina limpia se eliminaron primero los dos recursos de la versión con el siguiente comando. El operador retiró los dos finalizadores y después se completaron `helm uninstall kps --wait` y la eliminación del espacio de nombres. El caso original sigue registrado como fallo.

```sh
kubectl -n compat-helm-kps delete alertmanagers.monitoring.coreos.com,prometheuses.monitoring.coreos.com -l release=kps --wait --timeout=90s
```

## Compilación y reproducción

Se usaron Rust 1.100.1, LLVM 23.1.5, Linux musl nativo y el perfil ARM64 existente del servidor. LLVM avisó de cambios en el flujo de control de algunas funciones. El [procedimiento de enlace](../../bench/PGO.md#function-ordering) conserva los pesos del compilador. Usa 291 nombres adicionales de funciones de una carga instrumentada independiente. Los cambios de perfil o plataforma exigen mediciones propias. Los [resultados anteriores en Fedora](spec16-amd64.md) corresponden al historial y al índice de Raft.

Sigue las [instrucciones de preparación](spec16-qualification.md#repetir-una-prueba). Usa un directorio de trabajo absoluto y un archivo de salida nuevos cada vez. Para `switch`, indica el control en `PREVIOUS_PAIR`. Para `monitors`, usa la versión ARM64 original como `PREVIOUS_PAIR` y el control como `INTERMEDIATE_PAIR`. Ejecuta `compat/run.sh` por separado con el kubeconfig desechable de una máquina de cuatro vCPU y 12 GiB. Los [resultados de compatibilidad](../../bench/results/2026-12-26-core-arm64/compatibility.json) cubren L0–L4, un cliente 0.2.28 y pruebas de recuperación. El servidor usa el tamaño declarado por el esquema para estimar comparaciones CEL y conserva el límite de coste. Esto corrige el rechazo de una regla de PrometheusAgent.

```sh
export LITEK8S_RELEASE=1 CARGO_PROFILE_RELEASE_STRIP=symbols
dev/cargo build --release --locked --bin litek8s
SPEC16_BURSTS=120 bench/spec16-native.sh paced "$PAIR" "$OUT.json.gz"
python3 bench/spec16-core.py paced "$OUT.json.gz" --bursts 120
bench/spec16-native.sh "$GROUP" "$PAIR" "$NEW_OUT.json"
python3 bench/spec16-core.py "$GROUP" "$NEW_OUT.json"
python3 bench/spec16-core.py suite bench/results/2026-12-26-core-arm64
```

Usa seis ráfagas para las comparaciones cortas. Los demás grupos son `tenants`, `mixed`, `site`, `monitors`, `switch`, `gateway`, `restricted`, `relay` y `hub`. Para desactivar el orden basado en la carga, vuelve a compilar con `LITEK8S_PGO_ORDER=profile`. Para revertir la topología retira las etiquetas de los extremos antes que las de los concentradores. Espera a que terminen los Jobs con ruta antes de retirar la autorización y reiniciar el único servidor sin configuración de pasarela.
