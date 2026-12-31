# Copias de seguridad y restauración de volúmenes locales

La StorageClass `local-path` integrada aplaza el aprovisionamiento hasta
que se pueda asignar un Pod a un nodo. El PersistentVolume (PV) vincula
los siguientes Pods a ese nodo. Con crun, los datos se guardan en
`<node-dir>/crun/volumes/litek8s-pv-<pv-name>`. Conserva el directorio del
nodo al reiniciar el agente o el servidor. Las copias del WAL o de Raft
contienen los objetos de Kubernetes. Guarda por separado una copia de
los archivos del volumen en un almacenamiento que sobreviva a la pérdida
del nodo. Incluye los archivos y la identidad del servidor en un
[conjunto de recuperación sin conexión](recovery.md).

## Vinculación y almacenamiento subyacente

Omite `storageClassName` para aceptar la StorageClass predeterminada.
Si no existe al crear la solicitud, se le puede asignar una más adelante
mientras siga sin vincular y no pida un volumen concreto. Usa
`storageClassName: ""` para impedir esa asignación incluso si el clúster
adquiere una clase predeterminada.

Una solicitud con `spec.volumeName` solicita un PV específico. Un PV también puede reservarse para una solicitud configurando `spec.claimRef.namespace` y `spec.claimRef.name` y dejando el UID sin establecer. Una reserva compatible tiene prioridad sobre la provisión, incluyendo para `WaitForFirstConsumer`. Una reserva incompatible mantiene la solicitud pendiente para el administrador. La vinculación registra el UID de la solicitud en el PV. Una solicitud vinculada existente restaura una reserva eliminada en su PV. La ausencia de un PV o una identidad conflictiva establece la fase de la solicitud a `Lost` y mantiene su `spec.volumeName`.

Para un volumen estático sin reserva, usa el mismo `storageClassName` en
el volumen y en la solicitud. Un grupo con nombre puede utilizar una
StorageClass con `kubernetes.io/no-provisioner` o funcionar sin un objeto
StorageClass. Una solicitud con `storageClassName: ""` también necesita un
selector de etiquetas no vacío. El controlador comprueba los modos de
acceso, la capacidad, las etiquetas y el modo del volumen. Los PV locales
`Block` se seleccionan por separado de los de modo `Filesystem`. Prefiere la combinación más ajustada de modos de
acceso y después la menor capacidad suficiente. Esta búsqueda excluye los
clones, las restauraciones y los volúmenes aprovisionados por un proveedor
externo.

Con `WaitForFirstConsumer` en una clase de `kubernetes.io/no-provisioner`,
el planificador espera a que haya un Pod. Antes de hacer reservas, comprueba
que cada solicitud distinta pueda usar un volumen diferente en el mismo
nodo apto. Varios montajes de una misma solicitud usan un solo volumen.

- Las PVs agrupadas utilizan la fuente `/var/lib/litek8s/volumes/<pv-name>` y una afinidad basada en una sola hostname. Esta declaración se mapea al volumen de ejecución, incluyendo para PVs agrupadas existentes y copias restauradas manualmente que utilizan la misma convención. La ubicación y los puntos de montaje requieren tanto el nombre del nodo propietario como su etiqueta de hostname actual para que coincidan.
- Una conexión `local` estática vincula un directorio existente en la ruta `spec.local.path`. Establece la afinidad de nodo para identificar los nodos donde esa ruta contiene los datos. Durante el montaje, el agente verifica el nombre y las etiquetas del objeto de nodo actual.
  En Linux con crun o containerd, el primer Pod que usa el directorio
  puede establecer el grupo con `fsGroup`. Usa un directorio dedicado
  cuya ruta y directorios superiores controle el administrador. Los
  cambios de grupo y permisos persisten en disco. El agente omite las
  solicitudes de solo lectura, los enlaces simbólicos internos, los
  archivos con varios enlaces físicos y los montajes anidados. Con
  `fsGroupChangePolicy: OnRootMismatch`, si el grupo y los permisos
  de la raíz coinciden, se omite la actualización recursiva. Usa el
  mismo grupo para los consumidores simultáneos. Para cambiar de grupo,
  elimina antes los consumidores anteriores.
