# CNI con enrutamiento y NetworkPolicy de kube-router

El perfil `cni/kube-router` utiliza kube-router v2.10.0 como demonio host en cada nodo Linux privilegiado. litek8s asigna los CIDR de los Pods de cada nodo y crun invoca la cadena de plugins CNI de bridge, IPAM local y portmap. kube-router anuncia las rutas de los Pod mediante BGP y aplica las NetworkPolicy. litek8s proporciona el enrutamiento de servicios y DNS para `10.43.0.0/16`.

Configure cada puente CNI de cada nodo como `kube-bridge` y configura host-local con la CIDR de Pod asignada a ese nodo. Habilita el reenvío IPv4 y `br_netfilter` con `net.bridge.bridge-nf-call-iptables=1`. Instala `ipset` y `iptables` en el host. La topología de referencia utiliza dos nodos en una LAN, con la IP interna del nodo disponible en esa LAN y el puerto TCP 179 entre los nodos. Configura el reenvío de salida de Pod fuera de la CIDR de Pod del cluster.

Seleccione este perfil tanto en el servidor de API como en todos los agentes. Utilice directorios separados para el estado de los nodos al cambiar de perfil.

```bash
--runtime=crun --pod-network=cni --policy-provider=external \
  --external-policy-provider=kube-router \
  --cni-config=/etc/cni/net.d/10-litek8s.conflist --cni-bin-dir=/opt/cni/bin
```

Ejecuta el binario kube-router fijado como un servicio anfitrión privilegiado. Proporciona un kubeconfig protegido con los permisos de kube-router upstream y utiliza el nombre de nodo litek8s para `--hostname-override`.

```bash
kube-router --kubeconfig=/etc/kube-router/kubeconfig --hostname-override="$NODE_NAME" \
  --run-router=true --run-firewall=true --run-service-proxy=false --run-loadbalancer=false \
  --enable-cni=false --enable-pod-egress=false --enable-overlay=false \
  --service-cluster-ip-range=10.43.0.0/16 \
  --health-addr=127.0.0.1 --health-port=20244 \
  --metrics-addr=127.0.0.1 --metrics-port=20245 \
  --routes-sync-period=5s --iptables-sync-period=5s
```

El nodo se une antes de que kube-router comience, para que sus controladores puedan leer el CIDR asignado de los Pod. La preparación del nodo requiere el punto final de salud de kube-router, la versión fijada, la sincronización completa de rutas y la restauración completa del firewall IPv4. El agente mantiene los inicios de Pod mientras el proveedor está inactivo y se reanuda cuando se recupera. La anotación `litek8s.dev/pod-network-profile` del nodo reporta `cni/kube-router`.

En dos invitados Ubuntu desechables en la misma red LAN, ejecute `BENCH_WORK=/path/to/fixture bench/integrations-network-policy-e2e.sh /path/to/linux/litek8s`. Los invitados necesitan crun, ipset, iptables, curl y jq. El fixture instala kube-router v2.10.0, plugins CNI v1.8.0 y kubectl v1.33.13.  Verifica el tráfico de Pod y Servicio entre nodos, las reglas de denegación y autorización de NetworkPolicy, y la disponibilidad de los nodos durante un reinicio del proveedor.

El componente se probó en dos máquinas virtuales Ubuntu 24.04.5 arm64 con Linux 6.8.0-147 y crun 1.14.1. NGINX 1.28.0-alpine pasó las pruebas de preparación HTTP, DNS, ClusterIP, NodePort, LoadBalancer y HostPort. Los clientes BusyBox 1.36.1 verificaron la denegación de la entrada y el permiso selectivo sobre la ruta aprendida a través de BGP. Detener kube-router hizo que el nodo no estuviera listo, y al reiniciarlo se restauraron tanto la disponibilidad como el cumplimiento de las políticas. Ambos nodos recuperaron las asignaciones de IP de sus Pods después de la limpieza.

