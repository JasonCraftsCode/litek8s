# GPUs y otros dispositivos

Los nodos Linux pueden anunciar dispositivos desde especificaciones CDI o
mediante un plugin de dispositivos v1beta1 de Kubernetes. En crun, la opción
predeterminada sigue siendo CDI directo. Para habilitar el registro en un
nodo, consulta [Plugins de dispositivos](#plugins-de-dispositivos).

Para los ResourceClaims, consulta [Asignación dinámica de recursos](dra.md).
La API sirve `resource.k8s.io/v1` por defecto. Para programar Pods con
estas solicitudes, activa `--enable-dra` en los servidores de API y los
nodos Linux participantes.

## CDI integrado

Un nodo con GPUs (o cualquier otro dispositivo que un fabricante describa con
la [Container Device Interface](https://github.com/cncf-tags/container-device-interface))
se las ofrece a los pods como recursos extendidos, sin device plugin,
operador ni DaemonSet: el agente del nodo lee los specs CDI del nodo, anuncia
una unidad por dispositivo y le da a cada contenedor los dispositivos que
pidió. Nodos Linux con el runtime crun (servidores y agentes); no el runtime
Docker de los servidores macOS.

### En el nodo

Instala el driver del fabricante y su herramienta CDI, y genera el spec.
NVIDIA:

```bash
# el driver, luego el NVIDIA Container Toolkit (nvidia-ctk)
sudo nvidia-ctk cdi generate --output=/etc/cdi/nvidia.yaml
nvidia-ctk cdi list        # nvidia.com/gpu=0, nvidia.com/gpu=1, nvidia.com/gpu=all, ...
```

AMD (`amd-ctk cdi generate`) e Intel escriben el suyo igual. Después
(re)inicia el litek8s del nodo (`sudo systemctl restart litek8s-agent`, o
`litek8s-server` en un servidor): registra `2 nvidia.com/gpu device(s) from
CDI specs` y el Node las muestra:

```console
$ kubectl describe node gpu1 | grep -A6 Capacity
Capacity:
  cpu:             16
  memory:          65536000Ki
  nvidia.com/gpu:  2
```

El `kind` de cada spec (`nvidia.com/gpu`, `amd.com/gpu`,
`intel.com/gpu`...) se vuelve un recurso con una unidad por dispositivo con
nombre; `all` no cuenta. Los specs se leen de `/etc/cdi` y `/var/run/cdi`
(para un dispositivo definido dos veces gana el archivo posterior);
`LITEK8S_CDI_SPEC_DIRS=/a:/b` en el entorno del servicio lee otros en su
lugar, y un valor vacío apaga CDI.

### En un pod

Se pide en `limits`, como cualquier recurso de un device plugin:

```yaml
apiVersion: v1
kind: Pod
metadata:
  name: cuda-check
spec:
  restartPolicy: Never
  containers:
    - name: cuda
      image: nvcr.io/nvidia/cuda:12.6.3-base-ubuntu24.04
      command: ["nvidia-smi", "-L"]
      resources:
        limits:
          nvidia.com/gpu: 1
```

El scheduler pone el pod en un nodo con una GPU libre (o informa
`Insufficient nvidia.com/gpu`, y desaloja pods de menor prioridad para
conseguir una). En el nodo el contenedor recibe los edits CDI de sus
dispositivos: los device nodes (permitidos en su cgroup de dispositivos), las
librerías del driver montadas desde el nodo, el entorno y los hooks del
fabricante (`nvidia-ctk hook ...`). Nada en la imagen necesita saber de
litek8s.

- **Exclusivo.** Un dispositivo pertenece a un solo pod a la vez. Los
  contenedores de un pod reciben dispositivos distintos; los init containers
  reutilizan los del pod.
- **Persistente.** Qué pod tiene qué dispositivo se guarda en
  `<directorio del nodo>/cdi-allocations.json`, así que reiniciar el agente
  le devuelve a cada pod en ejecución los mismos dispositivos; los
  dispositivos de un pod quedan libres cuando el pod desaparece.
- **Leído al arrancar el contenedor.** Los edits salen de los specs tal como
  están cuando el contenedor arranca, así que regenerar el spec tras
  actualizar el driver no requiere reiniciar; agregar o quitar dispositivos
  sí (la capacidad se lee al arrancar).

Para mantener otros pods fuera de los nodos con GPU, ponles un taint
(`gpu=true:NoSchedule`, también en un
[cluster file](clusters.md#un-cluster-file)) y tolera el taint en los pods
con GPU.

## Plugins de dispositivos

Pase la opción `--enable-device-plugins` al `litek8s agent` o al `litek8s apiserver` que ejecuta el nodo local. Para servicios gestionados, pase la opción a través de `litek8s install agent` o `litek8s install server`. Aplique esta opción en cada nodo que ejecute un plugin. Los plugins de dispositivos requieren un Linux con privilegios, cgroup v2 y el runtime crun o CRI. CRI requiere su endpoint y configuración de red habituales, y los dispositivos CDI devueltos por los plugins requieren que el soporte CDI esté habilitado en el runtime CRI. Instale el controlador del proveedor en el host.

El agente escucha en `/var/lib/kubelet/device-plugins/kubelet.sock`. Ejecute el plugin como un servicio de nodo confiable o un DaemonSet privilegiado con este directorio montado en la ruta estándar. El directorio debe ser accesible únicamente por su propietario y el plugin debe ejecutarse con el UID Unix del agente. Reserve este directorio para un solo agente o kubelet y sus plugins. El agente elimina los sockets de plugins obsoletos al inicio. Un nodo dedicado puede establecer `--device-plugin-dir` en un directorio absoluto diferente y montarlo en la ruta que espera el plugin. El plugin sirve su punto final en el mismo directorio y se registra con `v1beta1.Registration/Register`.

El plugin registra un recurso cualificado como `vendor.example/gpu`. Solicita un número entero de dispositivos dentro de los límites de recursos del contenedor, manteniendo la misma solicitud si está especificada. El agente gestiona los recursos provenientes de los plugins registrados y los recursos que previamente asignó y guardó. Otros recursos escalares anunciados en el Nodo son independientes de la asignación de recursos del plugin. Los CDI agrupados poseen cualquier tipo que ya hayan anunciado. Para un plugin cuyo especificador de CDI define el mismo tipo, utilice la opción `--device-plugin-resource vendor.example/gpu` para que el plugin posea el recuento de recursos, manteniendo ese especificador de CDI disponible para las respuestas de Allocate. Repita la opción para cada tipo correspondiente. Desconectar los dispositivos en uso antes de cambiar su proveedor.

- **Inventario.** `ListAndWatch` incluye en la capacidad del Node todos los dispositivos anunciados y en los recursos asignables solo los que están en buen estado. Desconectar hace que el recurso sea inaccesible para nuevas asignaciones. Su última capacidad se mantiene durante cinco minutos, y luego el recurso se elimina a menos que el plugin se registre nuevamente. Un cambio en la salud deja los contenedores en ejecución solos.
- **Asignación.** Los identificadores de dispositivos son exclusivos entre Pods y entre los contenedores que se ejecutan simultáneamente. Los contenedores init ordinarios pueden ceder sus dispositivos a contenedores posteriores dentro del mismo Pod. Si se publicitan, el agente utiliza la asignación preferida del plugin y llama a su hook pre-inicio. Las respuestas de asignación pueden añadir variables de entorno, puntos de montaje, asignaciones de dispositivos y permisos, anotaciones de ejecución y nombres CDI completos.
- **Reiniciar.** El agente recrea `kubelet.sock` y elimina los puntos finales de plugins obsoletos. Un plugin puede volver a registrarse cuando el registrador aparece o cuando su propio punto final es eliminado. Un punto de control en `<node dir>/device-plugin-allocations.json` guarda los IDs de los dispositivos y la respuesta de Asignación por UID de Pod y contenedor. Un contenedor en ejecución mantiene sus dispositivos. Al reiniciarlo, se requiere que un plugin registrado informe de esos IDs como saludables, y reutiliza la respuesta guardada. Mantener el directorio de datos del nodo al reiniciar el agente.
- **Liberación.** Después de que un Pod finalice o sea eliminado, el agente verifica que sus contenedores estén detenidos antes de liberar los IDs de los dispositivos. Para una eliminación suave del Pod, intenta reintentar la limpieza fallida antes de confirmar la eliminación al servidor API. El protocolo del plugin de dispositivo no tiene una RPC de desasignación. Drene el nodo antes de desactivar la función o mover sus asignaciones a otro proveedor.

En un nodo Linux desechable que ejecuta litek8s o Kubernetes v1.33.13, ejecute `bench/device-plugin-e2e.sh <isolated-kubeconfig> <node> <restart-command> [args...]` como raíz. Utilice la ruta de socket predeterminada y proporcione el agente o comando de reinicio kubelet apropiado. El script utiliza la imagen `sample-device-plugin:1.7` sin modificar de Kubernetes y comprueba la asignación, contención, reinicio del agente y plugin, y reutilización del dispositivo después de la eliminación de Pod. Requiere `kubectl`, `jq` y acceso al registro para las imágenes de muestra y BusyBox.
[API de plugins de dispositivos de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/kubelet/pkg/apis/deviceplugin/v1beta1/api.proto)

## No soportado

- Reparto de tiempo integrado o uso compartido de un mismo ID de dispositivo
  entre Pods. Un plugin del fabricante puede exponer dispositivos lógicos o
  particiones MIG con identificadores distintos.
- PodResources por gRPC.
- Asignación mediante Topology Manager (afinidad NUMA o NVLink).
- Métricas de GPU. Ejecuta el exportador DCGM de NVIDIA y apunta Prometheus a él.
