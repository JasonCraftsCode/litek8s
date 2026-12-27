# Alta disponibilidad: varios API servers

`litek8s apiserver` puede correr como un cluster de 3 (o 5) servidores, como
k3s con etcd embebido: cualquiera de los servidores puede caerse sin perder
escrituras ni disponibilidad. Las mediciones están en
[bench/HA.md](../../bench/HA.md).

## Ponerlo en marcha

En máquinas Linux con systemd, `install.sh` (o `litek8s install`, como root)
configura cada servidor como el servicio `litek8s-server` e imprime los
comandos para los demás:

```bash
INSTALL=https://raw.githubusercontent.com/jairoFernandez/litek8s/main/install.sh

# The first server starts the cluster (a single server's objects move into it).
# Servers reach each other on the API port and the Raft port (API port + 1).
curl -fsSL $INSTALL | sh -s -- server --cluster-init

# Dos más se unen con el join token que imprime el primero (también en
# /var/lib/litek8s/apiserver/join-token; una credencial de administrador).
curl -fsSL $INSTALL | sh -s -- server --server https://192.168.1.10:6443 --token K10...::...

# Los agentes se unen a cualquier servidor y conocen los demás, con el token
# de agente (/var/lib/litek8s/apiserver/agent-token: une nodos, nada más).
curl -fsSL $INSTALL | sh -s -- agent --join https://192.168.1.10:6443 --token K10...::node:...

# En el servidor, consulta los miembros con el kubeconfig generado.
KUBECONFIG=/etc/litek8s/kubeconfig.yaml litek8s server list
```

Desde una laptop, lo mismo por SSH con un solo archivo
([docs/clusters.md](clusters.md)): con tres `servers`, `cluster apply`
arranca el primero con `--cluster-init` y une los otros dos a él.

```yaml
apiVersion: litek8s.dev/v1
kind: Cluster
metadata: {name: home}
servers: [{ssh: pi@192.168.1.10}, {ssh: pi@192.168.1.11}, {ssh: pi@192.168.1.12}]
agents: [{ssh: me@old-laptop}]
```

`litek8s install server` completa `--listen 0.0.0.0:6443 --data-dir
/var/lib/litek8s/apiserver --node-dir /var/lib/litek8s/node-agent --runtime
crun --kubeconfig /etc/litek8s/kubeconfig.yaml` y el `--node-ip` detectado
(pasa `--node-ip` en máquinas con varias direcciones), guarda el token en
`/etc/litek8s/server.env` (0600) en lugar de en la línea de comandos,
comprueba que los puertos 6443/6444 estén libres y espera a `/readyz`. Sin
systemd, ejecuta lo mismo a mano:

```bash
litek8s apiserver --data-dir /var/lib/litek8s/apiserver --listen 0.0.0.0:6443 \
  --node-ip 192.168.1.10 --cluster-init
LITEK8S_TOKEN=K10...::... litek8s apiserver --data-dir /var/lib/litek8s/apiserver --listen 0.0.0.0:6443 \
  --node-ip 192.168.1.11 --server https://192.168.1.10:6443
```

Los flags solo hacen falta la primera vez: un directorio de datos que
pertenece a un cluster reinicia como ese miembro (en ese caso `--cluster-init`
y `--server` se ignoran). Quita un servidor (`litek8s server remove`) antes de
reinstalarlo con un directorio de datos vacío; un servidor que vuelve con un
directorio de datos nuevo bajo el mismo nombre o la misma dirección reemplaza
su identidad anterior.

**Una sola dirección para los clientes.** kubectl acepta un servidor por
cluster. Corre el balanceador de carga integrado donde están los clientes (una
laptop, o cada agent):

```bash
litek8s lb --listen 127.0.0.1:6443 --server https://192.168.1.10:6443 --ca-file ./cluster-ca.pem
kubectl --server https://127.0.0.1:6443 --tls-server-name kubernetes.default.svc get nodes
```

El balanceador comprueba cada segundo `/readyz` en cada destino por HTTPS
verificado y entrega cada conexión TCP completa a un servidor listo.
Proporciona la CA de servicio del cluster con `--ca-file`. Para servidores
con `--allow-http`, `--http-check` comprueba el estado por HTTP sin cifrar.
`--tcp-check` comprueba la conectividad TCP. Ambas opciones usan la lista
configurada de servidores. El descubrimiento automático requiere HTTPS
verificado. También puedes usar una IP virtual (keepalived) o un nombre DNS
con las direcciones de todos los servidores. Cada uno sirve toda la API y
`/readyz` indica si se puede usar.

