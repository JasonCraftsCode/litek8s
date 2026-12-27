# litek8s para agentes LLM

Un agente que conoce Kubernetes ya conoce la mayor parte de litek8s: sirve la
API real, así que kubectl y Helm funcionan. Lo que no puede adivinar es la
superficie propia de litek8s (clusters de desarrollo, el socket de Docker, las
métricas/logs/alertas integradas, HA y la unión de nodos) ni en qué se diferencia
litek8s de upstream. Tres piezas cubren eso:

1. **`litek8s mcp`**: un servidor MCP en el mismo binario, con herramientas que
   responden en JSON estructurado y con salvaguardas.
2. **La skill para agentes** (`skills/litek8s/`, que imprime `litek8s skill`):
   cuándo usar litek8s y cuándo kubectl, flujos de trabajo, recetas de PromQL,
   diferencias con upstream, resolución de problemas.
3. **`-o json`** en los comandos propios de litek8s: `dev status`, `dev list`,
   `query`, `alerts` (y sus subcomandos), `logs`.

Para consultar solo lo necesario, usa `litek8s skill --list` y luego
`litek8s skill troubleshooting` u otra referencia. En la web,
[/llms.txt](https://litek8s.dev/llms.txt) enlaza cada página por separado.

## Claude Code

```bash
claude mcp add litek8s -- litek8s mcp                       # all tools
claude mcp add litek8s -- litek8s mcp --context litek8s-dev # pin a default cluster
claude mcp add litek8s-ro -- litek8s mcp --read-only        # no apply/delete/cluster changes
litek8s skill --install ~/.claude/skills                    # the skill, for every project
litek8s skill --install .claude/skills                      # or for this project only
```

Otros clientes MCP: el servidor habla MCP por stdio (JSON-RPC, un mensaje por
línea), versiones de protocolo 2025-06-18, 2025-03-26 y 2024-11-05:
`{"command": "litek8s", "args": ["mcp"]}`.

## Herramientas

| herramienta | qué hace | cambia cosas |
|---|---|---|
| `agent_run_*` | [Jobs simulados y de confianza](#ejecuciones-aisladas-de-agentes), estado, logs, informes y limpieza | start, step, retry, cancel (con `confirm`) |
| `clusters_list`, `cluster_status` | clusters de desarrollo: en ejecución, servidor, contexto, socket de Docker, nodos, pods, memoria | |
| `cluster_up` | arranca/crea un cluster de desarrollo (`nodes`, o un worker detenido con `node`) y espera a que esté Ready; agrega el contexto `litek8s-<name>` sin cambiar de contexto | sí |
| `cluster_down`, `cluster_delete` | detiene / elimina un cluster de desarrollo (o detiene un worker) | sí, `confirm` |
| `contexts_list` | contextos del kubeconfig; `probe: true` indica cuáles son de litek8s | |
| `get` | una tabla como la de `kubectl get` (columnas del servidor), o un objeto con sus eventos y su cadena de owners | |
| `describe` | el texto de `kubectl describe` más la cadena de owners | |
| `events` | eventos de un namespace o de un objeto, el más reciente al final | |
| `diagnose_pod` | por qué un pod no está Ready: hallazgos con causa y siguiente paso, condiciones, estados de los contenedores, última salida, probes, disponibilidad del nodo, eventos, owners, logs actuales y anteriores | |
| `apply` | server-side apply de YAML/JSON (texto o archivo), `dry_run` | sí |
| `delete` | elimina un objeto | sí, `confirm` |
| `pod_logs` | las últimas líneas de un contenedor (`previous`) | |
| `logs_search` | la búsqueda de logs integrada en pods y nodos, incluidos los contenedores eliminados | |
| `query`, `query_range` | PromQL sobre las métricas integradas | |
| `alerts_list`, `alert_silence`, `alert_unsilence` | alertas y silencios | silencios |
| `applications_list`, `application_status` | Applications de Argo CD (`argoproj.io`, sin importar qué controlador las reconcilie): sync, health, revisión, última operación, condiciones; los recursos de una app que están fuera de sincronía, no están sanos o se van a podar, con sus mensajes de health (leídos de los objetos en vivo cuando el status no los tiene, como con Argo CD v3: `health_from: live object`), los recursos fallidos de su operación, el historial y los eventos | |
| `application_diff` | qué difiere de git, por recurso: un diff unificado (`-` en vivo, `+` git) de los campos que define git, a partir del Secret `<app>.diff` que publica su controlador (ver docs/ui.md); con Argo CD, que no publica ninguno, lo indica | |
| `application_sync` | escribe la operación de sync que escribe la CLI argocd (las opciones de sync de la app, `prune`, `revision`), `wait_seconds` para esperar su resultado; sin `confirm` lista lo que está fuera de sincronía y lo que se podaría | sí, `confirm` |
| `application_refresh` | la anotación de refresh (también `hard`); responde una vez que el controlador la tomó | sí |
| `docker_ps`, `docker_images`, `docker_logs` | la API de Docker de un cluster de desarrollo | |

Las herramientas de la API de Kubernetes aceptan `context` (por defecto:
`--context`, si no, como `litek8s ui`: el contexto actual de `$KUBECONFIG`, y si
no, el cluster de desarrollo por defecto en ejecución). Las herramientas de
Docker reciben `cluster`.

`resources/list` enumera los recursos incluidos en el binario. Usa
`resources/read` con una URI, por ejemplo `litek8s://docs/auth.md` o
`litek8s://skill/references/troubleshooting.md`.

## Salvaguardas

- **Solo litek8s.** Antes de la primera llamada a un API server (y de nuevo
  cada minuto) el servidor lee `/version` *sin credenciales* y se niega a
  continuar a menos que `gitVersion` incluya `+litek8s`. Por lo tanto, el plugin
  exec de un kubeconfig (logins de la nube) nunca se ejecuta para un servidor que
  no es litek8s, y un contexto que apunta a un cluster de producción se rechaza
  con un mensaje que dice que uses kubectl. Las herramientas de Docker rechazan
  un engine cuya plataforma en `/version` no sea `litek8s`.
- **Confirmación.** `delete`, `application_sync`, `cluster_down` y
  `cluster_delete` no cambian nada sin `confirm: true`; sin eso responden qué
  pasaría (`would_delete`, el status del cluster). Las herramientas llevan
  anotaciones MCP (`readOnlyHint`, `destructiveHint`) para que los clientes
  puedan preguntarle al usuario.
- **`--read-only`** deja fuera todas las herramientas que cambian algo.
- **Tamaño.** Un resultado de más de `--max-output` caracteres (20000) se
  recorta: las listas conservan el principio, los logs y los eventos sus
  entradas más recientes, y `_truncated` dice cómo acotar la petición.
- **Nada se filtra a stdout.** Los comandos de clusters de desarrollo corren
  como procesos hijos con su salida capturada en el resultado.
- Solo `cluster_up` con `switch_context: true` cambia el contexto de kubectl. El contexto de Docker se mantiene.

## Ejemplo: un pod roto

```text
> diagnose_pod {"context": "litek8s-demo", "namespace": "default", "selector": "app=web"}
{"pod": "default/web-7c9f-abcde", "ready": false, "phase": "Running",
 "findings": [{"severity": "error", "reason": "CrashLoopBackOff",
   "message": "container web keeps exiting (4 restarts); last exit code 1 (Error: application error (see its logs))",
   "next_step": "Read previous_logs below: the reason it exited is usually in its last lines."}],
 "containers": [...], "owners": [{"kind": "ReplicaSet", ...}, {"kind": "Deployment", "status": "ready 0/1"}],
 "events": [...], "logs": {"web": {"previous_logs": ["Error: DATABASE_URL is not set"]}}}
```

litek8s registra los eventos de contenedor del kubelet (Pulled, Created,
Started, `Unhealthy` con lo que comprueba la sonda, `Killing`, `BackOff` y
`Failed` al descargar imágenes). Las repeticiones se cuentan en un mismo
Event. El diagnóstico también consulta los estados de los contenedores,
las últimas terminaciones y la configuración de las sondas.

## Ejecuciones aisladas de agentes

Usa `litek8s agent-run` para ensayar una operación de publicación de un informe sintético. **Elige `mock` para una simulación.** El perfil `trusted-oci` ejecuta un Job real. En modo simulado el cliente envía una ServiceAccount exclusiva y un Job suspendido con `dryRun=All`. No inicia un Pod, descarga la imagen de prueba, llama a un proveedor ni crea credenciales. El worker simulado solo avanza con `step`. No se instala ningún controlador, sondeo ni servicio en segundo plano.

Usa un contexto desechable. En el siguiente ejemplo de shell asigna el contexto a `CTX` y el namespace a `NS`. Usa el mismo kubeconfig, directorio de litek8s e identidad para la CLI y el servidor MCP.

```sh
agent_demo() { litek8s agent-run --context "$CTX" -n "$NS" "$@"; }
queued=$(agent_demo start --profile mock --seconds 900)
id=$(echo "$queued" | jq -r .run_id)
attempt=$(echo "$queued" | jq -r .attempt_id)
agent_demo template "$id"
agent_demo step "$id" "$attempt"   # running
agent_demo step "$id" "$attempt"   # waiting_for_approval
agent_demo status "$id"
```

Revisa la identidad, acción, argumentos y caducidad. Para autorizar esa operación exacta, asigna a `DIGEST` el valor de `approval_digest` revisado y continúa en la CLI.

```sh
agent_demo approve "$id" "$DIGEST"
agent_demo step "$id" "$attempt"   # reservar, enviar y perder la respuesta
next=$(agent_demo retry "$id" "$attempt")
attempt=$(echo "$next" | jq -r .attempt_id)
agent_demo step "$id" "$attempt"   # iniciar el reemplazo
agent_demo step "$id" "$attempt"   # conciliar por ID de operación
agent_demo step "$id" "$attempt"   # limpiar
agent_demo logs "$id"
agent_demo export "$id"            # informe JSON por stdout
```

Para detener la ejecución antes de tiempo usa `agent_demo cancel "$id"`. Esto revoca de inmediato el acceso del intento. Ejecuta `step` con los ID actuales para conciliar el recibo pendiente y terminar la limpieza. Al vencer el plazo también caduca el acceso. Consulta `phase` y `cleanup_pending` por separado. Solo se registran eventos del ciclo de vida. El manifiesto incluye el hash del informe JSON compacto. Un resultado desconocido sin recibo pasa a `review` y conserva la reserva. No repitas la operación.

MCP ofrece `agent_run_start` (envía `namespace` y `profile`), `agent_run_status`, `agent_run_template`, `agent_run_logs`, `agent_run_export`, `agent_run_step`, `agent_run_retry` y `agent_run_cancel`. Después del inicio envía `namespace` y `run_id`, además de `attempt_id` para avanzar o reintentar. La cancelación requiere `confirm: true`. Solo se aprueba en la CLI. Usa una terminal separada bajo control humano. La simulación presupone una cuenta local de confianza. MCP en modo de solo lectura oculta start, step, retry y cancel. Las consultas pueden actualizar el registro local con la caducidad observada, el estado del Job y el resultado guardado. Nunca cambian recursos del cluster.

Cada llamada usa SelfSubjectReview y SelfSubjectAccessReview y lee los namespaces de destino y `kube-system` para obtener sus UID. Para iniciar la simulación concede create y update de Job y create de ServiceAccount en el namespace. La aprobación exige una identidad humana con update de Job. Una ServiceAccount no puede iniciar ni aprobar una simulación. Usa get de Job para consultar y exportar, get y create para avanzar la simulación activa, create para reintentar, get y delete para cancelar y limpiar, y list de Pod y get de sus logs para los registros. Usa RBAC para separar identidades. AlwaysAllow identifica a los clientes sin autenticar como el administrador de desarrollo.

Ambos perfiles comparten dos plazas por registro local de namespace. Los Jobs de confianza ocupan una plaza hasta terminar la limpieza incluso al caducar. La simulación permite tres reintentos por ejecución. La plantilla solicita y limita 250m de CPU, 128 MiB de memoria y 64 MiB de almacenamiento efímero con un `emptyDir` nuevo. No se reutilizan PVC. El plazo es de 1 a 3600 segundos. Los valores predeterminados de `--cost-micros`, `--tokens`, `--requests` y `--outbound-bytes` son 100, 128, 1 y 1024. Son también la reserva mínima para la única operación. El consumo real es 42, 64, 1 y 256. Los reintentos conservan el presupuesto y el plazo originales. Conserva el registro en `agent-runs/` del directorio de datos hasta terminar y limpiar todas las ejecuciones. Para revertir el cambio deja de usar el comando y archiva el directorio. La simulación no crea estado que migrar en el cluster.

**Límite de validación.** Se rechazan los perfiles Pod reforzado, gVisor, VM exclusiva y nodo exclusivo. La verificación local con `LITEK8S_HOST_TRUST` no acredita al worker. En un worker con `LITEK8S_IMAGE_TRUST`, autoriza el digest para el nuevo UID de ServiceAccount, UID de namespace y UID de cluster. Un entorno para código sin confianza requiere políticas verificadas de host e imagen, los UID vigentes de ServiceAccount y Pod y mecanismos que impongan límites de recursos y acceso temporal al almacenamiento y a la pasarela. La plantilla de simulación incluye anotaciones de ruta, ejecución e intento y una única proyección de token de 600 segundos para `litek8s.dev/egress`. La protección IPv4 de crun no cubre el tráfico TAP de las VM. Quedan sin probar el aislamiento de VM reales, los perfiles de navegador, la limpieza en nodos desconectados y la contabilidad entre hosts. Ejecuta `dev/cargo test --lib agent_runs` y `dev/cargo test --test mcp agent_runs` para comprobar la simulación y la API en proceso.

### Jobs OCI de confianza

**Este perfil ejecuta una imagen real.** En un namespace de confianza, el administrador puede definir la anotación de Namespace `litek8s.dev/trusted-agent-image` con una imagen inmutable aprobada, por ejemplo `registry.example/team/batch@sha256:<64 dígitos hexadecimales en minúscula>`. Indica un registro con un punto en el nombre, localhost o un puerto explícito, por ejemplo `registry:5000/team/batch`. Usa un registro de confianza y una imagen cuyo proceso predeterminado se ejecute con UID 65532, raíz de solo lectura y escritura limitada a `/workspace`. Restringe los cambios de Namespace y de admisión a administradores de confianza. Elige una imagen que pueda ejecutarse varias veces sin riesgo porque Kubernetes puede reemplazar un Pod aun sin reintentos del Job.

Si se define `LITEK8S_HOST_TRUST` en el cliente, el envío requiere una versión local verificada y guarda su revisión. Para comprobar los [permisos firmados de imagen](registries.md#autorizar-imágenes-de-pods) antes de activar el Job, define también `LITEK8S_IMAGE_TRUST` en el cliente. El inicio devuelve `waiting_for_approval` y el nuevo `job.account_uid`. Configura un permiso firmado para ese UID, los UID de cluster y namespace de `owner`, el repositorio exacto y el digest. Usa `step` para verificarlo y activar el Job. Si el permiso falta o no es válido, el Job sigue suspendido. Mantén activa la autorización independiente de imágenes en cada worker.

Con la misma función de shell y un contexto de confianza seleccionado explícitamente, usa estos comandos.

```sh
job=$(agent_demo start --profile trusted-oci --seconds 300)
id=$(echo "$job" | jq -r .run_id)
attempt=$(echo "$job" | jq -r .attempt_id)
agent_demo status "$id"
agent_demo logs "$id"
agent_demo step "$id" "$attempt"
agent_demo export "$id"
```

Repite `step` hasta obtener una fase terminal y `cleanup_pending: false`. Usa `cancel` para solicitar la eliminación anticipada. Un Job suspendido es el propietario de una ServiceAccount nueva. El cliente comprueba de nuevo la aprobación antes de activarlo. Por defecto el Pod recibe los mismos límites de recursos, sin token, permiso de proveedor ni ruta de pasarela. Se aplica la red ordinaria del namespace. No se garantiza el aislamiento de código sin confianza. El cliente rechaza namespaces no confiables o aislados, solicitudes a proveedores, aprobaciones de acciones simuladas y reintentos en este perfil. El plazo del Job sigue activo sin el cliente.

Un administrador puede fijar también `litek8s.dev/trusted-agent-route` en ese Namespace para el proxy experimental IPv4 de crun en un único nodo. Con esta opción el Job proyecta un token de 600 segundos para `litek8s.dev/egress` en `/var/run/litek8s/egress/token`. Exige seguridad de Pod restringida y configura una ruta con los valores reales de `run`, `attempt` y `jobUid` además de los vínculos con el clúster, namespace, ServiceAccount y Pod. El nombre de una ruta por sí solo no concede acceso. El proxy comprueba la propiedad y las autorizaciones vigentes en cada solicitud.

Para compartir un **Agentgateway** externo entre Jobs de confianza, usa RBAC, el entorno crun y la red IPv4 integrada de un solo servidor. Define `LITEK8S_EGRESS_CONFIG` antes de arrancar el servidor. El archivo debe pertenecer al usuario del servidor, tener modo `0600` y usar la dirección IPv4 real del puente. Por ejemplo, para la ruta `tools` usa `{"listen":"10.42.0.1:8444","agentGatewayRoute":"tools","routes":{}}`. Configura tú mismo el servicio TLS en esa dirección. Este modo excluye las rutas fijas.

Junto a la imagen aprobada, fija las anotaciones del Namespace `litek8s.dev/trusted-agent-route=tools` y `litek8s.dev/trusted-agent-gateway=agentgateway`. El token proyectado dura 600 segundos y su audiencia es `litek8s.dev/agentgateway`. La pasarela debe validar la firma, el emisor, la audiencia, la caducidad y la identidad del intento en cada solicitud. También gestiona credenciales, cuotas y destinos. litek8s limita el tráfico del Pod y retira el entorno de red al perder la aprobación o el propietario. Retirar el acceso no deshace operaciones que ya haya aceptado el proveedor. Esta opción sigue limitada a Jobs de confianza.

La consulta de estado guarda el resultado terminal y el manifiesto. La exportación devuelve un informe JSON con la imagen, el UID del Job, la fase y los recuentos. La imagen puede escribir al terminar con éxito un objeto JSON pequeño como `{"items":7,"errors":0}` en `/dev/termination-log`. Solo se exportan esos dos recuentos de 32 bits sin signo en `output`. El espacio de trabajo es desechable. Los logs muestran eventos del ciclo de vida y, antes de la limpieza, solo las líneas exactas `agent: started`, `agent: finished` y `agent: failed` del contenedor. Se ocultan las demás. El inicio de confianza necesita create de Job y ServiceAccount además de los permisos de step y cancel. Estos comandos requieren get, patch y delete de Job, get y delete de ServiceAccount y list de Pod. Pueden terminar la limpieza tras revocar create. La cancelación sigue en `cancelling` hasta que la API confirme la eliminación del Job, sus Pods y la ServiceAccount. Los Jobs de confianza rechazan las opciones explícitas de presupuesto del proveedor. Un finalizador conserva el Job tras su TTL hasta que el cliente guarde el informe y ejecute la limpieza. Si se interrumpe el envío, usa los ID del error con status y step. Termina la limpieza antes de retirar el cliente o registro. Si se pierde el registro, un administrador debe revisar el Job y los UID de propietario, guardar el resultado necesario y quitar el finalizador `litek8s.dev/agent-result` antes de eliminarlo.

### Prueba de Job firmado

En una [máquina pequeña](../../CONTRIBUTING.md#small-host-fixture) desechable
con Linux ARM64, crun, kubectl, Python y OpenSSL, ejecuta
`sudo python3 bench/node/agent_runs.py --disposable-vm PAIR CACHE`.
Usa un directorio con `litek8s` y `litek8s-shim` para PAIR y el archivo de
imágenes de BusyBox de la prueba de recursos para CACHE. Se genera una
clave local, se verifican ambos ejecutables y se comprueba que el Job siga
suspendido sin permiso. Se firma el permiso de la cuenta nueva y se ejecuta
BusyBox. La prueba verifica la exportación y la eliminación del Job, del Pod
y de la cuenta. Destruye la máquina al terminar. La clave efímera solo
prueba los controles y no acredita la procedencia de una versión.

Copia `bench/node/resource-sample.py` junto a la prueba para usar `--evidence FILE`. Registra el servidor y los monitores observados cada 10 ms y contabiliza por separado la CPU de la CLI de litek8s. Añade `--restricted` en otra máquina virtual nueva con la protección de cargas IPv4 para comprobar una ruta y la proyección del token de 600 segundos sin permisos de acceso al proveedor. El Job de BusyBox no solicita nada al proveedor.

## `-o json`

```bash
litek8s dev list -o json            # {"clusters": [...], "environment": {...}}
litek8s dev status --name ci -o json
litek8s query 'up' -o json          # the Prometheus API's data object
litek8s alerts -o json              # active alerts (--all for resolved too)
litek8s alerts silences -o json
litek8s logs -l app=web --since 1h -o json   # one JSON object per line
```

## Pruebas

Pruebas unitarias junto al código (`src/mcp/*`: esquemas, salvaguardas,
recorte, reglas de diagnóstico); `tests/mcp.rs` maneja `litek8s mcp` por stdio
contra un API server dentro del mismo proceso (sin Docker), incluido el rechazo
de un servidor que no es litek8s. `compat/agents-e2e.sh` es el ciclo completo
con un agente real: un cluster de desarrollo desechable con un Deployment en
crash loop y otro que nunca está listo, Claude Code en modo headless
(`claude -p`, con solo las herramientas MCP de litek8s permitidas y la skill
instalada), y una verificación de que su respuesta nombra ambas causas
(`DATABASE_URL` en los logs anteriores, el puerto 8080 del probe).
