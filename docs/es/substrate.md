# Agent Substrate en litek8s

[Agent Substrate](https://ate.dev) ejecuta agentes que permanecen inactivos la mayor parte del tiempo:
Suspende y reanuda estas operaciones en menos de 500 ms dentro de los contenedores gVisor (o micro-VMs). Funciona con litek8s: la instalación de la clase gVisor utiliza el propio `ate-setup` (perfil "kind") de Substrate en un nodo crun, y su demostración de contador suspende y reanuda con su estado. Diseño de las piezas necesarias:
[especificaciones/09-pod-certificates.md](specs/09-pod-certificates.md).

## Qué se probó

Un servidor litek8s con su nodo local en crun 1.21, en una máquina OrbStack Ubuntu 26.04 arm64 (13 CPUs, cgroup v2, sin `/dev/kvm`), Substrate en `46b6ea90` (k8s.io/api v0.37) compilado desde el código fuente:

```bash
# on the node, as root
docker run -d -p 5001:5000 --name kind-registry registry:3   # ate-setup pushes here
iptables -P FORWARD ACCEPT                                   # Docker sets DROP; pods need forwarding
litek8s apiserver --runtime crun --kubeconfig /root/.kube/config &

# atelet pulls actor images through kind-registry:5000 (its kind overlay)
kubectl -n ate-system create service clusterip kind-registry --tcp=5000:5001
#   ... with an Endpoints object pointing at the node's IP:5001

ATE_INSTALL_KIND=true ate-setup deploy ate-system --context litek8s \
  --credential-provider='{"name":"k8s.io"}' \
  --ingress-allowed-spiffe-ids=spiffe://cluster.local/ns/ate-system/sa/atenet-client
ATE_INSTALL_KIND=true ate-setup deploy demo counter --context litek8s
kubectl ate create actor my-counter-1 -a ate-demo-counter --template counter
kubectl ate proxy actor my-counter-1 -a ate-demo-counter     # localhost:8000
```

Cada componente se ejecuta (firma de podcertificate para todos ellos, ate-api-server, ate-controller, ate-idp-server, atelet, router atenet y salida, PostgreSQL con TLS y certificados de pod, rustfs, el stack OTel), la plantilla de contador toma su instantánea de referencia, y los recuentos de actores:

| | latencia (total de `curl`) |
|---|---|
| Petición a un actor en ejecución | 14-21 ms |
| `kubectl ate suspend`, luego una solicitud (reanudar), 5 veces. | 106–122 ms |
| Suspender, eliminar todos los pods de workers, y luego una solicitud (restaurar desde la instantánea de rustfs en un worker nuevo). | 107 ms |

El contador seguía contando en todos (contadores de memoria, archivos y rootfs). Los grupos de contenedores del worker obtenían cada controlador (`cpuset cpu io memory pids`) y la memoria máxima del actor (`memory.max` de 512 MiB en este caso).

## Requisitos de la configuración probada

- `certificates.k8s.io` `ClusterTrustBundle` y `PodCertificateRequest` en las versiones `v1` y `v1beta1`, así como las proyecciones de `podCertificate` / `clusterTrustBundle` de los pods, con el nodo realizando la parte del kubelet. Como origen, solo las solicitudes realizadas por los nodos están vinculadas a pods reales (ej., `kubectl ate proxy` solicita un certificado de cliente sin ningún pod asociado).
- ejecutar sobre SPDY: `ate-setup` configura PostgreSQL con el `NewSPDYExecutor` de client-go.
- `net.ipv4.ip_unprivileged_port_start=0` (y `ping_group_range`) en el espacio de nombres de red de cada pod, tal como lo hace containerd: el servidor ate-api escucha en el puerto :443 como un usuario no root.
- `fsGroup` otorga permisos de lectura a los archivos con `defaultMode: 0600`: PostgreSQL (uid 70) lee su certificado.
- `hostPath`, `type` (`DirectoryOrCreate`, `FileOrCreate` y las comprobaciones) y `mountPropagation` (`HostToContainer`, `Bidirectional`).

Ya está bien: el `drop: [ALL]` del worker más sus 13 capacidades, seccomp y AppArmor `Unconfined` (litek8s no establece ningún perfil AppArmor), un espacio de nombres privado cgroup con cgroup2 montado de solo lectura (el worker lo monta), manchas y tolerancias, NetworkPolicies.

## Supuestos de Substrate ajenos a litek8s

- El perfil de `ate-setup` requiere un demonio Docker (`docker info` y `docker buildx` para la imagen de dataplane de Envoy) y un registro en `localhost:5001` desde el cual los nodos obtienen y los pods acceden como `kind-registry:5000`.
- Docker en el mismo host establece la política `FORWARD` a `DROP`.
- La base expone los directorios de montaje de GKE (`/home/kubernetes/bin`, `/etc/srv/kubernetes/cri_auth_config.yaml`); la capa "kind" los elimina.

## Trabajo pendiente

- El anfitrión carecía de `/dev/kvm`, por lo que la prueba no cubría las microVMs de Substrate ni `ate.dev/kvm`. Los nodos Linux actuales pueden optar por…
  [registro de plugin del dispositivo](gpus.md#plugins-de-dispositivos).
- Claves de nodo para los certificados de pod RSA y P-521 (Substrate utiliza P-256).
- La verificación del permiso `attest` al escribir el ClusterTrustBundle del firmante (un modelo RBAC simple en el recurso).
- Varios nodos y la suite e2e de Substrate.
