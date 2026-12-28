# Red entre nodos

Los pods en distintos nodos se comunican a través de una malla WireGuard del
kernel que litek8s configura por sí mismo: cada nodo recibe un `/24` del CIDR
del cluster (`10.42.0.0/16` por defecto) y una interfaz `litek8s-wg`, con cada
uno de los demás nodos como peer cuyas allowed IPs son el pod CIDR de ese nodo.
Las direcciones de los pods nunca se enmascaran (masquerade) entre nodos, así
que un pod ve la dirección real del pod que le habla, y los Services hacen DNAT
directamente a pods en otros nodos.

Las máquinas de casa suelen estar detrás de NAT, y una VM barata en la nube a
menudo tiene solo una dirección privada propia. litek8s maneja eso sin una VPN
delante:

- cada peer tiene un keepalive de 25 s, así que un nodo al que nadie puede
  llegar igual funciona: envía primero, y WireGuard aprende de dónde vienen
  sus paquetes;
- los endpoints vistos desde otros nodos se ofrecen como endpoints extra para
  probar, así que una casa cuyo router reenvía el puerto de WireGuard, o lo
  mapea igual para todos los destinos, es alcanzada directamente por los demás
  nodos;
- un par de nodos sin ningún camino directo pasa por un **relay**, un nodo al
  que ambos llegan.

```mermaid
flowchart LR
    subgraph cloud["VM en la nube · dirección pública"]
        s["servidor<br/>relay"]
    end
    subgraph home1["casa 1 · NAT"]
        a["nodo a"]
    end
    subgraph home2["casa 2 · NAT"]
        b["nodo b"]
    end
    a -->|"WireGuard, keepalive"| s
    b -->|"WireGuard, keepalive"| s
    a <-.->|"directo cuando los NAT lo dejan pasar,<br/>si no a ⇄ s ⇄ b"| b
```

## Relays

Por defecto los servidores hacen de relay (los nodos con el label
`node-role.kubernetes.io/control-plane`, que tiene el propio nodo de
`litek8s apiserver`). Ponle un label a otros nodos para que también hagan de
relay, o para dejar fuera a un servidor:

```bash
kubectl label node my-cloud-vm litek8s.dev/relay=true
kubectl label node my-server litek8s.dev/relay=false
```

Para usar una topología fija, actualiza primero todos los agentes y servidores.
Asigna la etiqueta `litek8s.dev.node-restriction.kubernetes.io/wireguard-role`
con el valor `hub` a los nodos de tránsito y después el valor `spoke` a los
extremos. Sin etiqueta se mantiene la malla normal. Un valor desconocido se
trata como `spoke`. Un extremo solo establece sesiones WireGuard con los
hubs. Para alcanzar otro nodo que no sea hub, ambos lados usan el primer
hub por nombre con conectividad directa confirmada en ambos sentidos.
`litek8s.dev/relay=false` impide el tránsito por un hub. Si ninguno sirve,
se retira el prefijo (`no-hub`), incluso si hay un camino directo. Para
volver a la malla, quita primero la etiqueta de los extremos.

Una sesión directa que antes respondía puede declararse inaccesible tras
dos ecos perdidos y 20 s sin recibir tráfico. Durante el arranque o al
usar un relay se mantiene la ventana de 40 s.

El camino de datos se queda en el kernel. Cuando `a` y `b` no tienen camino
directo y el relay `s` llega a ambos:

- en `a`, el peer `s` recibe el pod CIDR de `b` en sus allowed IPs (y la
  entrada propia de `b`, ninguna); lo mismo en `b` para `a`;
- `s` descifra, su tabla de ruteo devuelve el paquete a `litek8s-wg`, y
  WireGuard lo cifra hacia el otro nodo.

Cada relay reenvía solo entre peers de WireGuard y solo entre direcciones de
pods (cadena de filtro `LITEK8S-OVERLAY`: `-i litek8s-wg -o litek8s-wg -s
<cluster CIDR> -d <cluster CIDR> -j ACCEPT`, todo lo demás que venga del
overlay de vuelta hacia él se descarta; los nodos que no hacen de relay lo
descartan todo). Los peers son los nodos del cluster, que se unieron con el
token, y WireGuard acepta de cada uno solo sus propias direcciones de pods (o,
a través de un relay, las de los nodos que están detrás), así que el relay no
es un reenviador abierto.

Ambos extremos eligen el mismo relay. WireGuard descarta las respuestas
que no vuelven por la misma ruta. Entre los relays accesibles desde ambos
lados se elige el de menor tiempo de ida y vuelta a → relay → b. Cada agente
informa del tiempo de ida y vuelta a cada peer directo usando los pings que
se describen más adelante, con valores suavizados en incrementos de cerca
de un cuarto (1, 2, 3, 4, 5, 6, 8, 10, 13, 16, 20, 25, 32, 40, 50, 63, 79,
100 ms…). Para cada enlace se promedian los datos de ambos extremos.

Para evitar cambios continuos, el par conserva su relay mientras el tiempo
no supere el de la mejor ruta en más del 25 % más 2 ms. Si deja de ser
apto se descarta de inmediato. Solo se usan relays sin mediciones (agentes
antiguos) cuando no hay ninguno medido. En ese caso se usa rendezvous
hashing para repartir los pares sin cambiar las rutas al agregar otro relay.

