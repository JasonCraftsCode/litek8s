# Especificación 16b · Capacidad y presión de los nodos

**Implementación y verificación** · [Hoja de ruta y pruebas comunes](16-production-and-agents.md)

**Antes de integrar** — [16a](16a-capacity-benchmarks.md)

## Solicitudes efectivas

Para cada recurso se compara la suma de aplicaciones y contenedores de inicio reiniciables con cada contenedor de inicio y sus auxiliares reiniciables anteriores. La sobrecarga del Pod se suma al máximo una sola vez. Una aplicación de 64 MiB con un auxiliar de 16 MiB y 8 MiB de sobrecarga necesita 88 MiB. Un contenedor de inicio posterior de 96 MiB eleva el máximo a 120 MiB. Los Pods residentes conservan los recursos aún ocupados durante el cambio de tamaño. La cuota contabiliza los límites por separado.

## Diagnóstico y reservas del nodo

Consulta `kubectl get node NAME -o json`. El agente informa por separado de la capacidad total y asignable. Las tres condiciones de presión contienen mensajes JSON con los recursos disponibles, las reservas en bytes y milésimas de núcleo, el espacio y los inodos de los sistemas de archivos. Una medida ausente vale null, se omite la capacidad desconocida y la presión sin datos figura como `Unknown`. Una condición activa se mantiene ante errores de muestreo.

En Linux con los componentes integrados, el agente mide memoria, CPU, límites de cgroup v2 y sistemas de archivos de imágenes, capas de escritura, registros y volúmenes temporales. Cuenta cada dispositivo una sola vez y usa la capacidad del menor sistema de archivos cuando hay montajes independientes. El perfil CRI consulta a containerd los montajes de imágenes y capas de escritura y mide registros y volúmenes locales. Se desconoce la capacidad de almacenamiento si CRI no identifica el sistema de archivos de imágenes. Containerd gestiona la limpieza de imágenes. Docker anuncia la CPU y la memoria del daemon. Se desconocen su almacenamiento y presión actual porque puede ejecutarse en otra máquina.

Configura las reservas en el servidor con nodo local o en el agente. Por ejemplo, `--system-reserved=cpu=50m,memory=64Mi --kube-reserved=cpu=25m,memory=32Mi --eviction-reserved=memory=32Mi,ephemeral-storage=64Mi`. Las reservas del sistema y del orquestador valen cero por defecto. El ejemplo muestra las reservas de desalojo predeterminadas. Cada opción sustituye su lista completa. La capacidad asignable descuenta cada reserva una vez sin bajar de cero. Drena el nodo antes de cambiar las reservas. Si falta margen, restaura las opciones anteriores con el nodo drenado, reinicia el agente, verifica la capacidad asignable y la presión y vuelve a habilitar la asignación.

## Presión y desalojo

El agente toma muestras cada diez segundos independientemente de los latidos. Publica las transiciones de inmediato y actualiza el diagnóstico cada minuto. Se activa la presión por falta de memoria o espacio en disco, menos del 2% de inodos libres o menos de 32 PID disponibles. Para recuperarse debe superar el umbral en un 25% durante un minuto continuo. Con crun, si el núcleo termina un proceso por falta de memoria fuera del límite del propio contenedor, la siguiente muestra activa la presión de memoria aunque el núcleo ya haya liberado memoria. El monitor lo indica con `nodeOOM`. Ese evento por sí solo no causa otro desalojo. El agente ejecuta primero el recolector de imágenes integrado y elimina los registros archivados vencidos según la política de retención configurada. Si la próxima muestra sigue bajo el umbral o indica otra terminación por falta de memoria del nodo, desaloja un Pod por vez. Primero selecciona los Pods que exceden sus solicitudes, luego las prioridades menores y los excesos mayores. El cálculo de disco incluye registros activos, volúmenes temporales en disco y capas de escritura de crun con recorridos acotados. El desalojo por presión marca la fase `Failed` y el motivo `Evicted` independientemente del mantenimiento voluntario.

La opción `--require-node-limit` acepta `pids`, `scratch` e `io`. Solo crun con el controlador PID de cgroup v2 admite la garantía de la anotación de PID por contenedor. Ningún runtime admite actualmente límites estrictos obligatorios de espacio temporal o E/S. Exigir un control incompatible impide el arranque. Las solicitudes de almacenamiento efímero reservan capacidad para la asignación.

## Prueba en un nodo Linux desechable

Ejecuta [la prueba de presión](../../../bench/node-pressure-e2e.sh) como root en el [host pequeño](../../../CONTRIBUTING.md#small-host-fixture) con kubectl, jq, crun y util-linux. Pasa la ruta absoluta del binario Linux candidato. La prueba aísla la red y los montajes, simula medidas de memoria ausentes y bajas, escasez de espacio en disco, inodos y PID, y verifica el desalojo, el acceso a la API, la renovación del Lease, el bloqueo de la asignación y la recuperación estable.

## Código y pruebas

[`src/kube/agent/pressure.rs`](../../../src/kube/agent/pressure.rs) · [`src/kube/resources.rs`](../../../src/kube/resources.rs) · [`src/kube/agent/mod.rs`](../../../src/kube/agent/mod.rs) · [`src/kube/controllers/scheduler.rs`](../../../src/kube/controllers/scheduler.rs) · [`src/kube/quota.rs`](../../../src/kube/quota.rs) · [`src/kube/resize.rs`](../../../src/kube/resize.rs)
