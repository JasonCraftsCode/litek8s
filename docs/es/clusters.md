# Clusters de máquinas por SSH

Configura y mantén un cluster de máquinas reales (una Raspberry Pi, una laptop
vieja, una VM barata en la nube) desde tu laptop, sin iniciar sesión en cada
una:

- `litek8s install server|agent --ssh user@host` instala una máquina;
- `litek8s cluster apply -f cluster.yaml` instala o actualiza cada máquina de
  un archivo, y no hace nada cuando nada cambió.

Ambos usan tu propio `ssh`, así que `~/.ssh/config` (alias de Host,
`ProxyJump`, puertos, llaves), el agente SSH y `known_hosts` se aplican como
en cualquier `ssh` que escribas. Las máquinas necesitan Linux (x86_64 o
aarch64) con systemd, y root o sudo. No hace falta nada en ellas de antemano:
litek8s, crun e iptables se instalan si faltan.

## Una máquina

```bash
# a server (it runs pods too); adds the kubeconfig context and prints the join command
litek8s install server --ssh pi@192.168.1.10

# Usa el token de agente que imprime el servidor como AGENT_TOKEN
litek8s install agent --ssh me@old-laptop --join https://192.168.1.10:6443 --token "$AGENT_TOKEN"

litek8s uninstall --ssh me@old-laptop [--purge]
```

Qué pasa, un comando `ssh` por paso, con su salida transmitida de vuelta:

1. **Sondeo**: sistema operativo y arquitectura (`uname -s -m`), si sudo pide
   contraseña, systemd, y qué litek8s (si hay alguno) está instalado.
2. **Binario**: se conserva si el `/usr/local/bin/litek8s` de la máquina ya es
   el que se quiere. Si no, en este orden: se sube `--binary PATH` (un build de
   Linux, verificado para que coincida con la arquitectura de la máquina); se
   sube este mismo litek8s cuando es un build estático de Linux de la misma
   arquitectura; si no, la máquina descarga con su propio `curl` el archivo
   del release de GitHub de esta versión y lo verifica contra los `SHA256SUMS`
   del release (`--release v0.2.0` elige otro release; `LITEK8S_DOWNLOAD_URL`
   apunta a un mirror). Un build de desarrollo (`litek8s --version` dice `DEV`)
   no tiene release, así que necesita `--binary` (`bench/build-linux.sh arm64`
   compila uno).
3. **Paquetes**: crun e iptables desde el gestor de paquetes de la máquina,
   cuando faltan y el nodo va a correr pods con crun.
4. **Instalación**: `sudo litek8s install server|agent <flags>` en la máquina,
   exactamente como lo ejecutaría [la instalación local](multi-node.md): los
   mismos valores por defecto, chequeos y unidad de systemd. El join token va
   en un archivo 0600 (luego `/etc/litek8s/<role>.env`), nunca en una línea de
   comandos.
5. **Kubeconfig** (servidor): el contexto se agrega a tu kubeconfig
   (`$KUBECONFIG` o `~/.kube/config`) y se vuelve el actual, con la CA del
   cluster (verificada contra el join token) y `tls-server-name:
   kubernetes.default.svc`, así que a la API se llega por TLS verificado en la
   propia dirección de la máquina.

Volver a ejecutarlo con el mismo binario y los mismos flags deja el servicio
corriendo (`... already runs this binary with these flags: nothing to
change`); otros flags u otro binario reescriben la unidad y la reinician, y los
pods siguen corriendo durante el reinicio.

Los flags del lado SSH pueden ir en cualquier parte después de
`server`/`agent`; todos los demás son del servicio (`litek8s apiserver
--help`, `litek8s agent --help`):

| Flag | |
|---|---|
| `--ssh USER@HOST` | la máquina (o un Host de `~/.ssh/config`) |
| `-i FILE`, `--ssh-port N`, `--ssh-option K=V` | se pasan a `ssh` (`-i`, `-p`, `-o`) |
| `--binary PATH`, `--release TAG` | de dónde sale el binario (ver arriba) |
| `--context NAME` | servidor: el contexto del kubeconfig (por defecto: su nombre de nodo) |
| `--api-address HOST[:PORT]` | servidor: la dirección para el kubeconfig (por defecto: el host al que se conecta `ssh`, después de aplicar `~/.ssh/config`; si no, `--advertise-address`) |