Consulte la guía de usuario de [kube-router](https://www.kube-router.io/docs/user-guide/) y las [verificaciones de estado del controlador](https://www.kube-router.io/docs/health/).

## Perfil externo de doble pila

Un cluster litek8s fresco y de un solo servidor puede utilizar la misma cadena CNI directa con IPv4 e IPv6. Utilice crun, plugins CNI **v1.8.0**, kube-router **v2.10.0** para BGP y NetworkPolicy, y kube-proxy estándar **v1.33.13** en modo iptables para el enrutamiento de servicios. Configure IPv4 e IPv6 en la red local del nodo, habilite BGP entre los nodos, y active el enrutamiento y el filtrado de red para ambas familias. Cada configuración local del host necesita un rango para cada CIDR de Pod asignado al Nodo y rutas predeterminadas para ambas familias.

Utilice los indicadores de perfil anteriores en el servidor y los agentes, agregando `--service-dataplane=external` y `--node-ip-v6` de cada nodo. El servidor también toma tanto `--cluster-cidr-v6` como `--service-cidr-v6`. IPv4 sigue siendo la familia primaria Node y Pod.

```bash
--node-ip=192.168.77.41 --node-ip-v6=fd77:77:77::41 \
  --cluster-cidr=10.42.0.0/16 --node-cidr-mask-size=24 \
  --cluster-cidr-v6=fd42:42:42::/56 --node-cidr-mask-size-v6=64 \
  --service-cidr-v6=fd43:43:43::/112 --service-dataplane=external \
  --cluster-dns=192.168.77.41:53
```

Utilice `--enable-ipv6=true` en kube-router y pase `--service-cluster-ip-range=10.43.0.0/16,fd43:43:43::/112`. Mantenga el proxy de servicio deshabilitado. Utilice `--cluster-cidr=10.42.0.0/16,fd42:42:42::/56` en kube-proxy. Permita el paso de ambas familias de direcciones a través de los firewalls del host, según las necesidades de la carga de trabajo. El modo de ejecución, los CIDR de los Pods y los CIDR de los Servicios están fijos durante toda la vida de este perfil. Proporcione un nuevo cluster y migue las cargas de trabajo para volver a utilizar la red integrada.

Los servicios utilizan por defecto IPv4 `SingleStack`. Utilice `PreferDualStack` o `RequireDualStack` para solicitar ambas familias y `ipFamilies` para elegir la familia principal del servicio. El objeto de puntos finales heredados sigue esta familia principal. Los slices de puntos finales segmentan los backends por tipo de dirección. El resolvedor integrado proporciona respuestas A y AAAA para Servicios ClusterIP y sin cabeza, a través del socket DNS configurado. Los servicios de la API de inicio y el transporte DNS utilizan IPv4 en este perfil.

Ejecuta la misma carga de trabajo en pares separados de invitados Ubuntu 24.04 Linux frescos en una red local privada con acceso en tránsito a los componentes y registros de imágenes enlazados. El script utiliza los invitados ya presentes en `BENCH_WORK`. Se espera que utilice `duala` y `dualb` con las direcciones IPv4 `192.168.77.41` y `192.168.77.42` por defecto.  Sobrescribe `NODE_A`, `NODE_B`, `A_IP` y `B_IP` para que coincidan con el par preparado. Utiliza un prefijo IPv6 no utilizado: `fd77:77:77::/64`. El script provisiona los servicios del sistema y las rutas de host, y luego elimina el espacio de nombres de la carga de trabajo. Desecha los invitados después de recopilar los registros y las mediciones.

```bash
BENCH_WORK=/path/to/litek8s-guests bench/spec12-dual-stack-e2e.sh external /path/to/linux/litek8s
BENCH_WORK=/path/to/upstream-guests bench/spec12-dual-stack-e2e.sh upstream
```

Ambas entidades verifican las direcciones IP de Podes a través de nodos, las direcciones IP IPv4 e IPv6 de ClusterIP, y los NodePorts, así como los registros A y AAAA para los VIPs y los puntos finales sin cabeza. También revisan las políticas de red, las reglas de reenvío de kube-proxy y la ruta predeterminada para los servicios IPv4. El objetivo es provisionar kubeadm y kubelet v1.33.13, utilizando la misma CNI y perfil de políticas. Las pruebas de Linux y rendimiento están pendientes.

- [Configuración de doble pila kube-router v2.10.0](https://github.com/cloudnativelabs/kube-router/blob/v2.10.0/docs/ipv6.md)
- [Asignación Kubernetes v1.33.13 Service](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/registry/core/service/storage/alloc.go)