## Cómo se entera un nodo

Cada agente observa a sus peers cada 10 s, y le envía a cada peer al que rutea
directamente un pequeño datagrama UDP por WireGuard (a la dirección de overlay
del peer, puerto 9): WireGuard responde a un paquete de datos con un keepalive
en menos de 10 s, así que un camino que funciona lleva tráfico en ambos
sentidos (los keepalives por sí solos terminan siendo unilaterales: un paquete
recibido pospone el del otro lado).

| estado | significado |
|---|---|
| `direct` | ruteado directamente: llegó algo en los últimos 40 s por una sesión con menos de 180 s; con relay: se completó un handshake en la entrada directa desde que el par pasó por relay |
| `unreachable` | observado durante 40 s sin eso |
| `unknown` | observado durante menos de 40 s (recién arrancado, o la ruta acaba de cambiar); se conserva el último estado conocido |

Lo reporta al servidor, que lo guarda en el objeto Node (así cada servidor de
un control plane HA calcula las mismas rutas a partir de los mismos objetos) y
calcula las rutas:

- un par pasa por relay solo cuando un lado reporta al otro como
  `unreachable`: los pares que funcionan directamente nunca pasan por relay;
- vuelve a directo cuando ningún lado lo reporta más. La entrada directa sigue
  configurada mientras está en relay, sin allowed IPs, así que sus keepalives
  siguen sondeando el camino;
- si no hay ningún relay al que lleguen ambos lados, el par se queda en su
  entrada directa (`unreachable` en las rutas).

Mientras un peer está en silencio, su agente prueba el siguiente de sus
endpoints conocidos cada 20 s: el que anuncia, aquellos en los que otros nodos
lo ven (de donde vienen sus paquetes, detrás de su NAT) y, para un servidor, la
dirección a la que el agente se conecta al API server. Un peer que logra pasar
conserva el endpoint que WireGuard aprendió de sus paquetes.

Eso alcanza a un nodo detrás de NAT siempre que su router deje entrar paquetes
de otros nodos: un port forward de UDP 51820, un mapeo full-cone, la misma LAN.
Entre dos NAT que no lo hacen, no hay hole punching con el que contar: los
routers Linux, por ejemplo, le dan un puerto nuevo a un flujo cuando un paquete
sin respuesta del otro lado llegó primero, así que ningún lado ve nunca
contestar al puerto al que envía. Un par así pasa por relay, lo que consume
ancho de banda del relay (en una VM en la nube, su egress); reenvía el puerto
en uno de los routers para hacerlo directo.

Los cambios van al kernel peer por peer (sin reemplazo de todo el dispositivo),
así que rutear un par de otra forma nunca reinicia las demás sesiones.

## Cómo verlo

Anotaciones en cada Node:

| anotación | escrita por | contenido |
|---|---|---|
| `litek8s.dev/wireguard-public-key`, `litek8s.dev/wireguard-endpoint` | el agente, al unirse | su clave y el endpoint que anuncia |
| `litek8s.dev/wireguard-peers` | el servidor, a partir de los reportes del agente | peer → `{"state": "direct", "endpoint": "203.0.113.7:51820"}` |
| `litek8s.dev/wireguard-routes` | el servidor | peer → `direct`, `via <relay>` o `unreachable` |

```bash
kubectl get node home-a -o jsonpath='{.metadata.annotations.litek8s\.dev/wireguard-routes}'
# {"cloud":"direct","home-b":"via cloud"}
litek8s tree
# ├─ nodes
# │  ├─ Node cloud   Ready, 3 pods, pods 10.42.0.0/24
# │  ├─ Node home-a  Ready, 2 pods, pods 10.42.1.0/24, overlay: home-b via cloud
```

Métricas, en la observabilidad integrada ([observability.md](observability.md)),
por nodo:

| serie | |
|---|---|
| `litek8s_overlay_peer_receive_bytes_total{peer}`, `..._transmit_bytes_total{peer}` | contadores de WireGuard por peer |
| `litek8s_overlay_peer_last_handshake_age_seconds{peer}` | |
| `litek8s_overlay_peer_direct{peer}` | 1 directo, 0 inalcanzable |
| `litek8s_overlay_peer_relayed{peer,via}` | 1 cuando se llega a través de `via` |
| `litek8s_overlay_relayed_bytes_total` | en los relays: bytes reenviados para otros |
| `litek8s_overlay_peer_rtt_seconds{peer,via}` | ida y vuelta del último ping por el overlay (con `via` si hay relay). Se omite si no hubo respuesta |
| `litek8s_overlay_peer_pings_lost_total{peer}` | pings sin respuesta del peer |

```bash
litek8s query 'rate(litek8s_overlay_relayed_bytes_total[5m])'
litek8s query 'litek8s_overlay_peer_relayed == 1'
litek8s query 'avg_over_time(litek8s_overlay_peer_rtt_seconds[5m])'
litek8s query 'rate(litek8s_overlay_peer_pings_lost_total[5m]) * 10'   # proporción de pings perdidos
```