**sudo con contraseña**: litek8s la pide una vez por máquina, sin eco, y se la
pasa a `sudo -S` por la conexión SSH. Sin terminal (CI, un pipe) se detiene
mostrando la línea que debes agregar a `/etc/sudoers.d/` para usar sudo sin
contraseña, en lugar de quedarse colgado.

## Un cluster file

```yaml
apiVersion: litek8s.dev/v1
kind: Cluster
metadata:
  name: home                        # the kubeconfig context
servers:                            # 1, or 3 or 5 for an HA control plane
  - ssh: pi@192.168.1.10
agents:
  - ssh: me@old-laptop
    labels: {disk: ssd}
  - ssh: ubuntu@ec2-host
    name: ec2                       # the Node's name (default: its hostname)
    nodeIp: 10.0.0.7                # the address other nodes reach it at
    taints: ["gpu=true:NoSchedule"] # or {key, value, effect}
    args: [--node-grace-period, 10m]
```

```bash
litek8s cluster apply -f cluster.yaml           # instalar o actualizar el cluster
litek8s cluster status -f cluster.yaml          # service, version, node, readiness, pods per machine
litek8s cluster apply -f cluster.yaml --prune   # also remove agents taken out of the file
litek8s cluster delete -f cluster.yaml --yes [--purge]
```

`apply`:

1. sondea cada máquina (y pide las contraseñas de sudo, una a la vez);
2. instala los servidores en orden. Si hay varios, el primero recibe
   `--cluster-init` y los demás `--server <first> --token <its token>`
   ([docs/ha.md](ha.md));
3. agrega o actualiza el contexto de kubeconfig `<metadata.name>`;
4. instala los agents, todos a la vez, con `--join <first server>` y su token
   de agente (que solo une nodos; los servidores anteriores a 0.2.24 no
   tienen, y entonces es el join token);
5. define las labels y los taints de cada Node a través de la API, y anota el
   Node con el cluster, su rol y su destino SSH (`cluster.litek8s.dev/*`);
6. informa qué cambió, o `cluster home is up to date: nothing changed`.

Al volver a aplicar el mismo archivo con el mismo binario se renueva el
certificado de cliente del administrador. El contexto de kubeconfig puede
figurar como único cambio. La renovación por sí sola no reinicia los
servicios ni vuelve a subir el binario.

Las labels y los taints que no definió `apply` (a mano, por el controller del
ciclo de vida de los nodos) no se tocan; los que definió y ya no están en el
archivo se eliminan. Un agent quitado del archivo se informa; con `--prune` se
bloquea la programación y se solicita el desalojo por la API de Eviction,
salvo para Pods de DaemonSets y Pods espejo. Un rechazo pausa la retirada.
Tras el vaciado se desinstala litek8s (`--purge` también borra sus datos) y se
borra su Node. `apply` nunca quita servidores: saca uno de un control plane HA
primero con `litek8s server remove` ([docs/ha.md](ha.md)).

Todos los campos:

| Campo | |
|---|---|
| `servers[]`, `agents[]` | `ssh` (obligatorio), `name`, `nodeIp`, `labels`, `taints`, `args`, y `sshPort`, `identityFile`, `sshOptions` para esa máquina |
| `serverArgs`, `agentArgs` | flags que recibe cada servidor / agent, antes de sus propios `args` |
| `sshPort`, `identityFile`, `sshOptions` | para todas las máquinas (`sshOptions: [StrictHostKeyChecking=accept-new]`) |
| `apiAddress` | dónde esta máquina llega a la API (`host[:port]`; por defecto: el host SSH del primer servidor) |
| `joinUrl` | dónde se unen los agents y los demás servidores (por defecto: la IP de nodo del primer servidor, `https://<ip>:6443`) |
| `binary`, `release` | el binario a instalar (como `--binary` / `--release`, que tienen prioridad sobre ellos) |
| `registries` | una configuración de registries (mirrors, CAs, credenciales; relativa al cluster file) que cada máquina recibe como `/etc/litek8s/registries.yaml` ([registries.md](registries.md)) |

`args` no puede definir `--token`, `--join`, `--server`, `--cluster-init`,
`--node-name`, `--node-ip` ni `--registries`: `apply` los define a partir de
los campos. Los campos desconocidos son errores, y `apply` lista todos los
problemas de un archivo de una vez.

### Redes

