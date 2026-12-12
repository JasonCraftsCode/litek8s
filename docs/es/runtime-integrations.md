# Runtimes externos de Pods y redes

El entorno de ejecución integrado, la red y las políticas permanecen como predeterminados. Los nodos Linux con privilegios pueden unirse a containerd con una CNI de propiedad del entorno de ejecución, o a crun con una CNI directa. Utilice un directorio de datos de nodo nuevo para un cambio en la propiedad del entorno de ejecución o de la red. Drene el nodo y complete la eliminación de sus antiguos contenedores y volúmenes antes de volver a unirse con el nuevo perfil.

El servidor de API y sus agentes deben utilizar la misma red Pod y el mismo perfil de políticas. litek8s asigna a cada nodo su CIDR de Pod. Configure la red seleccionada para que solo se asignen direcciones desde ese CIDR y para establecer la comunicación entre los nodos. litek8s continúa sirviendo Kubernetes DNS y gestionando su proxy de servicios. Mantenga los proxies de servicios externos desactivados con estos perfiles.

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

El primer perfil CRI rechaza los espacios de nombres de usuario Pod, la configuración SELinux, `procMount`, `Localhost` seccomp personalizados, la estricta política de grupo suplementaria y el perfil de espacio de nombres no confiable de litek8s. Los flujos de WebSocket v4 de CRI no tienen señal EOF de stdin independiente. Los TTY interactivos y los comandos que terminan sin esperar a stdin EOF son compatibles con el punto final de transmisión containerd de referencia.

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