Cada nodo responde a pings en su dirección del overlay (puerto UDP 7) y
desde allí envía uno a cada nodo cada 10 s. Siguen la misma ruta que el
tráfico de los pods, incluido el relay cuando se usa. Si la respuesta no
llega antes de la siguiente ronda, el ping cuenta como perdido. Solo se
responde al CIDR del cluster, con un paquete del mismo tamaño que el ping.
Los nodos con versiones sin esta función no responden y sus peers cuentan
todos esos pings como perdidos.

## Una VM en la nube con IP pública

La dirección propia de una VM en la nube es privada (la pública es NAT 1:1).
Indícala con `--node-external-ip`: se convierte en el endpoint de WireGuard que
anuncia el nodo y en el `ExternalIP` del Node.

```bash
litek8s install server --node-external-ip 203.0.113.7       # or: litek8s apiserver ... --node-external-ip
litek8s install agent --join https://203.0.113.7:6443 --token ... --node-external-ip 198.51.100.4
```

Sin eso, los agentes igual prueban, para el nodo del servidor, la dirección a
la que se conectan al servidor, y el servidor aprende el endpoint público de
cada agente a partir de sus paquetes. Abre UDP 51820 (`--wireguard-port`) en el
security group de la VM.

## El API con otros nombres

El certificado del API server vale para `kubernetes.default.svc` y los demás
nombres internos del cluster, `localhost`, `127.0.0.1` y el hostname de la
máquina. Los kubeconfig que escribe litek8s se conectan a cualquier dirección
con `tls-server-name: kubernetes.default.svc`, y los secrets de cluster de
Argo CD pueden hacer lo mismo (`tlsClientConfig.serverName`). Los clientes que
no pueden (la autenticación Kubernetes de Vault, que llama a TokenReview; el
nombre DNS de un túnel o de un balanceador) necesitan el nombre en el
certificado: indícalo con `--tls-san`, repetible o separado por comas, nombres
DNS (`*.` permitido como primera etiqueta) o direcciones IP.

```bash
litek8s install server --tls-san k8s.example.com,203.0.113.7   # or: litek8s apiserver ... --tls-san ...
```

Cuando los nombres cambian, la misma CA vuelve a emitir el certificado en el
siguiente arranque: los nodos unidos, los kubeconfig y el token de join siguen
funcionando. Cada servidor HA tiene su propio certificado, así que detrás de un
balanceador dale los mismos nombres a todos. Un cluster creado por un
litek8s sin `--tls-san` no guardó la clave de su CA y no puede recibir más
nombres; su servidor registra en el log que `--tls-san` no se aplicó.

## Nombres de Services y DNS

El nombre de un Service puede comenzar con un dígito, como en `1gateway`.
Usa una sola etiqueta RFC 1123 en minúsculas de hasta 63 caracteres.
Un Pod puede resolver `1gateway.default.svc.cluster.local` a la ClusterIP
del Service.

Para un Service sin IP de clúster (`clusterIP: None`) y sin selector,
publica los puertos con nombre en sus EndpointSlices. Cada respuesta SRV
combina el puerto con las direcciones listas de ese mismo EndpointSlice.
Puedes publicar un nombre de puerto adicional. Si el Service ya declara
el nombre, los protocolos deben coincidir.

## Services LoadBalancer en servidores y nodos