Los agents no necesitan nada de eso: reciben la lista de servidores al unirse
y en cada conexión, la guardan en `<node-dir>/servers.json`, sondean el
servidor en uso cada 2 s y pasan al siguiente cuando no se puede alcanzar o no
está listo. Los pods llegan a la API por el Service `kubernetes`, cuyos
endpoints son todos los servidores vivos (cada uno renueva un Lease
`kube-system/litek8s-apiserver-<name>`; el líder publica los endpoints a
partir de los que están al día, como hace el lease endpoint reconciler de
kube-apiserver).

## Credenciales entre pares de Raft integrado

Configura una CA para los pares y conserva su clave de firma fuera del
cluster. Dale a cada servidor su propio certificado y clave privada.
Usa `system:litek8s:peer:<node-name>` como nombre común e incluye los hosts
anunciados de API y Raft en los nombres alternativos DNS o IP del certificado.
Autoriza el uso de TLS como cliente y servidor. Solo el propietario debe
poder leer la clave privada local. La API sigue usando la CA de Kubernetes
para kubectl, los agentes y otros clientes de Kubernetes.

Pasa `--peer-tls-config /etc/litek8s/peer-tls.yaml` a cada servidor de Raft
integrado. Las rutas pueden ser relativas al archivo de configuración.

```yaml
mode: prepare
caFile: peer-ca.pem
certificateFile: node-peer.pem
keyFile: node-peer.key
```

Para una migración gradual, reinicia un miembro a la vez y comprueba que
puede servir lecturas y escrituras antes de pasar al siguiente.

1. Actualiza todos los miembros con `mode: prepare`. Cada uno acepta mTLS
   entre pares y sigue usando el protocolo anterior en peticiones salientes.
2. Cambia todos a `mode: prefer`. Las peticiones salientes a otros miembros
   ya usan mTLS, incluidas las escrituras y flujos reenviados, propuestas,
   instantáneas y votos de Raft. Verifica cada miembro antes de continuar.
3. Cambia todos a `mode: required`. El token de unión compartido pierde sus
   privilegios entre pares y en la API general de Kubernetes. El requisito
   queda registrado en el directorio de datos. En futuros arranques ya no
   se puede volver al modo de compatibilidad ni omitir la configuración.

Un cluster nuevo puede arrancar en modo `required`. Para incorporar otro
servidor, genera primero su certificado de par. Usa el acceso local al
estado privado de un miembro actual para emitir una invitación.

```bash
sudo litek8s server peer-enrollment --data-dir /var/lib/litek8s/apiserver \
  --node lk4 --certificate /path/to/lk4-peer.pem --output /path/to/lk4.enrollment
```

Usa la invitación como token de unión del nuevo servidor y configura
`--peer-tls-config` en modo `prefer` o `required`. La invitación fija la CA
de la API y, por defecto, es válida durante 15 minutos para el certificado
indicado. La inscripción verifica la CA de pares y las direcciones
anunciadas, registra el ID de miembro asignado antes de transferir el estado
privado del cluster y permite reintentar el aprovisionamiento mientras la
invitación sea válida. Si la inscripción se interrumpe y la invitación
caduca antes de admitir al servidor, usa una invitación y un directorio de
datos nuevos. Si ya se admitió, reinícialo con el mismo directorio y su
certificado de par actual.

Usa `litek8s server remove NAME --context CONTEXT` con un kubeconfig de
administración que apunte al líder actual por HTTPS verificado. La eliminación
retira el nombre antiguo. Para reemplazarlo usa otro nombre y certificado.
En las conexiones existentes se comprueban la membresía y la caducidad del
certificado en cada petición. Los watches y flujos ya aceptados continúan
hasta que se cierran.

Para renovar el certificado de un par, emite otro para el mismo nombre y
direcciones del servidor activo y reinicia ese miembro. Para rotar la CA
por etapas, incluye ambos emisores en `caFile`. Distribuye el paquete con
ambos certificados a todos los miembros antes de sustituir los certificados
emitidos. Retira el emisor anterior tras recargar todos los miembros. El
reinicio de un servidor cierra sus conexiones existentes.