- Un `hostPath` PV estático asocia `spec.hostPath.path`. Los tipos admitidos son `Directory`, `DirectoryOrCreate`, `File` y `FileOrCreate`. Un tipo vacío acepta un directorio o un archivo existente. Se puede establecer la afinidad del nodo cuando la ruta solo está disponible en nodos específicos. Un provisionador externo puede gestionar el ciclo de vida de un `hostPath` PV vinculado, mientras que litek8s lo monta utilizando el UID de la solicitud existente y la ruta declarada.

Los volúmenes de ruta estática utilizan una única fuente con una ruta absoluta debajo de la raíz del host, sin componentes `..` y el modo de volumen `Filesystem`. Con crun integrado, `subPath` puede seleccionar un archivo o directorio en un volumen `hostPath` en línea o en un volumen estático `local` o `hostPath`. El entorno de ejecución ancla el objeto seleccionado en su propio espacio de nombres de montaje. Docker y los demonios CRI resuelven las rutas de enlace en su propio entorno de montaje, por lo que estas plataformas rechazan estas solicitudes de `subPath` antes de enviar un montaje. crun también crea un directorio faltante `subPath` y preserva los sistemas de archivos ya montados dentro de la selección. Las opciones de montaje estáticas no son compatibles. Utilice `Retain` para volúmenes de respaldo estáticos. litek8s gestiona la limpieza de los volúmenes de ejecución combinados.

Cuando un montaje usa `subPathExpr`, cada variable de entorno referenciada
debe tener un valor no vacío. Si falta una variable o su valor está vacío,
el contenedor queda en espera con `CreateContainerConfigError` para evitar
que monte un directorio más amplio. Usa `$$(NAME)` para incluir el texto
literal `$(NAME)` en una expresión.

### Dispositivos locales dedicados en Linux

Usa un PV estático `local` con `Retain`, afinidad a un solo nodo, la ruta
directa `/dev/<nombre>` de un disco entero dedicado y el mismo modo en el
PV y la PVC. Usa crun en Linux con números de secuencia de disco (Linux
5.16 o posterior). Reserva el disco exclusivamente para ese PV. Nunca
asignes discos de arranque, compartidos, particionados o de usuarios.
Desactiva el montaje automático y excluye a otros escritores, incluidos
los que puedan modificar el archivo de un dispositivo de bucle. La apertura
exclusiva del núcleo no impide todas las escrituras externas. Los contenedores
privilegiados ya tienen acceso a los dispositivos del host y pueden eludir
las restricciones.

La vinculación por sí sola no da acceso al dispositivo. Como root, crea
`<node-dir>/local-media` con modo 0700. Verifica de forma independiente
la propiedad en el nodo e instala de forma atómica en ese directorio un
archivo `<mayor>:<menor>.json` de root con modo 0600. Comprueba el UID del
PV actual, `/proc/sys/kernel/random/boot_id`, el nombre del dispositivo en
el núcleo y su número decimal, `blockdev --getdiskseq` y
`blockdev --getsize64`. Este ejemplo registra un sistema de archivos
ext4 **existente** en un dispositivo de bucle desechable.

```json
{
  "pv_uid": "06c980e9-4347-48cf-b79b-b59b5efea7a2",
  "boot_id": "99f62151-8047-4ed7-8c85-87f579df5a5a",
  "path": "/dev/loop7",
  "device": "7:7",
  "diskseq": 43,
  "bytes": 20971520,
  "mode": "Filesystem",
  "uuid": "11223344-5566-7788-99aa-bbccddeeff00",
  "format_blank": false
}
```

- Para `Block`, usa `mode` igual a `Block`, omite `uuid`, `format_blank` y
  `grow_to` y deja `local.fsType` sin definir. Usa `volumeDevices` solo en
  los contenedores que necesiten el disco. Solicita el acceso de solo lectura
  en la fuente PVC del Pod. El agente nunca formatea ni monta un dispositivo
  en modo de bloque.
- Para `Filesystem`, omite `local.fsType` o usa `ext4`. Indica el UUID exacto
  del sistema de archivos en minúsculas. El nodo necesita `wipefs` de
  util-linux para detectar firmas. Los errores, advertencias, datos desconocidos,
  montajes ajenos y cambios de identidad detienen la preparación.
