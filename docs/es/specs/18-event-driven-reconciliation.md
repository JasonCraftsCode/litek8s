# Especificación 18 · Reconciliación por eventos y soporte de plugins por defecto

**Implementación en curso** · [Pruebas de capacidad](16a-capacity-benchmarks.md) · [Nodos pequeños](../contributing.md#nodos-pequeños)

Un clúster en reposo debe hacer poco trabajo mientras nada cambie. Un controlador recién instalado debe quedar disponible enseguida, aunque ningún Pod lo haya solicitado todavía. Medir ambas propiedades y demostrar que la pérdida de notificaciones no deja una carga bloqueada.

La versión de referencia requiere activar expresamente las tres opciones. La API `resource.k8s.io/v1` ya se sirve sin `--enable-dra`. El inventario de temporizadores procede de `test/kubernetes-nonconformance-137` en `5797d07d` y se contrastó con `main` en `6524ecf1`. Los intervalos describen el código. Los objetivos son propuestas. Los [resultados específicos de Fedora](#resultados-en-reposo-en-fedora) cubren los cuatro cambios posteriores.

**Resultado esperado.** En las instalaciones nuevas, activar por defecto DRA, CSI y los plugins de dispositivos donde sean compatibles. Omitir las tres opciones en un nodo compatible equivale a pasar `--enable-dra --enable-csi --enable-device-plugins`. El usuario puede desplegar después un plugin compatible sin reiniciar litek8s. El operador decide por separado si instala controladores, cambia la StorageClass predeterminada o cambia el runtime. Conservar los protocolos de comunicación y los registros persistentes de las cargas.

## Valores predeterminados y compatibilidad

| Función | Sin opciones de integración | Selección explícita |
| --- | --- | --- |
| Servidor de API nuevo, incluso con `--no-node` | Activar CSI y DRA en el plano de control. Un servidor sin nodo no abre sockets de plugins | `--disable-csi` o `--disable-dra` desactiva esa integración en el servidor y en su nodo local |
| Agente compatible, integrado o independiente | Activar CSI y DRA en los nodos participantes e iniciar la escucha para plugins de dispositivos | En un agente independiente, `--disable-dra` y `--disable-csi` excluyen ese nodo. `--disable-device-plugins` siempre afecta solo al nodo |
| Host incompatible o compartido | Dejar inactivas las integraciones de nodo afectadas e indicar el motivo exacto. Conservar las API del servidor y las cargas ordinarias | Si se solicita la activación explícita, fallar e indicar cómo resolver el problema. Rechazar las opciones exclusivas de nodo con `--no-node` |

Conservar las opciones de activación sin argumentos como requisitos explícitos. Las de desactivación son nuevas. Rechazar combinaciones contradictorias antes de realizar cambios. Resolver en un único lugar los modos omitido, obligatorio y desactivado para la [CLI](../../../src/cli.rs), la [instalación](../../../src/install.rs), los argumentos del clúster y los [clústeres de desarrollo](../../../src/dev/mod.rs). Resolver el runtime efectivo antes de las [comprobaciones del host](../../../src/kube/agent/mod.rs). Tratar `--device-plugin-dir` y `--device-plugin-resource` como solicitudes explícitas de plugins de dispositivos, validarlas y rechazarlas si se ha desactivado la función. Probar las ocho combinaciones y ambos runtimes.

**Requisitos.** Usar Linux con privilegios, cgroup v2, crun o CRI configurado y rutas privadas de kubelet. Evitar la activación implícita en Docker, nodos sin privilegios y el host macOS. Evaluar el entorno de cada máquina virtual Linux aislada desde dentro. Exigir compatibilidad con CDI para entregar dispositivos DRA y para las respuestas de plugins que utilicen CDI. Respetar los recursos administrados por CDI integrado y las asignaciones explícitas de recursos. Nunca deducir la compatibilidad por la presencia de hardware, un chart de Helm o un plugin instalado.

**Propiedad de los sockets.** Antes de contactar con controladores o modificar rutas, comprobar la propiedad y permisos de los directorios, enlaces simbólicos, sockets de kubelet activos y otros agentes. Para los directorios creados por litek8s, establecer propiedad exclusiva con un bloqueo y una identidad de nodo persistente. Tratar un directorio de registro de propiedad dudosa como compartido. El bloqueo por sí solo no excluye a kubelet. Nunca eliminar sockets ajenos. Limitar la limpieza al reiniciar a directorios dedicados y verificados, y volver a comprobar la identidad de cada socket justo antes de eliminarlo. Probar dos agentes, un socket ajeno en escucha, un socket sustituido y sockets propios obsoletos. Conservar la comprobación de igualdad de UID y los permisos privados del [socket de registro](../../../src/kube/agent/device_plugin/registration.rs).

### Qué debe ejecutarse en cada nodo

- **Sin plugins instalados.** Iniciar una única vigilancia compartida del registro y escuchar en `/var/lib/kubelet/device-plugins/kubelet.sock`. En un nodo nuevo con directorios vacíos, comprobar que no haya capacidad de plugins ni RPC a controladores. Los Pods ordinarios evitan el bloqueo de asignación. Mantener local-path como StorageClass predeterminada.
- **Se registra un plugin de dispositivos.** Dejar que el [gestor actual](../../../src/kube/agent/device_plugin/mod.rs) inicie `ListAndWatch` aun sin consumidores. Informar de los cambios y reenviar el inventario al reconectar. Conservar el manejo de desconexiones, el periodo de gracia y las asignaciones guardadas. No iniciar un temporizador de descubrimiento para este protocolo.
- **Una carga solicita un recurso.** Llamar a `Allocate` solo para las solicitudes de dispositivos correspondientes. Preservar las versiones compatibles de la API de [DRA](../dra.md), su planificación, preparación y limpieza de solicitudes. Activar DRA no añade un protocolo de controlador nuevo. Comprobar que la falta de un controlador impida iniciar un Pod sin un dispositivo o montaje obligatorio. Probar Pods ordinarios junto a un plugin que no responde.

### Actualización y reversión

Registrar una política de valores predeterminados con versión al crear el clúster y el nodo. Las instalaciones previas sin versión conservan la activación explícita hasta su migración. Primero actualizar los binarios con los ajustes anteriores, después activar CSI y DRA de forma coherente en los servidores y activar los nodos participantes con opciones explícitas. Registrar la política nueva solo tras verificar todo el clúster. Respetar las opciones explícitas anteriores y heredar la configuración del clúster al unirse.

Conservar la [identidad de etcd con varios servidores](../../../src/kube/etcd/multi.rs), incluida la ausencia de campos DRA antiguos. Rechazar ajustes incompatibles entre servidores antes de escribir. Mantener la política anterior si la identidad almacenada requiere una migración aún no disponible. Verificar combinaciones de servidores y agentes nuevos y antiguos mediante la [negociación de capacidades](../../../src/kube/agent/hub.rs). Mantener `enableCsi` y `enableDra` en `/litek8s/v1/integrations` como ajustes del servidor. Mostrar las capacidades efectivas del nodo y los motivos de inactividad por separado del número de controladores registrados.

Nunca desactivar silenciosamente una integración requerida por el estado guardado. Conservar las comprobaciones del servidor al desactivar, `csi-mounts.json`, `dra-claims.json` y `device-plugin-allocations.json`. Probar el reinicio con recursos en uso, el rechazo de la desactivación, el drenaje y la desactivación correctos, y la reversión con las opciones explícitas del binario anterior. Al implementar, actualizar en ambos idiomas la ayuda de la CLI, las guías de [integraciones](../kubernetes-integrations.md), [dispositivos](../gpus.md) y DRA, los ejemplos de servicio y las condiciones de los entornos de prueba.

## Temporizadores restantes y alcance

| Área | Antes de la especificación 18 | Activación y alcance actuales |
| --- | --- | --- |
| [Agregación de API](../../../src/kube/aggregator.rs) | Cada servidor lista los objetos APIService y espera 2 s sin API delegadas o 1 s en caso contrario | Cambios de registro. Solo los servicios delegados tienen una comprobación de salud cada segundo por servicio. |
| [Watches de la API](../../../src/kube/server.rs) | Cada flujo se activa cada 5 s sin marcadores o 30 s con ellos | Datos, desconexión o vencimiento. Solo los flujos protegidos o de alcance restringido sin marcadores tienen una comprobación cada 5 s. Los que usan marcadores se activan cada 30 s. |
| [DRA](../../../src/kube/agent/dra/mod.rs) y [CSI](../../../src/kube/agent/csi/mod.rs) | Los agentes habilitados recorren el mismo registro cada 3 s y 5 s, respectivamente. DRA guarda la identidad de los sockets. CSI repite las RPC de registro | Una [vigilancia del registro](../../../src/kube/agent/csi/registry.rs) por nodo participante. Verificación cada 5 min o sondeo cada 3 s sin notificaciones. DRA no tiene temporizador de salud. Los detalles de CSI aparecen debajo. |
| [Autenticación](../../../src/kube/authentication_config.rs) | Con `--authentication-config`, se lee el archivo cada 5 s | Cambios del archivo con comprobación de metadatos cada 30 s en archivos locales con vigilancia directa y cada 5 s en los demás casos. Solo con el flag. |
| [Seguimiento de logs](../../../src/kube/agent/crun/log_reader.rs) | Al final del archivo, [Docker](../../../src/docker/engine.rs) espera 100 ms y [crun](../../../src/kube/agent/crun/mod.rs) y [CRI](../../../src/kube/agent/cri/logs.rs) 250 ms. Las [consultas en vivo](../../../src/kube/agent/obs.rs) sondean cada 500 ms | Solo lectores activos. Eventos del archivo y de salida con una comprobación cada 5 s, 10 s para consultas en vivo y 1 s para estados CRI sin seguimiento. Si fallan las notificaciones vuelven los intervalos de sondeo anteriores. |
| [Salidas en CRI](../../../src/kube/agent/cri.rs) | Se listan contenedores y sandboxes cada 3 s y al recibir eventos pertinentes del runtime | Eventos del runtime y [descriptores de proceso de Linux](../../../src/kube/agent/cri/exits.rs). Verificación cada 30 s con cobertura total o cada 3 s en los demás casos. Sin listados periódicos de salidas si no hay intentos pendientes. |
| [HPA](../../../src/kube/controllers/hpa/mod.rs) | Se vuelve a encolar cada 250 ms mientras hay trabajo asíncrono pendiente | Fin de tarea, reintentos y ciclo de métricas cada 15 s por cada HPA activo. |
| [Retención de eventos](../../../src/kube/controllers/misc.rs) | El servidor recorre los Events del grupo principal cada 60 s. El controlador recorre ambos grupos cada 300 s | Un vencimiento por Event lógico, normalmente 1 h tras su última marca de tiempo. Sin recorrido periódico de todo el almacén. |
| [Endpoints de alta disponibilidad](../../../src/kube/server.rs) | El líder lista los Leases de servidores cada 5 s | Solo el líder de alta disponibilidad. Cambios o vencimientos de Leases y cambios de endpoints, con un plazo de 30 s para corregir saltos de reloj. Cada servidor renueva su Lease cada 10 s. |
| [Interfaz de terminal](../../../src/ui/kube/watches.rs) | La vista inicial lista los Nodes cada 30 s | Un watch de Nodes para el contexto conectado de la interfaz. Si solo se permite listar o falta la versión de los recursos, se lista cada 30 s. |
| [Plugins de dispositivos](../../../src/kube/agent/device_plugin/registration.rs) | Socket de registro | Sin temporizador de descubrimiento. Un plugin registrado transmite cambios incluso sin consumidores. Cada desconexión inicia un único período de gracia de 5 min. |

En un nodo sano sin plugins, el único trabajo periódico de descubrimiento es la comprobación del registro compartido. Con un servidor compatible, el inventario CSI vacío se envía al conectar, reconectar o cambiar. Los servidores antiguos conservan el informe cada 30 s. Para cada controlador CSI registrado se comprueban la salud y los límites cada 5 s incluso sin montajes. Se mantiene el envío de inventarios no vacíos cada 30 s.

Fuera del descubrimiento, los agentes conectados envían latidos cada 10 s y buscan contenedores huérfanos cada 60 s tras la sincronización. Las políticas de red integradas se comprueban cada 3 s solo si hay Pods que requieren protección. Las métricas y las sondas siguen sus intervalos configurados. Este inventario cubre los bucles revisados en la especificación 18.

Conservar las elecciones y la renovación de Leases. El [gestor de controladores](../../../src/kube/controllers/mod.rs) ya espera cambios en el almacén o la próxima tarea programada. El [proxy de Services](../../../src/kube/agent/proxy.rs) ya espera notificaciones en régimen estable. Conservar la agrupación de cambios y los reintentos tras fallos.

## Reglas para cada cambio

1. Suscribirse antes de leer el estado inicial. Procesar los cambios recibidos durante la lectura. Reconciliar con el estado actual de la fuente de verdad. Una notificación indica un posible cambio.
2. Limitar la memoria según las claves activas y fijar un máximo para la cola. Agrupar invalidaciones repetidas de una misma clave. Preservar el orden de los registros del watch, los bytes de los logs y los intentos individuales de contenedor. Un cambio durante el procesamiento programa otra pasada. Limitar la concurrencia y permitir que otras claves avancen.
3. Ante desbordamiento, invalidación, reconexión o lectura incompleta, marcar el ámbito afectado para reconstruirlo. Reservar una señal de resincronización fuera de la cola limitada para evitar perderla por saturación. Reintentar fallos transitorios con esperas crecientes y variación aleatoria desde 100 ms hasta el intervalo anterior de sondeo. Un cambio nuevo puede interrumpir la espera.
4. Volver a comprobar identidad y generación antes de publicar resultados asíncronos. Cancelar trabajo obsoleto al cerrar, desactivar, perder el liderazgo o salir el último suscriptor. Liberar descriptores, vigilancias, referencias a tareas y estado por clave. Evitar mantener bloqueos del almacén durante operaciones de E/S.
5. Hacer visible el funcionamiento degradado. Registrar motivos, tiempo de sondeo y recuperación. Volver a la frecuencia anterior si las notificaciones fallan o no son fiables. Para el descubrimiento en el sistema de archivos, revisar cada 5 minutos por si se han perdido eventos sin aviso. Respetar los requisitos más estrictos indicados a continuación.

## Orden de implementación

### 1. Medir la referencia y eliminar trabajo en reposo de la API

Incorporar primero el entorno de medición y las pruebas de fallos. Empezar por los watches sin protección de identidad ni marcadores. En ese caso `tx.closed()` y el plazo de la solicitud ya cubren la cancelación. Omitir el intervalo. Conservar la [protección de identidad del nodo](../../../src/kube/node_authz.rs), las comprobaciones previas a la entrega, el avance de marcadores, la reproducción de eventos de la misma revisión y la recuperación de retrasos. Probar la desconexión en reposo, un cliente bloqueado, la invalidación del acceso y el vencimiento con datos en cola.

Para la agregación, señalar cambios en las especificaciones de APIService, los Services correspondientes y sus endpoints. Usar una señal específica de generación como [la notificación de cambios de APF del almacén](../../../src/kube/store.rs). Evitar activar un consumidor nuevo con cada escritura ajena. Reconstruir dependencias al resincronizar e ignorar cambios de estado generados por el propio controlador. Descubrir en cada servidor, escribir el estado solo con autorización de escritura vigente y restaurar el descubrimiento local al retirar una delegación. Mantener sondas independientes con límites y la frecuencia actual para servicios delegados. Una API delegada puede fallar o cambiar su respuesta sin modificar ningún objeto. Verificar que un servicio bloqueado no retrase a otro ni sobrescriba un registro más reciente.

### 2. Compartir notificaciones del sistema de archivos

Compartir un descriptor inotify de Linux abierto bajo demanda en cada runtime de Tokio. Aislar los runtimes para que detener uno no interrumpa a los lectores de otro. Compartir vigilancias de directorio con recuento de referencias. Filtrar por rutas de interés y separar las lecturas bloqueantes y RPC del lector de notificaciones. Vigilar los directorios padre antes de enumerar, incluido el ancestro existente más próximo cuando falten directorios. Restablecer la vigilancia tras una sustitución. Conservar el sondeo en plataformas incompatibles o al agotar el cupo de vigilancias. Medir por separado los descriptores y las vigilancias del kernel.

**CSI y DRA.** Cuando el nodo y el servidor activen una integración, observar `/var/lib/kubelet/plugins_registry` y los directorios padre de los sockets anunciados bajo `/var/lib/kubelet/plugins`. Mantener el requisito de conexión de CSI. Contemplar la confirmación tardía del servidor y la instalación posterior al arranque. Una llamada `GetInfo` identifica el tipo de registro. Enviarlo solo al gestor habilitado. Invalidar la caché al eliminar o cambiar cualquiera de los sockets, incluida su sustitución en la misma ruta. Descartar resultados de RPC obsoletos. Mantener validación de rutas y protocolos, exclusión de nombres duplicados, concurrencia limitada, plazos y límites independientes de CSI y DRA. Un controlador con mucha actividad no debe expulsar a otro válido de distinto tipo. Agrupar ráfagas de cambios de sockets durante un máximo de 50 ms. Identificar el registro por ruta, dispositivo, inodo y hora de cambio. Una escritura ajena no debe forzar un nuevo registro.

Enviar el inventario CSI al conectar, al reconectar y cuando cambie, incluso al perder el último controlador. Si el servidor anuncia `csi_empty_repair`, utiliza su suscripción al almacén para restaurar un CSINode vacío eliminado o desactualizado durante esa sesión. Reintentar tras 5 s si falla la reparación. Mantener los informes cada 30 s para servidores antiguos e inventarios no vacíos. Consultar `NodeGetInfo` cada 5 s por la conexión existente. Verificar la identidad y las capacidades al detectar cambios y en la primera consulta transcurridos 30 s. Volver a validar tras fallos de RPC. Evitar repetir el registro de controladores sanos sin cambios. Conservar la comprobación del socket DRA al usarlo y ambos registros persistentes durante las desconexiones. Probar la escucha tardía tras crear el socket, el reinicio solo del endpoint, nombres repetidos, controladores mixtos, muerte del controlador sin retirar el socket, recuperación de montajes y solicitudes, y reinicio del agente.

**Autenticación.** Vigilar la ruta configurada, su directorio padre y el destino resuelto si hay sustituciones de enlaces simbólicos. Reabrir y validar el archivo completo con su límite de tamaño. Conservar el rechazo al arrancar, la última configuración válida y el indicador de fallo de recarga. Verificar los metadatos cada 30 s para archivos válidos de Linux locales con un solo enlace y vigilancia directa. Mantener la verificación cada 5 s para enlaces simbólicos, otros sistemas de archivos y fallos de vigilancia o recarga. Releer cuando los metadatos no permitan confirmar la vigencia. Probar escritura directa, cambio de nombre atómico, datos inválidos, eliminación y reparación con solicitudes permitidas y denegadas. Nunca registrar el contenido de la configuración.

**Logs.** Reutilizar el cursor incremental de `main`. La rama revisada relee todo el archivo activo durante el seguimiento en reposo de crun y Docker. Si se traslada el cambio a esa rama, aislar el cambio de cursor en la referencia. Suscribirse antes de leer, consumir hasta el final y esperar nuevas escrituras, truncamiento, rotación, escritura final o cancelación. Agotar el descriptor anterior antes de cambiar de archivo. Compartir notificaciones entre lectores con posiciones y control de flujo independientes. Seguir altas y bajas de contenedores pertinentes para consultas en vivo. Preservar registros parciales de CRI, identidad del flujo, filtros de líneas finales y tiempo. Sustituir la comprobación de estado de cada lector CRI al final del archivo por la señal compartida de salida cuando esté disponible. Mantener un mecanismo de respaldo acotado si la señal no es fiable. Probar lectores en reposo, un cliente lento junto a otro rápido, sustitución con el mismo nombre, escritura final simultánea a la salida y cancelación inmediata.

### 3. Usar avisos de finalización y plazos explícitos

**CRI.** Suscribirse a `GetContainerEvents` y reconciliar al arrancar y reconectar. Una parada o eliminación es un indicio. Confirmar el estado o la ausencia del mismo intento antes de informar de su salida una sola vez. Conservar los estados Created y Unknown y proteger los intentos creados durante un listado. Reconciliar de inmediato si falla `try_send`. Activar el seguimiento de salidas al registrar el primer intento. Mantener el sondeo de respaldo de 3 s para flujos incompatibles o interrumpidos, intentos sin confirmar y sandboxes sin eventos fiables. Detener los listados periódicos cuando no haya intentos que seguir. En Linux, obtener el PID del estado detallado de containerd y confirmar el mismo intento, su propietario y el PID tras abrir su pidfd. Limitar a ocho las consultas simultáneas de preparación. Si el flujo está conectado y cada intento activo tiene un pidfd válido, comprobar el inventario cada 30 s. Confirmar por CRI las salidas señaladas por el descriptor. Recuperar el intervalo corto si algún intento pierde la vigilancia. Probar un evento perdido en una conexión sana, desbordamiento, eventos desordenados, reinicio del runtime y reutilización de nombres de Pods.

**HPA.** Avisar a la cola del controlador al terminar de leer métricas o de leer o escribir la escala, incluidos errores y cancelaciones. Mantener plazos, reintentos por conflictos, límites de concurrencia e historial de estabilización. Volver a comprobar UID del objeto, versión del recurso y liderazgo. Sustituir el objeto durante una solicitud y demostrar que un resultado obsoleto no puede escalar el reemplazo ni repetir una escritura completada.

**Caducidad de Events.** Unificar los dos recorridos en el controlador. Mantener un plazo por Event lógico, actualizarlo al renovarse y reconstruirlo tras reinicios o cambios de líder. Usar la marca de tiempo aplicable más reciente, incluida `firstTimestamp`. Volver a comprobar identidad y tiempo antes de una eliminación condicional. Cubrir las dos representaciones de la API, colisiones, registros presentes en un solo grupo y eliminaciones parciales. Agrupar el trabajo vencido. Mantener el TTL de una hora. En condiciones normales, nunca eliminar un registro antes de tiempo ni conservarlo más de 60 s tras vencer.

**Alta disponibilidad e interfaz.** Mantener la renovación de Leases de servidor. Al asumir el liderazgo, listar los Leases actuales, seguir sus renovaciones y programar el primer vencimiento de los plazos de 30 s. Volver a comprobar las marcas de tiempo al despertar, gestionar cambios del reloj y reparar modificaciones externas del endpoint publicado. Verificar la conmutación por error y el vencimiento sin escrituras posteriores. Para la interfaz, aplicar el patrón de listado y watch de Pods desde la versión del recurso del listado de Nodes. Recuperarse ante la caducidad del historial y las reconexiones. Si se prohíbe el watch, mantener el acceso de solo listado con el sondeo existente. Medir el coste de la interfaz por separado.

### 4. Cambiar los valores predeterminados

El cambio depende de la vigilancia del registro, la protección de sockets y las pruebas de compatibilidad. La interfaz y otros cambios independientes pueden publicarse por separado. Adaptar los entornos existentes de [CSI](../../../bench/csi-integration-e2e.sh), [DRA](../../../bench/dra-e2e.sh) y [plugins de dispositivos](../../../bench/device-plugin-e2e.sh) para arrancar nodos limpios sin opciones de activación. Añadir una fase que instale, use, retire y vuelva a instalar cada controlador sin reiniciar el agente. Conservar las pruebas de reinicio actuales. Incluir una ejecución conjunta con los tres registrados. Probar CSI hostpath y los simuladores que inyectan fallos en ejecuciones separadas.

Mantener dos pasadas de pruebas fuera de conformidad. **Con componentes incluidos** usa los valores predeterminados nuevos sin plugins instalados. **Extendida** añade los controladores o el runtime que requiera cada prueba. Actualizar las comprobaciones del entorno v1.37.3 fijado en `test/kubernetes-nonconformance-137` para verificar por separado las capacidades efectivas y el registro real. Conservar los controles negativos, incluidos los casos 1120–1122 con el controlador CSI solicitado deliberadamente ausente. Activar una opción no demuestra que el controlador funcione.

## Protocolo de medición

### Punto de partida actual

Usar máquinas virtuales Linux desechables nuevas en Fedora amd64/KVM y Apple silicon arm64/HVF. Comparar resultados del mismo host, arquitectura y función. Seguir la [preparación de la máquina virtual](../../../bench/SPEC13-FOOTPRINT.md) y el [procedimiento de entrenamiento de la versión](../../../bench/PGO.md). Mantener cada binario junto a su shim correspondiente. Usar credenciales aisladas del invitado, sin hosts externos ni recursos de nube.

Esta prueba inicial usa el [entorno integrado](../../../bench/run.sh) con cero y cinco Pods. Definir `BASE` con la ruta absoluta del binario de publicación para Linux y `BENCH_IMAGE_SHA256` con la suma verificada de la imagen de Ubuntu. Ejecutar desde la raíz del repositorio. Usar un directorio de salida nuevo por ensayo.

```bash
set -eu
: "${BASE:?}" "${BENCH_IMAGE_SHA256:?}"
unset BENCH_HOST_kubecrun BENCH_VM_FUNCTIONAL_TCG KEEP_VMS LITEK8S_SHIM
mkdir -p target
trial=$(mktemp -d "$PWD/target/spec18.XXXXXXXX")
BENCH_WORK="$trial/vm" OUT="$trial/results" LITEK8S_BIN="$BASE" \
  BENCH_IMAGE_SHA256="$BENCH_IMAGE_SHA256" KUBE_ARGS= \
  VM_CPUS=1 VM_MEM=512 BENCH_DISK=8G BENCH_DATA_DISK=8G \
  SETTLE_SECS=60 IDLE_SECS=300 bench/run.sh kube-crun
```

### Nuevas mediciones por implementar

Añadir un ejecutor de pruebas pareadas y un generador de informes sin conexión en `bench/`. Reutilizar el ciclo de vida de las máquinas virtuales, la instalación del shim y la [contabilidad de recursos](../../../bench/capacity.py). La prueba inicial por sí sola no mide activaciones individuales ni valida la matriz. Fijar las imágenes de las cargas por digest para la evaluación. Igualar TLS, RBAC, observabilidad, carga del host, kernel, runtime, herramientas, opciones de compilación, método de entrenamiento y semilla de la carga. Verificar las sumas del binario y el shim en cada invitado. Rechazar la ausencia de un controlador obligatorio, un registro inesperado en un control negativo, opciones efectivas incorrectas, muestras incompletas, contadores reiniciados, omisiones inesperadas o pruebas previstas ausentes.

| Ensayo | Entradas controladas | Observación obligatoria |
| --- | --- | --- |
| Integrado | 1 vCPU, 512 MiB y discos separados de 8 GiB para el sistema y los datos. Ejecutar 0, 1, 5 y 20 Pods. Abrir por separado 0, 1 y 100 watches sin actividad | Coste en reposo y bajo carga, entrega de eventos, cancelación y retorno a la referencia |
| Activado sin uso | El mismo invitado con las ocho combinaciones efectivas y sin controladores. Probar aparte el nuevo valor predeterminado sin opciones | Verificar ajustes de servidor y nodo, inventarios vacíos, arranque de Pods ordinarios y ausencia de llamadas de asignación |
| Extendido | Usar los perfiles de la [especificación 12](../../../bench/spec12-cluster.sh) `csi` para hostpath y `containerd` para CRI. Ampliar `bundled` con el simulador CSI de Kubernetes, el controlador de prueba DRA o dispositivos mixtos. Ejecutar por separado y después en combinaciones compatibles | Descubrimiento, E/S real, entrega de recursos solicitados, salida y limpieza. Igualar recursos dentro de cada par e identificar por separado los invitados más grandes |
| API y archivos | Añadir y retirar un APIService, cambiar sus endpoints, detener el servicio, sustituir un archivo de autenticación y rotar logs. Usar 1 y 20 lectores con un archivo en reposo y luego 100 líneas numeradas/s durante 60 s | Descubrimiento correcto, resultados de autenticación, entrega ordenada y último byte tras la salida |
| Controladores y clientes | Adaptador HPA con retraso, 1.000 Events con renovación escalonada, tres votantes con transferencia de liderazgo y un cliente de interfaz separado | Latencia de finalización, conjunto exacto de registros vencidos, convergencia de endpoints y totales correctos de Nodes al reconectar |

En cada fila afectada, probar régimen estable, cambios, fallo y recuperación, y después desmontar el entorno. Provocar desbordamiento de notificaciones, pérdida de vigilancia, carreras al arrancar y una ráfaga de 1.000 cambios en una clave junto con un cambio en otra. Verificar la convergencia de ambas mediante una lectura independiente nueva. Usar tiempo controlado para plazos largos en pruebas unitarias y al menos un vencimiento real por temporizador afectado en pruebas de integración. Repetir 100 veces el ciclo de suscripción, cambio y baja, y comprobar si quedan recursos retenidos.

### Comparaciones pareadas y evidencias

- Fijar la compilación A anterior al cambio y la candidata B. Ejecutar primero tres pares A/A para estimar el ruido. Ejecutar al menos cinco pares A/B alternando el orden. Usar una máquina virtual nueva por compilación, esperar 60 s de estabilización, medir 300 s en reposo e incluir una ejecución aparte de 15 minutos en reposo para observar recorridos de recuperación. Repetir arranques en frío y en caliente. Conservar todos los datos originales, incluidos los fallos.
- Comparar A y B con **ajustes efectivos idénticos**. En A activar solo las funciones elegidas. En B desactivar explícitamente las demás. Al cambiar los valores predeterminados, comprobar que una instalación nueva de B sin opciones coincida con B con las tres opciones activadas explícitamente en un host compatible. Usar el mismo diseño de pares alternados en dos comparaciones más. Comparar B sin opciones con B con las tres desactivadas para medir el coste combinado en reposo. Comparar B con A sin opciones en ninguna para medir el cambio percibido por el usuario. Probar por separado directorios nuevos y actualizados. Repetir frente al último cambio aceptado y frente a la A original para el resultado conjunto. Nunca atribuir al mecanismo de eventos un cambio de runtime, imagen o controlador.
- Calcular la CPU como `100 × Δusage_usec / elapsed_usec` para el cgroup del servicio. Separar núcleo, auxiliares, cargas y procesos de terceros según la especificación 16a. Registrar la PSS en reposo y máxima, anónima y respaldada por archivos, memoria del cgroup, `MemAvailable` del invitado, eventos OOM, descriptores de archivo, vigilancias, tareas y longitud de cola. Contar una sola vez el agente integrado.
- En ensayos de diagnóstico pareados y separados, contar vencimientos de temporizadores, notificaciones, reconciliaciones por causa, desbordamientos de cola, reintentos, recorridos de directorios, aperturas y bytes leídos, operaciones LIST y RPC por método. Medir las activaciones por segundo de los hilos del proceso mediante trazas del planificador del invitado cuando estén disponibles. Indicar expresamente si faltan trazas. Los cambios de contexto y los vencimientos de temporizadores son medidas distintas. Excluir las trazas de los ensayos principales de CPU.
- Usar un solo reloj monotónico por observación. Medir desde el estímulo hasta el efecto verificado, desde la disponibilidad del socket hasta el uso del controlador, la escritura hasta su visibilidad en la API, el vaciado del log hasta su recepción, la salida en el runtime hasta el estado del Pod y la eliminación del fallo hasta la recuperación. Registrar muestras originales, errores y tiempos de espera agotados. Usar al menos 100 ensayos por ruta rápida para p50/p95/p99. Mostrar los valores individuales de las interrupciones infrecuentes. Informar también de p95 de Pod Ready, p99 de la API, rendimiento y CPU por operación completada.
- Guardar un manifiesto con revisiones, sumas, configuración, topología, versiones, semilla y orden. Conservar muestras por ventana, latencias, nombres de pruebas previstas y observadas, resultados de validación e informe reproducible. Omitir credenciales y contenido de las solicitudes. Mostrar diferencias por par, mediana y rango por escenario y arquitectura. Probar el informe sin conexión con muestras ausentes, duplicadas y contadores reiniciados.

## Aceptación y despliegue

1. **Corrección ante todo.** Ejecutar las pruebas afectadas junto a cada implementación, luego `dev/cargo test` y las pruebas de integración desechables correspondientes. Incluir las selecciones de regresión integrada y extendida con los mismos nombres previstos en A y B. Conservar el historial. Para el nuevo valor predeterminado, comparar con el entorno A equivalente activado de forma explícita. Comprobar los nombres previstos antes de iniciar para evitar selecciones incompatibles. Exigir que se ejecute y pase cada comprobación nueva. Rechazar fallos nuevos, registros ausentes, efectos duplicados, escrituras obsoletas, pérdida de controles de acceso, fugas o colas sin límites.
2. **Verificar el comportamiento en reposo.** En reposo y sin fallos, exigir cero comprobaciones periódicas en watches sin protección ni marcadores, cero listados periódicos de agregación sin delegaciones tras inicializar y cero registros repetidos de controladores sanos sin cambios. Objetivo de al menos un 90 % menos de recorridos del registro por nodo y un 90 % menos de sondeos de logs en reposo por lector activo durante 15 minutos. Usar el recuento de A de cada par como denominador. Si A es cero, exigir cero en B e informar de los recuentos absolutos. Informar por separado del trabajo necesario de salud, metadatos y recuperación. Verificar que las integraciones desactivadas no añadan tareas ni vigilancias dedicadas.
3. **Conservar la capacidad de respuesta.** Objetivos p95 propuestos de 500 ms para registrar un controlador local sano, 1 s para una actualización válida de autenticación local y 100 ms para una línea ya escrita en un flujo local en reposo. Preservar los plazos de seguridad actuales y exigir la recuperación de una salida CRI perdida dentro del intervalo anterior de 3 s más el tiempo medido de RPC. Validar la recuperación desactivando deliberadamente la ruta rápida.
4. **Decidir con datos pareados.** Para cada métrica usar la mayor diferencia absoluta entre pares A/A como umbral inicial de ruido. Afirmar una mejora solo si la mediana de las diferencias pareadas supera ese umbral y coincide la dirección de al menos el 80 % de los pares. Investigar regresiones repetibles de CPU, memoria, rendimiento o latencia en percentiles altos antes de aceptar una etapa. Si el ruido oculta un cambio, alargar la ventana o añadir pares e informar que el resultado no es concluyente hasta resolverlo. Informar por separado de la reducción de sondeos y del ahorro medido de CPU.
5. **Validar los valores predeterminados.** En un nodo compatible recién instalado, la ejecución sin opciones debe mostrar las tres capacidades y superar la instalación posterior. El coste máximo adicional propuesto en reposo frente a B con las tres desactivadas es 1 MiB de PSS del núcleo y 0,02 puntos porcentuales de un núcleo de CPU por nodo. Comprobar cada función por separado. Exigir que la mediana del incremento pareado más el margen de ruido A/A quepa en cada presupuesto. Si el ruido por sí solo supera un presupuesto, mejorar la precisión antes del despliegue. Mantener las comprobaciones de capacidad de la [especificación 16a](16a-capacity-benchmarks.md) e informar por separado de incumplimientos anteriores.

Publicar cada cambio por separado tras sus comprobaciones. Si falla, revertir ese cambio, conservar el entorno de prueba y reproducir el fallo. Ejecutar la matriz combinada antes de publicar los valores predeterminados nuevos. Publicar por separado el coste medido sin controlador, con controlador en reposo y con una carga activa.


## Pruebas específicas de cargas en reposo

Ejecutar las mismas pruebas nativas en cada revisión. El commit `5815a407`
añade las pruebas a la implementación anterior. La ejecución corta verifica
el comportamiento. Para contar operaciones, ampliar el período de medición.

```sh
SPEC18_QUIET_SECONDS=62 dev/cargo test --lib spec18_quiet -- --nocapture --test-threads=3
```

Exigir tres pruebas aprobadas y cuatro registros JSON `spec18-quiet`. Contar
las RPC de un controlador CSI registrado y de un contenedor con su sandbox,
los informes de un registro CSI vacío y las verificaciones de metadatos de
un archivo de autenticación local. Las pruebas usan sockets Unix privados,
servicios gRPC simulados, un proceso real y la sustitución atómica de un
archivo. El flujo CRI omite deliberadamente el evento de salida. Separar la
preparación de la actividad en reposo y medir la confirmación de la salida
y la recarga tras el período de medición. Los recuentos no permiten deducir
ahorros de CPU o memoria.

### Resultados en reposo en Fedora

En Fedora Linux amd64 pasaron las tres ejecuciones en serie de cada revisión.
Cada prueba observó 62 s de reposo. Para repetir la comparación en serie, usar
el comando anterior con `--test-threads=1`. Los recuentos excluyen la
preparación y la recuperación. La referencia `5815a407` dio los mismos
recuentos en las tres ejecuciones. La última columna muestra cada ejecución de
`f1ef7784` en orden.

| Operación por 62 s | Referencia | Muestras finales |
| --- | ---: | ---: |
| Llamadas de listado CRI de contenedores y sandboxes en conjunto | 40 | 4, 4, 4 |
| Informes de inventario CSI vacío | 2 | 0, 0, 0 |
| RPC del controlador CSI registrado | 36 | 16, 16, 14 |
| Comprobaciones de metadatos de autenticación | 12 | 2, 2, 2 |

Se mantuvieron las 12 llamadas a `NodeGetInfo` y los dos informes no vacíos
por muestra. Las llamadas a `GetPluginInfo` y a `NodeGetCapabilities` pasaron
de 12 a una o dos por método. La prueba CRI no hizo consultas de estado en
reposo. La referencia detectó la salida omitida deliberadamente con dos
llamadas de listado en 795,502, 800,612 y 801,573 ms. La versión final usó una
llamada a `ContainerStatus` en 2,029, 2,000 y 2,040 ms. La salida se provoca a
un tiempo fijo desde el arranque y los tiempos de referencia dependen del
momento del ciclo de sondeo en que ocurre. Iniciar la vigilancia de procesos
Linux cuesta dos consultas detalladas de estado por intento en ejecución y
mantiene un descriptor durante la vigilancia.

Las recargas de autenticación tardaron 1,882, 2,920 y 1,850 ms en la
referencia y 2,762, 1,877 y 1,814 ms en la versión final.

En una prueba paralela independiente, cuatro de las cinco muestras de
referencia recurrieron al temporizador al detenerse el runtime de Tokio de
otra prueba. Una revisión intermedia también agotó el plazo de retirada de
CSI. La versión final aísla los lectores por runtime y superó tres pruebas
paralelas. Las pruebas cubrieron el cierre del runtime, un PID ausente, la
reparación del CSINode, la recuperación de enlaces simbólicos y la
autenticación HTTP. Las muestras cuentan operaciones en pruebas locales. No
demuestran mejoras de rendimiento, latencia de cola ni ahorros de CPU o
memoria en producción.

## Ejecución en Fedora

La herramienta [spec18.py](../../../bench/spec18.py) usa máquinas KVM nuevas.
Para cada binario amd64 y su shim, entrena PGO por separado con una unidad de
generación de código y nivel `s`. Conserva los mapas de roles y los recibos.
Usa `python3 bench/spec18.py run --help` para las rutas, revisiones y la imagen
verificada. Sin filtros mide tres pares de control y cinco por comparación.
Repite con `--pods 1`, `5` y `20`, con `--watches 1` y `100`, y con
`--seconds 900`. Para comparar una combinación usa `--scenario mask-0` hasta
`mask-7` junto con `--scenario noise`. El orden de bits es CSI, DRA y plugins
de dispositivos. `python3 bench/spec18.py report DIRECTORIO` valida las rondas
y genera el resumen sin conectarse al clúster. Ejecuta las pruebas de plugins
por separado con `SPEC18_VERIFY_DEFAULTS=1` en el candidato. Los resultados
del ensayo básico no demuestran el funcionamiento de los controladores.
Usa `--diagnostic` en una ejecución separada para registrar en
`diagnostics.json` la variación de los contadores de cada ensayo. Si la base
no ofrece instrumentación, el conjunto queda vacío. La máquina cuenta las
aperturas y cierres del directorio de registro en ambas versiones. Varias
aperturas simultáneas pueden agruparse. Informa de ellas por separado del
contador de exploraciones de la aplicación. Un histograma privado de tracefs
cuenta los eventos `sched_wakeup` de los hilos del servicio. Si el sistema
no admite trazas o cambia el conjunto de hilos, el informe recoge el motivo
en lugar de una tasa. El escenario `defaults` usa datos nuevos en ambas versiones.

Ejecuta `--scenario upgrade` por separado. Ambas máquinas arrancan A sin
opciones y guardan un marcador. Una reinicia A y la otra cambia a B, también
sin opciones. La máquina comprueba los UID originales del Node y del
ConfigMap, ambos archivos de política y las tres opciones efectivas. Las
tres integraciones deben permanecer desactivadas en ambas máquinas.

Para la prueba combinada, usa un `BENCH_WORK` nuevo y exporta
`SPEC12_PROFILE=csi` y `SPEC18_VERIFY_DEFAULTS=1`. Tras ejecutar
`bench/spec12-cluster.sh up`, ejecuta lo siguiente desde el repositorio.
Finaliza con `bench/spec12-cluster.sh down` aunque falle la prueba.

```bash
KUBECONFIG="$BENCH_WORK/spec12.kubeconfig" DRA_NODE=lk2 \
  DRA_RESTART_HOOK="$PWD/bench/spec12-cluster.sh" SPEC18_MIXED=1 \
  bench/dra-e2e.sh litek8s
```

El consumidor DRA escribe el UID de su Pod en un volumen CSI en lk2. La
prueba del plugin de dispositivos asigna dispositivos en ese nodo y reinicia
su agente. Tras el traspaso, el siguiente consumidor DRA debe leer los
mismos bytes. Mantén esta prueba de mayor tamaño separada de las mediciones
en reposo de la máquina pequeña.

Para comparar casos de Kubernetes usa `compat/conformance_runner.py --non-conformance`
con las mismas selecciones y semillas en A y B. Define `KUBECONFIG`
explícitamente para cada entorno local de la Spec 12. Solo para A, exporta
`SPEC12_REQUIRE_PLUGINS=1` antes de crear el entorno y pasa
`--spec18-baseline "$BASE" --revision 6524ecf1dc68635fbc8d5d74c65fd371bd8aaa8a`
al ejecutor con el mismo `BENCH_WORK` absoluto. A carece de las anotaciones
de capacidades. La comprobación valida los binarios en ejecución, opciones,
sockets, anotaciones DRA y propietarios de los CSINodes. Omite esas opciones
en B. Usa el entorno básico para `csi-absent` y `dra`. Esta última prueba
el plano de control con dispositivos simulados y sin plugin de nodo. Usa
el perfil CSI con `SPEC12_CSI_DEFAULT=1` para hostpath y el perfil
containerd para CRI.
