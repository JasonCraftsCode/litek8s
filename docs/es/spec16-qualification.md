# Validación de la especificación 16 · 26 de diciembre de 2026

Se usó una versión de desarrollo basada en `c743f3fe`. Las pruebas cubren parte de la [hoja de ruta de la especificación 16](specs/16-production-and-agents.md). Cada resultado solo se aplica a la configuración indicada.

## Pruebas de ejecución y versiones

| Grupo | Implementado o probado | Validación pendiente |
| --- | --- | --- |
| 16a–c | Saturación de tres votantes, escrituras repetidas, dos inquilinos con volúmenes y lectores propios, desalojo por presión y recuperación | Saturación sostenida, agotamiento global de recursos y clústeres mayores |
| 16d–f | [Compatibilidad](release-compatibility.md), transferencia de liderazgo, versiones mixtas en Raft, reutilización inmediata de puertos, reinicio y recuperación tras aislar el origen de etcd cifrado, identidad, Secret, dos volúmenes y SQLite fuera de línea | Instantáneas entre proveedores, bases activas con varios escritores y más versiones |
| 16g–j | Monitores independientes con tres versiones del servidor, acceso a imágenes en caché, Job OCI de confianza con Agentgateway compartido, HTTP, MCP, chat, rotación de clave, cancelación, pérdida de la pasarela y revocación | Monitores externos, presupuestos duraderos y efectos tras perder una respuesta del proveedor, red de VM sin confianza |
| 16k–l | Preparación OCI verificada, publicación autenticada y descarga TLS en un trabajador sin caché, restauración de instantánea de OpenBao, acceso mediante Kubernetes, rotación y revocación | Sustitución de proveedores y custodia independiente |
| 16m | [Comprobaciones de despliegue](rollout-policy.md) para dos aplicaciones cada 30 y 45 segundos junto a otra sin métricas. Recuperación verificada y fallo de verificación sin tráfico. | Pruebas más largas y métricas de pasarelas externas |
| 16n–o | Conmutación entre retransmisores y concentradores fijos de WireGuard con cuatro nodos y retirada de prefijos. Actualización de origen privado con DNS, HTTP y flujo continuo conservando el estado de otro controlador. | Prefijos separados por sede, túneles públicos, DNS y controladores reales en la nube |
| 16p, 16r | Push sintético autenticado, compilación y revisión firmadas, reversión local en Git, copias por digest en ambos sentidos y traslado de datos sin conexión | Integración con un servidor Git real, firmas multiplataforma y conmutación de tráfico real |
| 16q, 16t | Cambio de gestor con firma en una sede, rechazo de órdenes atrasadas, recuperación de acciones, paso de independiente a A, B, A e independiente, bloqueo del vaciado, desalojo y reemplazo sano. Actualización de kernel por separado. | Aprovisionamiento del sistema en sedes desconectadas y coordinación entre varios almacenes de gestión |
| 16s | [Pruebas en Windows WSL 2 y FreeBSD](platforms.md) sobre Fedora | Quedan por validar los workers nativos de ambos sistemas |
| 16u | Vista previa privada, reproducción del fallo, correo simulado y ajustes locales firmados por el responsable con control de vigencia y cambios | Revisión protegida y entrega en producción |