La laptop necesita SSH hacia cada máquina y HTTPS hacia el puerto 6443 del
primer servidor (detrás de NAT o de un jump host: reenvíalo y define
`apiAddress`). Los agents necesitan el `joinUrl` del primer servidor. Los pods
en nodos distintos se comunican por el overlay WireGuard (UDP 51820 entre
nodos). La API autentica a los clientes y aplica RBAC
([Autenticación y RBAC](auth.md)); aun así, mantén el 6443 en una red de
confianza o en una tailnet.

### Trasladar un volumen a otro nodo

Los volúmenes `local-path` de litek8s residen en un único nodo: la afinidad de nodo de un PersistentVolume asocia los pods que los utilizan a ese nodo, y sus datos son un directorio en ese nodo (`<node dir>/crun/volumes/litek8s-pv-<pv>`). Para retirar un nodo o equilibrar los nodos, se debe mover el volumen:

```bash
litek8s volume move db/data-postgres-0 --to node-2 --scale
```

- Actualice el servidor de API y ambos agentes antes de mover un volumen. Ambos nodos deben utilizar el entorno de ejecución crun incluido y tener una etiqueta `kubernetes.io/hostname` igual a su nombre de Nodo. litek8s verifica el destino nuevamente antes de eliminar el PVC original. El servidor de API debe completar la reconciliación de el PVC y registrar su UID de PV asociado.
- `--scale` pausa los StatefulSets y Deployments que usan el PVC y restaura sus conteos de réplicas después de la verificación. Detén otros consumidores manualmente. Elimine cualquier Pod finalizado programado que aún haga referencia a el PVC. Pause los escaladores automáticos, GitOps y otros reconciliadores que puedan reiniciar los consumidores durante la transición.
- Los datos viajan por SSH a través de esta máquina utilizando las anotaciones `cluster.litek8s.dev/ssh` configuradas por `cluster apply`. Utilice el directorio real de los agentes en ambos nodos con la opción `--node-dir`. El directorio del volumen de destino debe estar vacío. El usuario SSH necesita acceso a los directorios del volumen y al punto de montaje del verificador en `/proc/<pid>/root` en ambos nodos, y necesita permisos para leer y restaurar la propiedad de archivos, ACLs POSIX y atributos extendidos. Ambos nodos necesitan Bash, GNU tar con soporte para ACL y xattr, y `sha256sum`. El comando necesita permisos para crear y eliminar Pods temporales en el espacio de nombres de el PVC. Ambos nodos necesitan la imagen `busybox:1.36.1` disponible localmente o desde un registro.
- litek8s calcula los hashes de el PVC original mediante el montaje de un Pod de solo lectura y verifica la copia. Los hashes de los archivos cubren el contenido de los archivos, los ACLs de POSIX y los atributos xattrs legibles. Si se detecta un diagnóstico de tar o una discrepancia en la verificación de la copia, la operación se detiene antes de eliminar el PVC original. litek8s establece el PV original en `Retain` y verifica el PVC original después de que el PVC antigua se vacía. Luego, recrea el PV y el PVC con los mismos nombres y calcula el hash de la nueva solicitud mediante un montaje de solo lectura en el destino. Solo después de la verificación se reanudan las cargas de trabajo. La opción `--delete-source` también verifica los datos y la metadatos retenidos antes de eliminar la fuente.
- Si la copia falla, litek8s recupera las cargas escaladas una vez que confirma la vinculación original. Si la verificación de migración o montaje falla, las pausa y reportan dónde se guardaron los manifiestos originales. Utilice esos manifiestos y la fuente original para recuperarlos antes de reanudar los escritores.

Para una pérdida permanente de nodos, consulte [Realizar copias de seguridad y restaurar volúmenes locales](local-volumes.md).

## Mantenimiento gradual

Utiliza un solo operador y un nodo a la vez. Conserva el archivo original
del clúster y configura `joinUrl` con la dirección HTTPS de incorporación
instalada. El contexto indicado por `metadata.name` debe verificar TLS.
Utiliza credenciales de administrador y acceso SSH a los equipos Linux con
systemd. Revisa la [compatibilidad de versiones](release-compatibility.md)
y verifica el paquete de destino antes de empezar. El ejemplo usa una
compilación de distribución para Linux con las funciones nuevas. La etiqueta
existente por sí sola no identifica esa compilación. Conserva los auxiliares
junto al binario. Antes de ejecutar el instalador como administrador, se
comprueban la versión preparada y el SHA-256 del binario proporcionado.
La actualización requiere un Node administrado. Los servidores dedicados
con `--no-node` necesitan mantenimiento por separado.

