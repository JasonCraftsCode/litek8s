# Runtimes externos de Pods y redes

El entorno de ejecución integrado, la red y las políticas permanecen como predeterminados. Los nodos Linux con privilegios pueden unirse a containerd con una CNI de propiedad del entorno de ejecución, o a crun con una CNI directa. Utilice un directorio de datos de nodo nuevo para un cambio en la propiedad del entorno de ejecución o de la red. Drene el nodo y complete la eliminación de sus antiguos contenedores y volúmenes antes de volver a unirse con el nuevo perfil.

El servidor de API y sus agentes deben utilizar la misma red Pod y el mismo perfil de políticas. litek8s asigna a cada nodo su CIDR de Pod. Configure la red seleccionada para que solo se asignen direcciones desde ese CIDR y para establecer la comunicación entre los nodos. litek8s continúa sirviendo Kubernetes DNS y gestionando su proxy de servicios. Mantenga los proxies de servicios externos desactivados con estos perfiles.

## Monitor independiente de crun

Los paquetes de Linux y las imágenes de invitados colocan `litek8s-shim`
junto a `litek8s`. Instale ambos archivos de la misma versión en los nodos
crun y en los hosts de la API Docker. Un controlador sin cargas locales
puede funcionar por sí solo. El agente inicia un monitor por contenedor
para los registros, las conexiones y el estado de salida. Si el monitor
falta o no se puede ejecutar, el inicio falla. El agente nunca busca en
`PATH` ni ejecuta el servidor completo como sustituto.

Los monitores activos sobreviven a reinicios y actualizaciones del agente.
Los contenedores nuevos usan el ejecutable instalado. Para comprobar un
monitor, consulte `shim.pid` en el directorio del contenedor y ejecute
`readlink /proc/<pid>/exe`. Tras una actualización atómica, un monitor
anterior puede mostrar un inodo eliminado.

En los Pods de crun, los metadatos nuevos del sandbox y del contenedor
seleccionan el monitor independiente con el formato de estado de versión 1.
Antes de crear la carga, el auxiliar publica `monitor.json` en su directorio.
El registro vincula el sandbox, el ID de contenedor y el intento con el PID,
el ID de arranque, la hora de inicio del proceso y el dispositivo e inodo
del ejecutable. Si el Pod comparte el espacio de PID, el directorio del
sandbox guarda el registro de PID 1. Conserve los registros con sus
directorios. El agente rechaza versiones desconocidas e intentos que no
coincidan. Restaure un par de binarios compatible antes de reintentar.
Nunca borre un registro para forzar un reinicio.

Mientras el auxiliar publica su identidad, el intento permanece en el
inventario e impide inicios duplicados. Si se pierde la respuesta de inicio,
el agente solo reutiliza el intento si coinciden sus etiquetas y el digest
de la imagen resuelta. Si la etiqueta de imagen apunta a otra imagen, el
agente no reutiliza el intento aunque la especificación del Pod siga igual.

El agente sigue adoptando monitores anteriores que solo guardaban el PID.
Actualizar o revertir el par instalado afecta a los próximos inicios.
Los auxiliares activos conservan el ejecutable original hasta que terminan.
Drene el nodo para sustituirlos de inmediato. El monitor v1 recoge los
registros y el estado de salida. Si muere, el agente detiene la carga
restante, espera a que se vacíe el cgroup, elimina el estado residual de crun
y libera el sistema de archivos raíz y los montajes subPath. Los registros
siguen disponibles. Sin estado de salida, el intento devuelve el código 255.
La conexión interactiva y el cambio de tamaño del TTY usan el socket v1.
Los monitores anteriores del host solo permiten seguir los registros.

### Registros de contenedores y sesiones de conexión

Configure estas variables de entorno en el agente del nodo o en el servicio
Docker integrado. Se aplican al iniciar cada contenedor, también en las
microVM integradas. Una configuración no válida impide el inicio. Los
monitores en ejecución conservan sus ajustes.

| Variable | Valor inicial | Intervalo |
|---|---|---|
| `LITEK8S_CONTAINER_LOG_MAX_SIZE` | `10Mi` | De 64 KiB a 64 MiB, en bytes o con `Ki` o `Mi` |
| `LITEK8S_CONTAINER_LOG_MAX_FILES` | `2` | De 1 a 32 incluido el archivo activo, hasta 64 MiB en total |
| `LITEK8S_CONTAINER_LOG_PARTIAL_FLUSH_INTERVAL` | `500ms` | De 100 ms a 60 s, o `0s` para desactivarlo |
| `LITEK8S_ATTACH_IDLE_TIMEOUT` | `4h` | De 1 s a 168 h, o `0s` para desactivarlo |

Use números enteros con `ms`, `s`, `m` o `h` para las duraciones. Cada flujo de
salida escribe un registro CRI parcial tras la pausa configurada. Los saltos
de línea y la salida de attach siguen siendo inmediatos. Si un cliente no
puede recibir la salida pendiente durante 60 segundos, se desconecta incluso
si se desactiva la caducidad por inactividad. Los plazos se aplican al socket
de attach del monitor, incluido Docker y el invitado. No cambian los de exec.

El monitor rota `log` a `log.1`, después a `log.2` y así sucesivamente. Al
terminar espera hasta cinco segundos para sincronizar el archivo activo
antes de escribir `exit.json`. Guarda el último error en `shim.error` en
el directorio del contenedor.

Para la rotación externa en Linux, cambie el nombre del archivo activo desde
el directorio del contenedor y conéctese al socket de uso exclusivo del
propietario. Por ejemplo, con `socat` instalado y un nombre de archivo único,

```sh
mv log "archived-$(date +%s)" && test "$(socat -T 5 - UNIX-CONNECT:reopen.sock </dev/null)" = ok
```

Comprima o elimine el archivo únicamente después de recibir `ok`. Si falla
la reapertura, el descriptor original sigue activo. Los archivos externos
quedan fuera de la retención y del historial integrados. El socket del
invitado está dentro de la VM y el nodo no puede reabrirlo directamente.