En las [pruebas del núcleo en ARM64](spec16-core.md), la mediana de la PSS del líder final fue de 30.80 MiB en 119 pausas, por encima del máximo propuesto de 30 MiB. La CPU por escritura no varió al redondear al microsegundo. Se superaron 132 de los 133 casos predeterminados de compatibilidad. La [desinstalación de Prometheus](spec16-core.md#compatibilidad-y-apagado) requirió un orden de eliminación específico. Las mediciones de Fedora corresponden a los cambios anteriores del historial y el índice de Raft.

### Pruebas nativas

En [Fedora x86_64](spec16-amd64.md) pasaron los 15 ensayos de referencia, las 10 pruebas de alta disponibilidad y las 19 de despliegue. Los dos ejecutables de servidor se compilaron con las mismas entradas y perfiles nativos distintos. Tras tres ráfagas, la PSS mediana del líder en reposo fue de 42,36 MiB en x86_64 y 35,32 MiB en ARM64. Ambos superaron el límite propuesto de 30 MiB. La CPU de ambos quedó por debajo del 1 % de un núcleo. Las pruebas de doce ráfagas y cambio de gestor con firma se ejecutaron solo en ARM64.

Las [mediciones ARM64](spec16-arm64.md) separan los procesos incluidos de aplicaciones, clientes, registro, OpenBao, etcd y Agentgateway. El cambio de ejecución es opcional. Las herramientas de flota, entrega y autorización funcionan bajo demanda fuera de litek8s. Las 1623 pruebas Rust superadas incluyen alta disponibilidad y los dos esquemas anteriores de políticas. La batería predeterminada omite cinco pruebas de desarrollo ya existentes. Pasaron 108 pruebas Python de rendimiento y ejemplos. Los resultados históricos siguientes corresponden a sus compilaciones originales.

Las comparaciones posteriores de memoria en [ARM64](spec16-arm64.md#memoria-retenida-en-el-plano-de-control) y [Fedora x86_64](spec16-amd64.md#memoria-retenida-en-el-plano-de-control) evaluaron cambios en el historial de watch y el índice de Raft. En ARM64 pasaron 1626 pruebas de la batería predeterminada de Rust, incluidas las tres nuevas de regresión. Cada arquitectura reutilizó su perfil PGO existente. Los registros de publicación anteriores siguen correspondiendo a las compilaciones previas.

#### Repetir una prueba

Usa [spec16-native.sh](../../bench/spec16-native.sh) en Apple silicon con HVF o en Linux x86_64 con KVM. El ejecutor comprueba la arquitectura del servidor y del monitor antes de arrancar las máquinas y rechaza la emulación. Cada grupo requiere un `BENCH_WORK` absoluto nuevo, una salida sin usar y la ruta absoluta al directorio con ambos binarios. El script crea y elimina máquinas Ubuntu desechables de la arquitectura del host. El grupo `site` destruye la máquina de origen tras verificar el conjunto transferido. No se admiten hosts externos.

```sh
export PGO_FIXTURE=/ruta/absoluta/fixture
export BENCH_WORK=/ruta/absoluta/nueva
```

En x86_64, [spec16-fixture.py](../../bench/spec16-fixture.py) prepara un directorio nuevo con kubectl, los paquetes de crun y libyajl, y la imagen BusyBox de Linux amd64. La opción `--services` incluye los cuatro servicios externos y etcdctl. Los archivos se verifican antes de usarlos. La imagen de Ubuntu debe corresponder al SHA-256 fijado en el ejecutor. Usa `SPEC16_IMAGE_CACHE` para indicar el directorio que contiene esa imagen.

```sh
python3 bench/spec16-fixture.py amd64 "$PGO_FIXTURE" --services
bench/spec16-native.sh traffic /ruta/absoluta/binarios /ruta/absoluta/traffic.json
```

Para el resumen en x86_64 usa `python3 bench/spec16-report.py DIRECTORIO --target x86_64-unknown-linux-musl`. El analizador comprueba el registro de la compilación y el digest de la imagen para esa arquitectura. El objetivo predeterminado es ARM64.

En ARM64, el directorio contiene `kubectl`, `runtime-debs.tar.gz` y `resource-images.tar.gz` con los hashes que comprueba [pgo-run.sh](../../bench/pgo-run.sh). Las imágenes incluyen el manifiesto fijado de BusyBox para ARM64. El paquete de ejecución contiene crun 1.14.1 y libyajl.

Añade `registry` para `pull`, `agentgateway` para `gateway`, `bao` y `registry` para `services`, o `etcd` y `etcdctl` para `site`. La prueba de retransmisión instala wireguard-tools en los huéspedes. `switch` requiere además `PREVIOUS_PAIR`. Los otros grupos son `churn`, `paced`, `pressure`, `grants`, `ingress` y `move`. Los grupos `churn` y `paced` generan archivos gzip. Repite ambos con los pares anterior y candidato. Usa valores distintos de `BENCH_LAN_PORT` y `PGO_PORT` y un directorio nuevo en cada prueba simultánea. Reserva los cuatro puertos SSH siguientes a la base `PGO_PORT`.

Para ampliar la prueba usa `SPEC16_BURSTS=12 bench/spec16-native.sh paced /ruta/absoluta/binarios /ruta/absoluta/larga.json.gz`. Verifica los resultados con `python3 bench/spec16-churn.py --paced --bursts 12 /ruta/absoluta/larga.json.gz`. Cada ráfaga envía 4.800 escrituras en 30 segundos. Se miden 20 segundos de reposo entre ráfagas y 90 segundos al final. Usa 144 ráfagas para obtener al menos dos horas de muestreo. Guarda estos archivos aparte del informe habitual de tres ráfagas. La verificación exige el número de ráfagas indicado y rechaza reinicios de los contadores durante la limpieza.

Con más de tres ráfagas el modo `sample-process` usa los tiempos de usuario y sistema de `/proc/PID/stat` y los contadores del grupo de monitores. Comprueba el binario, PID y momento de inicio del servidor y exige que sea el único miembro del grupo al tomar la muestra. Si aparece un proceso transitorio, espera hasta diez intervalos de 10 ms. El tiempo de CPU de los hijos queda excluido. Los ensayos de tres ráfagas usan la CPU del grupo del servicio. Mantén separados los resultados. Para incluir una ejecución completa de doce ráfagas en el resumen, guarda el archivo como `paced-extended.json.gz`. Las filas de diagnóstico sin terminar quedan en el directorio de trabajo y no sirven para la calificación.

#### Adaptadores y autorizaciones externas

Después de planificar y registrar la operación, [executor.py](../../examples/fleet/executor.py) recibe el directorio del gestor, el ID de máquina, el ID de operación, la generación y `--adapter /ruta/absoluta`. El adaptador de confianza recibe JSON por la entrada estándar con `state` y `action`. Debe comprobar los permisos actuales del host y del clúster, impedir acciones duplicadas con `state.intent` y abstenerse de escribir durante `Inspect`. Devuelve el mismo `intent` y un `result` de `Observed` con un `event` verificado, o `Unknown` para seguir esperando. Solo una inspección con `NotApplied`, `fenced: true`, `online: true` y `confirmedAt` reciente permite reintentar. Un tiempo de espera agotado no prueba la ausencia de efectos. El ejemplo pierde a propósito la respuesta del alta y consulta el registro real. El diario requiere un directorio de gestión de confianza por máquina.

Cuando varios clientes usan el mismo diario, consulta `--status` antes de cada acción y pasa el valor de `revision` con `--expect`. El ejecutor comprueba la revisión bajo bloqueo antes de contactar con el adaptador. Si cambió, vuelve a leer la fase y comprueba la operación pendiente. Cada envío incrementa `dispatch`, incluso si el reloj no avanza durante un reintento. Este control presupone un único diario de confianza y autorizaciones de acceso independientes. No permite coordinar copias desconectadas.

```sh
python3 examples/fleet/executor.py "$private_directory" host-7 move-7 43 --status
python3 examples/fleet/executor.py "$private_directory" host-7 move-7 43 \
  --expect "$reviewed_revision" --adapter /absolute/path/to/host-adapter
```

#### Cambio de gestor en una sede

[handoff.py](../../examples/fleet/handoff.py) mantiene un diario autorizado por máquina en la sede. Dos gestores pueden tener claves y archivos de órdenes separados. Solo el operador de la sede puede crear el plan, asignar un responsable o cambiarlo. Usa un directorio privado, un archivo de firmantes de OpenSSH `managers` con una identidad y clave distintas por gestor, y un adaptador que controle el operador. Nunca des a los gestores acceso de escritura a esos archivos. El transporte y los permisos del operador son externos al ejemplo.

Tras crear el plan, consulta `--status` como se indicó antes y usa su revisión en `--expect`. La sede genera una solicitud para una sola fase. El gestor responsable la revisa y firma en su propio equipo. Devuelve los dos archivos por el canal de gestión autenticado. Solo la sede ejecuta `deliver`.

```sh
python3 examples/fleet/handoff.py "$private_directory" host-7 move-7 43 assign \
  fleet-a north primary --expect "$reviewed_revision"
python3 examples/fleet/handoff.py "$private_directory" host-7 move-7 43 request > command.json

ssh-keygen -Y sign -f "$manager_key" -n litek8s-fleet command.json

python3 examples/fleet/handoff.py "$private_directory" host-7 move-7 43 deliver \
  command.json command.json.sig --adapter "$host_adapter"
```

La orden caduca en 120 segundos y se vincula a la flota, sede, máquina, operación, generación, fase, propietario y revisión. Para cambiar de gestor, vuelve a consultar la revisión y ejecuta `assign` con la nueva identidad. Cada asignación incrementa la época de autoridad, aunque se vuelva al primer gestor. Si falta la confirmación de una acción, el siguiente gestor solo puede inspeccionarla. Cambiar de gestor no actualiza un inventario obsoleto. El grupo `handoff` repite `move` con dos claves y pierde la respuesta de cada alta. Este modelo requiere que la sede conserve el diario y controle el acceso al adaptador. No permite que dos copias aisladas autoricen cambios por su cuenta.

#### Otras autorizaciones

[reviewed.py](../../examples/platform/tools/reviewed.py) prepara una propuesta Git. El operador controla el directorio de políticas, el Deployment vigente, la clave del webhook y listas OpenSSH independientes de firmantes de compilación y revisión. Mantén estos datos fuera del repositorio propuesto. Se comprueban el HMAC SHA-256 de los bytes del push, el repositorio, la rama, el commit, el UID del namespace, la versión de política y la vigencia de la aprobación. La [prueba](../../examples/platform/tools/test_promote.py) construye las entradas exactas, incluidas las firmas separadas `litek8s-build` y `litek8s-release`.

[layout.py](../../examples/maintenance/layout.py) recibe un directorio privado, un caso y una ruta nueva para la propuesta. Muestra el diseño antes de solicitar la firma. El responsable firma el archivo exacto con el espacio de nombres OpenSSH `litek8s-layout`. Usa `--signature` para aplicarlo con `policy.json`, la lista `owners` y `settings.json` del operador. La actualización bloqueada guarda el recibo e incrementa la generación. El [ejemplo sintético](../../examples/maintenance/test_layout.py) prueba la caducidad, los cambios y la reutilización. No concede permisos de despliegue ni de correo.

### Pruebas con servicios y trabajadores activos

Ejecuta cada prueba en máquinas Linux ARM64 desechables con la [configuración de host pequeño](../../CONTRIBUTING.md#small-host-fixture). Los [resultados nativos](../../bench/results/2026-12-26-native-pgo/README.md) corresponden al mismo código fuente para ambos perfiles del servidor. Las credenciales, servicios, Pods y datos solo se usan en las máquinas de prueba.

- **Pasarela compartida.** [shared-gateway.py](../../bench/node/shared-gateway.py) inicia un Job OCI de confianza y Agentgateway 1.8.1. El token proyectado debe coincidir con la audiencia, la ServiceAccount y el UID del Pod. El Job accede a una API de inventario sintética, un modelo de chat y una herramienta MCP autorizada. Fallan otra identidad y una herramienta desactivada. NetworkPolicy bloquea el acceso directo y después deniega nuevas conexiones a la pasarela mientras siguen activos el mismo Pod y el servidor. Se prueba la revocación de red. Faltan pruebas independientes del intento firmado, la facturación y las sesiones abiertas.
- **Secretos.** [platform-services.py](../../bench/node/platform-services.py) crea un almacén privado OpenBao 2.7.4, toma una instantánea, escribe otro valor, restaura y verifica el valor original. Tras reiniciar exige dos partes de la clave y comprueba el acceso mediante Kubernetes, la lectura sin escritura, la rotación, la revocación y la eliminación de la ServiceAccount. Un único proceso de prueba guarda todas las partes.
- **Registro.** Distribution 3.1.5 exige autenticación con bcrypt en ambos registros locales. Fallan el acceso anónimo y una contraseña incorrecta. Dos imágenes ARM64 distintas se transfieren en sentidos opuestos mediante distribuciones OCI verificadas. La prueba comprueba el manifiesto y los blobs, reinicia el primer registro con credenciales nuevas y verifica ambos manifiestos. El [trabajador nuevo](../../bench/node/cold-pull.py) empieza con una CA privada y una caché del runtime vacía. La petición anónima falla. Un Pod con un Secret de descarga arranca por TLS y el trabajador guarda el digest publicado.
- **Traslado del trabajador.** Ejecuta el grupo `move` para incluir un cuarto huésped de reemplazo. [spec16-worker-move.py](../../bench/spec16-worker-move.py) separa las credenciales de evaluación y de gestión del host. Un presupuesto de interrupción bloquea el primer vaciado. Tras retirarlo, el gestor confirma el aviso de capacidad, bloquea la programación, desaloja mediante la API y espera un Pod nuevo en estado Ready. En cada baja aísla el estado antiguo, consulta ambos clústeres y verifica el rechazo HTTP 403 de las credenciales anteriores. El trabajador termina independiente. La prueba recuperó tres altas con respuestas perdidas y rechazó 15 órdenes retrasadas con una revisión del diario obsoleta. La prueba de reinicio también cubre el desalojo durante el mantenimiento.
- **Mantenimiento independiente.** Una [prueba del host](../../bench/spec16-standalone-update.py) actualizó el núcleo de Ubuntu 24.04 ARM64 de `6.8.0-147-generic` a `6.8.0-163-generic` sin clúster, kubeconfig ni proceso de litek8s activo. Usó el índice firmado de Ubuntu y descargó los paquetes antes de instalarlos. El [registro](../../bench/results/2026-12-26-native-pgo/arm64/standalone.json) muestra 12,1 s de instalación y 17,8 s de reinicio y verificación. Se conservó el ID de la máquina, cambió el ID de arranque y el núcleo instalado coincidió con el activo. Al repetir el resultado quedó un solo evento en el diario. Usa una máquina nueva `os16` con el núcleo original y los índices de apt actualizados. Ejecuta `python3 bench/spec16-standalone-update.py --disposable-vm OUTPUT` solo durante una ventana de prueba autorizada. Instala la versión fijada y reinicia la máquina. El paquete debe seguir disponible en la caché del huésped o en el repositorio. Esta prueba cubre una actualización del núcleo dentro de una misma versión del SO.

### Recuperación

**Almacenamiento externo.** La [prueba cifrada con etcd](../../bench/results/2026-12-26-native-pgo/arm64/etcd.txt) usó etcd 3.6.5 con TLS mutuo y el servidor de desarrollo nativo en macOS ARM64. Pasaron las cuatro series de 200 escrituras con observación, la restauración desde una instantánea con claves separadas, el rechazo de claves ausentes o incorrectas, la verificación de 79 objetos importados, las tres pruebas de reescritura y el cambio de escritor entre dos servidores.

En otra máquina Linux ARM64, la [prueba CSI](../../bench/results/2026-12-26-native-pgo/arm64/csi.txt) restauró un volumen desde una instantánea del controlador hostpath tras borrar el volumen original. Verificó el contenido de 8 KiB, la protección durante una restauración pendiente, el reinicio del controlador y las políticas Retain y Delete. La [medición](../../bench/results/2026-12-26-native-pgo/arm64/csi.jsonl) registró 21,81 MiB de PSS al principio y 32,93 MiB al final, con el controlador del volumen aún instalado y cinco monitores propios. El servidor consumió 2,65 s de CPU en 193,46 s. Se excluyen los procesos externos. La prueba cubre un solo host. La [prueba en dos hosts](spec16-arm64.md) cubre una exportación lógica de etcd con un volumen local. Falta verificar la recuperación entre proveedores.

Ejecuta `bench/release-compatibility/run.sh` en una copia que contenga el commit fijado. Comprueba que `dev/cargo test --locked --test ha -- --nocapture` no muestre pánicos de tareas ni errores. Al apagarse, el servidor bloquea las propuestas, detiene Raft y espera a que termine la tarea del líder antes de cerrar el runtime. Cancelar una transferencia simultánea no vuelve a habilitar las propuestas. El supervisor acepta una parada normal de Raft solo cuando se ha solicitado el apagado. La transferencia espera hasta dos segundos la confirmación de todos los seguidores antes de detener los latidos. Vuelve a comprobar el mandato, el liderazgo, la posición del registro y la replicación. Con un votante detenido, la prueba negativa exige que se rechace la transferencia y que la siguiente escritura con quórum tenga éxito. La tarea que renueva el arrendamiento de cada servidor también se cancela y se espera su finalización. Una escritura de Raft pendiente podía devolver el control después de que Tokio hubiera cerrado sus temporizadores. La prueba de compatibilidad detecta estos pánicos incluso si todas las aserciones pasan.

La prueba sin conexión usa una base de datos SQLite archivada por separado. Verifica siete escrituras confirmadas y los mismos UID en cada miembro restaurado. Se pueden realizar nuevas escrituras. Otra [prueba de volumen](../../bench/node/volume-recovery.py) desechable escribe contenido aleatorio desde un Pod de BusyBox en un PVC local, lo sirve por HTTP, sustituye el servidor, comprueba el contenedor y el monitor originales y detiene el escritor. Aparta los datos y el WAL originales, restaura el conjunto de recuperación y exige que un Pod nuevo con el mismo PVC sirva los mismos bytes. El origen queda aislado dentro de la máquina virtual. Esto comprueba la restauración en un solo host.

**Resultados.** En ARM64 pasaron 1621 pruebas de la suite predeterminada. Cinco ya estaban marcadas para ignorarse. Se conectó el cliente 0.2.28, se actualizaron y revirtieron los datos WAL y un votante antiguo se puso al día tras su sustitución mientras los otros dos aceptaban escrituras. Diez ensayos consecutivos de recuperación en ARM64 pasaron tras corregir la espera de los seguidores. La restauración final de ARM64 también recuperó los siete registros en ambos modos. Los ensayos completos con WAL y con tres votantes consumieron 0,31 y 1,10 segundos de CPU de litek8s respectivamente. En ensayos anteriores de x86_64 fueron 0,92 y 2,97 segundos. Incluyen arranque, verificación, casos negativos y cierre de compilaciones de depuración. Se excluyen el entorno Python y su aplicación.

En cuatro transferencias planificadas registradas por arquitectura no se perdió ninguna escritura confirmada. En ARM64 falló una solicitud y el intervalo máximo entre escrituras fue de 1,54 s. En la serie archivada de Fedora, anterior a los últimos cambios de apagado y reintentos, fallaron dos solicitudes y el intervalo máximo fue de 1,185 s. Ante una solicitud fallida, verifica el resultado antes de reintentar.

**Coste de una partición.** El receptor de métricas de Raft podía entregar la misma actualización en cada reintento. Cuando falla la verificación de quórum de una lectura o falta un líder para una escritura, se espera un cambio de líder, la parada o un plazo de 200 ms. En ARM64, dos cortes de red de cuatro segundos generaron 67 642 y 80 671 líneas con `timeout while confirming leadership` entre las marcas de partición y recuperación. Tras el cambio, cinco cortes en tres ejecuciones generaron 68, 39, 85, 53 y 85 líneas. Pasaron las pruebas de linealizabilidad. Los recuentos miden comprobaciones fallidas registradas durante la partición. No miden errores totales del cliente ni tiempo de CPU. Para repetir la prueba, ejecuta `dev/cargo test --locked --test ha linearizable_under_leader_kills_and_partitions -- --nocapture` y cuenta solo los intervalos completos de partición.

**Repetición en Fedora 45.** Pasaron las pruebas de regresión de apagado y reintentos. En dos particiones, los recuentos bajaron de 286 y 403 a 41 y 59. En la primera ejecución tras el cambio pasaron 9 de 10 pruebas de HA. El servidor reiniciado no pudo volver a enlazar su puerto de bucle local en 20 s. Tras el cierre había 1095 sockets en TIME_WAIT en ese puerto. Al repetir sin cambios pasaron las 10 pruebas, incluida la de linealizabilidad. La transferencia registró una solicitud fallida, ninguna escritura confirmada perdida y un intervalo máximo de 1,175 s. Queda por aislar el fallo intermitente del puerto.

### Reinicio de un nodo de trabajo

Usa un [entorno nuevo de tres nodos con los componentes incluidos](../../bench/spec12-cluster.sh), un servidor y dos agentes. Ejecuta la [prueba de mantenimiento](../../bench/spec16-worker-reboot.sh) una vez antes de eliminar el entorno. Define `LITEK8S_LOCAL` con la ruta a la CLI del repositorio y `REBOOT_IMAGE` con una imagen de BusyBox fijada por digest y disponible para ambos agentes. La prueba comprueba el entorno y el UID del clúster, crea alias del binario y la unidad de systemd con sus nombres habituales de instalación y proporciona los metadatos de gestión que suele escribir `cluster apply`. Solo reinicia la máquina virtual local de QEMU `lk2`.

Con una sola réplica en el nodo de destino, el comando de actualización se detuvo primero por falta de capacidad apta. Cuando otro nodo pasó a ser apto, la API de desalojo devolvió HTTP 429 para proteger la última réplica. Se rechazó una secuencia concurrente. Al aumentar a dos réplicas, el mismo plan pudo vaciar el nodo. Ambos reemplazos estaban listos en el otro nodo. El gestor del host solicitó un reinicio. El Node original volvió con otro identificador de arranque y la CLI restableció la planificación. Al repetir el comando ya completado se obtuvo el mismo registro. La prueba mantiene las versiones del sistema operativo y de litek8s.

En la repetición con el perfil combinado experimental para ARM64 pasaron las cuatro comprobaciones durante la espera del reinicio. Cada una comprobó que ambos Pods de reemplazo estuvieran listos y realizó una lectura HTTP dentro de uno de ellos. Se rechazó una secuencia anterior tras completar el plan. Ejecuta el [muestreador](../../bench/node/spec16-sample.py) como root en cada nodo de prueba cinco segundos antes de iniciar el ensayo. Vuelve a iniciarlo en el nodo reiniciado tras la prueba y espera 16 segundos antes de eliminar el entorno. Para precargar imágenes, usa el mismo [parche](../../bench/results/2026-12-26-spec16/isolation.patch) que en la prueba de aislamiento. Las muestras excluyen la CLI del operador, el tiempo sin conexión y los primeros segundos tras el arranque.

| Máquina virtual ARM64 | Muestras cada segundo | PSS combinado máximo (MiB) | Segundos de CPU observados |
| --- | ---: | ---: | ---: |
| Servidor | 46 | 35,50 | 0,18 |
| Nodo desalojado antes del reinicio | 17 | 22,71 | 0,04 |
| Nodo que recibe las réplicas | 48 | 23,51 | 0,10 |
| Nodo reincorporado | 18 | 19,45 | 0,02 |

### Mediciones de recursos

Solo se cuentan procesos de litek8s. La PSS es la memoria residente proporcional. El servidor incluye el worker integrado. Cada monitor crun residente se cuenta una vez. Se excluyen las cargas, crun, Agentgateway, registros, proveedores de secretos, Python, kubectl, el SO invitado y el host de la VM. La mediana de PSS se calcula sobre sumas simultáneas. La CPU se calcula a partir de los ticks de los procesos y el tiempo monotónico transcurrido, en porcentaje de un núcleo. Un cero indica que no se observó ningún tick. Se trata de pruebas individuales cortas con ticks de 10 ms. Las diferencias de pocos ticks no son concluyentes.

| Prueba | Ventana | Servidor MiB | Monitores MiB | Total MiB | CPU |
| --- | --- | ---: | ---: | ---: | ---: |
| ARM64 control | Vacío, 15 s | 19,76 | 0 | 19,76 | 0,00 % |
| ARM64 candidata | Vacío, 15 s | 21,37 | 0 | 21,37 | 0,00 % |
| ARM64 control | Un Pod inactivo, 15 s | 20,63 | 0,56 | 21,20 | 0,07 % |
| ARM64 candidata | Un Pod inactivo, 15 s | 23,08 | 0,57 | 23,65 | 0,00 % |
| ARM64 control | 120 solicitudes, 24 s | 21,12 | 0,31 | 21,43 | 0,08 % |
| ARM64 candidata | 120 solicitudes, 24 s | 23,97 | 0,31 | 24,28 | 0,17 % |
| ARM64 candidata | Dos Pods antes de observar, 15 s | 24,18 | 0,62 | 24,80 | 0,13 % |
| ARM64 candidata | Observación, 49 s | 28,84 | 0,62 | 29,46 | 0,06 % |
| ARM64 candidata | Finalizada, 15 s | 28,91 | 0,62 | 29,53 | 0,07 % |
| x86_64 con observación | Dos Pods antes de observar, 15 s | 41,11 | 0,78 | 41,89 | 0,13 % |
| x86_64 con observación | Observación, 49 s | 42,21 | 0,78 | 43,00 | 0,16 % |
| x86_64 con observación | Finalizada, 15 s | 42,23 | 0,78 | 43,01 | 0,13 % |

**Resultado principal.** Con un Pod inactivo en ARM64 el aumento de 2512 KiB correspondió a 2536 KiB más de PSS respaldada por archivos y 24 KiB menos de PSS anónima. Durante la primera ventana de observación, la mediana combinada aumentó en 4772 KiB, de los cuales 4536 KiB correspondían a archivos. La PSS siguió elevada durante los siguientes 15 segundos aunque el estado final de las políticas permaneció estable. Esto no demuestra una reserva permanente ni una fuga. El servidor supera el objetivo de 20 MiB. El servidor x86_64 supera el límite propuesto de 30 MiB incluso antes de la observación. Conviene volver a perfilar los binarios finales y repetir en cada arquitectura antes de establecer un presupuesto para la versión.

**Despliegues.** Dos Deployments llamados `web` en estado Ready sirvieron contadores sintéticos. La comprobación predeterminada de 30 segundos detectó 60 fallos en 300 solicitudes. La de 45 segundos, configurada por separado, pasó con cero fallos en 440 solicitudes en ARM64 y 450 en x86_64. Solo se necesitaron dos lecturas por Pod. La medición incluye la creación de políticas, el trabajo del controlador y las escrituras de estado.

**Flota.** Tras el despliegue en ARM64, 200 consultas consecutivas autenticadas tardaron 169 ms. Se aceptaron las 100 solicitudes vigentes y se rechazaron las 100 obsoletas. El servidor y los monitores consumieron cuatro ticks de CPU (40 ms) durante esa ráfaga y alcanzaron 29,88 MiB en conjunto. No se modificó la pertenencia al clúster.

**Jobs de confianza.** En máquinas virtuales ARM64 separadas se muestrearon el servidor y el monitor temporal cada 10 ms desde el arranque del servidor hasta la limpieza. El máximo observado fue de 33,57 MiB sin ruta y 35,04 MiB con protección y proyección de token. Ambos consumieron 0,24 segundos de CPU del servidor. No se observaron ticks del monitor. Los clientes temporales de litek8s consumieron 0,71 y 0,70 segundos de CPU respectivamente, medidos por separado. Su PSS y cualquier actividad del monitor entre muestras quedan fuera de esos máximos. No hubo llamadas a proveedores. En la prueba de volumen, desde la restauración hasta la primera lectura HTTP correcta transcurrieron 0,44 s.

**Alcance.** En ARM64 se usaron máquinas virtuales Linux en Apple silicon con una vCPU, 512 MiB y dos discos de 8 GiB. La compilación reprodujo los hashes de control del 16 de diciembre con la cadena musl fijada y el perfil PGO existente. La candidata local incluía los cambios del runtime anteriores a las últimas correcciones de apagado, transferencia y reintentos de HA. En Fedora se usó otra compilación x86_64 con observación anterior a los cambios de flota, agentes y rutas y el digest de BusyBox para esa plataforma. Compara solo las fases equivalentes dentro de una compilación o las dos pruebas de base en ARM64. Las herramientas de operador sin conexión no añaden procesos residentes de litek8s. Quedan por medir el coste por solicitud de las rutas y la carga sostenida de flota. Las pruebas nativas posteriores incluyen las correcciones de HA y el consumo conjunto de seis nodos.

Para volver a calcular el [resumen](../../bench/results/2026-12-26-spec16/summary.json) a partir de las [muestras guardadas](../../bench/results/2026-12-26-spec16/samples.json.gz), usa [summarize.py](../../bench/results/2026-12-26-spec16/summarize.py).

Usa el [entorno pequeño](../../CONTRIBUTING.md#small-host-fixture) y el [ejecutor de pruebas](../../bench/resource-trial.py) con un binario verificado, su monitor en el mismo directorio, `BENCH_EXPECTED_SHIM_SHA256` y las imágenes precargadas. Crea una máquina virtual desechable por comando. El directorio de la versión anterior contiene los dos ejecutables verificados por separado. Las comparaciones de desarrollo usan el [entorno de comparación local](../../bench/results/2026-12-26-spec16/harness.patch) con las mismas comprobaciones de integridad. No certifican una versión.

```sh
BENCH_RESOURCE_TRIAL=1 BENCH_ROLLOUT_HEALTH=1 BENCH_FLEET_PREVIEW=1 bench/run.sh kube-crun
BENCH_RESOURCE_TRIAL=1 BENCH_VOLUME_RECOVERY=1 BENCH_UPGRADE_FROM="$previous" \
  BENCH_PREVIOUS_BINARY_SHA256="$old_sha" BENCH_PREVIOUS_SHIM_SHA256="$old_shim_sha" bench/run.sh kube-crun
```

### Optimización guiada por perfiles en ARM64

El código final se compiló en este Mac para Linux ARM64 musl con Rust 1.100.1, LLVM 23.1.5 y Zig 0.15.2 para las dependencias en C. Esta comparación es independiente de las compilaciones nativas en Alpine anteriores. El perfil del repositorio procede de compilaciones nativas de Linux. Al cambiar de entorno puede variar la coincidencia de símbolos. No extrapoles el ahorro de la compilación cruzada a una versión nativa.

Los dos perfiles nuevos usaron solo el proceso instrumentado del servidor. Una máquina virtual ejecutó la carga de un nodo y otra las dos aplicaciones y 200 consultas de flota. Solo la segunda carga registró contadores de la función que determina el resultado del despliegue. Tras normalizar los recuentos, el perfil nuevo pondera las dos cargas en proporción de 3 a 1. La mezcla asigna pesos de 6, 3 y 1 al perfil anterior de varios roles, la carga de un nodo y la observación del despliegue. Son valores experimentales. Al regenerar los [perfiles](../../bench/results/2026-12-26-spec16/profiles.py) coincidieron ambos hashes. El compilador informó de 2239 discrepancias de hash de flujo de control en cada compilación nueva. LLVM puede descartar los contadores afectados. Todos los ensayos usaron el mismo monitor sin optimización por perfiles.

Los valores están en MiB. La primera fila mide el tamaño en disco. Para las fases sin Pods, en reposo, con tráfico y durante el despliegue se promedian dos medianas independientes del PSS conjunto. La prueba de presión se ejecutó una vez. Los picos de Jobs abarcan una ejecución desde el arranque hasta la limpieza. Una raya indica que no hubo medición. Cada comando usó una máquina virtual pequeña distinta. Algunas se ejecutaron a la vez en el mismo host de 16 núcleos tras compilar. Se excluyen las máquinas de entrenamiento.

| Fase | Perfil anterior | Nuevo | Mezcla |
| --- | ---: | ---: | ---: |
| Tamaño del ejecutable | 52,06 | 43,84 | 43,51 |
| Sin Pods | 31,18 | 16,08 | 15,52 |
| Un Pod inactivo | 34,84 | 17,69 | 17,17 |
| 120 solicitudes | 35,36 | 18,00 | 17,40 |
| Dos Pods antes de observar | 35,62 | 17,97 | 17,69 |
| Durante la observación | 36,29 | 18,36 | 18,17 |
| Tras la observación | 36,37 | 18,42 | 18,23 |
| Presión simulada | 40,54 | 32,68 | 32,60 |
| Pico del Job firmado | 41,57 | — | 32,28 |
| Pico del Job con restricciones | 41,27 | — | 33,68 |

En reposo con un Pod, el perfil previo y la mezcla consumieron cuatro ticks de CPU cada uno en 30 s combinados. Durante la observación ambos consumieron 14 ticks en 98 s. El perfil nuevo consumió tres y once ticks respectivamente. Un tick equivale a 10 ms. Las diferencias son demasiado pequeñas para concluir que se ahorra CPU. Los dos Jobs firmados consumieron 0,27 s de CPU del servidor por ejecución con el perfil anterior y 0,23 s con la mezcla. Los clientes de litek8s usaron 0,79 y 0,78 s frente a 0,68 s en ambos casos. Se excluyeron las llamadas externas.

**Presión y aislamiento.** Las tres compilaciones pasaron la [prueba de presión](../../bench/node-pressure-e2e.sh) que comprueba señales de disponibilidad y métricas ausentes, desalojo, renovación de Lease, bloqueo de la planificación y recuperación estable. En 119–120 segundos el servidor consumió 15, 10 y 11 ticks de CPU respectivamente. No hubo un monitor residente en esas muestras. La presión y la actividad de HA siguen siendo riesgos importantes para la memoria.

La [prueba de aislamiento](../../bench/spec16-isolation.sh) usó [la imagen fijada y paquetes precargados](../../bench/results/2026-12-26-spec16/isolation.patch). Con el perfil anterior, un servidor y dos agentes pasaron las pruebas entre nodos, restauración del WAL sin conexión, rechazo sin aplicación de políticas y repetición en el mismo nodo. La mezcla pasó con tres votantes de Raft. Las credenciales mantuvieron su ámbito tras cambiar de líder. Ambas pruebas verificaron autorización de red, revocación y reutilización del namespace. Se tomaron muestras cada segundo durante parte de las pruebas. El máximo observado por nodo fue de 45,04 MiB en el servidor independiente y 41,27 MiB en un votante. Las topologías son diferentes. Los ticks excluyen el trabajo anterior a la primera muestra y posterior a la última de cada proceso.

Para repetir la prueba, usa un directorio de compilación distinto por variante, un enlazador rust-lld y el mismo monitor sin instrumentar. Activa la comparación local con el parche del entorno de pruebas. Ejecuta la carga normal y la de despliegues con las consultas de flota en máquinas distintas. Usa un directorio nuevo en `BENCH_TRAIN_PROFILES` para cada una. Extrae únicamente el archivo `.profraw` del PID principal verificado y usa `llvm-profdata merge` por separado. La variable `out` apunta a un directorio nuevo para la combinación. Quita las variables de entrenamiento antes de medir. Entre los dos comandos de compilación, define `single` y `rollout` con las rutas de los dos perfiles indexados.

```sh
target=aarch64-unknown-linux-musl
export LITEK8S_RELEASE=1 LITEK8S_SHIM_PROFILE=off CARGO_PROFILE_RELEASE_STRIP=symbols
RUSTFLAGS=-Cprofile-generate=/tmp/lk-prof dev/cargo rustc --locked --release \
  --target "$target" --bin litek8s -- --cfg litek8s_pgo_training
python3 bench/results/2026-12-26-spec16/profiles.py "$LLVM_PROFDATA" \
  "pgo/$target.profdata" "$single" "$rollout" "$out"
LITEK8S_PGO_PROFILE="$out/blend.profdata" dev/cargo build --locked --release \
  --target "$target" --bin litek8s
```

**Decisión de publicación.** Estos dos perfiles experimentales quedan fuera de la versión predeterminada. La [validación nativa](../../bench/results/2026-12-26-native-pgo/README.md) emplea entrenamiento independiente por arquitectura y nivel de optimización. La [guía de PGO](../../bench/PGO.md) describe las comprobaciones.

### Resultados nativos con las correcciones de HA

La [comparación final](../../bench/results/2026-12-26-native-pgo/arm64/final/paired.md) aísla la corrección del cierre de la tarea de arrendamiento. El cambio de PSS en reposo fue inferior a 0,15 MiB por rol. El líder quedó en 28,74 MiB. El servidor corregido pasó 2.125 sondeos normales y registró dos errores en 298 sondeos durante la caída y reincorporación del líder. La mediana del p99 de LIST en el seguidor subió de 2,45 a 4,63 ms. En una [prueba más larga](../../bench/results/2026-12-26-native-pgo/arm64/README.md#longer-follower-check) con 1.500 solicitudes espaciadas por ensayo se solaparon los intervalos de 5,26–5,59 ms antes de la corrección y 5,10–5,41 ms después. Pasaron los 2.688 sondeos adicionales del Service. El ensayo de optimización siguiente se realizó antes de la corrección de cierre.

En [ARM64](../../bench/results/2026-12-26-native-pgo/arm64/README.md) se comparó el mismo código con el perfil del 16 de diciembre, el perfil nuevo de nivel 3 y otro entrenado para reducir el tamaño con `s`. La mediana de PSS con tráfico en seis nodos pasó de 147,94 a 138,59 y 124,08 MiB, respectivamente. Se incluyeron seis procesos principales y seis monitores. La mediana de CPU total fue del 1,54 %, 1,71 % y 1,71 % de un núcleo. Los intervalos se solaparon. Consulta el coste por LIST para cargas intensivas.

En [Fedora x86_64](../../bench/results/2026-12-26-native-pgo/amd64/README.md), la compilación con perfil propio para `s` redujo el tamaño del servidor en un 14,13 % frente al nivel 3 con perfil nuevo. El coste de CPU del despliegue aumentó entre un 3,2 % y un 26,7 % según el rol. Se mantiene el nivel 3 en ambas arquitecturas. Tras corregir el cierre se repitió la prueba de pérdida del líder tres veces en Fedora. La mediana de PSS del líder en reposo fue de 35,77 MiB y la primera escritura tras la caída tardó una mediana de 5,57 s. Hubo seis errores en 399 sondeos durante la caída y la reincorporación, y ninguno en los 589 ordinarios. Se conservaron todas las escrituras confirmadas y se reanudaron las observaciones.

Al reutilizar el perfil de nivel 3 con `s`, LLVM solo encontró una función común entre 166.476 y ninguna de las dos sondas mostró recuentos positivos. Hay que repetir el entrenamiento al cambiar el nivel. Los tres binarios con perfiles del mismo nivel recuperaron las siete escrituras confirmadas en WAL y en Raft. En la prueba de volumen local, el contenedor y su monitor sobrevivieron al cambio de binario y un Pod nuevo sirvió los datos restaurados en 0,45 s.

## Operación de flotas

Un gestor independiente usa [el cliente de vista previa](../../examples/fleet/planner.py) con un kubeconfig de confianza y correspondencias explícitas. Concede `create` sobre `nodeassessments` en el grupo de API `fleet.litek8s.dev` solo a los gestores autorizados. La solicitud a `POST /apis/fleet.litek8s.dev/v1alpha1/nodeassessments` tiene un límite de 4 KiB y se reenvía al líder mediante el mecanismo de HA habitual. Identifica cada clúster por el UID del namespace `kube-system`. Vincula el worker mediante las anotaciones del Node `cluster.litek8s.dev/role=agent` y `fleet.litek8s.dev/machine-id`. Impide cambios sin autorización. La vista previa no concede permiso para drenar ni inscribir.

El [adaptador opcional de Fleet](../../examples/fleet/fleetdm.py) hace una petición [Get host](https://fleetdm.com/docs/api/rest-api#get-host) por ejecución. Configura en el inventario de confianza una asociación verificada por separado, por ejemplo `"fleet":{"origin":"https://fleet.example.org","hostId":7,"uuid":"5a96ea7b-d742-4edb-91ff-6b1daf1c57ce","fleetId":null}`. Indica el ID de flota si el host tiene una asignada. Proporciona por la entrada estándar un token de solo lectura. Usa el resultado únicamente si el comando termina correctamente.

```sh
python3 examples/fleet/fleetdm.py inventory.json --origin https://fleet.example.org < "$token_file" > machine.json
```

El adaptador comprueba el ID numérico, el UUID y la asignación de flota. Conserva la pertenencia al clúster, registra los datos del SO y del procesador con su fecha de actualización y usa la fecha más antigua entre el inventario verificado y el último contacto con Fleet. Una señal de actividad reciente no actualiza una pertenencia caducada. Un host desconectado, una asignación desconocida o un cambio de identidad bloquean el plan. Las pruebas usan un servidor HTTPS local con respuestas sintéticas. Faltan la validación en una instalación real de Fleet y la de operaciones de escritura en toda la flota.

Proporciona un registro de máquina fechado de un inventario de confianza. Sustituye la marca de tiempo Unix y los UID por valores reales y vigentes. Para una máquina independiente usa `"membership":"standalone"`. Una actualización del SO requiere también `bootId` y `desiredOS`.

```json
{"machineId":"host-7","nodeName":"worker-7","confirmedAt":0,"online":true,"revision":14,
 "membership":{"clusterId":"cluster-a-uid","nodeUid":"node-uid"}}
```

```sh
python3 examples/fleet/planner.py machine.json move-7 43 cluster-b-uid \
  --kubeconfig "$config" --cluster cluster-a-uid=site-a --cluster cluster-b-uid=site-b > plan.json
python3 examples/fleet/checkpoint.py "$private_directory" plan.json --inventory machine.json
python3 examples/fleet/checkpoint.py "$private_directory" observation.json
```

En un traslado se consulta primero al destino. El gestor se detiene ante un inventario caducado, respuestas incoherentes, pertenencia desconocida, desconexiones u otra operación en curso. Solo el ID de aviso correspondiente permite aceptar una reducción de capacidad. Los bloqueos de almacenamiento o interrupción mantienen su efecto. Tras la aceptación, el [diario](../../examples/fleet/checkpoint.py) serializa los cambios de un gestor y rechaza observaciones antiguas o incompatibles. Aporta pruebas del host y del clúster verificadas por separado como en las [pruebas](../../examples/fleet/test_checkpoint.py). Cada adaptador conserva sus credenciales. El diario registra el progreso y nunca ejecuta comandos en la máquina. No arbitra entre gestores que usen distintos directorios de estado.

El diario conserva cada generación completada en un archivo independiente antes de iniciar la siguiente. Exige un inventario posterior que coincida con la última pertenencia, el UID de Node y, tras el mantenimiento, el ID de arranque. Usa un directorio privado en un sistema de archivos local con bloqueos y enlaces físicos. Define una política de archivo para el historial. El ensayo con observaciones simuladas abarcó una actualización en modo independiente, el alta en A, mantenimiento, traslado a B, salida y nueva alta en A.

La [prueba de la CLI](../../bench/release-compatibility/fleet.py) crea un origen con tres votantes y un destino independiente. El gestor consulta a un seguidor del origen con un Node sintético. La advertencia del líder detiene el plan hasta su aceptación. Si el destino rechaza el nombre, el Node original sigue disponible para la planificación. La prueba requiere kubectl y usa solo contextos temporales.

```sh
dev/cargo build --locked --bin litek8s
python3 bench/release-compatibility/fleet.py target/debug/litek8s
```

## Herramientas opcionales para operadores

Estos comandos se ejecutan bajo demanda fuera de litek8s. Usa entradas locales fiables. Sus pruebas no necesitan un controlador, un agente ni una cuenta externa.

- La [verificación de paquetes](../../examples/platform/tools/bundle.py) acepta un inventario de versión 1 con un mapa `packages`. Cada entrada indica `owner` y `version`. Una entrada `local` incluye `requires` y `manifests` con digests de manifiestos OCI de una sola plataforma aprobados por separado. Un propietario `external` solo añade un requisito de disponibilidad. Comprueba el total de bytes únicos antes de usar `--stage` con un directorio nuevo. Verifica las firmas por separado. Las capas se copian como bytes opacos.
- El [generador de Ingress](../../examples/platform/tools/tunnel.py) recibe un mapa de hosts con `namespace` e `ingressUid`, una lista completa de recursos de Kubernetes y una ruta de salida. Admite solo la clase `litek8s-tunnel`, HTTP simple, rutas Exact o Prefix y Services ClusterIP internos con selector. Proporciona instantáneas completas y autorizadas. Una ruta ausente se elimina. Una solicitud inválida conserva el archivo anterior.
- La [promoción](../../examples/platform/tools/promote.py) recibe un Deployment de Git en JSON, destino, registro de compilación verificado, autorización independiente y ruta de salida nueva. Un publicador de confianza debe autenticar los registros. La herramienta comprueba el hash del archivo anterior, el alcance del artefacto, el despliegue y la caducidad antes de generar la propuesta. El responsable de Git revisa y confirma el cambio. La [prueba](../../examples/platform/tools/test_promote.py) usa un repositorio temporal.
- La [vista previa](../../examples/maintenance/preview.py) reproduce un error de fin de mes con datos sintéticos. Separa el fallo del informe del ajuste de total acumulado y simula el envío. El directorio temporal privado caduca tras 900 segundos por defecto.

```sh
python3 -m unittest discover -s examples/platform/tools
python3 -m unittest discover -s examples/fleet
python3 -m unittest discover -s examples/maintenance
python3 examples/maintenance/preview.py examples/maintenance/issue.json --seconds 60
```