```sh
litek8s cluster upgrade -f cluster.yaml --node worker --sequence 1 \
  --release v0.2.29 --binary ./bin/litek8s
litek8s cluster upgrade -f cluster.yaml --node worker --sequence 2 \
  --release v0.2.29 --reboot
litek8s cluster upgrade -f cluster.yaml --node server-b --sequence 3 \
  --release v0.2.29 --binary ./bin/litek8s --backup /mnt/backup/set --key-file /secure/offline.key
```

Repite **el mismo comando** tras una pausa o interrupción. Incrementa la
secuencia del clúster solo después de `Complete`. Para coordinar una flota,
consulta el JSON de `data.plan` en el ConfigMap
`kube-system/litek8s-maintenance`. Limita la escritura a los administradores.
La versión del recurso protege los cambios concurrentes del plan. Registra
el UID del nodo, la huella del equipo, el identificador de arranque, el bloqueo
de programación original, la versión, el resumen opcional del binario y la
fase. Un cambio de equipo o destino detiene la operación. Conserva el
registro hasta terminar la recuperación.

- La sustitución en el sitio bloquea la programación en el nodo, ejecuta el
  instalador por SSH cuando cambia la versión o el resumen del binario y
  verifica el ejecutable activo, el entorno de ejecución, el estado del nodo
  y los identificadores de los contenedores activos. Evita despliegues simultáneos.
- Antes de reiniciar, traslada los datos locales. El cliente comprueba la
  capacidad disponible para ReplicaSets, ReplicationControllers y StatefulSets.
  Rechaza Pods sin controlador, datos locales y efímeros, máquinas virtuales
  compartidas y restricciones de ubicación incompatibles. Solicita un
  desalojo condicionado al UID y espera una nueva réplica Ready antes de
  continuar. Un rechazo, incluido HTTP 429, mantiene bloqueado el nodo.
  Resuelve el problema de presupuesto o capacidad y vuelve a intentarlo.
  En `AwaitingReboot` el comando sale con un código distinto de cero.
  El gestor del equipo debe reiniciar la máquina vaciada con la versión
  solicitada. Repite el comando para verificar que SSH y el agente anuncian
  el mismo identificador de arranque nuevo de Linux y restaurar el estado
  de programación original.
- Para [alta disponibilidad](ha.md), utiliza una `apiAddress` estable e
  independiente y una [copia verificada de Raft](recovery.md) cuya antigüedad
  no supere `--max-backup-age` (24 horas por defecto). Actualiza primero los
  seguidores. Todos los votantes deben estar sanos y al día. Termina la
  incorporación de aprendices antes del mantenimiento. Si el nodo elegido
  es el líder, tanto él como su sucesor deben admitir la transferencia
  planificada. El administrador necesita `post` en
  `/apis/server.litek8s.dev/v1/handoff` a través del líder. El líder anterior
  detiene los controladores y las nuevas escrituras, espera a que finalicen
  las propuestas pendientes y el sucesor aplique la última entrada, cierra de forma ordenada
  las conexiones TLS persistentes y espera a que venza su concesión. El
  límite de espera para sincronizar los votantes en cada comprobación es
  `--timeout` (3 minutos por defecto). El seguidor elegido se presenta a la elección sin cambiar la composición del
  grupo. Prevé una pausa en las escrituras y vuelve a conectar las
  observaciones y los flujos prolongados. Detente si falla una comprobación
  o se elige otro líder. Un líder antiguo sin esta ruta necesita una ventana
  de mantenimiento independiente. Las actualizaciones de un servidor único
  y las reversiones de versión en alta disponibilidad requieren un
  procedimiento de recuperación separado.

Este flujo no garantiza disponibilidad ininterrumpida. Antes de usarlo en
producción, prueba los artefactos exactos en equipos de reserva y mide por
separado las solicitudes de la aplicación, las escrituras confirmadas, los
efectos de los controladores y la reconexión de los flujos. Nunca borres el
registro ni fuerces la reanudación de la programación para eludir una
verificación fallida.

## Pruebas

`bench/cluster-e2e.sh` arranca tres VMs Ubuntu 24.04 (`bench/vm.sh`) y corre
el ciclo completo desde la Mac: apply (binario descargado como release desde un
servidor HTTP local), un re-apply que no reinicia nada, pods en los tres nodos
y a través del overlay, `status`, un agent quitado con `--prune`, y
`delete --yes --purge`.