En cada arranque, crun integrado establece `oom_score_adj` en los
contenedores normales y de inicio según la clase de QoS del Pod. Para
Burstable usa la solicitud de memoria concedida y la capacidad del nodo.
Un cambio de recursos que reinicia el contenedor recalcula el valor.
Los procesos en ejecución conservan su valor actual. Los ajustes negativos
para Pods Guaranteed y críticos para el nodo requieren `CAP_SYS_RESOURCE`
en el espacio de nombres de usuario inicial. Sin ese permiso el proceso
hereda el valor del runtime.

Con cgroup v2, el monitor registra los incrementos de `oom_kill` en `oom.json`
junto al registro aunque el proceso principal sobreviva. El nodo comprueba
la presión cada diez segundos y, si los eventos están activos, informa de
los incrementos en contenedores activos mediante avisos `OOMKill` del Pod.
Un contenedor puede terminar entre muestras. Los contadores identifican el
cgroup y no permiten identificar el proceso exacto.

El nodo también comprueba los límites positivos de `ephemeral-storage`
de los contenedores normales y de inicio reiniciables en Pods no críticos
de crun. Cada diez segundos mide los bloques de archivos asignados en la
capa de escritura actual y los registros gestionados. Si el contenedor
supera su límite, el nodo desaloja el Pod aunque tenga espacio libre.
La comprobación es periódica y recorre hasta 10 000 entradas y 64 niveles
de directorios. Puede subestimar el uso de árboles mayores y de archivos
eliminados aún abiertos. Los volúmenes compartidos y las capas de la
imagen quedan fuera del cálculo por contenedor.

## RuntimeClass

Un Pod sin `runtimeClassName` usa el runtime predeterminado del nodo. Si el Pod indica una `RuntimeClass`, el agente pasa su `handler` al runtime CRI externo, que debe tenerlo configurado. Los nodos con crun o Docker aceptan `crun` o `docker`, respectivamente. Si el handler no está disponible en el nodo asignado, falla la creación del sandbox y el agente emite `FailedCreatePodSandBox`. Define `scheduling.nodeSelector` en la clase para seleccionar los nodos que ofrecen ese handler. El agente comprueba los selectores antes de crear el sandbox, incluso para Pods vinculados directamente a un nodo.

El planificador incluye la sobrecarga de CPU, memoria y recursos extendidos al comprobar la capacidad del nodo. ResourceQuota suma la sobrecarga fija de los recursos del Pod sujetos a la cuota.

### Perfil de prueba de microVM dedicadas

En Linux amd64 con privilegios, instala los recursos de invitado y el ejecutable auxiliar de Dragonball de la misma versión. Inicia el agente con `--enable-microvm` y usa la red de crun, las políticas y el plano de datos de Services integrados. El agente verifica los recursos instalados y comprueba KVM, TAP y cgroup v2 antes de habilitar el handler `microvm`. Para artefactos de desarrollo, `--microvm-assets` y `--microvm-helper` aceptan rutas absolutas.

Después de superar la comprobación, un administrador puede asignar al Node la etiqueta protegida `litek8s.dev.node-restriction.kubernetes.io/microvm=true`. Usa esa etiqueta en `scheduling.nodeSelector` de la RuntimeClass con handler `microvm`. El agente comprueba la etiqueta actual antes de crear un sandbox, incluso para Pods vinculados directamente. El plano de control retira la etiqueta cuando el agente deshabilita las microVM o informa que ya no se cumplen las comprobaciones. Cuando el nodo se recupera, un administrador puede restablecer la etiqueta.

Para probarlo en un servidor nuevo con el paquete de Linux amd64 instalado, habilita el agente local.

```sh
sudo litek8s install server --enable-microvm
```

En el contexto de administración del clúster de prueba, asigna a `NODE` el nombre del nodo que superó la comprobación. Crea la clase y añade `runtimeClassName: microvm` a la especificación del Pod o a `spec.template.spec` en un Deployment.

```sh
kubectl label node "$NODE" litek8s.dev.node-restriction.kubernetes.io/microvm=true
kubectl apply -f - <<'YAML'
apiVersion: node.k8s.io/v1
kind: RuntimeClass
metadata:
  name: microvm
handler: microvm
scheduling:
  nodeSelector:
    litek8s.dev.node-restriction.kubernetes.io/microvm: "true"
YAML
```

Comprueba que el identificador del contenedor empieza por `microvm://` y que el identificador de arranque difiere del del host. En una imagen con `cat`, usa `kubectl exec "$POD" -- cat /proc/sys/kernel/random/boot_id`. Si la clase no está disponible, revisa los eventos del Pod y la etiqueta del nodo. El agente nunca sustituye la VM por un contenedor de proceso.

El perfil de prueba usa una VM por Pod. Acepta `emptyDir` en disco y en memoria, archivos proyectados del Pod y reclamaciones de sistemas de archivos con el almacenamiento local integrado. Los volúmenes en memoria son montajes tmpfs del invitado que los contenedores del Pod comparten y conservan al reiniciarse. Su tamaño está limitado por el presupuesto de memoria del invitado, el límite de memoria efectivo del Pod y el `sizeLimit` del volumen cuando se configura. El perfil rechaza los espacios de nombres y dispositivos del host, los contenedores con privilegios, los sysctls personalizados, los ajustes de AppArmor y SELinux, los perfiles seccomp `Localhost`, la propagación de montajes, `hostPath`, CSI, los volúmenes de imágenes y los volúmenes efímeros genéricos. El cambio de recursos en caliente queda fuera de este perfil de prueba. Drena los Pods de microVM antes de deshabilitar el backend o sustituir los recursos de la versión instalada.

La admisión registra el handler dedicado. Si se elimina la RuntimeClass o se vuelve a crear con otro handler, el Pod no puede iniciar un sandbox de sustitución con ese handler. El invitado dedicado conserva el primer ID de sandbox y el UID del Pod durante todo el arranque, incluso después de un fallo de configuración.

Las anotaciones `litek8s.dev/run-id` y `litek8s.dev/attempt-id` identifican [ejecuciones de agentes](specs/16j-agent-runs.md). Cualquiera de ellas exige una RuntimeClass dedicada con el handler `microvm`. El nodo exige además el backend integrado y la protección de red para cargas no confiables. Estas anotaciones no otorgan permisos. El perfil de prueba aún requiere validar la política del host y el control de salida por TAP antes de admitir ejecuciones reales de agentes no confiables.