- Un Pod que solicita una etiqueta SELinux requiere un nodo en modo
  obligatorio con la política de contenedores instalada. Para ext4 el agente
  comprueba el contexto del montaje y la etiqueta del inodo raíz al publicar
  y al recuperar. Los consumidores simultáneos deben compartir la misma
  etiqueta de archivo. El agente rechaza el reetiquetado recursivo.
  Una entrada en `local-media` tiene prioridad sobre el
  [registro de discos preformateados](runtime-integrations.md#registro-de-sistemas-de-archivos-dedicados).
  Registra cada disco en un solo lugar.
- **El primer formateo escribe todo el disco.** Solo en un disco nuevo,
  desechable, de 16 a 256 MiB y lleno de ceros, elige un UUID nuevo y activa
  explícitamente `format_blank` con `true`. Empieza con una solicitud con
  escritura. El agente serializa la preparación, comprueba dos veces cada
  byte y crea una imagen privada con `mkfs.ext4` de e2fsprogs. Reserva espacio
  para toda la imagen en el directorio del nodo. El agente sincroniza el
  superbloque principal al final. Si se interrumpe el proceso, examina las
  escrituras parciales sin conexión. Nunca borres un disco desconocido para
  forzar un reintento.
- Mantén la asignación hasta que termine el último consumidor. Los escritores
  simultáneos deben compartir el mismo `fsGroup`. Un lector puede usar un
  clon de solo lectura mientras haya un escritor. Si el primer montaje es
  de solo lectura, el escritor puede tener que esperar a que termine. Tras
  reiniciar el proceso, el agente verifica las identidades de los montajes.
  Tras reiniciar el nodo o reasignar el dispositivo, verifica la propiedad y
  registra la nueva identidad antes de recrear los consumidores. Retira el
  registro después del desmontaje. Borrarlo no revoca un contenedor activo.

#### Inspeccionar las publicaciones tras reiniciar el agente

Mantén el directorio del nodo privado y persistente. Un Pod puede desaparecer
de la API mientras sus contenedores siguen usando dispositivos. Antes de
reasignar un disco, comprueba el entorno de ejecución, la tabla de montajes
del agente y las siguientes rutas de `<node-dir>`. Usa el UID del Pod original
aunque otro Pod tenga el mismo nombre.

- Para Block, `pods/<pod-uid>/volumeDevices/kubernetes.io~local-volume/<pv-uid>`
  apunta al dispositivo registrado. Inspecciona el enlace con `readlink`.
  El agente usa un descriptor exclusivo para crun. El enlace por sí solo no
  demuestra que el número de dispositivo siga identificando el mismo disco.
- El registro correspondiente en
  `plugins/kubernetes.io/local-volume/volumeDevices/<major>:<minor>/<pod-uid>`
  conserva la asignación tras reiniciar el proceso. Una asignación incompatible
  bloquea la publicación, incluso al cambiar al modo Filesystem. Conserva
  estos registros hasta que el agente retire los contenedores anteriores y
  reconcilie sus asignaciones.
- Para dispositivos ext4 registrados, inspecciona el montaje en
  `pods/<pod-uid>/media-volumes/<volume>/mount` y los montajes de enlace en
  `pods/<pod-uid>/volume-subpaths/local~<volume>/<container>/<index>`.
  En cada inicio del contenedor, el agente resuelve el subPath solicitado
  dentro del montaje verificado y repone el enlace desmontado. El objeto
  elegido debe permanecer en ese sistema de archivos. Si falta una ruta
  en una publicación de solo lectura, el inicio falla.

Tras la eliminación, comprueba que hayan desaparecido los enlaces, registros
y montajes del Pod anterior. Otros consumidores pueden conservar sus propias
publicaciones. Si la limpieza se detiene, busca montajes ocupados o
inesperados e identidades que no coinciden. Nunca borres recursivamente
un directorio de Pod montado ni uses un enlace antiguo para autorizar
otra asignación.

#### Ampliación de ext4 en línea

Usa una clase ampliable `kubernetes.io/no-provisioner` y una solicitud con
escritura `ReadWriteOnce` o `ReadWriteOncePod`. Antes del montaje, añade
`"grow_to": 31457280` para ampliar de 20 a 30 MiB. Usa tamaños exactos en
bytes alineados al bloque del sistema de archivos. Aumenta la solicitud de
la PVC, amplía el **mismo** disco por separado y actualiza la capacidad del
PV. El administrador fija `status.allocatedResources.storage` de la PVC en
ese tamaño y `status.allocatedResourceStatuses.storage` en `NodeResizePending`.
El nodo verifica ambos UID y el montaje, amplía ext4 en línea y comprueba
el superbloque sincronizado antes de confirmar la capacidad. Comprueba de
nuevo los datos y el espacio tras volver a montar. No se admite reducir el
tamaño, ampliar volúmenes de bloque ni redimensionar el sistema de archivos
de un directorio montado por el administrador.

### Actualizar los PV locales estáticos existentes

Las nuevas PVs estáticas `local` registran `storage.litek8s.dev/local-backing: declared-path` al crearse. Los agentes anteriores utilizaban un volumen temporal llamado `litek8s-pv-<pv-name>` para fuentes arbitrarias de `spec.local.path`. Algunas versiones de desarrollo montaron la ruta declarada. Una PV existente y sin marcar mantiene su vinculación y espera una opción de respaldo antes de la siguiente montagem. Los agentes antiguos no pueden montar estas PVs a través del servidor API actualizado. Actualice el servidor API y los workers afectados antes de reiniciar las cargas de trabajo.

Detengan a los escritores y verifiquen un checksum conocido o una copia de seguridad contra los datos en el nodo propietario. Seleccione `legacy-runtime` si el volumen de ejecución contiene los datos, o `declared-path` si `spec.local.path` lo contiene. Para crun, el volumen de ejecución existente se encuentra en `<node-dir>/crun/volumes/litek8s-pv-<pv-name>`

```sh
kubectl annotate pv "$pv" storage.litek8s.dev/local-backing=legacy-runtime
```

La elección se fija para el UID del PV. Con `legacy-runtime`, un montaje falla si el volumen nombrado está ausente de ese nodo. Para migrar al respaldo de ruta declarada, detenga los escritores, copie los archivos heredados en el directorio host deseado, verifique la copia contra el original y cree un nuevo PV `Retain` para el directorio. Vincule de antemano una solicitud nueva, móntela en modo de solo lectura y compruebe la suma de verificación antes de reanudar los escritores. Mantenga los datos heredados hasta que se verifique la migración.

## Políticas de recuperación

- `Retain` deja el PV `Released` después de la eliminación de la solicitud y mantiene los archivos incluso si se elimina el objeto PV. Su UID de solicitud original permanece en el PV. Una solicitud creada con el mismo nombre tendrá un nuevo UID.
- `Delete` es la opción predeterminada para la clase agrupada. Una PV agrupada permanece en estado de eliminación hasta que el agente propietario confirme la eliminación del almacenamiento. Un agente desconectado o un agente más antiguo que no cuenta con soporte para la recuperación, dejará la PV en estado de eliminación. Restablezca el worker con un agente compatible para que la limpieza pueda completarse. En un cluster Raft, el servidor de API que mantiene la conexión del worker envía la solicitud de recuperación confirmada, incluso en caso de cambio de líder. Una solicitud completada antes de que se registrara el UID de la PV, sigue protegiendo ese volumen, incluso cuando `claimRef` está vacío, mientras la solicitud permanece Vinculada. Una solicitud perdida que nunca registró un UID de PV, no identifica un reemplazo que haya reutilizado el nombre. La recuperación espera hasta que una solicitud activa haya desaparecido o el controlador registre el mismo UID de PV. Un Pod programado que aún se refiere a la solicitud también espera, incluso cuando una `claimRef` extranjera haya marcado esa solicitud heredada como perdida. La solicitud perdida en sí misma no contiene un reemplazo. La solicitud de recuperación ya almacenada por un líder anterior se verifica nuevamente contra los titulares correspondientes antes de que se elimine su información, incluso cuando un seguidor la presenta después de un cambio de líder. Un agente que lee el PV por nombre después de su envío solo lo recibe mientras esos titulares aún están presentes. Eliminar un volumen por nombre de un servidor anterior no es autorizado: el agente mantiene los datos de respaldo. Un servidor anterior que no puede verificar el UID y los titulares mantiene la solicitud de recuperación pendiente.

Un PV integrado de terminación todavía puede cambiar de `Delete` a `Retain` mientras `kubernetes.io/pv-protection` está presente. Una vez que el controlador elimina ese finalizador, la eliminación del almacenamiento ya puede estar en curso y la política se congela.

Eliminar una solicitud local en uso espera a que se eliminen los objetos Pod programados, incluyendo los Pods en estado `Succeeded` o `Failed`. Para una migración planificada con ambos nodos accesibles, utilice…
[`litek8s volume move`](clusters.md#trasladar-un-volumen-a-otro-nodo). A
Se requiere una copia de seguridad cuando el disco original se pierde de forma permanente.

## Restaurar desde una copia externa al nodo

1. Antes del fallo, la aplicación escribe y utiliza el procedimiento de respaldo o archiva los archivos montados. Guarda la especificación de la solicitud, la clase de almacenamiento y la configuración de la carga de trabajo junto con el respaldo. Para el ejemplo de un solo archivo que se muestra a continuación, ejecútalo desde una terminal en otra máquina mientras el volumen en pausa está montado en `/data` en el Pod de respaldo.

   ```sh
   umask 077
   kubectl -n db get pvc data -o yaml > data-pvc.yaml
   kubectl -n db exec backup -- tar -C /data -cf - . > data.tar
   kubectl -n db exec backup -- sh -ec 'cd /data; sha256sum sentinel' > data.sha256
   tar -tf data.tar
   ```

2. Cuando la fuente se pierde permanentemente, asegúrala para que no pueda volver a ejecutar su carga de trabajo anterior. Detén cualquier reconciliador de GitOps y escala o detén la aplicación. Elimine el nodo perdido y espere a que sus Pods antiguos desaparezcan. Un nuevo Pod que utiliza la solicitud original espera la afinidad del nodo de los PVs antiguos. Guarde el manifiesto del PV antiguo y modifíquelos para que indiquen `Retain` antes de eliminar la solicitud original.

   ```sh
   pv=$(kubectl -n db get pvc data -o jsonpath='{.spec.volumeName}')
   kubectl get pv "$pv" -o yaml > old-pv.yaml
   kubectl patch pv "$pv" --type=merge -p '{"spec":{"persistentVolumeReclaimPolicy":"Retain"}}'
   kubectl -n db delete pvc data --wait
   kubectl wait --for=jsonpath='{.status.phase}'=Released "pv/$pv"
   ```

3. Cree una nueva solicitud con los modos de acceso, StorageClass y capacidad requeridos. Si la carga de trabajo lo requiere, utilice el nombre original de la solicitud, como una réplica de StatefulSet. Omitan el `spec.volumeName` antiguo, UID, estado y anotaciones de vinculación. Para una solicitud que utilice la clase integrada, cree un Pod de restaurador temporal que la monte en `/data` y seleccione el nodo de reemplazo según su etiqueta `kubernetes.io/hostname`. Permita que el scheduler asigne el Pod. Espere a que la nueva solicitud se vincule a un nuevo PV y verifique que el restaurador se está ejecutando en el nodo de reemplazo.

4. Restaurar el archivo, preservando la propiedad y los permisos según sea necesario para la aplicación. Verificar los datos antes de volver a utilizar los escritores.

   ```sh
   kubectl -n db exec -i restore -- tar -C /data -xf - < data.tar
   kubectl -n db exec -i restore -- sh -ec 'cd /data; sha256sum -c -; sync' < data.sha256
   kubectl -n db delete pod restore --wait
   ```

   Si la extracción o la verificación fallan, detenga a los redactores. Recree el nuevo objetivo en el almacenamiento limpio y vuelva a intentarlo desde el archivo guardado. Mantenga la copia de seguridad y el registro de PV liberado hasta que las propias comprobaciones de la aplicación tengan éxito. Si el disco antiguo se recupera, verifique su contenido offline antes de considerar una reversión.

## Entorno de pruebas de aceptación

En el entorno de prueba "Spec 12", primero ejecute el caso de reinicio básico del Pod, agente y servidor. Luego, ejecute el caso de pérdida y la pérdida permanente con el "hook" de la VM. El caso de pérdida implica eliminar una VM de trabajador desechable y su disco.

```sh
export KUBECONFIG="$BENCH_WORK/spec12.kubeconfig"
# Use bench/spec12-upstream.sh for the Kubernetes reference cluster.
SPEC12_RESTART_HOOK="$PWD/bench/spec12-cluster.sh" \
  compat/run.sh --tiers W1 --only workflow_pvc_recovery
export SPEC12_VOLUME_HOOK="$PWD/bench/spec12-volume-hook.sh"
compat/run.sh --tiers W1 --only workflow_local_pvc_reclaim,workflow_local_pvc_restore
```

El mismo escenario utiliza el fixture de referencia de Kubernetes v1.33.13 con el provisionador local-path. El caso combinado además requiere que la PV muestre que está en proceso de eliminación mientras el worker está desconectado. El controlador de PV de Kubernetes rastrea el UID de la solicitud, deja una PV retenida "`Released`" y delega la eliminación al plugin de volumen propietario.
[Controlador PV Kubernetes v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/volume/persistentvolume/pv_controller.go#L528)

### Prueba de actualización del almacenamiento local estático

Utilice [la configuración de actualización](../../bench/spec12-static-upgrade.sh) en un cluster de Especificación 12 ya en funcionamiento. Establezca `BENCH_WORK` en el directorio de almacenamiento del cluster. Utilice un cluster separado, iniciado con el binario de inicio específico para cada comando.

```sh
# Starting commit 608ca9c730775322e65f6745588c4102803b647a
bench/spec12-static-upgrade.sh legacy-runtime "$historical_bin" "$candidate_bin"
# Starting commit 16c1f6f4430736cf1e72803948c9c1a1f71b1046
bench/spec12-static-upgrade.sh declared-path "$piece2_base_bin" "$candidate_bin"
```

La prueba verifica el UID del kube-system, los procesos de VM propiedad, y los hashes de binarios en ejecución antes de utilizar el cluster.  Escribe sentinelas distintivas y de la misma longitud en ambos respaldos, verifica que la actualización preserve los UID de la solicitud y PV, y verifica la protección del montaje, la selección inmutable y el checksum después del reemplazo de Pod. Una PV estática fresca verifica que una actualización en vivo de la etiqueta del nodo permita que el worker correcto monte la ruta declarada y que la misma etiqueta en un trabajador diferente falle la restricción `metadata.name`. La prueba elimina sus objetos, etiquetas y datos de sentinelas, dejando el cluster en ejecución con el binario candidato.

### Prueba de traslado planificado

Ejecuta [la configuración de la migración planificada](../../bench/spec12-planned-move.sh) contra un grupo de nodos de "Spec 12" de disposición propia y agrupados, que utilizan la construcción candidata. Configura `BENCH_WORK` y `KUBECONFIG` para ese grupo y pasa el CLI del host de la construcción candidata.

```sh
for scenario in unsupported-source unsupported-target wrong-target-hostname finished-holder \
    dropped-copy-acl late-source-write changed-destination changed-destination-xattr success; do
  bench/spec12-planned-move.sh "$PWD" "$host_bin" "$BENCH_WORK/move-$scenario" "$scenario" || exit
done
```

Los casos negativos verifican la pre-verificación en tiempo de ejecución en ambos extremos, la afinidad de los nombres de host de destino antes de que los escritores se detengan, un Pod terminado que contiene la solicitud antigua, una ACL predeterminada faltante antes de la transición, una escritura durante el drenaje de la solicitud antigua, y corrupción de datos o xattr antes de la verificación del montaje. Los casos de éxito verifican tanto los UIDs de reemplazo, la afinidad de destino, el contenido de los archivos, el acceso POSIX y las ACLs predeterminadas, y un xattr binario a través del montaje de la carga de trabajo resucitada. También verifica la eliminación de la fuente. Los casos de fallo verifican las copias retenidas antes de eliminar su espacio de nombres.
