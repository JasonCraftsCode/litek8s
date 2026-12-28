# Autenticación y RBAC

Los servidores y los clusters de desarrollo nuevos usan HTTPS y aplican
RBAC por defecto. Usa el kubeconfig generado para verificar el servidor y
autenticarte. En desarrollo también puedes elegir un perfil de compatibilidad
local. Consulta [Seguridad de la API](dev.md#seguridad-de-la-api).

## Modos

`--authorization-mode` en `litek8s apiserver` (y en `install server`, y en los
`serverArgs` de un cluster file):

| Modo | Peticiones sin autenticar / denegadas | Para qué |
|---|---|---|
| `RBAC` (por defecto en servidores) | 401 / 403 | operación normal |
| `RBAC-audit` | permitidas, registradas como `RBAC-audit: would reject ...` / `RBAC-audit: DENY ...` | encontrar el RBAC que les falta a los charts de un cluster antes de aplicarlo |
| `AlwaysAllow` | permitidas sin aplicar RBAC | compatibilidad local |

Para registrar eventos de auditoría de Kubernetes según una política,
usa el [registro de auditoría de la API](audit.md). Funciona con todos
los modos de autorización.

## Activar la validación de tokens de Kubernetes v1.33

Los servidores usan el comportamiento de autenticación de litek8s por
defecto. Agrega `--kubernetes-authentication` a `litek8s apiserver` o a
`litek8s install server` para activar al arrancar la validación de tokens
de Kubernetes v1.33. En un archivo de cluster, agrega el flag a
`serverArgs` y aplica el archivo. Usa la misma opción en todos los
servidores HA.

```yaml
serverArgs: [--kubernetes-authentication]
```

Con el flag, la API y `TokenReview` comparten el autenticador bearer.
Las revisiones que omiten `spec.audiences` usan las audiencias de la API
(`https://kubernetes.default.svc.cluster.local` y `k3s`). Una extensión
con su propia audiencia debe pedirla y comprobar `status.audiences`.
`TokenRequest` también verifica la duración y la referencia al objeto.
El autenticador comprueba el UID y la vigencia del Pod, Secret o Node
al que está ligado el token. Si el cliente presenta un certificado y un
token bearer, el certificado tiene prioridad.

Con la configuración por defecto, `TokenReview` comprueba solo tokens
de service account y usa las audiencias del token si se omite
`spec.audiences`. En ambos casos se aplica `--authorization-mode`.

## Quién es quién

- **Tú (kubectl, Helm, `litek8s ui`)**: un certificado de cliente firmado por la
  CA de clientes del cluster. `CN` es el usuario, cada `O` un grupo. El
  kubeconfig que escribe un servidor (`/etc/litek8s/kubeconfig.yaml`) y el
  contexto que agregan `install --ssh` y `cluster apply` contienen
  `system:admin` en `system:litek8s:administrators`, válido por siete días.
- **Pods**. La API comprueba la firma del token, su audiencia, la cuenta de
  servicio y el Pod asociado. La opción de Kubernetes también verifica los
  vínculos con Secrets y Nodes. Con crun y containerd, si todos los
  contenedores tienen el mismo `runAsUser` efectivo, los tokens proyectados
  pertenecen a ese UID con modo `0600`. El `fsGroup` del Pod permite la
  lectura al grupo (`0640`), incluso sin un UID común. Si no se cumple
  ninguna de estas condiciones, se aplica el modo predeterminado de la proyección.
- **Nodos**. Un token de inscripción permite incorporar un worker con un
  nombre concreto. Después, el worker usa su propia contraseña sobre TLS.
  El token compartido anterior (`<data-dir>/agent-token`,
  `K10<CA hash>::node:<secret>`) sigue disponible para las actualizaciones
  graduales. La API identifica al worker como `system:node:<name>` en el
  grupo `system:nodes`. El autorizador Node limita el acceso a su propio
  Node y Lease, los Pods asignados, los objetos que necesitan y las
  revisiones delegadas.
- **Servidores de HA**. En modo de compatibilidad comparten un token de
  unión (`<data-dir>/join-token`). También concede `system:masters` en la
  API salvo que se configure `--disable-join-token-auth`. El
  [modo mTLS obligatorio de Raft](ha.md#credenciales-entre-pares-de-raft-integrado)
  desactiva ese acceso y usa invitaciones vinculadas al certificado para
  incorporar servidores.
- **Tus usuarios, desde fuera** (los flags de kube-apiserver; RBAC los
  enlaza como a cualquier otro usuario o grupo):
  - `--token-auth-file tokens.csv`: tokens bearer estáticos, uno por línea
    como `token,usuario,uid,"grupo1,grupo2"`, leídos al arrancar.
  - `--oidc-issuer-url https://... --oidc-client-id ID`: ID tokens de un
    proveedor OpenID Connect (Dex, Keycloak, Google, Entra ID, ...). El
    documento de descubrimiento y las claves del emisor se piden por HTTPS la
    primera vez que hacen falta y otra vez cuando un token nombra una clave
    que no se ha visto; se comprueban la firma (`--oidc-signing-algs`, RS256
    por defecto; RS/PS 256-512, ES256, ES384 y EdDSA), el emisor, la audiencia
    (el client ID), `exp` y `nbf`. El usuario es `--oidc-username-claim` (`sub`
    por defecto) tras `--oidc-username-prefix` (por defecto `<emisor>#`,
    ninguno para `email`, cuyo `email_verified` no puede ser false; `-` para
    ninguno); los grupos salen de `--oidc-groups-claim` tras
    `--oidc-groups-prefix`; `--oidc-required-claim clave=valor` (repetible) y
    `--oidc-ca-file`. Los usuarios que empiezan por `system:` se rechazan.
    kubectl obtiene los tokens con un plugin de credenciales como
    [kubelogin](https://github.com/int128/kubelogin).
  - `--authentication-token-webhook-config-file webhook.yaml`: un kubeconfig
    cuyo cluster es un servicio que autentica otros tokens bearer. Recibe un
    `TokenReview` (`authentication.k8s.io/v1`) por cada token que el servidor
    no reconoce; las respuestas se guardan
    `--authentication-token-webhook-cache-ttl` (2m por defecto) y los
    rechazos 10 s. Con el flag `--kubernetes-authentication`, la revisión
    incluye las audiencias solicitadas y la caché distingue tokens y
    audiencias. El usuario del kubeconfig es cómo el servidor se
    autentica ante él (certificado de cliente, `token` o `tokenFile`).
- **Impersonation**: cabeceras `Impersonate-User` / `-Group`, permitidas con el
  verbo `impersonate` (`kubectl --as`).
- **Anónimo**: solo `/healthz`, `/livez`, `/readyz`, `/version`, `/cacerts` y
  los documentos de descubrimiento OIDC; todo lo demás es 401.

Las ClusterRoles por defecto (cluster-admin, admin/edit/view con aggregation,
system:discovery, system:basic-user, system:public-info-viewer,
system:auth-delegator, system:monitoring, …) y sus bindings se crean en
clusters nuevos y existentes. `kubectl auth can-i` y `kubectl auth whoami`
responden de verdad.

## Migración a HTTPS y credenciales

Si todavía hay clientes que usan HTTP sin cifrar, configura `--allow-http`
antes de la actualización en cada servidor de API afectado. El mismo puerto
aceptará HTTP y HTTPS con la misma política RBAC. Las respuestas sin cifrar
incluirán una cabecera Warning de Kubernetes. Antes de quitar esta opción,
configura cada cliente para que use el kubeconfig del servidor y HTTPS
verificado. La inscripción de agentes y el tráfico entre servidores
requieren TLS verificado en todo momento.

Para renovar el kubeconfig habitual de administración, ejecuta este comando
en un servidor con acceso a la identidad guardada. Indica la dirección
pública de la API a la que se conectará el cliente.

```bash
sudo litek8s server credentials --data-dir /var/lib/litek8s/apiserver \
  --server https://api.example.com:6443 --output /etc/litek8s/kubeconfig.yaml
```

Si necesitas reparar los permisos RBAC de administración, usa `--recovery`
para emitir un certificado de `system:masters` válido durante una hora.
El archivo se reemplaza de forma atómica y solo el propietario puede leerlo.
Actualiza las copias y los contextos de otras máquinas antes de que caduquen.
Las credenciales antiguas conservan sus plazos de validez y reglas de confianza.

### Rotar la CA de clientes integrada

Genera un único paquete en uno de los servidores actuales de la API. Solo
el propietario debe tener acceso, ya que contiene la clave privada de la
próxima CA. Transfiérelo a cada servidor por un canal protegido y limita
el acceso a quienes administran las credenciales del cluster.

```bash
sudo litek8s server client-ca --data-dir /var/lib/litek8s/apiserver generate \
  --output /root/client-ca-rotation.json
```

1. Ejecuta `server client-ca --data-dir DIR stage --bundle FILE` en cada
   servidor y reinícialos de uno en uno. Comprueba el acceso a la API
   después de cada reinicio. Todos deben confiar en ambos emisores antes
   de la activación.
2. Ejecuta `server client-ca --data-dir DIR activate --bundle FILE` y repite
   los reinicios graduales. Renueva los kubeconfigs de los operadores y
   emite las nuevas credenciales de recuperación con `server credentials`.
   Verifica en cada servidor que funcionen tanto las credenciales nuevas
   como las anteriores durante la transición.
3. Una vez migrados los clientes, ejecuta
   `server client-ca --data-dir DIR retire --bundle FILE` y reinicia cada
   servidor. Comprueba que los certificados antiguos ya no permitan
   autenticarse y elimina las copias temporales del paquete privado.

Usa servidores compatibles con las tres fases. Un miembro nuevo de Raft
integrado recibe el estado de la CA gestionada al inscribirse mediante una
invitación específica. Con varios servidores y etcd externo, cada servidor
carga al arrancar la fase de rotación guardada en el estado compartido de
etcd. Guarda el archivo privado `client-ca-state.json` junto a la copia de
seguridad de la identidad de cada servidor. Siguen en servicio la CA de la
API, la clave de firma de cuentas de servicio, la CA del kubelet y la CA
del proxy de agregación.

### Rotar una CA de clientes externa

Configura `--additional-client-ca-file FILE` en cada servidor de API.
Durante un reinicio gradual, proporciona un paquete PEM con ambos emisores.
Distribuye las credenciales de la nueva CA y reinicia cada servidor con un
paquete que solo contenga el nuevo emisor. Esto afecta a los certificados
de cliente del puerto de la API de Kubernetes. La CA de administración y
recuperación integrada, la CA del proxy de agregación y el firmante de
ServiceAccount tienen mecanismos de confianza y emisión independientes.

### Revocar un certificado de cliente

Calcula la huella SHA-256 del certificado final codificado en DER. Añádela
en minúsculas como clave en `data` del ConfigMap
`kube-system/litek8s-revoked-client-certificates` con valor `revoked`.
Solo los administradores de credenciales deben poder escribir en este
ConfigMap. El almacén compartido distribuye los cambios entre los servidores
actualizados. La revocación rige desde la siguiente petición autenticada,
incluso por una conexión TLS existente. TLS comprueba la caducidad y la
confianza en el emisor al establecer la conexión. Los watches y flujos ya
aceptados continúan hasta que se cierran.

## Consultar el estado de seguridad

Asigna el ClusterRole `litek8s:security-viewer` a quienes necesiten consultar
`GET /litek8s/v1/security`. La respuesta incluye los avisos activos y la
política de escritura de Secrets. La TUI muestra el número y el detalle de
los avisos del cluster seleccionado. Raft integrado informa de todos los
miembros conocidos. Con varios servidores y etcd, los servidores publican
su estado efectivo cada 10 segundos, figuran como no disponibles tras
30 segundos sin informar y se omiten tras 24 horas. Para Headlamp y otros
clientes de Kubernetes, el Role `litek8s:security-events` de `kube-system`
permite leer los Events estándar de ese namespace. Crea RoleBindings para
los lectores que necesiten esos permisos.

## Inscripción de workers por nombre

Tras actualizar todos los servidores de API, emite un token para un worker
concreto desde un servidor con acceso a los archivos de identidad locales.

```bash
sudo litek8s server worker-enrollment --data-dir /var/lib/litek8s/apiserver \
  --node worker-a --expires-in 15m --output /etc/litek8s/worker-a.token
```

Usa el contenido del archivo como token de unión y configura
`--node-name worker-a` al iniciar o instalar el agente. El token fija la CA
del cluster y permite inscribir ese nombre una sola vez antes de caducar.
Tras la inscripción, el worker usa su propia contraseña sobre TLS verificado.
Los agentes actualizados la renuevan al cabo de 24 horas y se reconectan
con la nueva. El worker puede terminar una renovación interrumpida con la
credencial pendiente guardada en su directorio. Mantén ese directorio
privado y persistente. Eliminar el Node o el Secret de su contraseña
invalida la identidad y cierra las sesiones activas. Elimina el Node antiguo
antes de crear un token y un directorio para su reemplazo. Si se interrumpió
la inscripción antes de que el servidor guardara la credencial, emite otro token.

Durante una actualización gradual, conserva las credenciales de unión y los
directorios de los workers existentes. Actualiza primero los servidores de
API y luego reinicia los workers de uno en uno con el binario nuevo. Antes
de pasar al siguiente, comprueba que el Node esté listo y prueba una carga
que use credenciales proyectadas. Activa la inscripción por nombre cuando
todos los servidores sean compatibles. Para volver a una versión que no la
admita, restaura la configuración anterior del worker con credenciales
compatibles o vuelve a inscribirlo en esa versión.

## Autenticación JWT estructurada

Usa `--authentication-config FILE` con un objeto `AuthenticationConfiguration`
de Kubernetes `apiserver.config.k8s.io/v1beta1`. El archivo admite varios
emisores HTTPS con audiencias por emisor, CA personalizadas opcionales y reglas
CEL para atributos e identidades. Un cambio válido se aplica en la siguiente
recarga. Si es inválido, se conserva la última configuración válida y aparece
un aviso. Elige entre el archivo y los flags tradicionales `--oidc-*`.
Las asignaciones directas de atributos de usuario y grupo requieren un
prefijo explícito, que puede estar vacío para el emisor elegido. Si una regla
de identidad puede leer el atributo de correo y este está presente, se
exige `email_verified: true`.

En Linux, las notificaciones del sistema de archivos activan la recarga.
Para un archivo válido con ruta absoluta directa en un sistema de archivos
local compatible, la pérdida de una notificación puede retrasar la detección
hasta 30 segundos. Con enlaces simbólicos, varios enlaces físicos, sistemas
de archivos desconocidos, fallos de recarga o sin notificaciones se conserva
la comprobación cada cinco segundos. Usa la sustitución atómica del archivo.

## Actualizar un cluster creado con una versión anterior

Un servidor actualizado a esta versión arranca en modo `RBAC`. Dos cosas pueden
romperse:

### 1. Tu kubeconfig recibe 401 (`You must be logged in to the server`)

Los contextos que agregaban las versiones anteriores llevan un token de relleno,
que ahora se rechaza. Compruébalo:

```bash
kubectl --context <name> auth whoami
```

Arréglalo de cualquiera de estas formas:

- **Vuelve a ejecutar la herramienta que creó el contexto, con la CLI de esta
  versión**: pone el certificado de admin en lugar del token:

  ```bash
  litek8s cluster apply -f cluster.yaml        # clusters de un cluster file (también lkcloud)
  litek8s install server --ssh root@host ...   # un servidor instalado por SSH
  ```

  Una CLI `litek8s` anterior vuelve a escribir el token de relleno, así que
  actualiza la CLI de tu máquina (`brew upgrade litek8s`, o el script de
  instalación) antes de ejecutarlo. lkcloud llama al `litek8s` de tu `PATH` (o
  `LITEK8S_BIN`), así que lo mismo vale para `lkcloud up`.

- **Renueva las credenciales** con `litek8s server credentials` en el
  servidor y actualiza la copia local. Consulta [Migración a HTTPS y credenciales](#migración-a-https-y-credenciales).

### 2. Workloads que dependían de ser admin reciben 403

Charts, operadores y jobs que llaman a la API sin traer su propia
Role/ClusterRole funcionaban solo porque todos eran admin. Casos típicos: un pod
que usa la service account `default` del namespace (Jobs con `kubectl` sueltos,
hooks de Helm, workflows de n8n o de CI que llaman a la API), runners de CI que
crean Jobs o hacen exec en pods, motores de workflows que escriben sus propios
CRs.

1. Corre el servidor en modo audit un tiempo (un día cubre la mayoría de los
   CronJobs):

   ```yaml
   # cluster file (litek8s cluster apply), o `litek8s.serverArgs` de lkcloud
   serverArgs: [--authorization-mode, RBAC-audit]
   ```

2. Lee lo que se denegaría, una línea por usuario y tipo de acceso:

   ```bash
   ssh root@<server> 'journalctl -u litek8s-server --since -24h | grep "RBAC-audit: DENY"'
   ```

   Las líneas `RBAC-audit: would reject ...` son clientes sin credenciales
   válidas (un kubeconfig viejo, un token para otra audiencia).

3. Dale a cada una de esas service accounts una Role/RoleBinding (o
   ClusterRole/ClusterRoleBinding) con exactamente lo que hizo, en el chart o
   en tu repositorio GitOps, y compruébalo:

   ```bash
   kubectl auth can-i create jobs -n ci --as=system:serviceaccount:ci:runner
   ```

4. Cambia a `RBAC` (`serverArgs: [--authorization-mode, RBAC]`, luego
   `litek8s cluster apply`). Las denegaciones se siguen registrando, una vez por
   usuario y tipo de acceso:

   ```bash
   ssh root@<server> 'journalctl -u litek8s-server | grep -E "RBAC: forbidden|authentication failed"'
   ```

Los workloads que ya traen su RBAC (cert-manager, external-secrets,
ingress-nginx, el chart de Vault con `system:auth-delegator`, la instalación de
Argo CD o de litecd) funcionan sin cambios. Los ClusterRoleBindings a `admin` o
`edit` a nivel de cluster, inofensivos antes, ahora conceden exactamente eso:
leer Secrets en todos los namespaces. Redúcelos a RoleBindings en los
namespaces que los necesitan.

## Tus propios usuarios

Firma certificados con la CA de clientes, en el servidor (una CA Ed25519,
OpenSSL 3):

```bash
cd /var/lib/litek8s/apiserver            # el --data-dir del servidor
openssl genpkey -algorithm ed25519 -out jane.key
openssl req -new -key jane.key -subj "/CN=jane/O=dev-team" -out jane.csr
openssl x509 -req -in jane.csr -CA client-ca.crt -CAkey client-ca.key -CAcreateserial \
  -days 365 -extfile <(printf "extendedKeyUsage=clientAuth") -out jane.crt
```

Después vincula a `jane` (o al grupo `dev-team`) a un rol, por ejemplo
`kubectl create rolebinding jane-edit -n team --clusterrole=edit --user=jane`.
Si un certificado ya no debe servir para autenticarse, sigue el
[procedimiento de revocación](#revocar-un-certificado-de-cliente).

## API agregadas

Un APIService con TLS verificado en el backend recibe el usuario autenticado,
sus grupos y atributos adicionales a través de un certificado de cliente
exclusivo del front-proxy. Los servidores de extensión pueden leer la CA del
proxy y la configuración de cabeceras en el ConfigMap
`kube-system/extension-apiserver-authentication`. Tanto el reenvío de la
identidad como la presentación del certificado requieren verificar el TLS
del backend.

## Limitaciones

La autorización Node y NodeRestriction cubren parte de las reglas de
Kubernetes. Un kubelet puede listar u observar Pods con un selector exacto
`spec.nodeName` para su propio Node. En la [comparación con v1.37.3](specs/14-security-status.md),
ambos servidores devolvieron solo los Pods de ese Node cuando se modificaron
Pods en dos nodos. litek8s rechazó que el kubelet añadiera una etiqueta
arbitraria como `example.com/qualification` a su propio Node. Kubernetes
permitió la escritura. Usa una identidad de administrador para las etiquetas
personalizadas de Node. Consulta las [limitaciones](limitations.md).