### Perfil de prueba de microVM compartidas

El handler `microvm-shared` asigna sandboxes de Pod independientes a una microVM por nodo apto y grupo. Este perfil está pensado para servicios de confianza. Usa la etiqueta protegida de microVM en el selector de la clase y fija ambas revisiones de un Deployment al mismo nodo para realizar la actualización en la microVM existente.

Un administrador define un grupo creando una RuntimeClass con `handler: microvm-shared` y estas anotaciones.

| Anotación | Valor |
| --- | --- |
| `litek8s.dev/microvm-shared-namespace-uid` | El UID de `metadata.uid` del Namespace autorizado. |
| `litek8s.dev/microvm-shared-cpu` | Una cantidad positiva de CPU en milinúcleos enteros, hasta 255 CPU, como `1500m`. |
| `litek8s.dev/microvm-shared-memory` | Una cantidad positiva de memoria en bytes enteros, como `512Mi`. |
| `litek8s.dev/microvm-shared-idle-seconds` | El periodo de retención en inactividad, en segundos. Usa `0` para eliminar una microVM en cuanto quede vacía. |

El invitado aplica los límites de CPU y memoria del grupo al conjunto de contenedores de sus miembros. El supervisor del invitado y los procesos shim se ejecutan fuera de ese conjunto. Un miembro puede consumir la capacidad libre hasta sus propios límites. Configura límites por contenedor para proteger las demás cargas.

Los UID de la RuntimeClass y del Namespace identifican el grupo. La autorización y los límites son inmutables. Para cambiarlos se requiere una RuntimeClass nueva. Volver a crear el Namespace requiere una autorización nueva, aunque conserve el mismo nombre. La admisión rechaza los Pods de microVM compartidas en los namespaces con las etiquetas `litek8s.dev/isolation: untrusted` o `litek8s.dev/isolation: isolated`.

La red del invitado compartido usa una interfaz macvlan VEPA con IPv4 por Pod. Requiere aprendizaje de direcciones MAC y reenvío de retorno en el puerto TAP del puente del host, entrega mediante virtio-net para las direcciones MAC de los miembros y aplicación de NetworkPolicy en el host al tráfico entre Pods del mismo TAP.

Dimensiona el grupo para las réplicas activas y las réplicas adicionales que permite el Deployment. Si un Pod carece de una solicitud efectiva de CPU o memoria para su carga, reserva 25m de CPU o 16 MiB de memoria para el recurso omitido, más la sobrecarga fija correspondiente. El planificador contabiliza el grupo una vez por nodo, incluso durante el periodo de inactividad de la VM. La reserva de CPU del host es la capacidad del grupo con un mínimo de 250m. Redondea la capacidad de memoria al siguiente MiB entero, añade 64 MiB para el sistema invitado con un tamaño mínimo de 256 MiB para el invitado y suma 64 MiB para el proceso auxiliar del host. Por ejemplo, un grupo de 96 MiB reserva 320 MiB en el nodo. El agente publica las reservas activas en la anotación `litek8s.dev/microvm-shared-reservations` del Node. Tras apagar la VM, el planificador puede tardar hasta el siguiente latido del agente en detectar la capacidad liberada. Un fallo de la VM afecta a todos los Pods del grupo en ese nodo.

### Inspección y mantenimiento de nodos con microVM

El protocolo de invitado v2 comprueba el ID de arranque en cada operación del sandbox, incluidos los flujos. El protocolo de control del VMM sigue en la versión 1. Drena los invitados v1 antes de actualizar. Si el agente rechaza una VM activa por un cambio de recursos, restaura el paquete original y drénala. Si falla la verificación de propiedad, conserva el diario y las reservas de IPAM. Comprueba el UID del Pod, la generación de la VM y la dirección reservada antes de reintentar. La pérdida de conexión por sí sola no confirma que la VM haya terminado.

Para una VM dedicada, el agente toma el mayor valor entre la solicitud y el límite efectivos de memoria del Pod, lo redondea al MiB superior y añade 64 MiB para el sistema invitado. El mínimo del invitado es de 256 MiB. Si faltan ambos valores, el invitado recibe 256 MiB. El cgroup del VMM añade otros 64 MiB. La capacidad de CPU en régimen estable es de al menos 250m. Estas reglas de asignación corresponden al perfil de prueba. Usa mediciones del nodo para fijar la sobrecarga de RuntimeClass antes de planificar la densidad de las cargas.

Cada VM dedicada reserva al menos 320 MiB en el host. Usa nodos con al menos 2 GiB de RAM para las pruebas de microVM. En un nodo KVM desechable recién creado, usa [la prueba de capacidad](../../bench/spec15-dedicated.sh) con `SPEC15_CAPACITY_ONLY=1` para reservar toda la memoria asignable salvo 480 MiB y comprobar que el segundo Pod espere hasta que se elimine la primera VM. Prueba los dos invitados en un nodo nuevo sin esa reserva. Ejecuta las pruebas del modo compartido por separado con `SPEC15_SHARED_ONLY=1`.

El planificador integrado reserva el presupuesto de CPU y memoria del host de cada VM dedicada antes de asignar el Pod. La asignación directa requiere un nodo registrado. Para cambiar el presupuesto de una VM ya asignada, reemplaza el Pod. La sobrecarga de RuntimeClass se fija al admitir el Pod.

Para comprobar la comunicación entre nodos, ejecuta [la prueba de red superpuesta](../../bench/spec15-overlay.sh) desde una máquina aislada con un kubeconfig exclusivo, el UID esperado de kube-system, una configuración SSH privada, los nombres de dos nodos aptos y un directorio de resultados nuevo. Comprueba la identidad de los invitados, las transferencias por WireGuard, el DNS de los Services, NetworkPolicy y la limpieza de recursos.

Consulta los errores del sandbox con `kubectl describe pod` y el uso de los contenedores del invitado con `kubectl top pod --containers`. El host publica `litek8s_microvm_cpu_usage_seconds_total`, `litek8s_microvm_memory_working_set_bytes` y `litek8s_microvm_oom_kills_total` por nodo e identificador de VM. El conjunto de trabajo del host ya incluye la memoria residente del invitado. Sumar el de los contenedores a ese valor contabilizaría la memoria dos veces.