## Cómo funciona

```
 client ─┐                       ┌──────── leader ───────┐
 kubectl │  write  ┌─ follower ─┐│ HTTP handler          │
         └───────► │ forward ───┼┼► admission, defaults  │
                   │            ││   store.update ──► Raft log ──► followers
                   │ wait until ││                       │          (append,
                   │ applied ◄──┼┼── answer + log index  │           fsync)
                   └────────────┘└───────────────────────┘
```

- **Store replicado.** El almacén de objetos (`src/kube/store.rs`) no cambia
  en modo de un solo servidor (WAL en disco, mismo rendimiento y formato). En
  modo HA cada mutación se convierte en una [`Mutation`] autocontenida
  (create / update / delete, el objeto, la precondición de resourceVersion)
  que se agrega al log de Raft (openraft). La máquina de estados de cada
  servidor aplica el log a su store en memoria, comprobando ahí la
  precondición, así que cada servidor toma la misma decisión, guarda los
  mismos objetos con los mismos resourceVersions y registra el mismo historial
  de watch. La semántica de list, get y watch, el formato de resourceVersion y
  el comportamiento 410/reanudación son los mismos que en un solo servidor.
- **resourceVersion** sigue siendo el contador de mutaciones aplicadas del
  store, que es una función determinista del log: monótono en todo el cluster,
  y los watches se reanudan desde cualquier servidor con el mismo número.
  (Usar en su lugar el índice del log de Raft habría dejado huecos por
  precondiciones fallidas, entradas en blanco y de membresía, y habría
  cambiado la numeración de un solo servidor.)
- **Log y snapshots.** El log está en disco en archivos de segmento con
  verificación CRC; un hilo de flush lo agrega y lo hace durable, sincronizando
  con un solo `fdatasync` todos los appends que se encolaron mientras tanto
  (group commit); nada se confirma antes de ser durable en una mayoría. Cada
  20 000 entradas un snapshot (el formato de registro del WAL con una
  cabecera) reemplaza el log anterior a él (se conservan 2 000 entradas para
  que un follower ausente por poco tiempo se ponga al día desde el log). Al
  arrancar, un servidor carga su snapshot más reciente y reproduce el log.
  `--cluster-init` sobre un directorio de datos con el `objects.wal` de un
  solo servidor mueve esos objetos al primer snapshot. Para proteger los
  objetos seleccionados en ambos formatos, usa `--encryption-provider-config`
  en cada servidor. Consulta [Cifrado de Raft y rotación](raft-encryption.md).
- **Escrituras en un follower.** Las peticiones de escritura de los clientes
  (POST/PUT/PATCH/DELETE) se reenvían completas al líder, para que los
  asignadores en memoria (ClusterIPs, NodePorts, CIDRs de pods) y la admisión
  corran en un solo lugar. Las escrituras que hace el propio follower (estado
  de nodos de sus agents, leases) se reenvían como propuestas. En ambos casos
  el follower responde solo cuando ya aplicó la entrada (el líder devuelve su
  índice aplicado), así que un cliente que escribe y luego lee a través del
  mismo servidor ve su escritura. Las propuestas llevan un id (session, seq) y
  la máquina de estados recuerda los resultados hasta que el proponente los
  confirma, así que una propuesta reintentada después de que el líder murió
  entre el commit y la respuesta se aplica una sola vez.
- **Lecturas.** Gets, lists y watches se sirven desde el store local. Con
  `resourceVersion=""` (el valor por defecto, "el estado más reciente") pasan
  antes por una barrera de lectura: el líder confirma con una ronda de
  heartbeats que sigue siendo líder e informa su índice de commit (ReadIndex),
  y el servidor espera hasta haber aplicado hasta ahí. Esa es la lectura
  linealizable que kube-apiserver obtiene de etcd
  (`--consistent-list-from-cache` hace lo mismo: lee la revisión por quórum y
  luego sirve desde la caché). Los lectores concurrentes comparten una ronda de
  heartbeats. `resourceVersion="0"` lee lo que tenga el servidor (sin
  barrera), y `resourceVersion=N` espera hasta 3 s a que el servidor llegue a
  N (si no, `504 Too large resource version`, como kube-apiserver). Los
  handlers de escritura leen primero el objeto actual (para responder 404,
  fusionar un patch), así que una escritura que atiende un servidor también
  pasa por la barrera: sin ella, un líder depuesto aislado de los demás
  respondía 404 desde un estado desactualizado (el chequeo de
  linealizabilidad lo encontró).