Estos puertos forman parte del plano de datos integrado de Services. Para
el perfil de kube-proxy, consulta el [reenvío externo de tráfico de Services](kubernetes-integrations.md#reenvío-externo-de-tráfico-de-services).

Por defecto, el controlador integrado gestiona los Services sin clase de
`type: LoadBalancer`. Publica en `.status.loadBalancer` una dirección de
nodo, preferiblemente de un nodo listo y con `ExternalIP` si existe.
Los agentes escuchan en los puertos TCP del Service. Los clusters de
desarrollo publican esos puertos en loopback del host. Para exponerlos
públicamente, ábrelos en el grupo de seguridad de la VM. Si un puerto
está ocupado, el agente registra el error y vuelve a intentarlo cuando
cambian los Services. Si dos Services integrados piden el mismo puerto,
lo recibe el primero por namespace y nombre. Los NodePorts y los puertos
de comprobación de estado tienen prioridad.

Para limitar las nuevas conexiones TCP a los puertos del Service integrado,
indica los CIDR de clientes permitidos en `spec.loadBalancerSourceRanges`.
Si se omite la lista o está vacía, se permiten todos los orígenes. Indica la
dirección de red de cada CIDR. Por ejemplo, usa `192.0.2.0/24` para la
subred o `192.0.2.17/32` para un solo cliente IPv4. El agente
comprueba la IP de origen que recibe, que puede ser la del nodo del cliente
tras la traducción de direcciones. La comprobación también se aplica al
reenvío directo de Linux con `externalTrafficPolicy: Local`. ClusterIP,
NodePort y los puertos de comprobación de estado son independientes.
Restringe el acceso a los NodePorts por separado o desactiva su asignación
si los clientes deben usar solo el balanceador.

Para usar también un controlador externo, indica su clase en
`spec.loadBalancerClass` con un nombre cualificado de Kubernetes como
`example.net/frontend`. Puedes definirla al crear el Service o cambiar su
tipo a `LoadBalancer`. Mientras siga siendo `LoadBalancer` no se puede
añadir, cambiar ni quitar la clase. Al dejar de ser `LoadBalancer` se eliminan la
clase heredada y el estado del balanceador. El controlador externo gestiona
su propio frontend, estado y finalizadores de limpieza. litek8s conserva
el estado externo aunque el controlador no esté disponible. Los puertos
integrados del Service se cierran al iniciar el borrado. Los NodePorts y
las comprobaciones de estado siguen disponibles hasta que termine.

Para un proveedor que gestione Services sin clase, configura
`--loadbalancer-owner=external` en todos los servidores de API. En desarrollo,
usa `integrations.loadBalancerOwner: external` en `config.yaml` y reinicia el
cluster. Los agentes reciben el ajuste al conectarse. Actualiza todos los
servidores y agentes antes de combinar controladores o cambiar de responsable.
Si un agente antiguo se conecta en modo externo, el servidor registra un
aviso. Consulta el ajuste en `/litek8s/v1/integrations`. Los Services sin
clase conservan su estado hasta que el nuevo responsable lo actualice.
Para migrar con ambos frontends activos, crea un segundo Service, confirma
su dirección y estado, cambia el tráfico y elimina el anterior. Deja que su
controlador complete la limpieza. Antes de volver al controlador integrado,
haz que el externo limpie sus frontends sin clase y deje de gestionarlos.

En ambos modos están disponibles ClusterIP, DNS, Endpoints, EndpointSlices,
NodePorts TCP y puertos de comprobación de estado. Por defecto, la API
asigna NodePorts de datos. `allocateLoadBalancerNodePorts: false` impide
nuevas asignaciones automáticas y conserva los NodePorts explícitos o ya
asignados hasta que se quiten de `spec.ports[].nodePort`. Úsalo si el
proveedor enruta directamente a los Pods. El frontend integrado también
puede reenviar directamente desde el puerto del Service en ese caso.

Por defecto, el tráfico a la ClusterIP puede llegar a endpoints de
cualquier nodo. Con `internalTrafficPolicy: Local`, el proxy integrado usa
solo los endpoints del nodo del cliente. Este ajuste no afecta al
enrutamiento de NodePort ni de LoadBalancer.

Con el puente de crun, el proxy de Services y la red WireGuard integrados,
un proceso del host o un Pod con `hostNetwork` puede acceder a un Pod
remoto mediante una ClusterIP IPv4. Si el host eligió una dirección de
origen de la LAN, el destino remoto ve la puerta de enlace del puente de
Pods del nodo de origen. Esa dirección pertenece al CIDR de Pods del nodo
y puede circular por WireGuard. Se conserva el comportamiento de los
orígenes de Pod, los destinos locales y las conexiones directas a NodePort.

Para cada puerto del Service, el proxy elige primero los endpoints listos
permitidos por la política de tráfico. Si ninguno está listo en ese ámbito,
puede usar entradas de EndpointSlice con `terminating: true` que aún
acepten tráfico. Al igual que kube-proxy, interpreta la ausencia de
`serving` como verdadera. Estos endpoints no cuentan para las comprobaciones de
estado. Con la política Local, el proxy descarta los paquetes dirigidos al
puerto de la ClusterIP si solo hay endpoints disponibles en otros nodos.
Si no hay ninguno disponible en el cluster, rechaza las conexiones.

Con `externalTrafficPolicy: Local`, la API asigna `healthCheckNodePort` del
mismo rango que los NodePorts aunque su asignación para datos esté
desactivada. Una petición HTTP a ese puerto devuelve 200 si el nodo tiene
un endpoint local listo y las reglas del Service están al día. Si no hay
endpoints locales listos o las reglas llevan 60 segundos sin poder actualizarse,
devuelve 503. Las conexiones externas a NodePorts Local usan endpoints
del nodo receptor. Desde la red del host también se puede llegar a
endpoints de otros nodos. Si el runtime gestiona las IP de los Pods,
un cliente del host que usa su propio NodePort Local llega directamente al
endpoint elegido. Por WireGuard, tanto en rutas directas como por relay, el
endpoint ve la IP anunciada del nodo de origen una vez que el agente de
destino confirma que instaló la correspondencia de origen. Hasta entonces,
el proxy usa su conexión habitual al endpoint.

En el bridge integrado de Pods de Linux, un Pod también puede llegar a
endpoints de todo el cluster por el NodePort TCP Local de otro nodo. El
proxy usa `TPROXY` y enrutamiento por políticas en el bridge para conservar
el destino que ve la NetworkPolicy de salida. Para esos clientes, el
backend ve la dirección de origen de la conexión del proxy. La dirección
publicada por el controlador integrado puede apuntar a un nodo sin endpoint
local. Usa la política `Cluster` si los Pods pueden estar en nodos distintos.
Con la política Local y un frontend externo, configura el proveedor para
comprobar el puerto de estado de cada nodo.

`--disable-loadbalancer-ports` en un servidor o agente desactiva los puertos
integrados de Service en ese nodo. Para delegar en todo el cluster usa el
ajuste que determina el controlador responsable.

Un servidor con puertos de LoadBalancer deja el 443 libre para ellos. La API
no abre el puerto adicional interno (`--in-cluster-port`, normalmente 443).
Los pods llegan por la ClusterIP del Service `kubernetes`, que reenvía al
puerto de la API (6443). `--in-cluster-port 443` recupera el puerto adicional
y el Service LoadBalancer en 443 solo responde en los demás nodos.

La [prueba de aceptación de la pieza 11](../../compat/cases/S11-loadbalancer.sh)
usa un cluster IPv4 desechable de dos nodos. Ejecuta `compat/run.sh --tiers S11`
con `SPEC12_LB_MODE=bundled`, `external` o `reference` y el kubeconfig aislado
correspondiente. La referencia usa Kubernetes v1.33.13 con kubeadm y
kube-proxy. Una escritura de estado simula al controlador externo. Asigna a
`SPEC12_RESTART_HOOK` un ejecutable que reinicie el servidor de API de prueba
al recibir `server` para comprobar el estado y los puertos tras el reinicio.

## NetworkPolicies

Los nodos aplican las NetworkPolicies con iptables tanto en crun como en
Docker (servidores macOS con Docker Desktop u OrbStack). No hace falta
un plugin CNI ni un controlador de políticas adicional.

El API server hace la selección: para cada pod determina si alguna política lo
selecciona (ingress, egress o ambos, según `policyTypes` o su valor por
defecto: Egress solo para las políticas con reglas de egress) y qué está
permitido, como direcciones y números de puerto: los peers `podSelector` y
`namespaceSelector` se convierten en las IPs de los pods que coinciden (el
label `kubernetes.io/metadata.name` del namespace incluido), un `ipBlock` en
su CIDR con los rangos de `except` recortados, los puertos con nombre en el
número que el pod destino (ingress) o cada pod de destino (egress) le da a ese
nombre. Le envía a cada nodo las reglas de sus pods, recalculadas cuando
cambian los pods, los namespaces o las políticas (agrupadas cada 100 ms, solo
lo que cambió), y las reglas propias de un pod antes que el pod. El agente
carga las reglas de un pod cuando su sandbox obtiene su dirección, antes de que
arranque el primer contenedor, así que un pod seleccionado no tiene ni un
momento sin ellas.

En cada nodo, una cadena por cada dirección de pod aislado, detrás de
`LITEK8S-NETPOL`:

- `LITEK8S-FORWARD` salta a ella primero, y ve el tráfico entre pods del nodo
  (por el bridge; iptables lo ve a través de `br_netfilter` con
  `net.bridge.bridge-nf-call-iptables=1`, que el agente configura cuando
  aparece el primer pod aislado; los puertos de los pods en el bridge están en
  modo hairpin, como los configura el kubelet, así que un pod sigue
  llegándose a sí mismo a través de su propio Service), el tráfico que llega
  desde otros nodos y sale hacia ellos por el overlay, y el tráfico hacia
  cualquier cosa de afuera. El tráfico de Services se filtra después del DNAT
  del ClusterIP y antes del masquerade, así que se compara contra el backend
  real y el cliente real.
- `INPUT -i litek8s0` salta a ella: pods que le hablan al propio nodo, que es
  donde responden el DNS del cluster y el API server en el nodo donde corren.

Con el runtime Docker, las mismas cadenas se instalan en el namespace de red
del host de Docker (la VM Linux de Docker Desktop u OrbStack o el propio host
si Docker es local). Las carga el contenedor privilegiado `litek8s-service-proxy`
que ya gestiona las reglas NAT de Services, o el propio agente si se ejecuta
como root en Linux. Como un motor Docker puede ejecutar pods de varios agentes,
cada nodo tiene su propio distribuidor `LITEK8S-NETPOL-<hash of the node name>`
y sus cadenas de pods `LK8S-I<hash>-…` y `LK8S-E<hash>-…`. El distribuidor
se coloca al inicio de `FORWARD` (comunicación entre pods del bridge
`litek8s-pods` y hacia fuera, después del DNAT de Services) y de `INPUT`
(tráfico de los pods hacia la VM). Los enlaces se verifican en cada carga
porque Docker reconstruye `FORWARD` al reiniciarse.

El tráfico del bridge llega a iptables mediante `br_netfilter`. Docker Desktop
y OrbStack lo tienen activado y el contenedor auxiliar lo activa cuando puede.
Si el host no puede filtrar por falta de `br_netfilter` o de un contenedor
privilegiado con red del host, como en Docker rootless o Podman, falla la
carga de reglas. Un pod aislado no arranca y el motivo aparece en su estado
y en el log del agente. Para los pods en ejecución se registran y reintentan
los cambios hasta que se aplican. Las sondas, los port-forwards y los relays
de NodePort se ejecutan dentro del namespace de red del propio pod y quedan
fuera del filtrado, ya que Docker puede estar en una VM inaccesible desde el nodo.

Un paquete hacia un pod aislado pasa por su cadena de ingress, un paquete desde
uno por su cadena de egress (entre dos pods de un mismo nodo, por ambas): los
peers y puertos permitidos hacen return, todo lo demás se descarta. Las
respuestas (conntrack ESTABLISHED/RELATED) siempre pasan. Así, entre nodos, el
ingress se decide en el nodo de destino y el egress en el de origen.

El DNS del cluster no es un pod: lo responde el API server. Un peer de política
que seleccionaría a CoreDNS (`namespaceSelector` que coincide con
`kube-system`, o ninguno en una política de `kube-system`, y un `podSelector`
que coincide con `k8s-app: kube-dns`, o uno vacío) permite la dirección DNS del
resolv.conf de los pods; sus nombres de puerto son `dns` (UDP 53) y `dns-tcp`
(TCP 53). Una política de egress sin un peer así (o un ipBlock que contenga esa
dirección) deja al pod sin DNS, como en upstream. La regla habitual funciona
tal cual:

```yaml
egress:
  - to:
      - namespaceSelector: {matchLabels: {kubernetes.io/metadata.name: kube-system}}
        podSelector: {matchLabels: {k8s-app: kube-dns}}
    ports: [{port: 53, protocol: UDP}, {port: 53, protocol: TCP}]
```

Lo que no hace:

- El tráfico del nodo hacia sus propios pods siempre está permitido: las probes
  del kubelet, y los puertos NodePort y LoadBalancer, que litek8s retransmite
  desde un listener en el nodo (así que el pod ve al nodo como el cliente, y
  una política no puede distinguir a los clientes de un NodePort).
  Con Docker, el relay se conecta desde dentro del pod.
- Los pods con hostNetwork no son seleccionados ni son peers (como upstream lo
  deja abierto).
- Los conjuntos de peers siguen a los pods con un pequeño retraso: un pod nuevo
  es admitido por los demás una vez que su dirección se conoce y se envía
  (fail closed); una dirección liberada por un peer eliminado y asignada a un
  pod nuevo conserva los permisos del pod anterior hasta el siguiente envío
  (de milisegundos a un segundo).
- Un pod con `NET_ADMIN` puede enviar paquetes con la dirección de origen de
  otro pod en el bridge de su nodo (las respuestas no le vuelven).
- Solo IPv4; las reglas son de iptables (backend legacy o nft), una regla por
  (peer, puerto), suficiente para cientos de pods por política.

Las cadenas se eliminan junto con la dirección del pod (el agente las reescribe
cuando los pods se van) y con `litek8s uninstall` junto con todas las demás
cadenas `LITEK8S-*`. En Docker, el distribuidor vacío y sus enlaces se quedan
en el host hasta que se reinicia, al igual que la cadena NAT de Services.
El cálculo y la generación de reglas tienen pruebas
unitarias (`src/kube/netpol.rs`, `src/kube/agent/netpol.rs`, el orden de envío
en `src/kube/agent/hub.rs`), y el nivel L3 de compat tiene cuatro casos de
políticas (`compat/cases/L3-networkpolicy.sh`).

Con Docker (2026-11-14, `apiserver --runtime docker` en OrbStack 29.8,
macOS arm64), L3 pasó 11/11 casos, incluidos los cuatro de políticas.

Última ejecución (2026-10-29, `bench/cluster.sh up 2`: dos VMs Ubuntu 24.04
arm64 bajo qemu/HVF, crun): L3 11/11 y los casos de M1 que no son de caída con
br_netfilter activado; una verificación fijada con la base de datos en un nodo
y clientes permitidos y denegados en ambos; ninguna conexión desde un pod
denegado logró pasar mientras `litek8s-apiserver` (servidor y agente local) se
reiniciaba; todas las cadenas desaparecieron después de eliminar los pods.

## Namespaces no confiables

Un namespace con la etiqueta `litek8s.dev/isolation=untrusted` requiere la
protección IPv4 integrada y crun. Si ningún nodo apto anuncia esa protección,
los Pods quedan sin asignar. Se rechaza la asignación directa a un nodo no
apto. El worker comprueba la protección antes de iniciar la carga y la
detiene si detecta que se ha perdido. Detén las cargas sin protección antes
de marcar su namespace como no confiable.

La protección permite el DNS del cluster, bloquea los destinos de nodo y de
enlace local y exige una política de red explícita para los destinos privados.
El perfil rechaza el uso de la red del host. Se filtran las direcciones
visibles en el punto de filtrado. El tráfico NodePort puede llevar una
dirección de origen traducida según la ruta. En la prueba IPv4 integrada,
el NodePort del nodo que alojaba el Pod siguió accesible desde otro nodo.
El reenvío a través de un nodo distinto requirió una regla de entrada para
el puerto del Pod. Al eliminarla se bloquearon las conexiones nuevas por
esa ruta. Ten en cuenta ambas rutas antes de exponer un Pod no confiable
mediante NodePort.

Los perfiles con CRI externo, CNI externo o doble pila carecen de una
protección validada. Sus nodos pueden estar Ready para cargas ordinarias
mientras los Pods no confiables siguen Pending. Asignar directamente uno
de estos Pods a esos nodos devuelve HTTP 403.

Los clusters nuevos creados con `litek8s install server` aplican baseline
a los namespaces ordinarios sin etiqueta de aplicación explícita. El valor
se guarda una vez por cluster y se comparte entre sus servidores de API.
Los clusters existentes conservan su política al actualizarse. Si inicias
el servidor directamente, usa `--pod-security-baseline` para activar baseline.
Antes de activarlo en un cluster existente, usa las etiquetas de namespace
`pod-security.kubernetes.io/warn` y `audit` para detectar cargas afectadas.
Para una excepción, usa una etiqueta de aplicación explícita en el namespace.
Los namespaces del sistema conservan sus políticas explícitas.

Pod Security usa v1.37 para `latest`. Fija una versión anterior con
`pod-security.kubernetes.io/enforce-version` en el namespace. Por ejemplo,
Baseline desde v1.34 rechaza hosts explícitos en sondas y acciones de ciclo
de vida HTTP y TCP. Las reglas de algunas versiones permiten admitir Pods
de Windows o con namespaces de usuario. El agente de Linux indica
`CreateContainerConfigError` si se solicita alguno de esos entornos sin soporte.

## Experimento de salida restringida

Usa un servidor Linux desechable con RBAC en modo obligatorio, crun IPv4
integrado, Services y políticas integrados y nftables con entrada netdev
y DNAT. Solo participan los Pods con la anotación `litek8s.dev/egress-route`.
Usa un namespace administrado por el operador con la etiqueta `untrusted`
descrita arriba. Quien pueda crear otros Pods puede omitir la anotación.
El primer perfil permite clientes de salida en el nodo servidor. Los Pods
con `litek8s.dev/run-id` o `litek8s.dev/attempt-id` no pueden usar una ruta
restringida hasta verificar el filtrado de la interfaz TAP de la microVM.

1. Busca la dirección del puente `litek8s0` del servidor. Guarda
   `{"listen":"10.42.0.1:8443","routes":{}}` en un archivo JSON privado
   del propietario, sustituyendo la IP del puente. Asigna su ruta absoluta
   a `LITEK8S_EGRESS_CONFIG` en el entorno del servidor. Incluye la IP del
   puente en los SAN del certificado TLS del servidor. Reserva TCP 8443 y
   TCP/UDP 1053 en esa dirección.
2. Reinicia el servidor y crea un Pod en ese namespace con una ServiceAccount
   propia. Incorpora estos campos al Pod. Monta el volumen en modo de solo
   lectura en `/run/egress` dentro del contenedor cliente.

```yaml
metadata:
  annotations:
    litek8s.dev/egress-route: inventory
spec:
  serviceAccountName: reader
  automountServiceAccountToken: false
  dnsPolicy: ClusterFirst
  volumes:
    - name: gateway
      projected:
        sources:
          - serviceAccountToken:
              audience: litek8s.dev/egress
              expirationSeconds: 600
              path: token
          - configMap:
              name: kube-root-ca.crt
              items: [{key: ca.crt, path: ca.crt}]
```

3. Verifica el Pod, el namespace, la cuenta y la identidad del solicitante.
   Configura `routes.inventory` en el archivo privado según el ejemplo.
   Sustituye los marcadores por los valores vigentes y pon en `expires` una
   fecha futura en segundos Unix. `clusterUid` es el UID de `kube-system`.
   Sustituye el archivo de forma atómica con modo 0600. Mantén la credencial
   del servicio de destino fuera de la carga.

```json
{
  "clusterUid": "<cluster>", "namespace": "demo", "namespaceUid": "<namespace>",
  "serviceAccount": "reader", "serviceAccountUid": "<account>",
  "pod": "client", "podUid": "<pod>", "principal": "<operator>", "expires": 0,
  "dns": ["inventory.demo.svc.cluster.local"],
  "upstream": "192.0.2.10:443", "tlsName": "inventory.example.org",
  "path": "/v1/stock", "bearer": "<backend credential>",
  "requestsPerMinute": 12, "tokensPerMinute": 0, "concurrency": 1
}
```

4. Envía un GET a `https://10.42.0.1:8443/v1/inventory`. Verifica TLS con
   `/run/egress/ca.crt` y lee el token de `/run/egress/token` para cada
   petición. La pasarela se conecta a la IP configurada y valida `tlsName`.
   Un servidor simulado en loopback puede omitir `tlsName` para usar HTTP.
   La pasarela crea cabeceras nuevas, rechaza redirecciones y almacena hasta
   1 MiB de respuesta. Usa un destino de confianza que nunca devuelva las
   cabeceras. Elimina el permiso o sustituye la credencial para revocar o
   rotar el acceso. Las respuestas pendientes se revisan cada 250 ms.
   La revocación no deshace efectos ya producidos en el destino.

Una ruta con `model` solo acepta POST con `model`, `prompt` y `max_tokens`.
Se cobran los bytes de la entrada y los tokens de salida solicitados.
Los límites se aplican por ruta y proceso de pasarela y se restablecen al
reiniciar. Al agotarse se devuelve HTTP 429. No se admiten límites estrictos
de flota, transmisión continua, herramientas arbitrarias ni CONNECT. Esta
es la implementación de comparación con rutas fijas.

Para comparar [Agentgateway independiente](https://agentgateway.dev/docs/standalone/latest/documentation/configuration/security/backend-authn/),
ejecuta `python3 bench/egress-agentgateway.py /ruta/a/agentgateway`
con un binario 1.8.1 verificado en un host desechable. La prueba abre un
puerto temporal en todas las interfaces, protegido con una clave aleatoria,
y usa un destino simulado en loopback. Comprueba la sustitución de claves,
las peticiones sin autorización, las respuestas 429 y los registros. Para
colocarlo detrás de la pasarela de cargas en un laboratorio, apunta la ruta
a la dirección de loopback de Agentgateway, usa una clave de cliente distinta
como `bearer` y guarda la clave del destino en Agentgateway. Aísla el puerto
de otros hosts. Falta validar la ruta combinada.

El host comprueba la interfaz del sandbox antes de traducir y el destino
después de traducir. Una NetworkPolicy puede restringir los puertos de la
pasarela y DNS. El DNS restringido solo responde con registros A de Pods y
Services del clúster autorizados de forma explícita. Consulta el almacén
en vivo sin recursión ni caché compartida. Elimina los permisos, detén los
Pods dependientes y confirma la limpieza antes de liberar los puertos o
quitar la variable de entorno y reiniciar. Nunca vuelvas a una versión
anterior del nodo o servidor con Pods restringidos activos. Prueba la
pasarela, DNS y las reglas generadas con `dev/cargo test --lib egress`.

Para una prueba en vivo, instala crun, nftables, iptables, Python 3.12,
nsenter y kubectl en una [VM ARM64 pequeña](contributing.md#nodos-pequeños)
nueva y desechable. Copia [la prueba](../../bench/node/egress.py), el par
de binarios de Linux y la [caché de BusyBox](../../bench/results/2026-12-04-matched-resource/raw/fixture.json)
de la versión indicada en la VM. Ejecuta lo siguiente dentro de esa VM y
descártala después.

```sh
sudo python3 egress.py --disposable-vm /tmp/pair /tmp/resource-images.tar.gz
```

La prueba ejecuta un cliente HTTPS en el namespace de red del Pod y un
destino simulado en loopback. Comprueba la identidad, la rotación de claves,
los límites, DNS por UDP y TCP, políticas permisivas y restrictivas, un
reinicio abrupto de la pasarela y del agente, el bloqueo del tráfico
directo y la limpieza. El agente comprueba ambos puntos de filtrado de
nftables antes de anunciar su compatibilidad. Al arrancar y en la limpieza
periódica, elimina las tablas `lkeg_*` huérfanas según el inventario del runtime.

## Cómo probarlo

`bench/nat-e2e.sh` levanta tres VMs: un servidor con dirección pública y dos
casas, cada una ejecutando su agente en un network namespace detrás de su
propio NAT (ambas casas en `10.99.0.0/24`). Comprueba que las casas, que no
pueden llegar una a la otra, pasan por el relay con pod a pod y Services
funcionando en ambos sentidos, bytes con relay en las métricas y en
`litek8s tree`; que un port forward en un router las vuelve directas sin nada
por relay; que cortar ese camino las devuelve al relay y restaurarlo, a
directo; y luego ejecuta los niveles M1 (multinodo) y M2 (relay) del corpus de
compat a través de los NAT.

Última ejecución (2026-10-21, omarchy: qemu + KVM, guests Ubuntu 24.04 amd64,
2 vCPU cada uno): las casas pasaron por relay 44 s después de que arrancaron
sus agentes, se volvieron directas 27 s después del port forward, volvieron a
tener tráfico por el relay 45 s después de que se cortó su camino y fueron
directas otra vez 141 s después de que volvió (el siguiente handshake en la
entrada directa); M1 5/5 y M2 2/2.

`bench/relay-rtt.sh` prueba la elección de relay por tiempo de ida y vuelta
en un host Linux sin root ni VM. Usa un cluster de desarrollo de 5 nodos.
El servidor no actúa como relay. Se bloquea WireGuard entre dos workers
mediante iptables en la celda de uno de ellos. Otros dos workers sirven de
relay. Tras comprobar que el par usa uno, la prueba le añade 30 ms de demora
con netem en `eth0` de su celda. Ambos extremos deben cambiar al otro relay
y mantener el tráfico del overlay. En la última ejecución (2026-11-09,
omarchy), usaron el relay 49 s después del corte y cambiaron de relay 20 s
después de añadir la demora.

El cálculo de rutas, la observación, el diff de peers y las reglas tienen
pruebas unitarias (`src/kube/agent/relay.rs`, `src/kube/agent/overlay.rs`, `src/kube/agent/rtt.rs`).

## Límites

- La detección no es instantánea: un camino que se rompe pasa por relay después
  de alrededor de un minuto (40 s sin respuestas, luego el siguiente reporte y
  envío); un camino que vuelve se usa de nuevo cuando un handshake logra pasar
  por él, lo que puede tardar hasta el siguiente rekey de WireGuard (2-3
  minutos).
- Un solo salto de relay: un par pasa por relay solo a través de un nodo al
  que ambos lados llegan directamente.
- La malla integrada usa IPv4 y un puerto WireGuard por nodo. Consulta
  el [perfil externo de doble pila](kube-router.md#perfil-externo-de-doble-pila)
  para IPv6.
- Todos los nodos de un cluster deben ejecutar un litek8s que reporte peers
  (0.2 y posteriores): un agente más antiguo nunca usa un relay.