El archivo de versión para Linux amd64 instala el ejecutable auxiliar en `bin/litek8s-microvm-vmm` y los recursos del invitado en `share/litek8s/microvm`. Al crear el paquete se comprueba el ejecutable de la imagen de solo lectura del invitado. El agente contrasta los archivos instalados y su propio ejecutable con el manifiesto del paquete. Un fallo al arrancar genera `FailedCreatePodSandBox`. Consulta los registros del agente para ver el error de KVM, cgroup, TAP, los recursos del invitado o su arranque. Para instalar otra versión, marca el nodo como no planificable, drena los Pods de microVM y espera a que salgan las microVM compartidas inactivas. Instala el binario, el ejecutable auxiliar y los recursos del mismo archivo de versión. Reinicia el agente con `--enable-microvm`, verifica las comprobaciones y restablece la etiqueta de aptitud antes de volver a admitir Pods en el nodo. Conserva los datos del nodo y de los volúmenes persistentes locales durante el procedimiento.

El perfil de prueba incluido para Linux amd64 usa el kernel de Alpine `6.18.67-0-virt`. En la comparación del 14 de diciembre de 2026, Kubernetes v1.37.3 con containerd v2.3.8 y Kata 4.4.0 Dragonball ejecutó el kernel `6.18.62`. Pasaron diez de las doce pruebas de referencia. Fallaron el montaje de un subPath en memoria y el reenvío de puertos a la interfaz de bucle local del invitado. Estos resultados solo corresponden al entorno de referencia.

La comparación con Kubernetes upstream y Kata utiliza un entorno de prueba KVM desechable y verifica la identidad del sandbox de Kata, del proceso KVM y del arranque del invitado. [Procedimiento de comparación con versiones fijadas](../../bench/SPEC15-KATA.md)

## SELinux en nodos Linux

En nodos en modo obligatorio, instala la política dirigida y los contextos de
contenedores de la distribución (`selinux-policy-targeted`, `container-selinux`
y `policycoreutils` en Fedora). Usa sistemas de archivos con atributos
`security.selinux`. El agente necesita permiso para validar contextos en
selinuxfs, montar volúmenes y etiquetar sus propios archivos. Comprueba
`getenforce`, `sestatus`, `ps -eZ` y `ls -Zd` en el nodo. Ante una denegación,
mantén la política activa y conserva las etiquetas del árbol del host.

* crun directo requiere `+SELINUX` en `crun --version`.
* Para containerd 2.x, configura `enable_selinux = true` en
  `[plugins.'io.containerd.cri.v1.runtime']` con las 1024 categorías habituales.
  Comprueba `enableSelinux` en `crictl info` tras reiniciar containerd. El agente
  verifica el estado detallado de CRI antes de iniciar cargas etiquetadas.
* Linux sin SELinux conserva el comportamiento del runtime y de AppArmor.
  Las opciones explícitas de SELinux requieren un runtime compatible. Una
  política activa en modo permisivo impide iniciar cargas etiquetadas. El
  perfil de microVM sigue sin admitirlas.

El agente usa los contextos de proceso y archivo instalados. Las opciones
`securityContext.seLinuxOptions` del contenedor sustituyen todas las del Pod.
Conserva el directorio de datos de los Pods entre reinicios. Contiene las
reservas MCS privadas, incluido el nivel compartido por el sandbox y los
contenedores sin nivel propio. Usa un único asignador por almacén del runtime.
Coordina los niveles explícitos y el acceso al almacenamiento entre nodos.
Los contenedores con privilegios pueden eludir el aislamiento MCS. Un nivel
puede seleccionar la etiqueta del volumen aunque containerd ejecute el proceso
con `spc_t:s0`. Se rechaza la petición de un dominio confinado con privilegios.

### Registro de sistemas de archivos dedicados

En un nodo Linux con SELinux en modo obligatorio y crun o containerd, dedica
cada sistema de archivos a un PV y un solo nodo. Restringe la programación a
ese nodo. Mantén el directorio del nodo reservado al agente. Como root, crea
el registro correspondiente en `--node-dir` con modo 0700. Instala de forma
atómica un archivo normal `<metadata.uid del PV>.json` de root con modo 0600.
Nunca permitas que un Pod escriba en el registro. La autorización solo cubre
el origen exacto. Elimínala tras detener al consumidor y desmontar el volumen.
Borrar el registro no revoca un montaje activo.