- **Singletons.** Los controllers, el scheduler, el ciclo de vida de los
  nodos, la expiración de Events, los objetos de bootstrap y el reconciliador
  de endpoints de la API corren solo en el líder; se inician después de que
  confirmó su término y aplicó todo lo anterior, y se detienen cuando pierde
  el liderazgo. Sus escrituras nunca se reenvían: si el servidor ya no es el
  líder fallan, así que los controllers de un líder depuesto no pueden actuar
  sobre un estado desactualizado. Todos los servidores corren la parte de
  descubrimiento de la agregación de APIs (cada uno necesita los tipos
  agregados en su registro); solo el líder escribe el status de los
  APIService.
- **Streams.** `logs`, `exec`, `attach`, `port-forward` y el proxy de pods se
  retransmiten al servidor al que está conectado el nodo del pod (el Lease del
  nodo lo nombra); a los webhooks y API servers agregados en esos nodos se
  llega a través de un túnel entre servidores hacia la conexión del agent de
  ese nodo.
- **Métricas.** Cada servidor almacena las muestras de los agentes conectados.
  Las consultas de `/prometheus`, `metrics.k8s.io` y las reglas de alerta
  combinan las series de todos los servidores. Solo el líder evalúa las
  alertas (ver [observabilidad](observability.md#con-varios-api-servers)).
  Los informes de `/litek8s/v1/{cpu,memory,disk}` que muestra la pantalla
  de inicio de `litek8s ui` también consultan a los demás servidores. Si
  uno no responde, su nodo aparece con una fila de error.
- **Transporte.** Los servidores hablan HTTPS anclado a la CA del cluster y
  autenticado con mTLS entre pares o, en modo de compatibilidad, con el
  secreto de unión. Raft (RPCs, propuestas,
  read indexes) en un listener propio, por defecto el puerto de la API + 1
  (`--raft-port`), y las peticiones reenviadas en el puerto de la API. Raft,
  sus conexiones y su listener corren en dos hilos propios, así que una
  ráfaga de trabajo de la API en un servidor pequeño nunca retrasa los
  heartbeats; una petición de Raft que openraft dejó de esperar igual termina
  en segundo plano, de modo que su conexión se reutiliza en lugar de volver a
  abrirse. Un servidor que se une obtiene la CA (verificada contra el hash del
  token), el certificado de servicio y la clave de service account del
  servidor al que se une. En modo obligatorio, usa una
  [invitación para el servidor](#credenciales-entre-pares-de-raft-integrado) y, para
  los agentes, la [inscripción de workers](auth.md#inscripción-de-workers-por-nombre).
- **Temporizadores.** Heartbeats cada 300 ms; un follower convoca una elección
  después del lease del líder (3 s) más un tiempo aleatorio de 1.5–3 s sin
  recibir uno, así que un líder muerto se reemplaza en unos 5 s (bench/HA.md:
  4.7–5.9 s sin poder escribir en la mayoría de las caídas del líder, hasta
  15 s cuando los flushes del log eran lentos). openraft 0.9 además le da a
  cada AppendEntries un intervalo de heartbeat para completarse (las
  peticiones tienen un tope de 512 KiB, así que los objetos grandes van de a
  unos pocos). En discos rápidos dedicados y una red cableada,
  `LITEK8S_RAFT_HEARTBEAT_MS=100` en cada servidor da failovers de ~2 s (ver
  Discos más abajo para saber por qué no es el valor por defecto).

## Modelo de consistencia

| Petición | La atiende | Garantía |
|---|---|---|
| create / update / patch / delete | el líder (reenviada) | linealizable; un 2xx significa que hizo commit en una mayoría |
| get / list / watch, `resourceVersion=""` | cualquier servidor, después de la barrera de lectura | linealizable |
| get / list, `resourceVersion="0"` | cualquier servidor | puede estar desactualizada (como la watch cache de kube-apiserver) |
| get / list / watch, `resourceVersion=N` | cualquier servidor, una vez que llegó a N | no más antigua que N |
| el mismo cliente, escribe y luego lee a través de un servidor | ese servidor | read-your-writes |

Una petición que falla con `504 Timeout` (sin líder durante 15 s, o el
servidor quedó aislado) puede haberse aplicado o no, como con los timeouts de
etcd.

## Discos

Cada servidor escribe el log de Raft con `fdatasync` antes de confirmar una
entrada, como etcd, y el núcleo de openraft 0.9 espera ese flush antes de
atender el siguiente mensaje, heartbeats incluidos. Un follower cuyo disco
tarda segundos en hacer flush (una tarjeta SD, o un disco compartido con pulls
de imágenes que escriben gigabytes) no puede responder heartbeats mientras
tanto, y los demás eligen un nuevo líder. Para que los flushes sean cortos, el
log está preasignado (segmentos de 16 MiB escritos llenos de ceros, como el WAL
de etcd), así que un append es una sobrescritura sin metadatos que el sistema
de archivos tenga que registrar en su journal: en ext4 un commit del journal
esperaría a todos los demás archivos sucios del disco. Por eso los
temporizadores por defecto toleran ~4.5 s sin heartbeat; con discos rápidos
dedicados se pueden acortar (`LITEK8S_RAFT_HEARTBEAT_MS=100`); bench/HA.md
mide ambos casos.

## Límites

- Un servidor aislado de la mayoría sigue sirviendo lecturas con
  `resourceVersion="0"` y watches activos desde su último estado; su `/readyz`
  pasa a false en menos de 3 s para que los balanceadores de carga y los
  agents se alejen.
- La membresía cambia de a un servidor a la vez; 3 o 5 votantes. Los learners
  (servidores sin voto) solo se usan mientras un servidor se une.
- Cada servidor autentica a los clientes y aplica RBAC. Las peticiones
  reenviadas llevan la identidad autenticada. Los clusters nuevos usan
  una CA de clientes independiente de la clave de las cuentas de servicio.
  Los clusters existentes pueden [rotar la CA de clientes](auth.md#rotar-la-ca-de-clientes-integrada)
  sin cambiar la clave de firma de las cuentas de servicio.
- Las escrituras de Scale pueden incluir condiciones adicionales al
  resourceVersion del objeto de destino que se verifican al confirmar la
  escritura. La generación 1 de mutaciones Raft admite una revisión de
  objeto (`guard`). La generación 2 admite además otras revisiones (`guards`)
  y el mandato de Raft capturado (`term`). Antes de proponer la escritura,
  el líder comprueba que todos los votantes y learners admitan la generación
  necesaria. Las propuestas protegidas de Scale permanecen en el líder que
  las preparó. Cada servidor anuncia su generación al unirse. Si no hay
  anuncio o se trata de un registro histórico de generación 1, se supone
  generación 0 porque los líderes antiguos asignaban la generación 1 sin
  verificar la compatibilidad. Los nuevos miembros de generación 1 registran
  su declaración por separado. Los servidores existentes anuncian su
  capacidad la próxima vez que asumen el liderazgo.
- La replicación de Events y la limpieza de CRD usan una capacidad aparte
  para comprobar `precondition` y `absent`. Cada miembro la anuncia
  independientemente de su generación de Scale. Si una mutación usa ambos
  formatos, todos los votantes y learners deben admitir ambos. Los seguidores
  pueden reenviar condiciones que solo afectan a Events si los miembros de
  destino anuncian que las admiten.
- Antes de agregar un learner antiguo, el líder toma una instantánea y
  elimina las entradas de Scale retenidas que aquel no pueda aplicar.
  Una sola entrada de Event con condiciones en el historial de Raft, aunque
  se haya rechazado, obliga a los miembros nuevos a admitir ese formato.
  Las instantáneas conservan este requisito. El líder registra las capacidades
  del learner antes de liberar el bloqueo de propuestas con condiciones.
  Vuelve a comprobar el learner y el avance de la replicación antes de
  ascenderlo a votante.
- Para ejecutar un binario anterior, retira el miembro y vuelve a incorporarlo
  con un directorio de datos de Raft nuevo. Reiniciar con el marcador `joined`
  existente conserva la generación y el registro de esa membresía. La pieza
  14a solo cifra los bytes del objeto. Las condiciones que se verifican al
  confirmar se conservan en la envoltura de la mutación.
