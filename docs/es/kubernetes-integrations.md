# Integraciones de Kubernetes

Un servidor independiente utiliza su WAL, o Raft integrado si está configurado para HA. El agente predeterminado selecciona crun en un host Linux compatible, y Docker en caso contrario. La red de pods, las NetworkPolicies, las métricas de recursos, los volúmenes locales y la reconciliación de despliegues tienen implementaciones integradas. Cada opción a continuación selecciona una dependencia o controlador externo específico.

| Opción | Servicio | Predeterminado |
| --- | --- | --- |
| `--storage-backend=etcd` | apiserver | WAL o Raft integrado |
| `--runtime=cri --cri-endpoint=unix:///run/containerd/containerd.sock` | apiserver con nodo local, agente | auto |
| `--pod-network=builtin\|cni\|runtime` | apiserver, agente | builtin |
| `--policy-provider=builtin\|external\|none` | apiserver, agente | builtin |
| `--service-dataplane=builtin\|external` | apiserver, agente | builtin |
| `--enable-csi` / `--disable-csi` | servidor y agente | automático |
| `--enable-dra` / `--disable-dra` | servidor y agente | automático |
| `--enable-device-plugins` / `--disable-device-plugins` | nodo local | automático |
| `--local-provisioner=enabled\|disabled` | apiserver | enabled |
| `--hpa-controller=builtin\|disabled` | apiserver | builtin |
| `--scheduler=builtin\|external` | apiserver | builtin |
| `--loadbalancer-owner=bundled\|external` | apiserver | bundled |
| `--cloud-provider=none\|external` | apiserver | none |
| `--pod-routes-owner=bundled\|external` | apiserver | bundled |
| `--enable-rollout-policy` | apiserver | off |

Los servidores nuevos activan CSI y DRA incluso con `--no-node`. Los nodos
nuevos con Linux privilegiado, cgroup v2, crun o CRI y rutas privadas de kubelet
activan ambos y escuchan el registro de plugins de dispositivos. El registro
no instala controladores ni cambia la clase de almacenamiento local.
Docker y los nodos sin privilegios conservan los modos del servidor.
En el nodo, las anotaciones `litek8s.dev/plugin-capabilities` y
`litek8s.dev/plugin-policy` muestran las capacidades negociadas y las
restricciones locales. Comprueba aparte CSINode, ResourceSlice y los recursos
asignables del nodo.

Los directorios antiguos sin versión mantienen la activación explícita.
Conserva los ajustes al actualizar. Para exigir una función, usa la opción
`--enable-*` correspondiente. Si falla un requisito, el nodo no arranca.
Antes de desactivar una función, drena las cargas y comprueba sus registros.
Los servicios aceptan, por ejemplo, `litek8s install server --disable-dra`
y `litek8s install agent --disable-device-plugins`. En la sección
`integrations` de desarrollo usa `disableCsi`, `disableDra` o
`disableDevicePlugins`. No compartas los directorios con otro kubelet.

Utilice las banderas de servicio con `litek8s install server|agent`. En los archivos del cluster, coloque las banderas compartidas en `serverArgs` y `agentArgs`, y las rutas o direcciones específicas del nodo en los `args` del host. Las rutas se refieren al host donde se ejecuta el servicio. Proporcione sus certificados, sockets y archivos de plugin allí antes de la instalación. La API `/litek8s/v1/integrations` informa sobre el servidor y los modos de red seleccionados. Los nodos reportan la versión de ejecución en `status.nodeInfo` y la salud de las dependencias a través de `Ready`.

Para un cluster de desarrollo local, el archivo `config.yaml` acepta la configuración del controlador y del provisionador local. El HPA se ejecuta por defecto. Para desactivarlo, establece `hpaController: disabled`. Inicia o reinicia el cluster de desarrollo para aplicar estas configuraciones.

```yaml
integrations:
  hpaController: builtin
  enableRolloutPolicy: true
  localProvisioner: enabled
  loadbalancerOwner: bundled
```

Utilice hosts Linux privilegiados o invitados Linux aislados para los perfiles de nodo externos. Mantenga el tiempo de ejecución del nodo y el modo de red a través de reinicios. Para modificarlos, descargue el nodo, finalice el Pod y la desconfiguración de la red, y luego reemplace el directorio de datos del nodo y vuelva a unirse. El servidor de API y todos los nodos que se unan deben acordar el perfil de red y el perfil de política del Pod.