* Para un PV local estático usa un dispositivo ext4 dedicado directamente en
  `/dev`, sin opciones de montaje y sin `local.fsType`. En `local-devices`
  registra la ruta directa y el UUID del sistema de archivos obtenido con
  `blkid`, por ejemplo
  `{"path":"/dev/vdc","uuid":"11223344-5566-7788-99aa-bbccddeeff00"}`.
  Este registro nunca autoriza el [formateo](local-volumes.md#dispositivos-locales-dedicados-en-linux). Rechaza un dispositivo ocupado o un
  UUID distinto.
* Para iSCSI con sesión ya iniciada usa un portal IPv4, un LUN,
  `ReadWriteOncePod`, `Retain` y un sistema de archivos compatible con
  ext4. Instala `iscsi-initiator-utils` en Fedora. El administrador gestiona
  la autenticación y el inicio y cierre de la sesión. Añade el campo
  `"iscsi":{"targetPortal":"10.0.0.2:3260","iqn":"iqn.2026-01.example:disk","lun":0}`
  al registro del dispositivo. Incluye `"readOnly":true` dentro de ese campo
  si figura en el PV. El agente verifica la sesión activa del kernel.
  No gestiona el descubrimiento, el inicio de sesión automático, secretos
  CHAP ni rutas múltiples.
* Ambos tipos de dispositivos usan un contexto SELinux de montaje verificado,
  `nodev` y `nosuid`. Requieren una única etiqueta de archivo compatible.
  Estos dispositivos no admiten la política recursiva. El agente inicializa
  `fsGroup` una vez en montajes de escritura y conserva un registro de
  recuperación fuera del sistema de archivos.

## iSCSI nativo en Linux

Usa un nodo Linux con privilegios de root, números de secuencia de
disco, iniciador TCP, enlaces por ruta de udev, util-linux y open-iscsi
(`iscsi-initiator-utils` en Fedora). Inicia iscsid y carga `iscsi_tcp`.
Reserva el destino completo para este nodo. Restringe el acceso en el
destino y usa una red privada de confianza. El agente comprueba el portal,
IQN, LUN e interfaz, pero no puede autenticar al servidor ni impedir
que otro equipo escriba. Nunca expongas al kernel un sistema de archivos
de origen desconocido.

Usa crun para bloques sin formato o sistemas de archivos. Para sistemas
de archivos también puedes usar containerd local con acceso al mismo árbol
de montajes. El agente prepara y comprueba el montaje o el enlace de
`subPath` antes de pasarlo a CRI. CRI no permite exigir `nosuid,nodev` en el
montaje del contenedor. Con containerd 2.3.5 y runc 1.5.2 esas opciones
solo se conservaron en el nodo. Usa crun si las necesitas dentro del
contenedor. Autoriza solo medios y cargas de confianza.

Prepara un único registro manual de open-iscsi para el portal IPv4 y el
IQN exactos en la interfaz TCP predeterminada. Deja la sesión cerrada.
Configura `node.session.nr_sessions=1`, `node.session.initial_login_retry_max=1`,
`node.conn[0].timeo.login_timeout=5` y
`node.session.timeo.replacement_timeout=10`. Verifica la detección
automática de LUN y `node.session.auth.authmethod=None`. El agente valida
el registro, inicia la sesión al usar el primer volumen y la cierra cuando
el último Pod libera todos los LUN. El administrador conserva el registro.
No se admiten el descubrimiento de destinos, CHAP, iniciadores personalizados,
rutas múltiples ni el formateo automático.

Para un PV estático usa `Retain`, `ReadWriteOnce` o `ReadOnlyMany`, el mismo
modo en el PV y la solicitud y afinidad con el nodo autorizado. Usa
`spec.iscsi` en el PV o `spec.volumes[].iscsi` para un sistema de archivos
en línea. Indica una IPv4 numérica en `targetPortal` (puerto 3260 por
omisión), un nombre `iqn.` y un LUN entre 0 y 255. Deja `fsType` vacío
o usa `ext4` para sistemas de archivos. Solo se montan sistemas ext4 y
ext2 existentes con UUID verificado mediante el controlador ext4. SELinux
requiere una etiqueta de montaje compatible entre consumidores. Para RWOP
con sesión previa sigue vigente el procedimiento anterior.

Como root, crea `<node-dir>/iscsi` con modo 0700. Verifica por separado
el medio, la capacidad en bytes y el UUID del sistema de archivos.
Instala de forma atómica un archivo de root con modo 0600 llamado
`<iqn>-<lun>.json`. Por ejemplo, `iqn.2026-01.example:disk-0.json`
puede contener

```json
{
  "pv_uid": "06c980e9-4347-48cf-b79b-b59b5efea7a2",
  "target": {"targetPortal": "192.0.2.1:3260", "iqn": "iqn.2026-01.example:disk", "lun": 0},
  "mode": "Filesystem",
  "bytes": 67108864,
  "uuid": "11223344-5566-7788-99aa-bbccddeeff00"
}
```

* Para un volumen en línea sustituye `pv_uid` por `"namespace": "example"`.
  Esto autoriza a **todos los Pods de ese espacio de nombres** a solicitar
  el LUN. Dedica un espacio de nombres y retira el permiso antes de reutilizarlo.
* Para exigir solo lectura, añade `"readOnly": true` dentro de `target`
  y solicítalo en el origen en línea, el PV o la referencia a la PVC en el Pod.
* Para un PV de bloques usa `"mode": "Block"`, omite `uuid` y `fsType`
  y solicita `volumeDevices`. El agente nunca formatea ni monta este LUN.
  La vinculación y los volúmenes declarados sin usar no inician sesiones.

Conserva el directorio del nodo al reiniciar el agente. Si se pierde el
destino, el agente aún puede cerrar la sesión fallida cuando termine el
último consumidor y se liberen todos los montajes y dispositivos. Deben
coincidir los identificadores de arranque y sesión, el inodo de sysfs,
el IQN, la interfaz y el portal persistente. Una conexión fallida no
puede atender a un Pod nuevo.

Si desaparece la sesión, cambia su identidad o se interrumpe el inicio
antes de guardar el registro, detén los consumidores y revisa la sesión,
los montajes y los usuarios de los dispositivos antes de recuperarlos
manualmente. El agente rechaza sesiones desconocidas. Nunca cierres
una sesión solo por el nombre del destino.
Retirar el permiso no revoca el acceso existente. Espera la
limpieza de los Pods y el cierre final antes de reasignar los LUN o borrar
registros.

En un iniciador Linux desechable con SELinux inactivo, la prueba privilegiada
`bench/fixture-tests.sh iscsi` recibe en `LITEK8S_ISCSI_GRANT` la ruta de un
permiso de solo lectura en línea para el espacio `iscsi-fixture`. Usa un
destino de prueba dedicado sin sesión activa y un archivo
`/litek8s-iscsi-fixture` que contenga `litek8s-iscsi-fixture` y un salto de
línea. La prueba verifica la publicación repetida, dos consumidores, la
lectura tras retirar uno y el cierre final en un espacio de montajes privado.

## NFS nativo en Linux

Usa crun o containerd en un nodo con privilegios de root, soporte de NFS
en el kernel y `/sbin/mount.nfs` (`nfs-common` en Ubuntu o `nfs-utils`
en Fedora). Solo los clientes NFS necesitan la herramienta. Para v3,
permite también el acceso a rpcbind, mountd y los servicios de bloqueo.
Usa una red privada y limita las exportaciones a clientes de confianza.
El servidor controla los propietarios y permisos. El agente no cambia
`fsGroup` ni las etiquetas SELinux de forma recursiva. Comprueba que la
política del nodo permita NFS. MCS no separa a los usuarios de una
exportación compartida.

Por ejemplo, un administrador puede publicar este volumen estático y su PVC.

```yaml
apiVersion: v1
kind: PersistentVolume
metadata: {name: shared}
spec:
  capacity: {storage: 2Gi}
  storageClassName: ""
  accessModes: [ReadWriteMany]
  persistentVolumeReclaimPolicy: Retain
  mountOptions: [vers=4.0]
  nfs: {server: 10.0.0.2, path: /exports/data}
---
apiVersion: v1
kind: PersistentVolumeClaim
metadata: {name: data}
spec:
  storageClassName: ""
  volumeName: shared
  accessModes: [ReadWriteMany]
  resources: {requests: {storage: 1Gi}}
```

La vinculación comprueba capacidad, modos de acceso e identidad. No
autoriza al nodo a contactar con el servidor. En **cada nodo apto**, bajo
`--node-dir`, crea el directorio como root con modo 0700 e instala de
forma atómica archivos JSON regulares de root con modo 0600. Impide el
acceso de los Pods a estos directorios. Usa el UID del PV, no el de la PVC.

* Para una PVC, incluso la de un volumen efímero genérico, escribe
  `{"server":"10.0.0.2","path":"/exports/data","version":"4.0"}`
  en `nfs-exports/<UID-del-PV>.json`. El aprovisionador externo gestiona
  la creación y recuperación de la exportación. Registra cada nuevo PV
  antes de iniciar las operaciones de E/S.
* Para un volumen en línea como
  `{name: data, nfs: {server: 10.0.0.2, path: /exports/data, readOnly: true}}`,
  escribe `[{"server":"10.0.0.2","path":"/exports/data","version":"4.0","read_only":true}]`
  en `nfs-inline/<espacio-de-nombres>.json`. Cualquier Pod autorizado para
  usar NFS en línea en ese espacio puede solicitar los orígenes indicados.
  Elimina el permiso antes de reutilizar el nombre del espacio. Cada archivo
  admite hasta 4 KiB.

Usa una dirección IPv4 literal y una ruta absoluta (`/` o componentes con
letras, dígitos, puntos, guiones y guiones bajos). Indica `version` como
cadena `3` o `4.0`. El nodo elige esa versión si el PV la omite o el
volumen está en línea. Las opciones explícitas `vers=` o `nfsvers=` deben
coincidir. Usa una opción por elemento en `mountOptions`. Se admite la
anotación antigua equivalente separada por comas. Se usan TCP, montajes
`hard`, `nodev` y `nosuid` en el nodo. Incluye las opciones explícitas
`relatime`, `sync`, `nodev`, `nosuid` y `noexec` en el registro como lista
ordenada, por ejemplo `"options":["relatime"]`. Usa crun si solicitas
`noexec`, `nosuid` o `nodev`. La interfaz CRI no permite exigir estas
opciones al montar el volumen en el contenedor. Containerd puede
descartarlas aunque estén presentes en el nodo. Indica `"read_only":true` si el origen tiene
`readOnly` o el PV usa `ro`. Una referencia a la PVC o un montaje de
contenedor de solo lectura también limita a ese consumidor. Se rechazan
las demás opciones. No se admiten Docker, microVM ni dispositivos de
bloques NFS.

Ambos entornos admiten `subPath` en Linux con `openat2`. El agente fija
el archivo o directorio dentro de la exportación antes de iniciar el
contenedor. Sustituir una entrada en el servidor no cambia el destino
del contenedor en ejecución. Al reiniciar el contenedor, el agente
actualiza la referencia con `statx` y sustituye el montaje obsoleto tras
comprobar su identidad. El servidor controla la herencia de permisos de directorios
nuevos. Si el servidor deja de responder, se pueden bloquear las consultas
del kernel. El agente permite ocho consultas simultáneas de subPath y
devuelve un error tras 20 segundos. Cada consulta bloqueada conserva su
plaza y el bloqueo del Pod hasta que termina. El agente añade el valor
numérico de `pv.beta.kubernetes.io/gid` del PV NFS montado a los grupos
suplementarios del Pod. Limita la administración de PV a personal de confianza.

Cada volumen solicitado de un Pod tiene su propio montaje. En el nodo busca
`pods/<UID>/nfs-volumes/<nombre>/mount` en `/proc/self/mountinfo`. Al
reiniciar, el agente verifica el registro guardado, el servidor, la ruta,
el protocolo y las opciones. Tras eliminar los contenedores, el agente
desmonta el volumen del Pod sin borrar la exportación. Quitar el permiso
no revoca un montaje activo. El intento de montaje tiene un límite de 20
segundos. Con un montaje `hard`, la E/S de las aplicaciones puede quedar
a la espera de que vuelva el servidor.

Dentro de `--node-dir`, los nuevos montajes de subPath usan
`pods/<UID>/volume-subpaths/nfs~<volumen>/<contenedor>/<índice>`.
El prefijo los separa de los montajes CSI. Para usar herramientas que
inspeccionan `/var/lib/kubelet/pods`, inicia un nodo dedicado con
`--node-dir=/var/lib/kubelet`. No compartas ese directorio con otro
agente ni con kubelet. Conserva el mismo directorio al reiniciar.
Los montajes existentes en `nfs-volumes/<volumen>/volume-subpaths`
permanecen allí hasta eliminar el Pod. Si existen ambas rutas para el
mismo volumen, el agente se detiene antes de elegir una ruta ambigua.
Comprueba mountinfo y el registro del volumen antes de intervenir.

Para una exportación desechable con escritura y ambas versiones, ejecuta
`LITEK8S_NFS_SERVER=10.0.0.2 LITEK8S_NFS_PATH=/exports/test bench/fixture-tests.sh nfs`
en un cliente Linux desechable. Requiere root o sudo sin interacción,
jq y util-linux. Comprueba los montajes en un espacio de montaje privado.

## containerd

Utilice una instancia dedicada de containerd 2.x con CRI v1, un socket Unix local, cgroup v2 y una red CNI configurada. La configuración de referencia utiliza containerd 2.1.6, runc 1.3.4 y plugins CNI 1.8.0. Ejecute el servidor de streaming HTTP de containerd en una dirección de bucle de retorno fija. La dirección de streaming predeterminada de litek8s es `127.0.0.1:10010`. Establezca la opción `--cri-stream-address` con la dirección que haya configurado en containerd si difiere. [Configuración de containerd CRI](https://github.com/containerd/containerd/blob/v2.1.6/docs/cri/config.md)

Pase estas banderas a `litek8s apiserver` y `litek8s agent`, además de las opciones habituales de nodo y unión.

```text
--runtime=cri
--cri-endpoint=unix:///run/containerd/containerd.sock
--pod-network=runtime
--policy-provider=none
```

El agente comprueba que el runtime y CNI estén listos. Cuando detecta
una interrupción, la indica en el estado del Node y vuelve a comprobarlo
en cada latido. Las etiquetas CRI y el directorio del nodo identifican al
propietario del sandbox para que el agente pueda recuperar sus Pods en
ejecución al reiniciarse. Conserva ese directorio entre reinicios.

El agente ejecuta las sondas y los hooks de tipo exec mediante `ExecSync`
de CRI en el socket Unix, la misma RPC que usa el kubelet para ejecutar
comandos en el contenedor. Las sesiones interactivas de exec, attach y el
reenvío de puertos usan el servicio de streaming en loopback. La prueba
comprueba ambos endpoints por separado. [Kubernetes v1.33.13 kubelet](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/kuberuntime/kuberuntime_container.go) · [Protocolo CRI v1](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/cri-api/pkg/apis/runtime/v1/api.proto)

Las sondas exec de CRI envían `timeoutSeconds` como límite del comando y
permiten dos minutos más para establecer la RPC, leer toda la salida y
entregar el resultado. Un código de salida distinto de cero o un tiempo
de espera agotado del que informa el runtime cuentan para el umbral de
fallos. Ante otros errores de ejecución el agente hace hasta tres intentos.
Si fallan todos, descarta la muestra. [Reintentos de sondas en Kubernetes v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/prober/prober.go#L120-L132) · [Manejo de tiempos de espera del cliente CRI](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/cri-client/pkg/remote_runtime.go#L484-L516)

Cada contenedor utiliza su propio presupuesto de apagado en `preStop`. Los sidecars nativos esperan a los contenedores de la aplicación y se detienen en el orden inverso de la declaración, mientras que el tiempo de gracia permanece. Un tiempo de gracia de eliminación más corto entra en vigor durante el apagado. La eliminación explícita con cero tiempo de gracia omite los hooks y permite una ventana de parada de dos segundos. [Orden de terminación de Kubernetes v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/kuberuntime/kuberuntime_termination_order.go) · [Parada de Kubelet con tiempo de gracia](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/kuberuntime/kuberuntime_container.go#L776-L793)

El primer perfil CRI rechaza los espacios de nombres de usuario Pod, `procMount`, `Localhost` seccomp personalizados, la estricta política de grupo suplementaria y el perfil de espacio de nombres no confiable de litek8s. Los flujos de WebSocket v4 de CRI no tienen señal EOF de stdin independiente. Los TTY interactivos y los comandos que terminan sin esperar a stdin EOF son compatibles con el punto final de transmisión containerd de referencia.

Extrae imágenes de un registro, o importa imágenes individualmente con `ctr --namespace k8s.io images import`. La API Docker `litek8s dev` utiliza su propio almacén de imágenes. En un cluster de containerd, utiliza las `imagePullSecrets` de Kubernetes para imágenes privadas y configura la confianza de CA y espejos de registro en containerd.

## CNI directo con crun

Transmite estas banderas al servidor y a los agentes, ajustando las rutas absolutas para cada nodo.

```text
--runtime=crun
--pod-network=cni
--cni-config=/etc/cni/net.d/10-litek8s.conflist
--cni-bin-dir=/opt/cni/bin
--policy-provider=none
```

La lista de redes y los binarios deben pertenecer a root y solo root debe poder modificarlos. Direct CNI acepta las listas de red 0.4.0, 1.0.0 y 1.1.0. Conserva la configuración aplicada y el resultado de los plugins por sandbox para la limpieza. Establece `disableCheck` únicamente cuando la cadena seleccionada no implemente `CHECK`.

El informe de perfiles de referencia sin política identifica `litek8s.dev/pod-network-profile` como `runtime/none` o `cni/none`. Para utilizar CNI enrutado y la aplicación de NetworkPolicy externa con crun, configure el perfil [kube-router](kube-router.md).

## Entorno de prueba con dos nodos privilegiados

Cree dos invitados de Linux aislados en una red local compartida, utilizando el asistente de benchmark, e instale kubectl v1.33.13 en el primer invitado. Con invitados denominados `cria` y `crib` en las direcciones `192.168.77.31` y `192.168.77.32`, ejecute los siguientes comandos desde la raíz del repositorio.

```bash
bench/vm.sh ssh cria 'sudo bash -s -- cri 10.42.0.0/24 10.42.1.0/24 192.168.77.32' < bench/integrations-network-node.sh
bench/vm.sh ssh crib 'sudo bash -s -- cri 10.42.1.0/24 10.42.0.0/24 192.168.77.31' < bench/integrations-network-node.sh
bench/integrations-network-e2e.sh cri /path/to/linux/litek8s
```

Para CNI directo, utilice invitados frescos con crun instalado y reemplace `cri` con `crun`. La prueba ejecuta NGINX 1.27.5 y BusyBox 1.36.1, comprueba el DNS y el tráfico entre nodos, ejercita los puertos Service y Pod, utiliza registros y secuencias, y reinicia el agente y el tiempo de ejecución seleccionado. Los archivos Node y API están aislados en `/var/lib/litek8s-external-network-fixture`. El accesorio cambia el estado de enrutamiento y servicio Linux y está destinado a huéspedes desechables.

El 2026-11-30, el entorno de prueba Ubuntu 24.04.5 arm64 de dos nodos ejerció los perfiles containerd 2.1.6 y crun 1.14.1 con kubectl v1.33.13 y la misma lista de complementos de red CNI 1.8.0. NGINX pasó la preparación de HTTP, el tráfico entre nodos Pod, DNS, ClusterIP, NodePort, LoadBalancer, HostPort, registros, reenvío de puertos y comprobaciones de métricas de recursos. Los contenedores BusyBox ejercieron la finalización de init, la preparación de exec y la propagación de un código de salida de exec distinto de cero. El agente se reinicia y conserva el ID del contenedor NGINX. Detener containerd cambió su Node a no listo, y reiniciar containerd restauró la preparación y el acceso al mismo contenedor.

El perfil de containerd también descargó BusyBox 1.36.1 de un registry
Distribution 2.8.2+ds1 en loopback, con TLS verificado y una credencial de
autenticación básica generada. La misma imagen dio `ErrImagePull` antes de
que el Pod proporcionara un `imagePullSecret` de Kubernetes. Con kubectl
v1.33.13, una sesión interactiva de `attach` envió stdin a un shell de
BusyBox, devolvió la salida y cambió el tamaño de la terminal dentro del
contenedor de 31 × 101 a 43 × 123.

Ejecuta `bench/integrations-cri-auth-e2e.sh` como root dentro del entorno guest de containerd, utilizando la ruta del kubeconfig y el nombre del Node local. Esto requiere skopeo, OpenSSL y apache2-utils, y reinicia temporalmente el containerd del entorno. Luego, ejecuta `bench/integrations-cri-stream-e2e.sh` desde el host de pruebas, utilizando Expect, el nombre de la VM y la ruta del kubeconfig dentro del entorno guest.

## Validación con Helm y kubectl

Ejecute la misma configuración Spec 12 piezas con 7 puertas en un nuevo par de invitados para cada perfil. Utilice una versión de Linux de la revisión en prueba, con Linux kubectl v1.33.13 y Helm v3.18.6 para la arquitectura de los invitados, y `jq` en el host. Ambos invitados necesitan acceso al registro para la aplicación BusyBox con digest fijada y la imagen de prueba "pause" en el perfil CRI. La configuración utiliza dos invitados Ubuntu de 1 GiB, con dos núcleos de vCPU, por ejecución. Proporcione un `BENCH_WORK` separado para cada perfil y utilice los puertos SSH y LAN disponibles.

| Perfil de prueba | Red Sandbox y Pod | Servicio de DNS y reenvío |
| --- | --- | --- |
| `cri` | Containerd 2.1.6 y runc 1.3.4. Containerd utiliza los plugins CNI 1.8.0 y gestiona la desconexión de los contenedores a través de CRI. | litek8s |
| `crun` | litek8s crea el entorno sandbox de crun y llama directamente a las mismas bibliotecas de CNI, con la cadena aplicada guardada para la desinstalación. | litek8s |
| `bundled` | litek8s utiliza crun, su puente y IPAM, y la red WireGuard. | litek8s |

Ambas perfiles externos utilizan las rutas de la red configurada y la cadena de puente/mapa de host con IPAM local. El CRI `StopPodSandbox` libera la conexión de red. La deselección directa de CNI invoca `DEL` en orden inverso. [Ciclo de vida del sandbox v1.33.13 de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/kubelet/kuberuntime/kuberuntime_sandbox.go) · [Especificación CNI 1.0.0](https://github.com/containernetworking/cni/blob/spec-v1.0.0/SPEC.md#deleting-an-attachment) · [Asignador v1.8.0 local de host](https://github.com/containernetworking/plugins/blob/v1.8.0/plugins/ipam/host-local/backend/disk/backend.go)

Ejecuta desde la raíz del repositorio con `LINUX_LITEK8S`, `LINUX_KUBECTL` y `LINUX_HELM` apuntando a los binarios Linux correspondientes. Repite el bloque para `cri`, `crun` y `bundled`, cambiando el perfil en la primera línea.

```bash
profile=cri
export BENCH_WORK="$PWD/target/spec12/piece7/$profile"
export BENCH_LAN_PORT=47800
set -o pipefail
bench/vm.sh up cria 2431 1024 2 192.168.77.31
bench/vm.sh up crib 2432 1024 2 192.168.77.32
bench/vm.sh scp cria "$LINUX_KUBECTL" /tmp/kubectl
bench/vm.sh scp cria "$LINUX_HELM" /tmp/helm
bench/vm.sh ssh cria 'sudo install -m 0755 /tmp/kubectl /tmp/helm /usr/local/bin/'
for node in cria crib; do
  bench/vm.sh ssh "$node" 'sudo apt-get update -qq && sudo apt-get install -y -qq crun iptables curl'
done
if [[ "$profile" != bundled ]]; then
  bench/vm.sh ssh cria "sudo bash -s -- $profile 10.42.0.0/24 10.42.1.0/24 192.168.77.32" < bench/integrations-network-node.sh
  bench/vm.sh ssh crib "sudo bash -s -- $profile 10.42.1.0/24 10.42.0.0/24 192.168.77.31" < bench/integrations-network-node.sh
fi
bench/spec12-runtime-e2e.sh "$profile" "$LINUX_LITEK8S" 2>&1 | tee "$BENCH_WORK/qualification.log"
bench/vm.sh down crib
bench/vm.sh down cria
bench/vm.sh lanhub-stop
```

La prueba instala, actualiza, revierte e desinstala el gráfico W1. Verifica las extracciones de imágenes frías, las sondas HTTP y exec, los registros actuales y seguidos, la entrada stdin y los códigos de salida exec, el reenvío de puertos de pod, y las solicitudes a la IP y el nombre DNS del Pod remoto. El pod compañero verifica el exec `postStart` y la recuperación de estado después de una salida no cero y un comando con tiempo de espera. La prueba compara los pods activos con sus registros de asignación y reinicia el agente trabajador. En modo CRI, también detiene containerd en cada nodo. Después del reinicio, verifica las UIDs, IPs, propietarios de IPAM y IDs de contenedores originales del Pod, y verifica que el mismo contenedor compañero responde a las sondas. Al finalizar, el asignador de cada nodo debe haber liberado todas las IPs de Pod. El perfil integrado reinicia el agente y reutiliza los shims crun supervivientes.

Conserva cada registro con el SHA de la construcción y las versiones de los paquetes de invitado. Los datos de invitado protegidos se almacenan en `/var/lib/litek8s-external-network-fixture/test-<profile>`. Repetir en invitados frescos para mantener la validez de las afirmaciones de extracción y propiedad. El fixture combinado específico 11 añade CSI y etcd a una topología CNI de propiedad de ejecución.
