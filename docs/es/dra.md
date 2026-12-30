# Asignación dinámica de recursos

litek8s sirve `resource.k8s.io/v1` por defecto para DeviceClass, DeviceTaintRule,
ResourceClaim, ResourceClaimTemplate y ResourceSlice. El perfil de
planificación DRA para Linux con crun o con un runtime CRI compatible con
CDI también sirve `resource.k8s.io/v1beta1`. Al registrar el complemento
del kubelet, el agente prefiere `v1.DRAPlugin` y acepta controladores que
solo anuncian `v1beta1.DRAPlugin`. Esta elección es independiente de la
versión de la API de ResourceClaim. El ejemplo usa
el controlador de GPU sintética de Kubernetes SIGs y no necesita una GPU
física. [Tutorial de DRA de Kubernetes v1.33](https://v1-33.docs.kubernetes.io/docs/tutorials/cluster-management/install-use-dra/) · [Versión 0.1.0 del controlador](https://github.com/kubernetes-sigs/dra-example-driver/releases/tag/v0.1.0)

## Activación y uso

Los servidores y nodos Linux compatibles nuevos activan DRA automáticamente. Usa `--enable-dra` para exigir DRA o mantenerlo activo en instalaciones antiguas. Usa `--disable-dra` para desactivarlo en el servidor o en un agente independiente. Utilice `--runtime=crun` o configure `--runtime=cri` con containerd y CDI habilitados. Utilice un cluster de pruebas dedicado para el ejemplo. El controlador utiliza los directorios estándar: `/var/lib/kubelet/plugins_registry`, `/var/lib/kubelet/plugins` y `/var/run/cdi`. Proteja estas rutas de acceso de las cargas de trabajo normales.

El controlador publica el inventario de `ResourceSlice`. Una `DeviceClass` y los selectores de la solicitud determinan los dispositivos elegibles. El scheduler integrado evalúa todas las solicitudes contra el mismo nodo elegible, registra la asignación y el UID del Pod en cada solicitud, y vincula el Pod. Una `ResourceClaimTemplate` crea una solicitud propiedad del Pod. Los contenedores reciben dispositivos CDI para sus entradas `resources.claims` y solicitan nombres. Los pods del controlador, las especificaciones CDI, los slices de recursos y el estado de la solicitud pueden ser inspeccionados con las herramientas estándar de Kubernetes.

Cuando desaparece un controlador registrado, el servidor espera 30 segundos por si vuelve a registrarse. Con los siguientes latidos del agente, solicita la eliminación de los objetos `ResourceSlice` de ese controlador que pertenecen al nodo y que no han cambiado. Si el controlador vuelve a registrarse, se cancela la limpieza pendiente. Cada sesión del agente empieza sin eliminaciones pendientes. Comprueba si queda inventario obsoleto tras una desconexión o un reinicio del servidor.

```sh
kubectl api-resources --api-group=resource.k8s.io
kubectl get resourceslices --field-selector spec.driver=gpu.example.com -o yaml
kubectl get deviceclasses
kubectl -n "$namespace" get resourceclaims -o yaml
kubectl -n "$namespace" describe pod "$pod"
```

El planificador asigna dispositivos de generaciones completas de grupos. Un ResourceSlice puede indicar un nodo o seleccionar nodos con un solo término en `spec.nodeSelector`. La solicitud conserva la intersección de los selectores de los dispositivos. Un dispositivo local o con `bindsToNode: true` fija la solicitud al nodo elegido. Varios Pods pueden usar la misma solicitud en nodos compatibles. Las solicitudes ordinarias tienen acceso exclusivo, incluso entre nodos.

Una carga de supervisión puede solicitar `exactly.adminAccess: true` en un espacio de nombres con la etiqueta `resource.kubernetes.io/admin-access: "true"`. Las solicitudes administrativas pueden seleccionar dispositivos en uso y dejarlos disponibles para las solicitudes ordinarias. El controlador recibe el indicador administrativo en el resultado de la asignación. Limita esta etiqueta a espacios de nombres de confianza. La API la comprueba al admitir la solicitud o plantilla y al otorgar una nueva asignación. Al retirar la etiqueta se conservan las asignaciones existentes.

Una cuota de espacio de nombres como `gold.deviceclass.resource.k8s.io/devices` limita los dispositivos solicitados de la clase `gold`. La API contabiliza la solicitud definitiva al crearla, incluso antes de la asignación. El consumo se mantiene hasta que se elimina la solicitud. Cada petición `All` reserva 32 unidades de cuota.

El perfil admite recuentos y solicitudes `All`, selectores CEL sobre el controlador, atributos y capacidad, y configuración opaca del controlador. Un atributo de versión es una versión semántica, por lo que los selectores usan `semver()` y `isGreaterThan` como lo hace Kubernetes v1.33.13. Un dominio de atributo faltante se lee como un mapa vacío. Cada nueva asignación de ResourceClaim está limitada a 32 dispositivos, incluidos los dispositivos ya asignados a un volumen que la Pod reutiliza.

En las nuevas asignaciones, cada solicitud debe tolerar todos los taints `NoSchedule` o `NoExecute` aplicables al dispositivo, incluidos los de DeviceTaintRule. Usa `Equal` para una clave y un valor exactos o `Exists` para cualquier valor. Con `Exists`, omitir la clave acepta todas las claves. Omitir el efecto acepta ambos efectos. El planificador registra las tolerancias de cada solicitud con sus dispositivos. Las solicitudes con `tolerationSeconds` quedan pendientes porque el planificador no puede aplicar la caducidad.

El soporte de programación no se extiende a las subrequeridas priorizadas, restricciones de dispositivos, desalojo por taints, contadores compartidos o topología de inventario de todos los nodos o por dispositivo. Un Pod que utiliza una solicitud de volumen pasa a través del planificador integrado.

El servidor de API mantiene el estado de asignación y reserva en el almacén de objetos configurado. El agente de nodo escribe `dra-claims.json` dentro de su directorio de datos del nodo antes de enviar las RPCs de preparación. Conservar este archivo, el estado del controlador dentro de su directorio de plugin, y el directorio CDI durante los reinicios. Después de que los contenedores se detengan, el agente intenta las operaciones de des-preparación incompletas y confirma la limpieza al API. El consumidor final libera la asignación. Las solicitudes nombradas permanecen disponibles para su reutilización, mientras que las solicitudes propiedad de Pod son eliminadas.

El nodo bloquea un ResourceClaim de reemplazo con el mismo espacio de nombres y nombre pero con otro UID hasta que se elimine del registro local la entrada del anterior. Esto también se aplica tras un reinicio o una limpieza interrumpida.

Antes de registrar una nueva preparación, el agente comprueba que estén registrados todos los controladores necesarios sin resultados en caché. Si falta uno, la preparación se bloquea sin crear un nuevo registro de limpieza. Si una solicitud de preparación pudo haber llegado al controlador, el agente conserva el registro incluso tras un reinicio. En ese caso, un Pod completado o eliminado puede seguir protegido hasta que el controlador se vuelva a conectar y confirme la limpieza. Los controladores que el agente aún no ha invocado no bloquean la limpieza. En las entradas antiguas del registro, cada controlador enumerado puede haber preparado dispositivos. Retira todas las cargas con dispositivos antes de volver a una versión del agente que no distinga estos estados.

Si un controlador no puede liberar sus dispositivos, el agente continúa la limpieza de los demás controladores y solicitudes. Conserva las liberaciones correctas entre reinicios y mantiene la protección hasta que todos los controladores necesarios confirmen la limpieza.

Para revertir, detén la creación de cargas de dispositivos y elimina los consumidores mientras el controlador y ambas banderas DRA estén activos. Confirme que las solicitudes no tengan asignaciones ni reservas antes de eliminarlas. Elimine el controlador, plantillas, clases e inventario, y luego reinicie con `--disable-dra`. Mover los dispositivos preparados de una solicitud a un nodo de reemplazo requiere una nueva asignación una vez que el nodo original haya completado la limpieza.

## Entorno de pruebas de compatibilidad en vivo

`bench/dra-e2e.sh` ejecuta un escenario contra tanto litek8s como Kubernetes **v1.33.13** estándar. La imagen publicada por defecto es `registry.k8s.io/dra-example-driver/dra-example-driver:v0.1.0` con el hash `sha256:50358e27c213a483c23d15f1cd9ea47cf59ae706cbf7e6dc56d38db8fbf7ec05`. Es una imagen Linux amd64. La prueba verifica un GPU publicado por el driver, la selección y asignación de la hora de programación, la competencia entre una solicitud nombrada y una solicitud generada, la aislamiento CDI entre contenedores, reinicio del kubelet o agente, reinicio del servidor API, reinicio del driver, llamadas de deselección, reutilización de dispositivos y limpieza de solicitudes. Registra la asignación, eventos, logs y la versión de la API bajo `DRA_ARTIFACTS` o un directorio temporal.

Ejecute el escenario secuencialmente en clusters desechables con kubectl, `jq`, un trabajador de Linux llamado `lk2`, y tiempo suficiente para que la imagen se reinicie. El aprovisionamiento ascendente usa kubeadm, kubelet, kube-scheduler, kube-controller-manager y kube-apiserver sin modificar. El `SPEC12_ENABLE_DRA=1` opcional establece la prueba de características en los cuatro componentes y sirve `resource.k8s.io/v1beta1` explícitamente.

```sh
export BENCH_WORK=/absolute/path/to/dra-upstream
SPEC12_ENABLE_DRA=1 bench/spec12-upstream.sh up
KUBECONFIG="$BENCH_WORK/spec12.kubeconfig" DRA_NODE=lk2 \
  DRA_RESTART_HOOK="$PWD/bench/spec12-upstream.sh" bench/dra-e2e.sh upstream
bench/spec12-upstream.sh down
```

```sh
export BENCH_WORK=/absolute/path/to/dra-litek8s
export LITEK8S_BIN=/absolute/path/to/committed-linux-litek8s
bench/spec12-cluster.sh up
KUBECONFIG="$BENCH_WORK/spec12.kubeconfig" DRA_NODE=lk2 \
  DRA_RESTART_HOOK="$PWD/bench/spec12-cluster.sh" bench/dra-e2e.sh litek8s
bench/spec12-cluster.sh down
```

Para la validación funcional en un host arm64 con la imagen publicada, establezca `BENCH_VM_ARCH=amd64 BENCH_VM_FUNCTIONAL_TCG=1` en el comando `up` de cada cluster y proporcione un binario amd64 de litek8s. Mantenga estos invitados fuera de las mediciones de rendimiento y los recursos. Establezca `DRA_WAIT_SECONDS` para permitir un programado y una descarga más lentos en estos invitados. Cada cluster necesita su propio directorio de scratch.

### Imagen nativa del controlador para ARM64

La etiqueta v0.1.0 corresponde al commit upstream `e8df5dab8083da9337d71e49a6a4009e5c96bb9f`. Construya el controlador sin modificar en una máquina Linux nativa arm64 para pruebas nativas. El perfil utiliza Go 1.23.6, el upstream `go.sum` y una imagen de runtime "scratch". Mantenga los hashes de código fuente y binario, y el digest OCI publicado junto con los artefactos de ejecución. Utilice el **mismo digest de imagen** en ambos clusters. [Código fuente del controlador](https://github.com/kubernetes-sigs/dra-example-driver/tree/e8df5dab8083da9337d71e49a6a4009e5c96bb9f) · [Checksums de descarga de Go](https://go.dev/dl/)

Establece `DRA_REPO` como un repositorio de registro de prueba al que ambos clusters puedan acceder. El siguiente paso construye el plugin upstream y publica la imagen utilizando Docker Buildx con BuildKit 0.13 o superior. Ejecútalo desde un directorio de scratch separado.

```sh
set -eu
: "${DRA_REPO:?Registry repository for the native ARM64 image}"
test "$(uname -m)" = aarch64
revision=e8df5dab8083da9337d71e49a6a4009e5c96bb9f
work=$(mktemp -d)
git clone --depth 1 --branch v0.1.0 https://github.com/kubernetes-sigs/dra-example-driver.git "$work/source"
test "$(git -C "$work/source" rev-parse HEAD)" = "$revision"
curl -fsSL https://go.dev/dl/go1.23.6.linux-arm64.tar.gz -o "$work/go.tar.gz"
printf '%s  %s\n' 561c780e8f4a8955d32bf72e46af0b5ee5e0debe1e4633df9a03781878219202 "$work/go.tar.gz" | sha256sum -c -
tar -xzf "$work/go.tar.gz" -C "$work"
mkdir "$work/image"
(
  cd "$work/source"
  export GOTOOLCHAIN=local CGO_ENABLED=0 GOOS=linux GOARCH=arm64
  "$work/go/bin/go" mod download
  "$work/go/bin/go" mod verify
  "$work/go/bin/go" build -mod=readonly -trimpath -buildvcs=false -ldflags=-buildid= \
    -o "$work/image/dra-example-kubeletplugin" ./cmd/dra-example-kubeletplugin
)
git -C "$work/source" rev-parse HEAD >"$work/source-revision"
"$work/go/bin/go" version >"$work/go-version"
sha256sum "$work/source/go.sum" "$work/image/dra-example-kubeletplugin" >"$work/build.sha256"
cat >"$work/image/Dockerfile" <<'DOCKERFILE'
FROM scratch
LABEL org.opencontainers.image.source=https://github.com/kubernetes-sigs/dra-example-driver
LABEL org.opencontainers.image.revision=e8df5dab8083da9337d71e49a6a4009e5c96bb9f
COPY dra-example-kubeletplugin /usr/bin/dra-example-kubeletplugin
ENTRYPOINT ["/usr/bin/dra-example-kubeletplugin"]
DOCKERFILE
export SOURCE_DATE_EPOCH="$(git -C "$work/source" log -1 --format=%ct)"
docker buildx build --platform linux/arm64 --provenance=false --sbom=false \
  --build-arg SOURCE_DATE_EPOCH --metadata-file "$work/image.json" \
  --output "type=image,name=$DRA_REPO:v0.1.0-arm64,push=true,rewrite-timestamp=true" "$work/image"
export DRA_DRIVER_IMAGE="$DRA_REPO@$(jq -er '."containerimage.digest"' "$work/image.json")"
printf '%s\n' "$DRA_DRIVER_IMAGE" | tee "$work/driver-image"
```