Consulte [Servicios de Balanceador de Carga](networking.md#services-loadbalancer-en-servidores-y-nodos) para la gestión de la propiedad compartida y para cambiar el propietario de los Servicios sin clases. Consulte [Administrador de control externo en la nube](cloud-controller-manager.md) para la inicialización de nodos, la propiedad de las rutas de Pod y el perfil de Hetzner Cloud desechable.

## Selección de componentes externos

litek8s mantiene la API de Kubernetes, el scheduler, los controladores y el agente de nodo en cada uno de estos perfiles. Habilita el componente que proporcione la funcionalidad que necesita tu carga de trabajo. Los [fixtures opcionales](../../compat/conformance-data/README.md#opt-in-backend-fixtures) muestran cómo ejecutar los suites upstream v1.37.3 y la carga de trabajo combinada contra los backends seleccionados.

| Cuando necesites | Verificación de componentes y aceptación. |
| --- | --- |
| Herramientas de gestión y recuperación independientes para Kubernetes. | **etcd** con mTLS y un prefijo dedicado. Verificar escrituras cuando un miembro se cae y realizar una prueba de restauración de copia de seguridad. Realizar copias de seguridad del contenido del volumen de la carga de trabajo por separado. [etcd externo](#etcd-externo) · [Recuperación de volúmenes](local-volumes.md) |
| Herramientas estándar de CRI y adjuntos de Pod gestionados por CNI. | **containerd 2.1.6** con **runc 1.3.4** utiliza `bridge`, `host-local` y `portmap` de **CNI plugins 1.8.0**. Verifique las operaciones de descarga de imágenes, el tráfico entre nodos y la adopción de contenedores en ejecución después de un reinicio. Para el enrutamiento BGP y las NetworkPolicies, el perfil **crun + kube-router 2.10.0** tiene su propio punto de acceso. [Integraciones de runtime](runtime-integrations.md) · [perfil kube-router](kube-router.md) |
| Almacenamiento compartido, respaldado por el proveedor o replicado. | El sistema utiliza **Kubernetes CSI Hostpath v1.15.0** para probar la creación, el montaje y las uniones. Para las cargas de trabajo, utilice **NFS CSI** con un NAS existente, el controlador CSI de su proveedor para discos en la nube, o **Longhorn** para almacenamiento replicado. Verifique la recuperación utilizando el backend elegido. [Configuración CSI](#csi-y-storageclasses-locales) |
| Kubernetes DNS con zonas de reenvío privadas | Ejecuta **CoreDNS** con el plugin `kubernetes` y una regla `forward` para la zona privada. Para una primera prueba, dirige las cargas de trabajo seleccionadas a su Servicio utilizando `dnsPolicy: None` y `dnsConfig.nameservers`, con sufijos de nombre del espacio de nombres y del cluster según sea necesario. Verifica la resolución UDP y TCP desde diferentes nodos. Mantén el servicio DNS integrado para las demás cargas de trabajo hasta que se hayan validado la asignación y la política del resolvedor predeterminado. [Plugin CoreDNS Kubernetes](https://coredns.io/plugins/kubernetes/) |
| El tráfico de entrada de TLS o tráfico de aplicación que se dirija a través de un gateway. | Ejecuta **Agentgateway** con una `GatewayClass`, `Gateway` y `HTTPRoute` en la red de Pod existente. Verifica la terminación TLS, el estado de las rutas y los backends entre nodos. Prueba los flujos de salida que se dirigen explícitamente a través del gateway. La redirección de salida transparente tiene dependencias adicionales. [API de Gateway Agentgateway](https://agentgateway.dev/docs/kubernetes/latest/documentation/about/gateway-api/) · [Salida ambiental](https://agentgateway.dev/docs/kubernetes/latest/integrations/istio/ambient-egress/) |
| Envío de servicio estándar | El fixture de **kube-proxy v1.33.13** independiente utiliza el modo iptables con `--service-dataplane=external`.  Verifique los cambios en ClusterIP, NodePort y EndpointSlice, y la recuperación después de reiniciar kube-proxy. Agregue un controlador LoadBalancer si necesita direcciones de servicio externas en este perfil. [Evaluación de enrutamiento de servicios](#reenvío-externo-de-tráfico-de-services) |
| Plugins o políticas de programación personalizadas | Comience con **kube-scheduler v1.33.13** bajo un nombre `schedulerName`. Verifique la asignación, la prioridad y el comportamiento durante una falla del scheduler antes de intentar `--scheduler=external` para el perfil predeterminado. Utilice un provisionador externo o volúmenes preasignados para estas cargas de trabajo. [Calificación del scheduler externo](#scheduler-externo) |
| Metadatos de la instancia en la nube y LoadBalancers gestionados. | Comience con el ajuste “Hetzner Cloud Controller Manager v1.37.0” si Hetzner es su proveedor de destino. Su proveedor local verifica la inicialización de Node, el registro del objetivo y la limpieza del LoadBalancer. Utilice el perfil de nube desechable para la ingresión y limpieza reales. Seleccione la versión del controlador de nube para la versión de Kubernetes que se está probando. [Calificación del controlador de nube](cloud-controller-manager.md) |
| Monitoreo y alertas centralizadas | Ejecuta **Prometheus y Alertmanager**, junto con **Grafana** para los paneles. Utiliza `/prometheus/federate` de litek8s para las métricas integradas y emplea `kube-prometheus-stack` cuando necesites recursos de Prometheus Operator, como `ServiceMonitor` para la recopilación de métricas de las aplicaciones. Verifica las métricas exportadas, la recopilación de métricas de las aplicaciones y una notificación real. Verifica el Metrics Server y el HPA antes de eliminar las métricas de los recursos integrados. [Observabilidad y autenticación de scraping](observability.md#autenticación-para-recopilar-métricas) |
| Registros centralizados con retención más allá del nodo. | Ejecuta **Grafana Alloy** como un DaemonSet y envíalo a **Loki**, preferiblemente fuera del nodo en el perfil "small-host". Verifica las rutas reales de los logs de ejecución, y luego consulta los logs de una carga de trabajo después del reemplazo de Pod. Los valores existentes de Alloy apuntan al esquema estándar `/var/log/pods`. Verifica los puntos de montaje de los logs al utilizar crun integrado. [Valores de fixture de Alloy](../../bench/obs/alloy-values.yaml) · [Valores de fixture de Loki](../../bench/obs/loki-values.yaml) |

El [Perfil de prueba delegado](../../compat/conformance-data/README.md#opt-in-backend-fixtures) provee etcd, containerd, CNI y CSI. Use las pruebas separadas de arriba cuando califique un componente adicional, luego repita las pruebas combinadas con la nueva configuración de propiedad.

## Scheduler externo

El scheduler integrado utiliza `default-scheduler`. Un Pod que omite o tiene un `spec.schedulerName` vacío utiliza ese perfil. Para ejecutar un perfil específico además de éste, especifique el nombre en el Pod o en la plantilla del Pod de la carga de trabajo, y asigne ese perfil únicamente al programador externo. Un Pod propiedad de un programador que no está disponible permanece en estado Pendiente hasta que el scheduler vuelva a estar disponible. La especificación explícita de `spec.nodeName` asigna un Pod directamente. Los DaemonSets utilizan la afinidad de nodo para apuntar a Pods programados externamente en nodos individuales.

Utilice el `kube-scheduler` v1.33.13, junto con un kubeconfig para una identidad dedicada. El [manifest de RBAC del laboratorio](../../compat/fixtures/external-scheduler-rbac.yaml) muestra los permisos para programar y utilizar un Lease en un namespace dedicado. Utilice una clave o token de cliente protegido. Desactive `DynamicResourceAllocation` para las comprobaciones estándar de colocación de Pod de esta configuración. El flujo de DRA tiene su propio driver y configuración de nodo. El laboratorio desactiva el listener HTTPS del scheduler. Configure la autenticación y autorización si se expone ese listener. [Flujo de DRA](dra.md)

```yaml
apiVersion: kubescheduler.config.k8s.io/v1
kind: KubeSchedulerConfiguration
clientConnection:
  kubeconfig: /etc/kube-scheduler/kubeconfig
leaderElection:
  leaderElect: true
  resourceLock: leases
  resourceNamespace: scheduler-lab
  resourceName: litek8s-scheduler
profiles:
- schedulerName: alternate-scheduler
```

```sh
kube-scheduler --config=/etc/kube-scheduler/config.yaml \
  --secure-port=0 --feature-gates=DynamicResourceAllocation=false
```

Para transferir el perfil predeterminado, primero verifique el perfil alternativo. Agregue `--scheduler=external` a `litek8s apiserver` o `litek8s install server` y reinicie utilizando el mismo directorio de datos. Para el desarrollo local, configure `integrations.scheduler: external` en `config.yaml` y reinicie el cluster de desarrollo. Para la alta disponibilidad (HA), configure `--scheduler=external` en todos los servidores API y complete esas reinicias antes de agregar `default-scheduler` a la lista de `profiles` del scheduler externo. Reemplace el proceso del scheduler externo para cargar el nuevo perfil. Verifique el campo `scheduler` en `/litek8s/v1/integrations` para confirmar el modo de cada servidor. Los vínculos existentes sobreviven al cambio. Agende un nuevo Pod sin especificar `schedulerName` para verificar la transferencia.

Para revertir los cambios, elimine `default-scheduler` de la configuración externa y reinicie el scheduler. Luego, inicie cada servidor de litek8s con `--scheduler=builtin`. Los pods asignados al perfil alternativo continúan dependiendo del scheduler externo. Utilice un provisionador externo o volúmenes pre-enlazados para los pods programados externamente. El scheduler integrado provisiona las solicitudes `local-path` mientras programa los pods.

## Reenvío externo de tráfico de Services

Establezca `--service-dataplane=external` en todos los servidores de API y agentes. Ejecute kube-proxy **v1.33.13** en modo iptables en cada nodo que sirva tráfico ClusterIP o NodePort. Esta opción selecciona al propietario del Servicio de forma independiente de `--pod-network` y `--policy-provider`. El perfil de referencia utiliza crun, el puente integrado y la superposición WireGuard, y la NetworkPolicy integrada. Los nodos y agentes locales requieren Linux con privilegios y crun o CRI. Utilice el mismo backend de iptables para kube-proxy y la red de Pod en un host específico. Habilite el reenvío IPv4, haga que el puente sea visible para iptables con `br_netfilter`, y asegúrese de que el nodo pueda enrutar a los CIDR de Pod en otros nodos. Permita los NodePorts relevantes a través del firewall de cualquier host.
[Kubernetes v1.33 Service IPs virtuales](https://v1-33.docs.kubernetes.io/docs/reference/networking/virtual-ips/)

Dale a kube-proxy un kubeconfig dedicado que llegue al API directamente a través de una dirección de servidor. Otorgue los permisos en el `system:node-proxier` ClusterRole ascendente, incluido el watch ServiceCIDR. Establezca `--hostname-override` en el nombre Kubernetes Node y `--cluster-cidr` en el CIDR del cluster Pod (`10.42.0.0/16` por defecto). Supervise kube-proxy por separado y supervise su punto final local `/healthz`. Si se detiene, las reglas del kernel existentes pueden continuar sirviendo el último estado sincronizado. Se reanuda cuando kube-proxy se vuelve a conectar. El agente mantiene al propietario seleccionado a través de reconexiones, y Node La preparación continúa rastreando al agente, el tiempo de ejecución y Pod red. [Inicio de Kubernetes v1.33.13 kube-proxy](https://github.com/kubernetes/kubernetes/blob/v1.33.13/cmd/kube-proxy/app/server.go) · [Permisos de nodo-proxier ascendente](https://github.com/kubernetes/kubernetes/blob/v1.33.13/plugin/pkg/auth/authorizer/rbac/bootstrappolicy/policy.go#L574)

La API continúa asignando direcciones y puertos de Servicio, reconciliando Endpoints y EndpointSlices, y proporcionando DNS integrado. Las variables de entorno del entorno de Servicio permanecen disponibles, incluyendo ClusterIP y el puerto en modo externo de la API de Kubernetes. En modo externo, litek8s omite las reglas de iptables de Servicio, los escuchadores de NodePort, y los escuchadores y la publicación de estado de LoadBalancer incluidos. Un controlador de LoadBalancer separado puede gestionar las direcciones de entrada. Consulte [Servicios LoadBalancer](networking.md#services-loadbalancer-en-servidores-y-nodos) para la gestión compartida y para cambiar el propietario de los servicios sin clases. Verifique `serviceDataplane` en `/litek8s/v1/integrations` y `litek8s.dev/service-dataplane=external` en los nodos conectados.

Comienza con nodos limpios. Para cambiar un cluster existente, programa un período de mantenimiento y detén todos los procesos que instalan las reglas de Service en los nodos afectados. Reinicia los nodos a la nueva configuración, eliminando cualquier regla persistente del propietario anterior, antes de comenzar con el nuevo propietario. Los agentes en modo externo se niegan a iniciarse cuando el backend iptables activo todavía tiene las cadenas de Service integradas. Para revertir, detén kube-proxy en todas partes y elimina sus reglas antes de reiniciar litek8s con el propietario integrado. Reconcilia cualquier estado existente de LoadBalancer con el controlador LoadBalancer seleccionado. Los cambios de propiedad de Service pueden interrumpir el tráfico mientras se reconstruyen las reglas.

### Validación

Ejecutar en invitados Linux desechables con puertos SSH y LAN no utilizados. El perfil litek8s requiere una construcción Linux del candidato, kubectl v1.33.13 para la arquitectura del invitado, y `jq` en el host de la prueba. El fixture verifica los checksums de kube-proxy fijados para arm64 y amd64, y utiliza BusyBox fijado con digest para la carga de trabajo.  Verifica ClusterIP, NodePort, DNS, enlaces de Servicio, NetworkPolicy, cambios de EndpointSlice, propiedad de reglas, reinicio del worker durante una falla del proxy, y eliminación de reglas al eliminar un Servicio. La ejecución upstream utiliza la misma carga de trabajo y el kube-proxy gestionado con kubeadm del cluster de referencia.

```bash
export BENCH_WORK="$PWD/target/spec12/piece8/external"
export BENCH_LAN_PORT=47800
set -o pipefail
bench/vm.sh up cria 2431 1024 2 192.168.77.31
bench/vm.sh up crib 2432 1024 2 192.168.77.32
bench/vm.sh scp cria "$LINUX_KUBECTL" /tmp/kubectl
bench/vm.sh ssh cria 'sudo install -m 0755 /tmp/kubectl /usr/local/bin/kubectl'
for node in cria crib; do
  bench/vm.sh ssh "$node" 'sudo apt-get update -qq && sudo apt-get install -y -qq crun iptables curl'
done
bench/spec12-service-dataplane-e2e.sh external "$LINUX_LITEK8S" 2>&1 | tee "$BENCH_WORK/qualification.log"
bench/vm.sh down crib
bench/vm.sh down cria
bench/vm.sh lanhub-stop

export BENCH_WORK="$PWD/target/spec12/piece8/upstream"
bench/spec12-upstream.sh up
bench/spec12-service-dataplane-e2e.sh upstream 2>&1 | tee "$BENCH_WORK/qualification.log"
bench/spec12-upstream.sh down
```

## etcd externo

Utilice etcd 3.6 con TLS mutuo verificado y un prefijo de clave dedicado. etcd gestiona las revisiones y el consenso, y una clave de escritor respaldada por "lease" aísla las escrituras del servidor de API. Cada servidor de API mantiene una vista indexada en memoria alimentada por una observación de prefijo. `/readyz` espera una revisión linealizable y que esa vista se sincronice. Los clientes vuelven a listar después de que expire el cursor de observación. Una respuesta de escritura indeterminada requiere leer el objeto antes de intentar la modificación. Las listas continuas leen la primera revisión de etcd de la página. Si la compresión ha eliminado esa revisión, el servidor devuelve HTTP 410 para que el cliente pueda volver a listar.

Habilite la autenticación de etcd y otorgue al certificado del cliente acceso de lectura y escritura al prefijo dedicado, incluyendo la barra final. Por ejemplo, un administrador de etcd puede ejecutar lo siguiente utilizando sus credenciales de mantenimiento. El nombre común del certificado del cliente es `litek8s`.

```sh
etcdctl user add litek8s --no-password
etcdctl role add litek8s
etcdctl role grant-permission litek8s readwrite /clusters/lab/ --prefix
etcdctl user grant-role litek8s litek8s

litek8s apiserver --data-dir /srv/litek8s/lab \
  --storage-backend=etcd --etcd-endpoints=https://etcd1.example:2379,https://etcd2.example:2379 \
  --etcd-prefix=/clusters/lab --etcd-ca-file=/etc/litek8s/etcd-ca.pem \
  --etcd-cert-file=/etc/litek8s/etcd-client.pem --etcd-key-file=/etc/litek8s/etcd-client.key
```

Este comando ejecuta un único servidor API. Proteja la clave del cliente con el modo `0600`. Mantenga el directorio de datos para la autoridad de certificación API local, el firmante y la identidad de unión. Realice una copia de seguridad separada de etcd, utilizando la misma protección que las claves privadas del servidor. Los archivos de identidad incluyen `tls.json`, `sa.key` y `join-token`. Utilice un archivo de identidad separado para la salud de los miembros de etcd, la compresión, las instantáneas y el mantenimiento. [Autenticación y autorización de etcd](https://etcd.io/docs/v3.6/op-guide/authentication/rbac/)

Utiliza `--encryption-provider-config` para proteger los valores de los objetos seleccionados. La misma política se puede utilizar con importación, exportación y reescritura offline. Ver…
[Encriptación de objetos API en etcd externo](etcd-encryption.md) para el despliegue,
rotación y restauración.

### Servidores de API redundantes

Implementa dos o más frontends detrás de un balanceador de carga TCP estable que gestione las actualizaciones a TLS y HTTP. Asigna a cada frontend su propio directorio de datos y una dirección de API accesible desde los demás. Utiliza los mismos puntos de acceso de etcd y un prefijo dedicado, la misma dirección IPv4 del balanceador de carga y puerto, y la misma configuración del cluster y la configuración de autenticación. Por ejemplo, en el primer frontend, añade estas opciones al comando de etcd anterior:

```text
--no-node --listen=0.0.0.0:6443 --in-cluster-port=0
--advertise-address=api1.example:6443 --etcd-api-endpoint=192.0.2.40:6443
```

Ejecuta los agentes de nodo de forma independiente y combínalos a través del balanceador de carga. El autor posee sus conexiones en vivo y publica el balanceador de carga como el punto final del Servicio `default/kubernetes`. Para la resolución de nombres integrada en el cluster, configura un oyente `--cluster-dns` accesible en cada frontend o transmite los puertos TCP y UDP 53 a través del balanceador de carga al vincular la resolución de nombres a una dirección comodín. Dirige las kubeconfig de los clientes al balanceador de carga y utiliza `tls-server-name: kubernetes.default.svc`. Realiza la prueba `/readyz` y utiliza `--authorization-mode=RBAC` con las mismas configuraciones de autenticación en cada frontend. Mantén al menos un autor y un agente de respaldo durante las actualizaciones. Un agente de respaldo que utiliza un protocolo de disponibilidad interno diferente al de su autor, reporta como no disponible hasta que ambos utilicen el mismo protocolo.

La primera interfaz almacena el certificado de servicio, la clave de firma de la cuenta de servicio y el secreto de unión, bajo el prefijo dedicado de etcd. Cada interfaz deriva la misma CA (Autoridad de Certificación) del clave de firma.  Si se omite el parámetro `--hpa-controller`, las interfaces existentes utilizan el modo HPA registrado en la identidad compartida. Un nuevo cluster registra `builtin` por defecto. Se debe utilizar una bandera explícita para coincidir con el modo almacenado. Tratar las instantáneas de etcd y el acceso al prefijo como acceso a las claves privadas del cluster y a los Kubernetes Secrets.

Para convertir un prefijo existente de un solo servidor etcd, detenga ese servidor y inicie el primer frontend multi-servidor utilizando su directorio de datos y archivos de identidad. Inicie otros frontends con directorios vacíos después de que el primero inicialice el prefijo. Actualice todos los binarios del servidor API antes de habilitar este modo. Para una migración offline, detenga todos los frontends antes de la exportación y utilice las banderas de conexión originales. Importe a un prefijo vacío antes de habilitar el modo multi-servidor. Después de restaurar una instantánea multi-servidor a un nuevo cluster etcd, inicie los frontends con directorios locales frescos y el prefijo y la configuración del cluster guardados.

Los clientes utilizan una revisión etcd linealizable en cualquier interfaz. El poseedor del lease gestiona las escrituras, la asignación de CIDR para Servicios y Pods, y la reconciliación del controlador. Durante la elección, una interfaz puede seguir sirviendo a los clientes actuales mientras que las escrituras pueden devolver 503. Tras un fallo, el sucesor debe esperar a que expire el lease de escritura de 20 segundos si el servidor antiguo no puede revocarlo. Después de que cambie el lease, una solicitud anterior no puede confirmarse en el escritor antiguo. Lee el objeto antes de intentar una escritura indeterminada. Conexiones como sesiones de agente, exec y redirecciones de puertos se reestablecen a través del balanceador de carga. El historial de observabilidad permanece local a cada interfaz. Un "watch" puede reanudar desde su versión de recurso en una interfaz "caliente" que aún conserva ese historial. Un cursor expirado, incluso uno anterior al snapshot de una interfaz recién iniciada, requiere una lista. Se requiere un quorum externo de etcd independientemente del número de interfaces. [Las API de etcd garantizan](https://etcd.io/docs/v3.6/learning/api_guarantees/)

El fixture multi-frontend de etcd 3.6.5 desechable se ejecuta con `bench/etcd-integration-e2e.sh /path/to/litek8s --multi-server-only`.

### Migración sin conexión

1. Detenga todas las escrituras, incluidas las de los controladores. Detenga el servidor WAL o siga el procedimiento de mantenimiento del cluster Raft para verificar que exista una instantánea consistente que contenga las últimas escrituras aplicadas. Proteja una copia de seguridad de la fuente y la identidad del cluster.
2. Si el WAL de origen está encriptado, siga el procedimiento de reescritura en texto plano antes de exportar. [Encriptación del WAL y reversión](wal-encryption.md#revertir-los-cambios). Cree un archivo de archivado con `litek8s storage export-local --wal /path/to/objects.wal --output /secure/objects.json`. Para Raft, pase `--raft-snapshot /path/to/snap-*.snap` con el archivo de instantánea verificado específico. Los objetos exportados incluyen Secrets y RBAC. Proteja el archivo de archivado de la misma manera que protege la copia de seguridad de origen.
3. Utilice un nuevo directorio de servidor de API con la identidad y las claves de la fuente. Para un destino encriptado, proporcione su política de encriptación durante la importación inicial y en cada intento de reintento.

   ```sh
   litek8s storage import-etcd --input /secure/objects.json --data-dir /srv/litek8s/lab \
     --etcd-endpoints=https://etcd1.example:2379,https://etcd2.example:2379 \
     --etcd-prefix=/clusters/lab --etcd-ca-file=/etc/litek8s/etcd-ca.pem \
     --etcd-cert-file=/etc/litek8s/etcd-client.pem --etcd-key-file=/etc/litek8s/etcd-client.key \
     --encryption-provider-config /etc/litek8s/encryption.yaml
   ```

   La importación comienza con un prefijo vacío, verifica los recuentos de objetos y el contenido, y registra un rango de versiones de recursos discontinuo. Si se interrumpe, ejecuta de nuevo el comando con el mismo archivo y prefijo. Mantén los lectores para cada proveedor y clave que ya se hayan utilizado durante la importación. Para un destino de texto plano, omita la opción `--encryption-provider-config`.
4. Inicie el servidor de la API en modo etcd, utilizando la misma política de cifrado para un destino cifrado.  Vuelva a listar las cachés de los clientes y verifique la identidad y las cargas de trabajo del cluster antes de volver a abrir el tráfico.

Para reparar el orden de eventos a partir de una importación completa de etcd, detenga el servidor de API y ejecute nuevamente `storage import-etcd` con la opción `--repair-event-order`, el archivo de copia original y el mismo prefijo. La reparación verifica el archivo de copia contra el contenido actual y comprueba que cada copia de Event que se va a reescribir sigue siendo su registro de importación original. Realice la reparación antes de reescribir la encriptación si `rewrite-etcd` informa que la autoridad de importación de eventos heredada está invertida. Si la operación se interrumpe, repita el proceso con la misma opción y el archivo de copia antes de reiniciar el servidor.
[Corrección de errores y recuperación de eventos](etcd-encryption.md#resolver-errores-al-reescribir-events)

Para volver a WAL, detén el servidor API con respaldo en etcd. Para una fuente encriptada, proporcione una política que pueda leer todos los valores de los objetos actuales. El archivo de copia contiene objetos descifrados.

```sh
litek8s storage export-etcd --output /secure/latest.json --data-dir /srv/litek8s/lab \
  --etcd-endpoints=https://etcd1.example:2379,https://etcd2.example:2379 \
  --etcd-prefix=/clusters/lab --etcd-ca-file=/etc/litek8s/etcd-ca.pem \
  --etcd-cert-file=/etc/litek8s/etcd-client.pem --etcd-key-file=/etc/litek8s/etcd-client.key \
  --encryption-provider-config /etc/litek8s/encryption.yaml
litek8s storage import-wal --input /secure/latest.json --data-dir /srv/litek8s/lab-wal
```

Para una fuente de texto plano, omita `--encryption-provider-config` al exportar. Restaure la identidad en el nuevo directorio y vuelva a listar los clientes después del inicio. Elimine la fuente WAL después de la primera escritura aceptada en etcd.

Toma instantáneas de etcd con una identidad de operador. Restaura en un cluster etcd aislado utilizando `etcdutl snapshot restore`. Para los observadores de Kubernetes, utiliza un incremento de versión y marca las versiones incrementadas como compactadas. Reinicia el cluster restaurado con un directorio de identidad de litek8s fresco, que contenga el material de firma y TLS respaldado, y la configuración de prefijo restaurada. Lista y verifica los objetos antes de aceptar escrituras. El marcador de backend del directorio antiguo lo vincula al ID original del cluster etcd y al prefijo.
[etcd recuperación de desastres](https://etcd.io/docs/v3.6/op-guide/recovery/)

## CRI, CNI y políticas

Las [precondiciones de tiempo de ejecución y red](runtime-integrations.md) incluyen containerd 2.1.6, CNI de propiedad de la ejecución y CNI directa de crun. litek8s asigna el CIDR de Pod para cada nodo. El IPAM de la red asigna las direcciones de Pod, y las rutas de red seleccionadas conectan entre los CIDR de los nodos. litek8s mantiene DNS y el proxy de servicios. Utilice `--policy-provider=none` para el perfil "solo puente". El [perfil kube-router](kube-router.md) añade el enrutamiento BGP y la aplicación de NetworkPolicy externa a la CNI de crun.

Trasladar las cargas de trabajo de CRI al almacén de imágenes de Kubernetes de containerd, ya sea a través del runtime o mediante un registro. La API de Docker y la carga de imágenes de desarrollo aún utilizan el almacén de imágenes crun.

## Etiquetas SELinux de los volúmenes

Consulta los [requisitos del nodo](runtime-integrations.md#selinux-en-nodos-linux).
Usa la misma etiqueta de archivo en los contenedores que montan un volumen.
El agente etiqueta los archivos gestionados, incluido `emptyDir`, antes de usarlos.
Para PV locales estáticos con sistema de archivos, prepara un árbol exclusivo
con el tipo de archivo de la política de contenedores (normalmente
`container_file_t`). Evita rutas solapadas y datos ajenos. El agente fija el
directorio y comprueba los tipos antes de cambiar categorías. Nunca reetiqueta
`hostPath` de forma recursiva. Prepara los sockets del controlador por separado
con una política adecuada para él y sus contenedores auxiliares.

Un PV con sistema de archivos, etiqueta explícita y `CSIDriver.spec.seLinuxMount:
true` usa por defecto la opción de montaje de SELinux. El controlador debe
conservar las demás opciones y aplicar el contexto al preparar y publicar el
volumen. El agente verifica el montaje publicado y la etiqueta de su raíz.
Los contextos incompatibles bloquean la publicación hasta liberar el montaje
anterior. `spec.securityContext.seLinuxChangePolicy: Recursive` selecciona el
reetiquetado de archivos, que también se usa cuando el controlador no admite
contextos de montaje. Usa etiquetas compatibles al compartir almacenamiento de
escritura. El reetiquetado recursivo puede cambiar el acceso de otros usuarios
y no aísla escritores simultáneos incompatibles. Los dispositivos de bloques sin
sistema de archivos carecen de etiqueta de sistema de archivos.

Kubernetes 1.37 activa por defecto los montajes SELinux en todos los modos de
acceso. Durante una transición, `--selinux-mount-rwop-only` en el servidor API
los limita a ReadWriteOncePod. Retira los consumidores antes del cambio.
Consulta los eventos `FailedMount`, `SELinuxLabelConflict` y
`SELinuxChangePolicyConflict`, los contadores del nodo `volume_manager_selinux_*`
y el indicador integrado `selinux_warning_controller_selinux_volume_conflict`
en `/metrics`.

## CSI y StorageClasses locales

Las StorageClasses nuevas usan `reclaimPolicy: Delete` y
`volumeBindingMode: Immediate` de forma predeterminada. Indica `Retain`
al crear la clase si el aprovisionador debe conservar los datos tras eliminar
la solicitud. Crea otra clase para cambiar cualquiera de estos valores.
Los PV existentes conservan su propia política.

Habilita CSI en el servidor y en los nodos Linux privilegiados que ejecutan el controlador y los consumidores de volúmenes. Instala los "sidecars" del controlador con su RBAC publicado. Utiliza el directorio de socket del registrador: `/var/lib/kubelet/plugins_registry` y coloca cada socket del controlador en `/var/lib/kubelet/plugins`. El controlador necesita propagación compartida de montajes entre su contenedor y el nodo. La inscripción del controlador publica `CSINode`, incluyendo los IDs de los nodos del controlador y las claves de topología.

Tras reservar los directorios de complementos, el nodo CSI prepara
`/var/lib/kubelet/pods` antes del registro del controlador. En un nodo
nuevo, los controladores pueden montarlo como hostPath de tipo
`Directory`. El directorio debe pertenecer al usuario del agente y
no permitir escritura al grupo ni a otros usuarios. Un enlace simbólico
o un directorio inseguro desactiva CSI automático e impide el inicio
con `--enable-csi` explícito. Se conserva el contenido existente.

Un CSIDriver de confianza puede solicitar tokens de cuenta de servicio
vinculados al Pod para sistemas de archivos persistentes e integrados
mediante `spec.tokenRequests`. Usa destinatarios distintos. Un destinatario
vacío selecciona los predeterminados de la API. La duración predeterminada
es de una hora. Configura `spec.serviceAccountTokenInSecrets: true` para
entregar `csi.storage.k8s.io/serviceAccount.tokens` solo en el mapa de
secretos de `NodePublishVolume`. En otro caso se envía en el contexto
del volumen, que el controlador puede registrar. Protege los registros y
restringe la modificación de objetos CSIDriver. Estos tokens no se envían
en la preparación ni se guardan en el registro local de montajes. Los
volúmenes de bloques sin formato no los solicitan.

Para cargas de larga duración, configura `spec.requiresRepublish: true`
antes de montar el volumen. El nodo solicita datos nuevos de publicación
aproximadamente cada minuto, incluidos tokens nuevos si se solicitaron.
Si falla la actualización, se reintenta tras diez segundos y se conserva
el montaje. El controlador debe actualizar las credenciales sin sustituir
el montaje activo. Las credenciales pueden caducar si el controlador o
la API siguen sin estar disponibles.

Al eliminar una VolumeAttributesClass, queda pendiente la eliminación si
algún PVC la solicita, la indica como actual o la tiene como destino de
una modificación en curso. Un PV también protege su clase incluso después
de eliminar el PVC. Revisa los PV retenidos si la eliminación no termina.
Esta protección funciona independientemente de que el controlador CSI
permita cambiar los atributos del volumen.

Para un volumen CSI vinculado, el planificador integrado prefiere un nodo
donde el controlador esté registrado. Si ninguno es apto, el Pod puede
asignarse mientras se espera el registro. Para exigir el registro antes
de la asignación, establece `spec.preventPodSchedulingIfMissing: true` en
el CSIDriver. La afinidad de nodo del volumen sigue siendo obligatoria.
La asignación por sí sola no permite conectar ni montar el volumen.

El proveedor local gestiona las StorageClasses de `litek8s.dev/local-path`. Los provisioners externos gestionan sus nombres de provisioner correspondientes. Para `WaitForFirstConsumer`, litek8s selecciona un nodo utilizando el driver y su topología, y luego espera a que el provisioner externo cree el PV. Para un driver con capacidad de adjuntar, litek8s crea el VolumeAttachment y el external-attacher actualiza su estado y contexto de publicación. Mantén un nodo aislado si muere mientras mantiene un volumen. Un finalizador de Pod CSI mantiene la eliminación hasta que el nodo confirme la eliminación del volumen. Los Pods completados liberan sus volúmenes y attachments mientras sus objetos permanecen disponibles. Un volumen `ReadWriteOncePod` permanece con su consumidor actual hasta que se complete la limpieza, incluso si otro Pod se asigna directamente al nodo. Un Pod asignado directamente que compite por el volumen recibe una advertencia `FailedMount` que identifica la solicitud en uso.

El planificador integrado puede desalojar Pods de menor prioridad que usan solicitudes `ReadWriteOncePod` si todos están en el mismo nodo apto y los controladores necesarios están registrados allí. El Pod entrante espera a que termine la limpieza antes de tomar el relevo. Establece `preemptionPolicy: Never` en su PriorityClass para impedir que desaloje otros Pods.

Drena un nodo y completa la limpieza de CSI antes de deshabilitar CSI en él. Elimina los finalizadores y attachments de CSI del cluster antes de deshabilitar CSI en el servidor. Mantén el registro de CSI del nodo a través de reinicios.

### Usar CSI por defecto

1. Cree la clase CSI StorageClass con el nombre del provisionador del controlador. Pruebe con una PVC que nombre la clase y un Pod que escriba y lea el volumen. Para una clase `WaitForFirstConsumer`, permita que el scheduler coloque el Pod de prueba utilizando selectores o afinidad.
2. Promocione la clase CSI, y luego desestímala. Suspenda la creación de solicitudes que dependan del incumplimiento de estas dos acciones si la transición debe ser precisa. Cuando ambas clases estén marcadas como predeterminadas, las nuevas solicitudes que omitan la clase utilizarán la clase más reciente según la fecha de creación, y en caso de empate, se resolverá por el nombre de la clase en orden ascendente.

   ```sh
   kubectl annotate storageclass my-csi storageclass.kubernetes.io/is-default-class=true --overwrite
   kubectl annotate storageclass local-path --overwrite \
     storageclass.kubernetes.io/is-default-class=false \
     storageclass.beta.kubernetes.io/is-default-class=false
   kubectl get storageclass
   ```

3. Si también desea dejar de crear volúmenes locales, reinicie el servidor de la API de litek8s con `--local-provisioner=disabled`. Mantenga CSI habilitado y conserve los directorios de datos del servidor y los nodos. Verifique la configuración actual con `kubectl get --raw /litek8s/v1/integrations`. En un cluster HA, configure la opción en cada servidor para que siga la liderazgo.
4. Recrea un consumidor de una solicitud local existente y verifica sus datos. Luego, crea una solicitud omitiendo el `storageClassName` y verifica que su PV adjunto tenga el `spec.csi.driver` esperado. Cuando la provisión local está desactivada, el controlador integrado mantiene nuevas solicitudes `local-path` pendientes. Una solicitud que se refiere a un PV local o `Lost` compatible puede unirse con CSI desactivado. El controlador repara los vínculos interrumpidos y verifica el UID de la solicitud antes de que un Pod pueda utilizar el volumen. Actualiza los servidores de API antes que los agentes para que las comprobaciones de montaje puedan leer las etiquetas actuales del nodo. Para clusters que ya ejecutan CSI, coordina ambas actualizaciones en una única ventana de mantenimiento. Mantén los consumidores de volumen existentes y pausa las nuevas uniones de volumen hasta que el servidor y su agente de nodo se hayan actualizado. La nueva publicación de CSI requiere los UID de PVC y PV, y el manejo de volumen del controlador, que los agentes más antiguos no envían. Una solicitud completada se convierte en "Perdida" si su PV nombrado está ausente o ya no tiene la reserva asociada a esta solicitud. Restablecer el UID original de la solicitud al PV previsto permite la recuperación de la vinculación. Una solicitud explícita `storageClassName: ""` solicita un PV sin clase.

Mantén la StorageClass, PVs, PVCs y los datos del nodo existentes. El switch afectará la selección predeterminada para las solicitudes creadas después del cambio de anotación. Las solicitudes que ya estén asignadas a una clase, las mantengan. Para mover los datos de una carga de trabajo, provisiona una solicitud CSI separada, quiesce los escritores, copia o restaura los datos, verifica que sean correctos, y cambia la carga de trabajo a la nueva solicitud. Conserva la fuente y su respaldo mediante la validación. Para revertir la configuración predeterminada, activa `local-path` y desactiva la clase CSI. Reinicia el servidor con `--local-provisioner=enabled` para reanudar la provisión local. Mantén el controlador CSI y los sidecars funcionando para las solicitudes que ya estén en CSI.

Las unidades de almacenamiento CSI para PV admiten montajes completos de volumen, `subPath` y `subPathExpr` en crun y containerd.

La preparación de subcamino de CSI requiere `openat2` (Linux 5.6 o superior). La creación automática copia los permisos del volumen raíz y publica cada nuevo directorio utilizando `renameat2(RENAME_NOREPLACE)` después de verificar el modo. Si el bit de ID difiere del modo que Linux heredería, el agente utiliza el evento de creación de directorios del kernel para restaurar los permisos en el inode creado. En un kernel o sistema de archivos que no puede reportar y abrir ese inode por handle, pre-crea el subdirectorio con los permisos requeridos. Soporta directorios y archivos regulares, crea directorios faltantes dentro de las publicaciones escribibles, y expande expresiones desde el entorno resuelto del contenedor. Se rechazan rutas absolutas, componentes `..`, enlaces simbólicos absolutos y cruces de montaje. Los enlaces simbólicos relativos pueden resolverse dentro del montaje publicado. El agente vincula el inode abierto a un nodo objetivo antes de que el runtime cree el contenedor. Conserva el objetivo a través de reinicios del agente y lo elimina antes de llamar a `NodeUnpublishVolume`. Una vinculación ocupada mantiene en espera la limpieza de CSI.

### Prueba de subrutas de CSI

Utilice `kubectl` v1.33.13 y Helm v3.18.6 en los fixtures de prueba 12 desechables. Configure `BENCH_WORK` y `KUBECONFIG` para cada perfil. Habilite CSI tanto en el servidor litek8s como en los nodos, tal como se describe a continuación. Ejecute el mismo gráfico y las pruebas de validación contra ambos clusters, utilizando el controlador hostpath v1.15.0, el provisioner v5.2.0, el attacher v4.8.0 y el registrar v2.13.0.

```sh
# litek8s
CSI_DRIVER_NODE=lk2 bench/csi-integration-e2e.sh "$KUBECONFIG" --setup-only
bench/csi-subpath-e2e.sh "$KUBECONFIG" bench/spec12-csi-hook.sh

# Stock Kubernetes v1.33.13
CSI_DRIVER_NODE=lk2 bench/csi-integration-e2e.sh "$KUBECONFIG" --reference-setup-only
bench/csi-subpath-e2e.sh "$KUBECONFIG" bench/spec12-csi-hook.sh --reference
```

La prueba verifica directorios literales y expandidos, archivos de solo lectura, y checksums estables a través de reinicios de agente, reinicios de contenedor y reemplazo de Pod. Verifica que el worker rechace enlaces simbólicos externos y rutas expandidas externas, y cuenta los montajes de vinculación y publicación antes y después de la eliminación de Pod. El fixture también espera la eliminación de los anexos y la eliminación de la recuperación. Mantiene el fixture del controlador compartido disponible para casos posteriores.

Ejecuta `dev/cargo test csi_subpath` en Linux para las pruebas específicas. Ejecuta `bench/fixture-tests.sh mounts` en un sistema Linux desechable para probar los volúmenes de imagen y los montajes bind de CSI en un espacio de nombres de montaje privado. La prueba de CSI verifica que al reemplazar una ruta después de resolverla se mantiene el enlace al inodo abierto. Kubernetes v1.33.13 también pasa al entorno de ejecución un montaje bind de la subruta abierta. Su mecanismo de resolución permite enlaces simbólicos absolutos que apuntan al interior del volumen y puede atravesar montajes anidados.
[Implementación de subtrayectoria Kubernetes Linux](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/volume/util/subpath/subpath_linux.go)

CSI admite PVs para sistemas de archivos y bloques sin formato. Para bloques sin formato, utilice `volumeMode: Block` en la solicitud y especifique la ruta del dispositivo en el `volumeDevices` de cada contenedor que lo utilice. Esto requiere un controlador CSI con soporte para bloques y un nodo Linux privilegiado utilizando crun o CRI. El entorno otorga el dispositivo mapeado al contenedor solicitante. Utilice `persistentVolumeClaim.readOnly: true` para acceder al dispositivo de forma de solo lectura en un contenedor sin privilegios.

### Prueba de bloques sin formato de CSI

Utilice el mismo método de trabajador desechable, el punto de anclaje de reinicio ejecutable y la configuración de CSI que se utiliza en la prueba de acceso de propiedad. En la ejecución del perfil combinado:

```sh
CSI_DRIVER_NODE=lk2 bench/csi-integration-e2e.sh "$KUBECONFIG" --setup-only
bench/csi-block-e2e.sh "$KUBECONFIG" bench/spec12-csi-hook.sh
```

Dirigirse a los puntos `BENCH_WORK` y `KUBECONFIG` en el perfil de Kubernetes v1.33.13 de referencia para ejecutar el caso de prueba:

```sh
CSI_DRIVER_NODE=lk2 bench/csi-integration-e2e.sh "$KUBECONFIG" --reference-setup-only
bench/csi-block-e2e.sh "$KUBECONFIG" bench/spec12-csi-hook.sh --reference
```

La prueba utiliza un bloque PVC de una clase `WaitForFirstConsumer`. Verifica la integridad de los bytes después del reinicio del agente y del contenedor, la visibilidad del dispositivo por contenedor, la entrada/salida de solo lectura, dos consumidores compartiendo un volumen estadiado, desconexión y reconexión, y la limpieza de las rutas de publicación y el dispositivo de bucle del controlador. El trabajador necesita `losetup` de util-linux, `/dev/loop-control` y dispositivos de bucle de Linux. litek8s utiliza un dispositivo de bucle de solo lectura para fijar cada publicación durante los reinicios del agente y lo libera antes de dejar de publicar.

### Orígenes de volumen no admitidos

Los nodos Linux pueden montar [exportaciones NFS registradas](runtime-integrations.md#nfs-nativo-en-linux).
Los nodos Linux admiten [LUN iSCSI asignados](runtime-integrations.md#iscsi-nativo-en-linux) con crun y volúmenes de sistema de archivos con containerd local.
Los orígenes iSCSI o FlexVolume no admitidos bloquean la preparación del volumen
con un error explícito. Las versiones anteriores podían escribir en
almacenamiento local temporal. Antes de actualizar los Pods afectados,
copia los datos que necesites y comprueba el almacenamiento de destino.
Un volumen sin origen sigue usando `emptyDir`. Para el almacenamiento
aprovisionado, usa una PVC admitida o un controlador CSI en línea.

### Volúmenes efímeros genéricos

Para `volumes[].ephemeral.volumeClaimTemplate`, el controlador crea una
PVC llamada `<nombre-del-pod>-<nombre-del-volumen>` en el espacio de
nombres del Pod. Usa las etiquetas, anotaciones y solicitud de almacenamiento
de la plantilla. Se aplican las comprobaciones habituales de cuota,
planificación, vinculación y montaje de PVC. El UID del Pod debe coincidir
con el del propietario controlador. Si hay otra PVC con el mismo nombre,
el Pod espera.

Al eliminar el Pod, el recolector de basura elimina su PVC. La política
de recuperación del PV determina si se elimina o conserva el almacenamiento.
Revisa las cuotas y clases de almacenamiento antes de actualizar. Los Pods
pendientes con plantillas válidas pueden empezar a aprovisionar almacenamiento.
Actualiza el servidor y el agente. El perfil microVM sigue excluyendo los
volúmenes efímeros genéricos.

### Volúmenes CSI efímeros en línea

Para la fuente `volumes[].csi` de un Pod, el controlador registrado debe declarar `Ephemeral` en `CSIDriver.spec.volumeLifecycleModes`. El agente de Linux publica el sistema de archivos directamente a un destino para el UID del Pod y el nombre del volumen. Transmite el tipo de sistema de archivos de la fuente, la bandera de solo lectura, los atributos del volumen y la referencia opcional `nodePublishSecretRef` del espacio de nombres del Pod. Establezca `podInfoOnMount: true` para los controladores que utilizan la identidad del Pod o la clave de contexto `csi.storage.k8s.io/ephemeral`.

El controlador gestiona la asignación y la eliminación en `NodePublishVolume` y `NodeUnpublishVolume`. Los volúmenes montados sobreviven un reinicio del agente, y un nuevo Pod obtiene almacenamiento incluso si tiene el mismo nombre. Se debe conservar el controlador y el archivo `csi-mounts.json` del agente durante el proceso de desmontaje y reinicios del nodo. El finalizador de limpieza del Pod litek8s espera la confirmación del nodo.

Un Pod que ya tiene el volumen de scratch más antiguo para la misma entrada `volumes[].csi` mantiene ese volumen hasta que el Pod sea eliminado. El agente no publica una segunda instancia además de esta. Crear un nuevo Pod representa el límite de recreación, incluyendo la sustitución con el mismo nombre. Solo un contenedor de inicialización, un contenedor de aplicación o un contenedor temporal causan que un volumen sea publicado, por lo que un volumen inline sin usar no espera a que el controlador se registre. Una vez que `NodeUnpublishVolume` se registra en `csi-mounts.json`, la eliminación local de la ruta inline no requiere que el controlador esté registrado. Sin embargo, una publicación o desempaquetado pendiente sí lo requiere.

Con crun y containerd, el `fsGroup` del Pod define el grupo de los archivos proyectados y activa la herencia del grupo en los directorios `emptyDir`. Los volúmenes `emptyDir` en memoria respetan un `sizeLimit` positivo al montarse.

Para los sistemas de archivos CSI en línea y persistentes, los controladores que anuncian `VOLUME_MOUNT_GROUP` reciben el `fsGroup` del Pod en `NodePublishVolume` y, cuando corresponde, en `NodeStageVolume`. El controlador aplica el grupo. Los dispositivos de bloque sin formato no reciben un grupo de montaje.

Si el controlador no ofrece esa capacidad, el agente de Linux comprueba `CSIDriver.spec.fsGroupPolicy` en cada publicación. `File` activa los cambios de propiedad para volúmenes de sistema de archivos con escritura. `None` los desactiva. La opción predeterminada, `ReadWriteOnceWithFSType`, requiere un tipo de sistema de archivos y un volumen en línea o un PV con `ReadWriteOnce` o `ReadWriteOncePod`. El agente verifica primero el montaje publicado y respeta `fsGroupChangePolicy: OnRootMismatch`. Omite montajes anidados, enlaces simbólicos y archivos con varios enlaces físicos. Los cambios de grupo y permisos persisten. En volúmenes grandes, el recorrido recursivo puede retrasar otras operaciones CSI en el nodo.

En la fase de finalización, el agente elimina un sandbox de Docker o detiene un crun o sandbox de CRI para liberar su red. Los contenedores de tareas que finalizan permanecen disponibles para los registros.

Estas pruebas están cubiertas en el proceso. El flujo de trabajo de Linux principal aún necesita `bench/csi-inline-e2e.sh` para la configuración predefinida, y nuevamente con la opción `--reference`. Esta comprobación fue realizada en la versión anterior y no se ha vuelto a ejecutar para esta corrección.

En el conjunto de fixtures desechables Spec 12, habilite CSI tanto en el servidor como en los workers, y ejecute la prueba con los parámetros `BENCH_WORK` y `KUBECONFIG` del fixture.

```sh
bench/csi-inline-e2e.sh "$KUBECONFIG"
```

Utilice `--reference` con el conjunto de pruebas de Kubernetes v1.33.13.

```sh
bench/csi-inline-e2e.sh "$KUBECONFIG" --reference
```

Ambas perfiles utilizan Hostpath CSI v1.15.0 y el registrador de nodo v2.13.0. El gateway compara la autorización, el aislamiento de volúmenes, los montajes de solo lectura y la eliminación, tanto en condiciones normales como cuando el agente o kubelet están detenidos. Verifica que los objetivos de nodo y los directorios de respaldo del driver desaparezcan, y que el Pod superviviente mantiene sus datos tras reiniciar. litek8s prefiere el directorio del nodo con `inline~` para distinguir los nombres "inline" de los nombres de PV. Ambos perfiles utilizan las mismas "handles" de volumen visibles para el driver.
[Kubernetes CSI montador v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/volume/csi/csi_mounter.go)

### Prueba de propiedad y reinicio de CSI

Utilice un cluster Linux aislado y privilegiado con kubeconfig, `kubectl` v1.33.13, `jq`, y un trabajador cuyo agente puede detenerse independientemente del servidor API. Comience habilitando CSI en el servidor y el worker, y habilitando el provisionador local integrado. Instale la configuración de hostpath existente en el worker, y luego ejecute el proceso de transferencia con un hook ejecutable para ese cluster.

```sh
CSI_DRIVER_NODE=worker bench/csi-integration-e2e.sh "$KUBECONFIG" --setup-only
bench/csi-storage-handoff-e2e.sh "$KUBECONFIG" /path/to/cluster-hook
```

Para la fixture de VM Spec 12 desechable, inicie un clúster nuevo con los valores predeterminados. Utilice `lk2` para `CSI_DRIVER_NODE` y pase `bench/spec12-csi-hook.sh` como el hook. El mismo hook también admite la parada y el inicio del kubelet de la fixture de referencia.

El hook recibe `local disabled` o `local enabled` para reiniciar el servidor API con el valor correspondiente de `--local-provisioner` y esperar a que su API esté disponible. Recibe `agent stop NODE` o `agent start NODE` para detener o iniciar el proceso del agente trabajador. Conserva los contenedores en ejecución y los volúmenes, incluyendo el controlador y ambos sidecars del lado del controlador, mientras el agente está detenido. Para los agentes de systemd instalados, estas acciones son `systemctl stop litek8s-agent` y `systemctl start litek8s-agent` en el worker seleccionado, con `KillMode=process`.

La prueba verifica la fuente PV, el propietario y la retención del checksum local original, así como las solicitudes pendientes por la configuración local deshabilitada y el almacenamiento sin clases explícito. Elimina un consumidor CSI montado cuando el agente esté detenido y verifica que la conexión permanezca. Después de que el agente retorna, espera la desconexión, verifica el checksum después de la reconexión y comprueba la eliminación de la recuperación. El controlador fijado garantiza que se despubliquen y se desestaminen antes de la desconexión, y la desconexión antes de la eliminación del volumen. La prueba restaura los valores predeterminados y la configuración local de provisioning, y elimina sus cargas de trabajo. El controlador y las clases permanecen instalados para la configuración de prueba de integración combinada.

Para ejecutar la misma prueba en la referencia de Kubernetes v1.33.13 con el provisionador local-path de Rancher de referencia, utiliza la opción `--reference-setup-only` con el comando de configuración y `--reference` con la prueba. La prueba escala el provisionador local de la referencia a cero y lo restaura. El hook detiene y reinicia el kubelet del worker de la referencia.

El controlador PV v1.33.13 vincula los PV existentes de forma independiente, sin necesidad de asignación dinámica, y delega nuevos volúmenes utilizando la anotación del proveedor asociado a la solicitud. Además, en Kubernetes (upstream), se asigna un valor predeterminado retroactivamente para las solicitudes pendientes elegibles que se crearon cuando no existía un valor predeterminado. En litek8s, la selección del valor predeterminado ocurre durante la creación de la solicitud. En el cluster de referencia, el controlador de adjuntar/desconectar normalmente espera a que el kubelet informe que el volumen ya no se está utilizando y tiene rutas de desconexión forzada. litek8s espera a que el agente confirme la limpieza del montaje a través del finalizador del Pod. El controlador externo-attacher posee las llamadas de adjuntar y desconectar del controlador del driver en ambos perfiles.
[Controlador PV Kubernetes v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/volume/persistentvolume/pv_controller.go)
· [Reconciliador de adjuntar/desconectar de Kubernetes v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/volume/attachdetach/reconciler/reconciler.go) · [CSI external-attacher v4.8.0](https://github.com/kubernetes-csi/external-attacher/blob/v4.8.0/pkg/controller/csi_handler.go) · [Controlador Hostpath CSI v1.15.0](https://github.com/kubernetes-csi/csi-driver-host-path/blob/v1.15.0/pkg/hostpath/controllerserver.go)

### Restauración de instantáneas CSI

Instala las CRDs de VolumeSnapshot y el controlador de snapshots, y ejecuta el sidecar de snapshotter con el controlador. El controlador de snapshots gestiona los finalizadores de vinculación y protección para los snapshots y su contenido. El sidecar de snapshotter llama al controlador para crear y eliminar snapshots. El provisionador externo restaura los datos en un nuevo PV de filesystem utilizando una StorageClass para el mismo controlador.
[Controlador de instantáneas CSI v8.2.0](https://github.com/kubernetes-csi/external-snapshotter/blob/v8.2.0/pkg/common-controller/snapshot_controller.go)
· [CSI aprovisionamiento externo v5.2.0](https://github.com/kubernetes-csi/external-provisioner/blob/v5.2.0/pkg/controller/controller.go)

Detenga las escrituras antes de crear la instantánea. Espere a que la
instantánea indique `status.readyToUse` antes de crear una solicitud en el
mismo namespace. En `spec.dataSourceRef` o `spec.dataSource` indique el grupo
`snapshot.storage.k8s.io`, el tipo `VolumeSnapshot` y el nombre de la
instantánea. Solicite al menos el tamaño indicado por `status.restoreSize`.
El controlador de instantáneas v8.2.0 usa `spec.dataSource` para reconocer
una restauración en curso. El aprovisionador externo v5.2.0 lee primero
`spec.dataSource` y, si falta, `spec.dataSourceRef`.

Si el VolumeSnapshot pertenece al mismo namespace, litek8s escribe ambos
campos al crear, reemplazar o aplicar un parche a la solicitud. Vuelve a
normalizarlos después de la admisión mutante para que tanto la admisión
de validación como ambos componentes vean la misma solicitud. Si solo
hay un campo almacenado, get, list y watch devuelven los dos. Los parches
JSON se aplican a esa misma vista. Leerla deja intacto el objeto almacenado.
Las actualizaciones de estado guardan el estado nuevo y la especificación
original aunque un webhook la modifique. Si ambos campos están presentes,
deben coincidir. Si `dataSourceRef` incluye un namespace, este se conserva
solo en ese campo y la identidad completa del origen es inmutable. litek8s
rechaza referencias explícitas a instantáneas de otro namespace. Verifique
los datos restaurados antes de pasar la carga a la nueva solicitud.

Una clase `Delete` de snapshot elimina el objeto de contenido y el snapshot de respaldo cuando se elimina su VolumeSnapshot. Una clase `Retain` mantiene ambos. Conserva el identificador de snapshot del contenido retenido y el respaldo en el que se basa, para su recuperación posterior. Para eliminar intencionalmente un snapshot retenido después de eliminar su VolumeSnapshot, cambia la propiedad `spec.deletionPolicy` del contenido a `Delete` y elimina el contenido mientras el controlador y el acompañante estén disponibles. Deja que ambos componentes de snapshot sigan ejecutándose hasta que las eliminaciones solicitadas se completen. Con CSI habilitado, al eliminar un espacio de nombres que aún contiene un VolumeSnapshot con un finalizador, se mantiene ese espacio de nombres hasta que el controlador de snapshots elimine el finalizador y registre la limpieza de la política de eliminación. Las solicitudes de restauración pendientes para estos snapshots se eliminan incluso cuando no tienen un finalizador de PVC, incluyendo después de un reinicio, para evitar que el controlador de snapshots permanezca esperando en ellas. Otros recursos personalizados en el espacio de nombres se eliminan directamente una vez que los objetos protegidos han desaparecido. Con CSI deshabilitado, la eliminación del namespace elimina el VolumeSnapshot junto con otros recursos personalizados y no espera a un finalizador de snapshot. El fixture de hostpath almacena sus snapshots en el worker seleccionado, por lo que la pérdida del almacenamiento de ese worker también implica la pérdida de sus snapshots.

La configuración de la ruta hostpath para los volúmenes dinámicos permite la creación de volúmenes dinámicos. Estos PVs incluyen la etiqueta `pv.kubernetes.io/provisioned-by` y el finalizador "external-provisioner", y la operación de eliminación espera a que este finalizador esté presente. litek8s elimina un PV dinámico solo cuando ambas etiquetas y el finalizador están presentes. El provisionador externo v5.2.0 aún puede reconocer un PV estático sin etiquetar, utilizando su driver, y eliminar el volumen de respaldo una vez que el PV se libera con la política de eliminación "`Delete`". Utilice "`Retain`" cuando sea necesario preservar ese volumen de respaldo. Las comprobaciones de checksum, Retain y Delete del gateway utilizan volúmenes dinámicos. La restauración crea un nuevo PV dinámico a partir de la instantánea. El gateway elimina el volumen de origen antes de verificar el checksum de la instantánea, que corresponde a los datos de la instantánea.

Ejecuta la prueba de restauración en un nuevo cluster Linux privilegiado y desechable con `kubectl` v1.33.13, `jq` y `curl`. Utiliza el perfil de VM "Spec 12" incluido, con CSI habilitado tanto en el servidor como en los nodos de trabajo, utilizando un nodo de trabajo específico como `lk2`.

```sh
CSI_DRIVER_NODE=lk2 bench/csi-integration-e2e.sh "$KUBECONFIG" --setup-only --snapshots
bench/csi-snapshot-restore-e2e.sh "$KUBECONFIG"
```

Para Kubernetes v1.33.13, utilice `--reference-setup-only --snapshots` en el comando de configuración y `--reference` en la prueba de restauración. Ambos utilizan el controlador de instantáneas v8.2.0 sin modificar y el sidecar. La prueba elimina el volumen de origen antes de verificar el checksum restaurado, verifica la protección durante una restauración sin conexión y al reiniciar un controlador, y verifica Retener y Eliminar contra los archivos de snapshot del controlador. En caso de éxito, elimina sus cargas de trabajo y recursos de snapshot. El controlador hostpath, el sidecar, las StorageClasses y los CRDs permanecen instalados para su reutilización. En caso de fallo, imprime diagnósticos y mantiene sus recursos en el cluster de descarte para su inspección.
### Ampliación del sistema de archivos con CSI

Establece `allowVolumeExpansion: true` en la clase de almacenamiento CSI y ejecuta el driver con su función estándar `external-resizer`, con permiso para modificar el estado de PVs y PVCs. Aumenta `spec.resources.requests.storage` en el PVC vinculado. El resizer posee `ControllerExpandVolume`, la capacidad del PV y la transferencia para la expansión del nodo. El agente llama a `NodeExpandVolume` para un sistema de archivos `ReadWriteOnce` o `ReadWriteOncePod` publicado y escribible, cuando el driver lo anuncia. La solicitud incluye la ruta publicada, la ruta de staging cuando esté presente, el tamaño de almacenamiento asignado en bytes y las credenciales del `nodeExpandSecretRef` cuando está configurado. El método de transferencia heredado `FileSystemResizePending` utiliza la capacidad del PV cuando la asignación y su estado de redimensionamiento no están presentes. Los drivers solo de control pueden completar la redimensión directamente a través del resizer para los modos de sistema de archivos compatibles.

El estado de PVC mantiene la capacidad anterior hasta que el RPC del nodo se complete. Luego, el agente publica el tamaño confirmado en la solicitud y elimina el estado de redimensionamiento del almacenamiento. Acepta los estados `NodeResizePending` y `NodeResizeInProgress`, así como la condición heredada `FileSystemResizePending`. En caso de un fallo transitorio de RPC o de escritura del estado, se realizan reintentos con retroceso limitado. Después de un reinicio del worker o una resincronización completa de la alimentación, el agente verifica el estado pendiente para la solicitud montada. Un controlador que devuelve `FailedPrecondition` pausa la expansión para ese volumen en el nodo hasta que se elimine la última publicación. Los cambios en la expansión y el tamaño de recuperación requieren el acceso al sistema de archivos escribible soportado.

La transferencia se realiza utilizando Kubernetes v1.33.13. Kubernetes registra errores para la expansión en uso por cada volumen montado y soporta la expansión a través de múltiples nodos. El perfil litek8s mantiene los errores transitorios como candidatos para reintentos y reconcilia la expansión después de la publicación, incluso cuando recupera un Pod ya en ejecución. [Kubernetes CSI expander](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/volume/csi/expander.go) · [Kubernetes node-expansion state machine](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/volume/util/operationexecutor/node_expander.go) · [External resizer v1.13.2](https://github.com/kubernetes-csi/external-resizer/tree/v1.13.2)

#### Prueba de ampliación con el volumen montado y reinicio

Utilice un conjunto de pruebas desechables Spec 12, con CSI habilitado en el servidor y el worker. El "hook" de la VM requiere `BENCH_WORK` para el conjunto de pruebas en ejecución. El trabajador seleccionado necesita dispositivos de bucle, `losetup`, `mkfs.ext4` y `resize2fs`. Construya el proxy de prueba con Go 1.23 o superior, para la arquitectura del worker, por ejemplo, `arm64`.

```sh
proxy="$(mktemp -d)/csi-expansion-proxy"
(cd bench/csi-expansion-proxy && CGO_ENABLED=0 GOOS=linux GOARCH=arm64 go build -mod=readonly -o "$proxy" .)
CSI_DRIVER_NODE=lk2 bench/csi-expansion-e2e.sh "$KUBECONFIG" bench/spec12-csi-hook.sh "$proxy"
```

Ejecute el mismo comando con la opción `--reference` añadida en un cluster Kubernetes v1.33.13 Spec 12 separado; esto verifica la versión del servidor y reinicia el kubelet de ese trabajador. El gateway utiliza el controlador hostpath v1.15.0, el provisionador y el attach existente, y el resizer estándar v1.13.2. La implementación de prueba de hostpath valida la solicitud de expansión del nodo, pero mantiene sus volúmenes como directorios. El proxy de la fixture redirige las llamadas CSI y expande el sistema de archivos ext4 basado en bucles bajo el directorio de datos del controlador después de que hostpath acepte `NodeExpandVolume`. [Implementación de nodo hostpath](https://github.com/kubernetes-csi/csi-driver-host-path/blob/v1.15.0/pkg/hostpath/nodeserver.go)

La prueba ejecuta continuamente a través del Pod original montado. Verifica la activación de StorageClass, el crecimiento de la PV antes del avance del estado de PVC, una falla temporal de un nodo y un intento de reintento interrumpido al detener el agente del worker. Comprueba que un reintento tras reiniciar crece el sistema de archivos, actualiza la capacidad del PVC a `128Mi`, elimina el estado pendiente y preserva la identidad del contenedor y la suma de comprobación de los datos del escritor.

## Controladores de cargas de trabajo

Para limitar el historial de Pods, inicia `litek8s apiserver` con
`--terminated-pod-gc-threshold=N`. El valor predeterminado, cero, desactiva
esta limpieza. Un valor positivo conserva hasta N Pods aptos en fase Failed
o Succeeded entre **todos los espacios de nombres**. El controlador revisa
el historial al arrancar y agrupa las nuevas terminaciones durante 20 segundos.
Elimina primero los Pods desalojados y después los más antiguos, en lotes de
hasta 64. También se pierde el acceso a sus registros mediante la API de Pods.
Los Jobs sin terminar conservan sus Pods para calcular el progreso. Los
borrados pendientes quedan fuera del límite y los finalizadores pueden
demorar la eliminación. Usa el mismo límite en todos los servidores de API.
Con varios servidores y etcd externo, elígelo al crear el clúster.

El controlador HPA integrado reconcilia `autoscaling/v1` y `autoscaling/v2` de forma predeterminada. El controlador utiliza la descubrimiento para resolver un objetivo dentro del namespace del HPA y leer y escribir su subrecurso `/scale`. Esto cubre las cargas de trabajo integradas y los CRDs que son servidos por litek8s. Para un objetivo personalizado, habilita `subresources.scale` en la versión del CRD que se está sirviendo y establece `specReplicasPath` y `statusReplicasPath` para los campos de réplicas enteros. Establece `labelSelectorPath` para el campo de cadena que selecciona los Pods de la carga de trabajo. El controlador de la carga de trabajo es responsable de mantener ese selector y de reconciliar el campo de réplicas con Pods reales. Utiliza `--hpa-controller=disabled` para mantener los objetos HPA y el `/scale` manual disponibles con la reconciliación integrada deshabilitada. El controlador muestrea CPU y memoria utilizando el proveedor de métricas de recursos seleccionado. Se necesitan solicitudes de recursos para los objetivos de utilización. Se tienen en cuenta las mediciones obsoletas y faltantes de manera conservativa al considerar la reducción de escala. litek8s rechaza exponentes numéricos de rango fuera del rango de 32 bits firmados en la creación y reemplazo de JSON, la fusión de JSON y las uniones estratégicas, el resultado de las "JSON Patch", y la anotación de métricas en `autoscaling/v1`. Kubernetes v1.33 limita algunos exponentes más grandes a ese rango.

Una APIService agregada seleccionada para métricas necesita verificación de TLS en el backend y autorización delegada para la cuenta de servicio del HPA. Cuando el servidor de API se ejecuta con `--kubernetes-authentication`, la revisión de tokens delegada debe solicitar el público `https://metrics.k8s.io`. Cuando el HPA es responsable del recuento de réplicas, se debe omitir este campo en la reconciliación periódica de Git. El controlador integrado también admite métricas personalizadas de Pod y Objetos, y métricas externas de un APIService verificado. El adaptador seleccionado mantiene su función como fuente del HPA durante una falla, y las métricas fallidas bloquean la escalada. Para ejecutar un controlador HPA estándar, configure `--hpa-controller=disabled` antes de iniciarlo. Consulte [adaptadores de métricas HPA](specs/12-hpa-adapters.md) para la configuración de autenticación delegada y el fixture de carga de trabajo de la cola.

Utilice [RolloutPolicy](rollout-policy.md) para optar una Despliegue para observación o recuperación automática de plantillas de Pod. El modo de observación permite que Helm o GitOps gestionen la recuperación de despliegues. Además, una reversión de un despliegue de Helm también puede restaurar otros objetos de chart. Trate los datos persistentes, las migraciones de bases de datos y la recuperación a nivel de despliegue como operaciones de la aplicación.

## Reproducir las pruebas de integración

- `bench/etcd-integration-e2e.sh /path/to/litek8s` utiliza un etcd real 3.6.5 y kubectl.  Verifica mTLS, un escritor protegido, una observación durante la compresión, respuestas de escritura perdidas, brechas de revisión, paginación consistente, una ejecución de admisión, eliminación durante una alerta de espacio, conmutación de observación, persistencia, conmutación de WAL, exportación inversa y restauración de instantáneas, y el corpus L0/L1.
- `bench/integrations-network-e2e.sh cri|crun /path/to/linux/litek8s` utiliza dos invitados privilegiados con ejecución (runtime) fijada y los componentes CNI.
- `bench/integrations-cri-auth-e2e.sh` y `bench/integrations-cri-stream-e2e.sh` verifican una descarga privada desde un registro y una conexión interactiva con ajuste de tamaño de la terminal.
- `bench/integrations-network-policy-e2e.sh /path/to/linux/litek8s` utiliza kube-router v2.10.0 en dos máquinas Linux para verificar la CNI enrutada, las reglas de denegar y permitir para las políticas de red, y la recuperación ante fallos del proveedor.
- `bench/csi-integration-e2e.sh /path/to/isolated-kubeconfig` prueba el controlador de ruta de alojamiento v1.15.0, el registrador de controlador de nodo v2.13.0, el aprovisionamiento v5.2.0 y el agregador v4.8.0 con kubectl sin modificar. Verifica el traspaso de solicitudes exclusivo mientras el Pod completado todavía está presente.
- `bench/spec11-hpa.sh /path/to/isolated-kubeconfig` impulsa BusyBox 1.36.1 a través de la escalada y la reducción de escala estabilizada. Ejecuta el mismo script con `disabled` como segundo argumento contra un cluster iniciado con `--hpa-controller=disabled` para verificar que la escalada manual funciona fuera de los límites de un HPA almacenado.
- [Laboratorio del scheduler externo](../../bench/external-scheduler-e2e.sh) se ejecuta con `bench/external-scheduler-e2e.sh /path/to/litek8s /path/to/kube-scheduler`. Requiere kube-scheduler v1.33.13, kubectl, Bash y Python 3. Ejecuta un servidor WAL temporal y un programador de referencia contra dos nodos simulados, verifica el comportamiento "Pending" durante una falla, y verifica conflictos y reinicios. No requiere un entorno de ejecución de contenedores ni credenciales del cluster. Establece `KEEP_SCHEDULER_LAB=1` para preservar los registros privados y el WAL después de una ejecución exitosa.
- `bench/spec12-hpa-scale.sh KUBECONFIG DISPOSABLE_CONTEXT builtin` verifica la escalada impulsada por CPU a través de la ruta de réplicas anidada y el selector de estado de un CRD, incluyendo escrituras "stale" `/scale` después de ediciones de los padres y reemplazo de objetivos. Utilice `disabled` para la verificación manual de la escalada o `upstream` contra Kubernetes v1.33.13. Los perfiles `builtin` y `upstream` requieren un nodo programable y métricas de CPU de Pod funcionales.
- `bench/rollout-policy-e2e.sh /path/to/isolated-kubeconfig` utiliza Helm 4.0.0 y NGINX 1.28.0-alpine para la actualización y la recuperación.
- `bench/integrations-combined-e2e.sh /path/to/isolated-kubeconfig` utiliza una implementación gestionada por HPA con CSI y RolloutPolicy en un cluster etcd y CRI de dos nodos. Un Pod en el nodo par lee los datos originales a través del Servicio de la carga de trabajo después del despliegue.

El flujo de integración [manual](../../.github/workflows/kubernetes-integrations.yml) ejecuta los perfiles de carga de trabajo de etcd y crun en CI. Utiliza máquinas virtuales dedicadas y rutas `LITEK8S_HOME` aisladas para ejecuciones locales.

### Combinaciones probadas

| Perfil | Resultado |
| --- | --- |
| WAL en macOS, kubectl v1.33.13 | L0/L1 obtuvieron 57/57. |
| etcd 3.6.5 con mTLS con ámbito, kubectl v1.33.13 | L0/L1 obtuvieron una calificación de 57/57. Se completaron: migración, exportación inversa, restauración de instantáneas, rechazo de TLS, gestión de escritor, y compresión de monitorización en tiempo real. |
| WAL, crun 1.14.1, Ubuntu 24.04 arm64 | Las versiones de Helm v4.0.0 y NGINX 1.28.0-alpine pasaron una actualización bajo tráfico y un retroceso de la liberación de Helm tras una falla de preparación. Helm restauró el Deployment y el ConfigMap. La política de Deployment recuperó una imagen defectuosa independiente. |
| Red de crun integrada y volúmenes locales, kubectl v1.33.13 | Todas las 17 pruebas de L2 y las 11 pruebas de L3 fueron exitosas. Los diagramas L4 seleccionados: Podinfo, metrics-server y el provisionador local de OpenEBS, pasaron las pruebas de instalación y verificación. |
| WAL, crun 1.14.1, HPA integrado | BusyBox 1.36.1 pasó de una réplica a dos y volvió a una al terminar la ventana de estabilización de reducción de réplicas. |
| Dos nodos, containerd 2.1.6 o crun 1.14.1, plugins CNI 1.8.0 | Ambos perfiles sin políticas superaron las pruebas de tráfico entre nodos y de Services con NGINX 1.27.5-alpine, adopción del runtime y limpieza de IPAM. También pasaron la recuperación de containerd, las descargas privadas y el cambio de tamaño de la terminal. |
| Dos nodos, crun 1.14.1, complementos CNI 1.8.0 y kube-router 2.10.0 | Aprendizaje de rutas BGP, comprobaciones de políticas de tráfico y acceso pasadas. Restauración del reinicio del proveedor, verificación de la disponibilidad del nodo. |
| WAL y crun con referencias CSI. | Provisionamiento estático y diferido, fallo y recuperación de conexión, reinicio de pods y agentes, eliminación de namespaces y recuperación de recursos (Delete/Retain). |
| Dos nodos, etcd, containerd, CNI, CSI, HPA y políticas de despliegue. | Una implementación gestionada por HPA escaló de 1 a 2 y luego de nuevo a 1. Tras la implementación de su imagen, un cliente en el nodo de pares accedió a los datos CSI originales a través del Servicio. Las pruebas de actualización y recuperación de Helm y NGINX también fueron exitosas en este perfil. |
| WAL y Docker Engine 29.1.3, Ubuntu 24.04 arm64 | Se aprobaron seis casos de aprendizaje L2 para la preparación del despliegue, contenedores iniciales, volúmenes compartidos, pruebas HTTP, registros, ejecución y reenvío de puertos. |

Consulte [las mediciones de rendimiento](integrations-performance.md) para obtener los detalles exactos de las construcciones, los rangos, la huella, la ejecución oficial de conformidad y los objetivos de lanzamiento.
