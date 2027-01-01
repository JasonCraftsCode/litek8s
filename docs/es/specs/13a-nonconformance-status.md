# Especificación 13a · Resultados del diagnóstico de Kubernetes v1.37.3

[Punto de control](#punto-de-control) · [English](../../specs/13a-nonconformance-status.md) · [Catálogo fijado](../../../compat/nonconformance-catalog-v1.37.3.csv)

## Candidatos de regresión y alcance

La [herramienta de revisión](../../../compat/nonconformance_review.py) combina
el catálogo fijado con el [historial de casos](../../../compat/nonconformance-history-v1.37.3.csv)
y las [decisiones de alcance](../../../compat/nonconformance-scope-v1.37.3.csv).

```sh
python3 compat/nonconformance_review.py
python3 compat/nonconformance_review.py --ids 9,175,467,1180,1357 --csv
python3 compat/nonconformance_review.py --state open --csv
python3 compat/nonconformance_review.py --state candidate --csv
```

Para omitir los éxitos previos, filtre el plan completo desde la raíz del
repositorio. Use los `ids` resultantes para cada paso. Con `--state candidate`
se eligen los candidatos de regresión. Antes de emitir los grupos, la
herramienta verifica que cada ID del inventario aparezca exactamente una
vez. Conserva el entorno, la condición de preparación y las instrucciones
del grupo original. Compruebe los requisitos de los ID seleccionados
antes de ejecutarlos. Este comando solo escribe CSV en la salida estándar.

```sh
plan=docs/specs/13a-nonconformance-plan-v1.37.3.csv
python3 compat/nonconformance_review.py --plan "$plan" --state open --csv
```

En `bfe2f703`, 861 casos tenían éxitos históricos acreditados y otros 106
habían pasado durante esta campaña. La revisión comenzó con los 1.777 ID
restantes. Un candidato requiere un éxito en litek8s. Conservar su entorno
y comprobar la aserción original en la compilación de publicación. Un caso
abierto aún requiere investigación. Registrar un éxito en `pass_revision`
solo tras verificar la selección, la aserción y la limpieza. Conservar
todos los intentos a continuación.

El CSV de casos conserva el resultado original en `catalog_x86_64`, la
revisión en `catalog_revision` y las observaciones en `catalog_note`.
Compare estos campos con `assessed` y `pass_revision`. Por ejemplo,
el caso 500 agotó el tiempo en el catálogo y luego pasó en `cedd528a`.

Cada decisión indica el requisito, las líneas de código en
kubernetes/kubernetes v1.37.3 y una condición de reapertura. Incluyen
omisiones incondicionales (`disabled`), API retiradas (`removed`),
combinaciones excluidas por la propia suite (`pattern`), plataformas o
proveedores no disponibles (`fixture`), mecanismos obsoletos sin una
implementación compatible (`legacy`), componentes ausentes (`component`) y
funciones opcionales desactivadas por defecto en Kubernetes sin implementación
local equivalente (`opt_in`). La etiqueta de la función por sí sola nunca
excluye un caso. Estas decisiones no cambian los filtros del ejecutor ni los
resultados históricos. Por ejemplo, los dos casos SCTP desde el nodo
siguen omitiéndose por la [limitación del cliente original](https://github.com/kubernetes/kubernetes/issues/96482).
Los casos de reinicio de almacenamiento requieren una comprobación aparte
porque SSH local puede acceder al nodo y el agente puede detenerse de
forma independiente.

Usar `capability` para operaciones fuera de un perfil de almacenamiento
documentado. Conservar juntos el fallo observado, la operación no admitida
y las condiciones de reapertura. Comprobar los [volúmenes locales](../local-volumes.md)
por separado de la [ampliación CSI](../kubernetes-integrations.md#ampliación-del-sistema-de-archivos-con-csi).

Los [159 informes archivados de CI de Kubernetes](../../../compat/nonconformance-reports-v1.37.3.csv)
abarcan 13 nombres de tareas del 26 de noviembre al 28 de diciembre de
2026 UTC con distintas compilaciones. Las columnas `ci_` cuentan
coincidencias exactas de JUnit con el sufijo del catálogo. Una entrada
ausente carece de resultado. Una omisión sin motivo se registra como
`unspecified`. La falta de evidencia o la antigüedad no justifican una
exclusión. Para verificar los hashes y reproducir los recuentos, guardar
los XML enlazados bajo `<archivo>/<tarea>/<compilación>/junit_01.xml`
con el nombre completo de la tarea y pasar `--verify-archive <archivo>`
a la herramienta de revisión.
Cada informe debe contener una sola suite de Ginkgo con una única
propiedad `DryRun=false`. Ginkgo también marca como exitosas las pruebas
seleccionadas durante una simulación.

### Revisar exclusiones anteriores

La [cola de revisión](../../../compat/nonconformance-revisit-v1.37.3.csv)
reabre 1.218 de los 1.396 ID originales y el caso 327. Los otros 178
requieren una segunda revisión de su exclusión. Se conservan la cola
original (`queue`) y la categoría anterior (`prior_scope`). La columna
`review_state` indica el progreso actual.

```sh
python3 compat/nonconformance_review.py --revisit --csv
python3 compat/nonconformance_review.py --revisit confirm --csv
python3 compat/nonconformance_review.py --revisit confirmed --csv
python3 compat/nonconformance_review.py --revisit all --state candidate --csv
```

Los comandos seleccionan casos activos, confirmaciones pendientes,
exclusiones confirmadas y éxitos posteriores, respectivamente. Una
selección vacía devuelve un código distinto de cero. Estos filtros no
modifican la selección de pruebas en vivo.

Tras los 31 fallos P0, priorice NodePort UDP, NFS nativo, volúmenes
locales y cambios de recursos de Pods. Los 340 casos de capacidades
incluyen 11 del grupo inicial. Prepare entornos locales aislados para
Windows, SELinux, CSI, reinicios, 327, OpenStack y CoreDNS. Investigue
después los demás proveedores y las funciones opcionales. Registre los
controles equivalentes por separado. Para acreditar un éxito verifique
la selección exacta, las aserciones de Kubernetes en litek8s y la limpieza.

| ID P0 | Primera decisión o requisito |
| --- | --- |
| 303, 308 | Probar el [reenvío externo](../kubernetes-integrations.md#reenvío-externo-de-tráfico-de-services). Observar tráfico UDP continuo por NodePort al cambiar el puerto de destino y sustituir el servidor. |
| 448 | Comprobar la política Local de TCP del proxy externo con un destino en terminación. Conservar el acceso entre nodos de S11 en el modo integrado. |
| 1123, 1124, 1212, 1213 | El simulador integrado registra llamadas sin montar. Conservar la comprobación del montaje. Exigir publicación real, evidencia del GID y ambas secuencias de reintento de preparación. |
| 1011 | Conservar la reserva del dispositivo durante la limpieza tras el borrado forzado, la sustitución con el mismo nombre y el reinicio. |
| 2609–2615 | Usar discos vacíos desechables asignados. Verificar remontaje, datos y grupo propietario. Rechazar dispositivos ocupados o dudosos y separar el modo de bloque sin formato. |
| 1176, 1178, 1180, 1181 | Conservar nombres únicos frente a escrituras tardías de estado. Comparar el ciclo de vida por UID aparte de las búsquedas por nombre de Kubernetes. |
| 429, 549, 559 | Distinguir la recuperación de cadenas de kubelet, el complemento de credenciales y la inspección del espacio de montajes de kubelet de los controles del agente integrado. |
| 911, 932 | Exigir espacios de nombres de usuario reales y asignaciones distintas en el host antes de probar el Pod restringido. |
| 172, 179, 189 | Verificar la compatibilidad con la propiedad opcional de archivos proyectados para certificados, tokens y paquetes de confianza. |
| 924–926, 1136 | Verificar SELinux en modo obligatorio y las etiquetas del nodo. Separar el reetiquetado de emptyDir de las opciones de montaje CSI. |

Los 159 informes archivados de Kubernetes incluyen 44 éxitos para cada
uno de los casos 303, 308 y 448. La suite v1.33.13 ya cubre el reemplazo
del servidor y el uso de destinos locales en terminación. La prueba del
cambio de puerto aparece en v1.37.3. Estas observaciones no acreditan
éxitos de litek8s.

### Archivos del complemento de dispositivos de ejemplo

El caso 941 comprueba la asignación del complemento de dispositivos
con DRA disponible. El caso 1028 requiere una asignación del complemento
y una solicitud DRA independiente en el mismo Pod. Ejecute cada caso
en su propio clúster desechable.
El [complemento de ejemplo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/images/sample-device-plugin/sampledeviceplugin.go#L56-L76)
crea sus archivos en `/tmp` y devuelve esas rutas como origen del montaje
en el nodo. Su [DaemonSet](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/testing-manifests/sample-device-plugin/sample-device-plugin.yaml)
no comparte ese directorio. Use la [política de prueba](../../../compat/fixtures/spec13a-sample-device-files.yaml)
solo para estos diagnósticos en máquinas nuevas y desechables.
Da al complemento privilegiado acceso de escritura al directorio temporal
de la máquina invitada, como en la [prueba de dispositivos](../../../bench/device-plugin-e2e.sh).
Nunca la instale en nodos compartidos.

Verifique el contexto del entorno, la ausencia de ambos objetos de
política y de archivos confidenciales en el directorio temporal y que
no existan archivos ni enlaces simbólicos en `/tmp/Dev-1` o `/tmp/Dev-2`.
Cree la política y su vínculo antes de la prueba. Deje que Allocate cree
el archivo. Verifique el mismo dispositivo e inodo en el complemento,
el nodo y el consumidor en Running. Compruebe que coexista el inventario
DRA y que no se genere una solicitud para el recurso del complemento.
Para 1028 use containerd y verifique además la reserva y preparación
de la solicitud explícita, los cambios de CDI y la liberación mediante
unprepare. Elimine el vínculo y luego la
política por nombre exacto. Compruebe la retirada del complemento y la
liberación de los recursos antes de destruir las máquinas.

### Simulador CSI integrado con un sistema de archivos desechable

Los casos 1123, 1124, 1212 y 1213 usan el [simulador integrado](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/base.go#L193-L209).
Su [método de publicación](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi-test/mock/service/node.go#L200-L234)
registra un directorio. La política del simulador desplegado no puede
propagar un montaje que el controlador integrado nunca creó. Conserve
la comprobación del montaje de litek8s.

Use la [política de prueba](../../../compat/fixtures/spec13a-csi-hook-mount.yaml)
solo en invitados Linux nuevos y aislados. Compile el [programa auxiliar](../../../bench/csi-expansion-proxy/cmd/mock-mount/serve_linux.go)
en `bench/csi-expansion-proxy` con
`CGO_ENABLED=0 GOOS=linux GOARCH=amd64 go build -mod=readonly ./cmd/mock-mount`.
Compruebe el clúster seleccionado y la ausencia previa de las políticas,
los complementos de prueba y los volúmenes reales. Cree la política y su
vínculo antes de la prueba. Compruebe que solo el socket del simulador
integrado cambió a `/csi/upstream.sock`. En el invitado seleccionado,
inicie un auxiliar como root por cada socket nuevo. Pase el nombre único
del controlador del directorio padre bajo `/var/lib/kubelet/plugins`.
Los clientes originales usan `csi.sock`.

El auxiliar admite un sistema de archivos preparado y escribible por
controlador. Reenvía las solicitudes originales y conserva los fallos
inyectados. Tras una publicación correcta, monta un directorio privado
del invitado por enlace y aplica el grupo delegado si lo hay. Desmonta
antes de que el simulador elimine el destino. Compruebe dispositivo,
inodo y grupo en el consumidor y el invitado, ambos campos de grupo en
las RPC originales o los tres fallos de preparación y el reintento
exitoso. Exija Running, retirada de la publicación, fin de la preparación
y ausencia de montajes o entradas residuales en el diario. Detenga el
auxiliar tras la limpieza, elimine el vínculo antes de la política y
destruya los invitados. No reutilice los datos ni atribuya persistencia
o éxitos de Kubernetes a las pruebas del auxiliar.

### Montajes del simulador CSI desplegado

Usar la [política de montaje](../../../compat/fixtures/spec13a-csi-mock-mounts.yaml)
solo para diagnósticos ampliados en máquinas aisladas y desechables.
Verificar el contexto y la ausencia de los dos objetos de admisión.
Instalar el archivo con `kubectl create -f` antes de la prueba y eliminar
por nombre exacto primero el vínculo y luego la política al finalizar.
La política comprueba la imagen privilegiada y las rutas antes de activar
la propagación bidireccional. Confirmar ambos montajes en el StatefulSet
y el Pod. Esto permite que los montajes del complemento sean visibles en
el nodo. Nunca instalar en un clúster compartido. El proxy integrado no
crea ningún montaje que se pueda propagar.

Registrar nombre del controlador, nodo, propietario del socket, dispositivo
e inodo durante el registro. Exigir un consumidor real y comparar la raíz
de montaje, dispositivo e inodo del volumen en consumidor, controlador y
nodo. Registrar los residuos tras la limpieza de la prueba. Solo se puede
eliminar un `csi.sock` inactivo en la ruta original bajo
`/var/lib/kubelet/plugins/<driver>/`. Exigir una ruta canónica sin enlaces
simbólicos, la misma identidad del socket y ausencia de Pod, proceso,
registro, montaje o entrada de diario. Comprobar que no haya escuchas ni
descriptores abiertos en ningún espacio de nombres del huésped. Repetir
las comprobaciones justo antes de desvincular ese único socket. Ante la
duda, conservarlo y marcar el fallo. Repetir la verificación de todos los
huéspedes y exigir que la API quede limpia.

## 2026-12-28 · Controles de acceso, aislamiento de volúmenes y descubrimiento de Services

La revisión inicial fue `300eaf6d`. La primera candidata fue `2faab104`.
La segunda, `656292ad`, incluye las comprobaciones adicionales de
LoadBalancer que se detallan a continuación. La revisión conjunta
`03161dfc` añade los cambios de DNS y del ejecutor. Los [resultados históricos](../../../compat/NONCONFORMANCE.md)
se mantienen por separado. Solo cuentan los intentos verificados en vivo.

### Hallazgos y decisiones de publicación

| Investigación | Evidencia y corrección | Impacto y riesgo de regresión |
| --- | --- | --- |
| B01 · 1068, 1069, 1070 | `kubelet_healthz_reviews_bearer_access_for_the_serving_node` reprodujo HTTP 200 con un token firmado de ServiceAccount limitado a `nodes/configz`. El manejador HTTPS omitía la revisión. `70a245b7` comprueba `get` sobre `nodes/healthz` o `nodes/proxy` para ese nodo. Ambos permisos dan 200. Un permiso ajeno o para otro nodo da 403 y las credenciales ausentes o inválidas dan 401. | Publicar la corrección de RBAC. Solo se exponía la respuesta de estado. Las sondas anónimas del puerto 10250 necesitan credenciales. Las del servidor de API mantienen su política. |
| B02 · 345 | El puerto integrado aceptaba un cliente excluido con afinidad y el DNAT Local reenviaba sin comprobar el origen. `1a5988ec` verifica la IP real del cliente al conectarse y el origen antes del reenvío directo. Las pruebas cubren cambios y retirada de la lista, afinidad, NodePort y ClusterIP. | Publicar para impedir el acceso de clientes excluidos. Con NAT debe permitirse la dirección traducida. Las conexiones existentes y los NodePorts siguen siendo independientes. |
| B02 · control de reinicio | La prueba de sincronización antigua conservaba un DNAT sin restricciones cuando otro proceso ocupaba el puerto. `445081e9` retira las reglas obsoletas de puertos conocidos incluso si falla la apertura, conservando las demás. | Publicar junto con la corrección de enrutamiento. Afecta a los flujos antiguos de Services tras un reinicio. Las instantáneas completas ya sustituyen las cadenas. |
| B02 · número de reglas | Con 64 CIDR, 10 endpoints locales y afinidad ClientIP, la primera corrección generaba 1280 reglas DNAT por puerto. `59ef6d8b` usa 64 comprobaciones de origen y 20 reglas DNAT. Las pruebas verifican puertos, limpieza de reglas antiguas y cambio al proveedor externo. | Publicar para limitar el consumo de memoria y el coste de restauración. Verificar la nueva cadena NAT en Linux con orígenes permitidos y excluidos. |
| B02 · control de admisión | La API aceptaba `192.0.2.17/0`, cuya máscara incluye todas las direcciones IPv4. `656292ad` rechaza nuevos rangos ambiguos y conserva las cadenas CIDR existentes en actualizaciones ajenas. | Publicar para detectar errores antes de exponer el servicio. Es necesario corregir los manifiestos que introducen valores inválidos. |
| B03–B05 · control independiente de `subPathExpr` | `hostpath_subpath_expr_requires_all_variables_before_mounting` inició un contenedor cuando la única variable estaba vacía. Así se seleccionaba la raíz del volumen. `2faab104` unifica la expansión estricta para todos los tipos de volumen. Los valores vacíos o ausentes impiden la creación, mientras que funcionan el directorio válido y el dólar escapado. | Publicar para proteger los datos de directorios vecinos. Un Pod mal configurado puede quedar en espera con `CreateContainerConfigError`. Recrear los contenedores existentes para aplicar la comprobación. Este hallazgo es independiente de las pruebas oficiales de enlaces simbólicos. |
| B10 · 320 | La nueva prueba de API y DNS recibió HTTP 422 para `1gateway`. Kubernetes 1.37 activa [RelaxedServiceNameValidation](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/features/kube_features.go#L2054-L2058) en todos los clústeres. `689b01dd` admite un dígito inicial y resuelve la ClusterIP asignada. | Publicar por compatibilidad con los manifiestos. Riesgo bajo. Siguen vigentes el límite de longitud y la restricción de una sola etiqueta, también para los nombres generados. |
| B10 · 315 | La prueba con varios EndpointSlices devolvió ambos registros A, pero ninguna respuesta SRV para el puerto HTTPS adicional. `03161dfc` obtiene cada puerto y sus direcciones listas del mismo EndpointSlice. | Publicar para el descubrimiento de Services sin ClusterIP ni selector. Pueden aparecer nombres adicionales en DNS. Las pruebas conservan el control de protocolo y el filtro por selector. No cambia el reenvío. |
| B61 · 1536 | El ejecutor rechazaba una [prueba del modo predeterminado en Linux](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/storage/empty_dir.go#L316-L321) que omite `emptyDir.mode`. `23b85976` permite seleccionarla en Linux con los componentes integrados. | Publicar el cambio del ejecutor. Se conservan la verificación del inventario, las comprobaciones de informes y el resultado anterior. Los modos explícitos 1537 y 1538 siguen bloqueados. |

La implementación de referencia comprueba los [subrecursos del nodo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/server/auth.go),
los [rangos de origen del Service](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/apis/core/validation/validation.go)
y las [variables de las subrutas](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/container/helpers.go).
El entorno de kubeadm de referencia carece de balanceador en la nube. El
caso 345 requiere un puerto accesible con direcciones de origen distinguibles.

### Verificación local

En macOS arm64 con Rust 1.100.1 se aprobaron 63 pruebas específicas del
agente, proxy y validación. En `03161dfc`, `dev/cargo test` aprobó 1779
pruebas con cinco exclusiones ya existentes. Se aprobaron 42 pruebas
de compatibilidad en el árbol de trabajo y 38 solo con los cambios
confirmados.

El plan asigna los 2744 ID una vez cada uno. Para las 99 selecciones
`catalog` (1421 ID), el binario fijado para Darwin arm64 produjo exactamente
los nombres previstos en paralelo y en serie tanto en la selección como
en el JUnit preliminar. Otros 48 ID en nueve grupos requieren revisar el
ejecutor, el proveedor o el sistema operativo del nodo. Los 1275 restantes
están en H01–H06. También se verificaron los cinco nombres de conformidad
`Variable Expansion .*subpath`. Estas comprobaciones sin clúster usaron
la semilla 137003 y un proceso. Los registros privados están en
`target/spec13a/`.

La instalación de Rust 1.100.1 carecía de Clippy. Con 1.99.0,
`dev/cargo clippy --features ui-client --all-targets -- -D warnings`
falló tanto en `300eaf6d` como en `03161dfc` con los mismos 283 diagnósticos
por archivo y mensaje.

### Fedora amd64 · ejecuciones en vivo

Todas las selecciones usan la suite original de Kubernetes v1.37.3 para
Linux amd64 y el kubectl correspondiente, la semilla 137003 y un proceso
de Ginkgo. Cada grupo identifica sus resultados privados en Fedora.
El controlador y `--check-live` deben terminar con código cero.
Los archivos del cliente de referencia tienen estos SHA-256.

```text
archive   57a065c5e43fb40a7cc8976290dee761b5563921f5b6641fe774814d28ba9b33
e2e.test  8cc673218a2768e651d477de460ecb10cf3eed5ac645d64de610f47076075671
kubectl   9a1b55af2795b25dd288dbef62387db9b5530087ab918d28c6ad067f2e3cb07c
Ginkgo    89eef2781490f3b467ad531c8b590ab64a12a909c7ec9d6d46d6c1db577de764
```

#### Kubernetes de referencia

Fedora 45 con KVM ejecutó tres invitados Ubuntu 24.04.5 amd64 con
Kubernetes `f81a9c5f95912fd97b7c8aa4966301aeae84a253`, containerd 2.3.8
y runc 1.5.3. El SHA-256 de la imagen fue
`04e8f2461a16a44e78a370284471f29616cdd9baf1893df25807b71f985b6c94`.
Cada invitado usó dos vCPU, 4096 MiB y un solo disco de 32 GiB para
satisfacer los requisitos de kubeadm. Compare solo el comportamiento.
El UID del clúster se mantuvo y los tres nodos siguieron Ready y sin taints.

| Paso | ID | Resultado esperado y observado | Controlador / verificador |
| --- | --- | --- | --- |
| B01 | 1068, 1069, 1070 | HTTP 200, 200, 403 | 0 / 0 |
| B03 | 1900, 1894, 1895, 1896 | Lectura válida de directorio y tres rechazos `CreateContainerConfigError` que mencionan `subPath` | 0 / 0 |
| B04 | 1921, 1915, 1916, 1917 | Lectura válida y los mismos tres rechazos en hostPath directo | 0 / 0 |

El ejecutor de `300eaf6d` registró los 11 éxitos sin reintentos ni omisiones.
El desmontaje terminó con código cero. Se retiraron los invitados, el
conmutador, el túnel y las credenciales y se comprobaron los puertos libres.
Los registros privados en `/var/tmp/lk-stock-13a.aiHlDFSn/evidence/`
incluyen `redacted.json`, `commands.txt` y `SHA256SUMS`.

Un segundo clúster de referencia nuevo usó los mismos componentes,
recursos y comprobaciones. Los 11 casos adicionales pasaron al primer intento.

| Paso | ID | Resultado esperado y observado | Controlador / verificador |
| --- | --- | --- | --- |
| B07 | 170, 171, 186, 188 | Ambas solicitudes HEAD rechazadas y permisos de lectura de Secrets según la carga de trabajo | 0 / 0 |
| B05 | 2224, 2218, 2228, 2216 | Cuatro PV locales enlazados. Lectura válida, ruta externa rechazada, lectura en montaje de solo lectura y desmontaje tras el borrado | 0 / 0 |
| B10 | 317, 315, 320 | Resolución de nombres parciales, HTTP y HTTPS en EndpointSlices distintos sin Endpoints antiguos, y `1kubernetes` | 0 / 0 |

El [caso 2228](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/subpath.go#L378-L392)
solo lee el archivo tras montarlo en modo de solo lectura. Para comprobar
el rechazo de la escritura hace falta otra prueba.

Las sondas independientes al puerto 10250 dieron los mismos códigos en
`/metrics` y `/metrics/resource`. Sin credenciales dieron 401 y con la
ServiceAccount predeterminada, 403. Con `get nodes/metrics`, GET dio 200
y HEAD dio 403. El [autorizador de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/server/auth.go#L83-L99)
deja vacío el verbo para HEAD. El desmontaje terminó con código cero y se
liberaron todas las máquinas y puertos. El segundo registro está en
`/var/tmp/lk-stock-b07-b05.lgYeTcOl/evidence/` e incluye `redacted.json`,
`commands.txt`, `independent-1/statuses.json` y `SHA256SUMS`.

#### Base integrada · `300eaf6d`

Se crearon dos clústeres nuevos con UID verificado en Fedora 45 con KVM,
cada uno con tres invitados Ubuntu 24.04.5 amd64. Cada invitado usó una
vCPU, 512 MiB, discos separados de 8 GiB para el sistema y los datos,
kernel 6.8.0-147 y crun 1.14.1. La imagen y los clientes coincidieron con
las huellas de referencia anteriores. Se compiló litek8s 0.2.29 con Rust
1.100.1. El perfil integrado usó la red integrada y local-path, con CSI,
DRA y plugins de dispositivos habilitados sin controladores registrados.
Un script privado y un espejo del registro prepararon los archivos
verificados de la caché.

```text
litek8s   0da7b0d416daff51e0206e018bb74e9374361192cf93ef2b1ca7a4ea937222f5
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Intento | ID | Resultado esperado y observado | Controlador / verificador |
| --- | --- | --- | --- |
| B01-01 | 1068, 1069, 1070 | Los tokens proyectados para healthz y proxy dieron 200 como se esperaba. El token limitado a configz recibió 200 en lugar de 403 en `192.168.77.81:10250/healthz`. | 1 / 1 |
| B02-01 | 345 | Tras diez minutos, el cliente externo excluido aún recibía HTTP 200 en `192.168.77.81:80`. | 1 / 1 |

Las cuentas sin permisos y las sondas anónimas obtuvieron 200 en los tres
nodos. El control `/pods` rechazó esas solicitudes. El balanceador observó
el origen permitido `192.168.77.83`, el Pod excluido `10.42.0.3` y el cliente
excluido `192.168.77.99`. Los tres recibieron HTTP 200. El backend vio
`10.42.0.1` en los tres casos. El filtrado debe preceder al reenvío.

No hubo omisiones, ausencias, interrupciones ni reintentos. Se retiraron
las máquinas, discos, túneles y puertos de escucha. La evidencia privada
en `/var/tmp/lk137-initial.dEKdpDdD/` incluye `REPORT.md`, `REPRODUCE.md`
y `SHA256SUMS`.

#### Primera candidata integrada · `2faab104`

Las tres primeras correcciones usaron la misma imagen, recursos,
versiones de cliente y crun que la base. La compilación amd64 musl usó
Rust 1.100.1. B01, B02 y B07 se ejecutaron en clústeres verificados
distintos. B10 reutilizó el clúster de B07.

```text
litek8s   3c64e651a3432e91fca932a767c909412e2f638635d30870858141be9a386204
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Paso | ID | Resultado esperado y observado | Controlador / verificador |
| --- | --- | --- | --- |
| B01 | 1068, 1069, 1070 | HTTP 200, 200, 403. Las sondas adicionales en todos los nodos confirmaron 403 sin permisos y 401 para solicitudes anónimas. | 0 / 0 |
| B02 | 345 | El destino .81 distinguió .82 y .83 como orígenes de los Pods. Con la restricción solo se conectó .82. Se bloquearon .83 y el cliente .99. | 0 / 0 |
| B07 | 170, 171, 186, 188 | Ambas solicitudes HEAD recibieron 405 en lugar de 401 o 403. Pasaron ambas comprobaciones de Secrets. | 1 / 1 |
| B10 | 317, 315, 320 | Pasaron los nombres parciales. Ambos resolutores fallaron en la consulta SRV de HTTPS durante 120 iteraciones pese a tener un EndpointSlice listo. Admisión rechazó `1kubernetes`. | 1 / 1 |

El Service Local pasó 30 sondas, entre ellas la conservación de la IP
original, NodePort y la comprobación de estado. Las solicitudes GET
independientes a `/metrics/resource` dieron 200 para `nodes/metrics`,
403 para la identidad sin permisos y 401 para el acceso anónimo. En
`/metrics`, el puerto compatible con kubelet rechaza HEAD antes de
despachar la solicitud y no ofrece las métricas generales de kubelet.
Ninguno de los dos 405 demuestra autorización. Mantener abiertos 170 y
171. Volver a comprobar los verbos y permisos de referencia al implementar
esa API. Una denegación fija ocultaría la ausencia de la ruta permitida.

No se omitió ni faltó ningún caso. Se retiraron los invitados, túneles,
credenciales, concentradores LAN y espejos. El registro privado en
`/var/tmp/lk137-candidate.fClYx1ff/redacted/` incluye `validation.md`,
`build.txt`, `ingress-redacted.csv` y `local-redacted.csv`.

#### Verificación de acceso integrada · `656292ad`

El árbol verificado fue `6d73817490432a4508a383cbd94aaa4635bc9798`.
Los tres invitados nuevos usaron los mismos recursos, imagen de Ubuntu,
crun y configuración predeterminada sin controladores de la base. Los
tres estaban Ready y ejecutaban los binarios verificados. La compilación
nativa para amd64 musl usó Rust 1.100.1, LLVM 23.1.5 y PGO del servidor.

```text
litek8s   f3c9574fa61ce2e7174711bba2f0f2752260879373972caddec5831819a1c30c
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

El intento 01 combinó **B01** (1068, 1069, 1070) y **B02** (345).
Las cuatro comprobaciones pasaron. El controlador y el verificador
terminaron con código cero, sin omisiones, ausencias ni reintentos.

- Los permisos de healthz y proxy dieron 200. Los de configz y los de
  otro nodo dieron 403. Las solicitudes anónimas y los tokens inválidos
  dieron 401.
- En otra prueba de un Service Local, cambiar el CIDR permitido invirtió
  el acceso de dos clientes externos. Se observaron las 16 conexiones de
  entrada. Los contadores del salto por origen y de DNAT coincidieron.
  NodePort funcionó en los ocho intentos. Se verificaron el vaciado y la
  eliminación de las reglas.
- Crear un Service con `192.0.2.17/0` dio HTTP 422. El GET posterior dio 404.

Se desmontaron el clúster, el ejecutor y los clientes. Se detuvieron las
seis máquinas, el túnel, el concentrador LAN y el espejo. Todos los puertos
asignados quedaron libres. La evidencia privada se conserva en
`~/.cache/lk-b01b02-final.M9wAGPjb/` en Fedora, en `result.json`,
`attempts/01/` y `evidence.sha256`.

#### Almacenamiento integrado · `2faab104` y `656292ad`

Cada versión se ejecutó en un clúster nuevo con UID distinto y las
huellas verificadas del binario y del shim indicadas antes. Los entornos
de almacenamiento usaron la imagen Ubuntu 24.04.5 con SHA-256
`ce8aacfc51dca2628edf87901336f21d0443bb9961d8523e727f33d76c2c77e2`,
los mismos recursos en tres nodos, crun 1.14.1, la configuración
integrada predeterminada y Ginkgo 2.32.0. La ruta opcional configz dio
404. Los procesos, los ajustes de integración y las anotaciones de los
nodos permitieron verificar la configuración.

| Paso | ID o selección | `2faab104` | `656292ad` |
| --- | --- | --- | --- |
| B03 | 1900, 1894, 1895, 1896 | 4/4 | 4/4 |
| B04 | 1921, 1915, 1916, 1917 | 4/4 | 4/4 |
| B05 | 2224, 2218, 2228, 2216 | 4/4 | 4/4 |
| Conformidad | `Variable Expansion .*subpath` | 5/5 | Interrupción y luego 5/5 |
| Pods independientes | Expresión vacía y con valor | 2/2 | 2/2 |
| B61 | Solo 1536, ejecutor `23b85976` | Sin ejecutar | 1/1 |

En cada ejecución de 12 casos los registros confirmaron cuatro lecturas
correctas y siete rechazos antes de iniciar el contenedor principal.
El caso restante desmontó el volumen tras el borrado. El lector
independiente con valor vacío quedó en `CreateContainerConfigError`.
Con valor solo vio los datos seleccionados. Falló el intento de escritura
en el montaje de solo lectura. B61 omitió el modo y una comprobación
independiente midió 0777. El controlador, Ginkgo, la selección y las
verificaciones en vivo aplicables terminaron con código cero en las
ejecuciones acreditadas, sin omisiones ni ausencias.

El primer comando de conformidad de `656292ad` terminó con código 143 en
el host. El JUnit recuperado del invitado mostró cinco éxitos y Ginkgo
terminó con código cero, pero se desconoce el código del controlador. El
intento quedó sin acreditar. Se verificaron la disponibilidad y la
limpieza de namespaces antes del reintento. No quedaron Pods, PV,
montajes ni directorios del runtime de las pruebas. Se retiraron las
máquinas, túneles, credenciales, concentradores y puertos de escucha.
Los reintentos de preparación y todas las ejecuciones se conservan en
`/var/tmp/lk13a-b03-05.ubEUirMu/` en Fedora. Consulte `verified-results.json`,
`evidence/validation.json`, `656292ad/evidence/validation.json` y
`656292ad/attempts/expr-01.status`.

#### Compilación conjunta · `03161dfc`

Dos clústeres independientes usaron los mismos binarios, imagen de Ubuntu
de la base, recursos de tres nodos y configuración integrada verificada.
Ambos tenían tres nodos Ready, crun 1.14.1, interfaces negociadas, ningún
controlador registrado y local-path como única clase predeterminada. El
árbol `effb3de64281ca4dd9852d69ae285e6b0f399563` incluye los nueve
cambios. El segundo clúster reutilizó la compilación sin recompilar.

```text
litek8s   89090d0ff0b641a2a24b1ee540f084a38268e74f57f50e402faf39d9f49990b7
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Clúster e informe | Selección exacta | Resultado esperado y observado | Controlador / verificador |
| --- | --- | --- | --- |
| 1 · B10 | 317, 315, 320 | Se resolvieron nombres parciales, registros SRV de HTTP y HTTPS separados y nombres de Service que empiezan por dígitos. | 0 / 0 |
| 1 · bundled-services | 299, 300, 315, 318, 435, 442, 446, 458, 459, 460 | Pasaron los diez, incluida la repetición de 315. | 0 / 0 |
| 1 · Conformidad | `DNS should resolve DNS of partial qualified names for services` | Pasaron las consultas de Services con y sin ClusterIP. | 0 / 0 |
| 1 · B01 | 1068, 1069, 1070 | HTTP 200, 200, 403 | 0 / 0 |
| 1 · B02 | 345 | El acceso siguió los cambios de los CIDR solicitados. | 0 / 0 |
| 2 · B03–B05 | 1900, 1894, 1895, 1896, 1921, 1915, 1916, 1917, 2224, 2218, 2228, 2216 | Cuatro lecturas, siete rechazos de rutas externas, cuatro PV estáticos enlazados y desmontaje correcto. | 0 / 0 |
| 2 · B61 | 1536 | El directorio montado tenía modo 0777. | 0 / 0 |
| 2 · B07 métricas | 170, 171 | Ambas solicitudes HEAD dieron 405. La prueba acepta 401 o 403. | 1 / 1 |
| 2 · B07 Secrets | 186, 188 | Se pudo leer el Secret de la carga asignada. Se denegó el Secret ajeno. | 0 / 0 |

Las 28 comprobaciones adicionales de DNS pasaron por UDP y TCP, incluido
el filtrado de direcciones no listas, cinco nombres válidos que empiezan
por dígitos y seis nombres inválidos rechazados con HTTP 422. En el
clúster 2 las solicitudes GET independientes a `/metrics/resource` dieron
401 sin autenticación, 403 sin permisos y 200 con `get nodes/metrics`.
Se reprodujo la discrepancia de HEAD en B07. No hubo omisiones, ausencias
ni interrupciones en esta compilación. Se desmontaron ambos entornos y
se liberaron sus puertos.

- El clúster 1 conservó `REPORT.md`, `evidence/verified.json` y
  `attempts/` en `/var/tmp/lk13a-03161dfc.DdcrMNlc/`.
- El clúster 2 conservó `REPORT.md`, `meta/results.json` y `SHA256SUMS`
  en `/var/tmp/lk13a-final.Tef47ClJ/`.

**Comprobaciones de capacidad de B06.** La primera terminó con código 2
al encontrar otros ocho invitados y compilaciones de Rust activas. Tras
el desmontaje, la segunda aún encontró cuatro invitados QEMU, rustc al
99 % de CPU y un proceso e2e activo. No se ejecutaron 343 ni 344. Consulte
`/var/tmp/lk13a-b06-03161dfc.3M0zhX6l/capacity.txt`.

### Primer punto de control

En `03161dfc` **pasaron 31 ID de diagnóstico distintos** en 32 ejecuciones
satisfactorias. Dos ID fallaron y siguen en investigación. Otros 2711 no
se han ejecutado en vivo en esta compilación. **Quedan 2713 abiertos**.
No se aceptó ninguna omisión ni exclusión. Los controles de conformidad
y las comparaciones de referencia se contabilizan aparte. No se repitió
el requisito de publicación de 462 casos.

## 2026-12-28 · Acceso al nodo, cambios de recursos y terminación ordenada

### Hallazgos y decisiones de publicación

| Casos | Regresión y corrección | Impacto y riesgo de regresión |
| --- | --- | --- |
| B07 · 170, 171 | La prueba con token firmado recibió 405 antes de la autenticación. `35880536` revisa el método HTTP real antes de atender la solicitud. Un agente anterior que omite el método sigue solicitando GET. Una consulta GET autorizada a `/metrics` expone la identidad del nodo y el número de entornos de Pod activos. | Publicar para los clientes que comprueban el acceso antes de recopilar métricas. Riesgo moderado porque la nueva ruta debe aplicar el RBAC del nodo. HEAD requiere verbos comodín sobre el subrecurso de métricas porque el autorizador de Kubernetes usa un verbo vacío. |
| B09 · 862, 863, 457 | Las dos pruebas de terminación ordenada fallaban al detenerse todas las sondas. `28e6aee4` mantiene las sondas de disponibilidad de los contenedores iniciados hasta que se detiene cada uno. Las de inicio y actividad terminan al comenzar el período de gracia. | Publicar para evitar tráfico nuevo hacia destinos que dejan de atender solicitudes durante el drenaje. Riesgo moderado en el orden de apagado. Una cola de estado llena puede demorar una actualización, pero la eliminación forzada sigue adelante. |
| B08 · control independiente de QoS | Al investigar 665, la prueba de estado recibió Burstable para un Pod que solo solicitaba un dispositivo. `67cc0465` usa CPU y memoria no nulas en el ámbito efectivo para el estado y la admisión de cambios de recursos. Se prueban almacenamiento, ceros, contenedores de inicio, cantidades equivalentes y presupuestos del Pod. | Publicar para mantener la coherencia entre el estado y la política de recursos. Riesgo bajo a moderado para Pods antiguos con solicitudes ausentes o de valor cero. |
| B08 · 665, 669, 679, 763, 793 | Faltaba `process.oomScoreAdj` en la configuración OCI y el agente no enviaba el valor. `5b9a5099` usa la solicitud de memoria concedida, la QoS y la capacidad del nodo en cada arranque. Una prueba unitaria de 512 MiB verifica 932 → 942 → 932 para 35 → 30 → 35 MiB en intentos distintos. | Publicar para elegir correctamente qué proceso terminar cuando falta memoria. Riesgo moderado por el cambio de prioridades del kernel. Los procesos en ejecución conservan su valor. Los valores negativos requieren que el runtime tenga `CAP_SYS_RESOURCE` en el espacio de nombres de usuario inicial. |
| B09 · 440 | La prueba del agente agotó el tiempo de espera del desalojo. `e9c2902f` comprueba los archivos de escritura y los registros gestionados de cada contenedor crun con límite incluso sin presión en el nodo. La prueba mantiene el Pod con 5 MiB, ignora intentos antiguos y lo desaloja con 10 MiB. | Publicar para reducir el riesgo de agotar el disco. Riesgo moderado por la E/S y la terminación de cargas que antes sobrepasaban sus límites declarados. Solo se comprueban los contenedores normales y de inicio reiniciables de Pods no críticos. El muestreo cada diez segundos recorre hasta 10 000 entradas o 64 niveles por capa de escritura. Puede subestimar árboles mayores y archivos eliminados aún abiertos. Los límites de volúmenes compartidos se tratan aparte. |
| B09 · 844 | El proxy de Pods del nodo devolvió 404. Un permiso que incluía el puerto dio 403 y el inventario directo omitió la fase. `9427be1d` negocia la lectura del estado real de los Pods del agente, incluida la fase Running durante preStop. Los dos formatos de descubrimiento anuncian solo GET. | Publicar para diagnosticar el drenaje. Riesgo moderado por el inventario de varios espacios de nombres. Exigir `get nodes/proxy` con el nombre solicitado literal, incluido el puerto si se indica. Admitir solo la lista de Pods y el puerto de kubelet. El agente no recibe URL ni token. El proxy limita la respuesta a 4096 entradas, 1 MiB y cinco segundos. Los agentes anteriores o desconectados dan 503. |
| B09 · 862, 863, 457 | El primer informe de disponibilidad durante el período de gracia hacía que la API eliminara un Pod cuyo proceso seguía vivo. `1a809a70` conserva las actualizaciones ordinarias hasta que el nodo asignado confirma la parada del mismo UID o se fuerza la eliminación. El último finalizador y la confirmación pueden llegar en cualquier orden. | Publicar para evitar la reutilización prematura del nombre y la pérdida del estado de servicio. Riesgo moderado si se pierde la confirmación. El Pod puede quedar en terminación hasta la reconciliación o la eliminación forzada. |
| B11 · 410, 412 | El tráfico de ClusterIP desde el host solo llegaba al destino local. La prueba de regresión detectó que faltaba la traducción de origen para destinos remotos. `39f851cb` usa la puerta de enlace del puente cuando una dirección local ajena al CIDR de Pods llega a un Pod remoto por WireGuard tras el DNAT del Service. | Publicar para restablecer el acceso desde el host y hostNetwork. Riesgo moderado porque los destinos remotos ven la puerta de enlace del puente. La regla requiere crun integrado, el proxy integrado y la red superpuesta. Excluye clientes Pod, destinos locales y conexiones directas a NodePort. |

La [política de OOM](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/qos/policy.go),
las [pruebas de sondas](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/container_probe.go),
la [prueba de preStop](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/pre_stop.go)
y el [gestor de desalojos](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/eviction/eviction_manager.go)
de Kubernetes definen las comparaciones. La comprobación de almacenamiento
cubre los límites de contenedor en el sistema de archivos integrado.
Este trabajo no incorpora cambios de recursos a nivel del Pod, contabilidad
de memoria de DRA ni un proxy de nodos de uso general.

### Verificación local

En macOS arm64 con Rust 1.100.1 pasaron 8 comprobaciones de autorización,
7 pruebas de valores predeterminados y cambios de recursos, 23 de OOM y
cambios de recursos, 11 de almacenamiento, presión y terminación y 24 de
inventario del nodo y funciones relacionadas. Algunos controles se repiten
entre ejecuciones. La batería predeterminada de `dev/cargo test` superó
1787 pruebas en `5b9a5099` y 1794 en `9427be1d`, con cinco omisiones
preexistentes en cada una. La batería de compatibilidad de Python superó
38 pruebas desde el archivo del commit y 42 en el árbol de trabajo.

El binario fijado de Darwin coincidió con las 63 selecciones de diez grupos,
incluidas las repeticiones, tanto en las listas sin conexión como en los
JUnit preliminares. Cubrieron B01, B06–B09, B11, la muestra ampliada de B08,
el subconjunto de sondas de B09, `bundled-drain` y `bundled-resize`. Clippy
con Rust 1.99.0 y las advertencias como errores siguió fallando con los mismos
283 diagnósticos por archivo y mensaje que en `03161dfc`. Los registros
privados están en `target/spec13a/round2/`.

Las dos pruebas de regresión de la API perdían el Pod y conservaban un
período de gracia de 30 segundos tras la parada, respectivamente. Pasaron
con la corrección junto con otras 81 pruebas específicas. En la primera
ejecución completa de `1a809a70` pasaron 1684 pruebas de biblioteca y falló
una del planificador. Su entorno suponía que retirar un finalizador de
usuario significaba que el proceso ya había salido. El cambio exclusivo
de prueba `8bf4b51e` comprueba que la nominación siga protegiendo al
reemplazo durante otro ciclo de planificación y envía la confirmación
que faltaba. Al repetir la batería pasaron las 1796 pruebas activas con
cinco omisiones preexistentes.

Pasaron la regresión de ClusterIP desde el host y otras 70 comprobaciones
de red, proxy y políticas. En `39f851cb` pasaron las 1797 pruebas activas
con cinco omisiones preexistentes. La comparación de Clippy no cambió.

La segunda verificación preliminar confirmó 27 selecciones en 12 grupos,
incluidas las pruebas individuales de despliegue de B06, los subgrupos
de B09 y B11, B01 y B07 juntos, B08 y los próximos casos de B12 y B13.
Estas comprobaciones sin conexión no cuentan como resultados en vivo.

### Fedora amd64 · Kubernetes v1.37.3

Todas las ejecuciones siguientes usaron los clientes fijados arriba, la
semilla 137003 y un proceso de Ginkgo. Las filas indican los códigos de
salida del ejecutor y de la verificación de selección exacta. Los lotes
fallidos conservan sus códigos originales aunque pasen pruebas individuales.

#### Referencia B08 y B09

Un clúster de referencia nuevo coincidió con el perfil anterior de kubeadm,
el código fuente y las huellas de la imagen y los clientes. Cada uno de sus
tres invitados tenía dos vCPU, 4096 MiB y un disco de 32 GiB. Los 14 casos
pasaron al primer intento. Comparar solo el comportamiento porque los
tamaños de los entornos difieren.

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B08a | 738, 739 | Se rechazaron los cambios de recursos BestEffort. | 0 / 0 |
| B08b | 665, 669, 679, 763, 793 | Los valores de PID 1 en 665 y 763 fueron 992 → 993 → 992. En 669 fueron 992 → 990 → 992. El caso 679 mantuvo 992 sin reiniciarse. El caso 793 mantuvo −997 en ambos reinicios. | 0 / 0 |
| B09a | 862, 863, 844 | Los dos primeros perdieron la disponibilidad tras 5,875 y 5,049 segundos en fase Running, sin reinicios. El caso 863 salió con 137 tras el período de gracia. El Pod de preStop siguió en fase Running. | 0 / 0 |
| B09b | 440, 448, 449, 457 | Tras el desalojo se rechazó la conexión. Los destinos en terminación que seguían disponibles atendieron tráfico en ambos casos Local. El destino no disponible dejó de atenderlo. | 0 / 0 |

El observador opcional de EndpointSlice reprodujo el historial de eventos
tras recibir una matriz nula. Un supervisor de preparación inactivo terminó
con 143. Ninguno afectó a las pruebas. Los tres nodos siguieron Ready con
las identidades previstas. El desmontaje salió con cero, eliminó invitados
y credenciales y liberó los puertos. Fedora conserva `findings.md`,
`redacted.json`, `commands.txt` y `SHA256SUMS` en
`/var/tmp/lk-stock-b08-b09.kEqUxzOO/evidence/`. El SHA-256 del manifiesto es
`99d9e3fb234a152f5a32beb4db55cf3811dc6807af7e8c37108c37f147be8ab2`.

#### Referencia integrada adicional · `03161dfc`

Un entorno nuevo de tres nodos reutilizó las huellas verificadas del
servidor y del monitor indicadas arriba. La comprobación de capacidad de
B06 devolvió 2. Dos VM ajenas consumían unos cuatro núcleos, por lo que
no se iniciaron 343 ni 344.

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B08 | 738, 739 | Ambos cambios inválidos se rechazaron. El Pod siguió en BestEffort sin asignación. | 0 / 0 |
| B08 | 665 | La API y el cgroup coincidieron tras el reinicio. PID 1 indicó 0 en vez de 935. | 1 / 1 |
| B09 nodos, primer intento | 862, 863, 844 | El comando del host recibió SIGTERM. El invitado siguió en ejecución y registró tres fallos. Se detuvieron el concentrador LAN y la réplica del registro, y dos nodos pasaron a NotReady. Se excluye del recuento. | Interrumpido |
| B09 nodos, repetición | 862, 863, 844 | Tras recuperar los UID originales de los nodos, la disponibilidad siguió activa al desaparecer los archivos de las sondas. La consulta de Pods del nodo dio 404. | 1 / 1 |
| B09 Services | 440, 448, 449, 457 | El Pod siguió en fase Running con 10 MiB frente a un límite de 5 MiB. Un Pod llegó al NodePort Local de otro nodo. El caso 449 pasó. El destino de 457 devolvió 503 en `/readyz`, pero la API aún indicaba Ready y el Service devolvió 200 en `/hostname`. | 1 / 1 |

Pasaron tres pruebas individuales y fallaron siete en diez ID distintos.
El intento recuperado se conserva aparte. La presión del host aumentó
durante el grupo de Services. Se eliminaron los entornos y se verificaron
4866 sumas de comprobación en `/var/tmp/lk13a-resume.Rmj8OdbS/`
(`REPORT.md`, `PREPARATION.md`, `SHA256SUMS`).

#### Integrada · `5b9a5099`

La primera compilación nueva con Rust 1.100.1 y musl coincidió con el
árbol `9bca9917bb7a4a801c26ecb6174feb01c7f72505`. Los tres invitados
pequeños de Ubuntu usaron la imagen verificada, crun 1.14.1 y los valores
integrados anteriores. Se indican los SHA-256 del servidor y del monitor.

```text
litek8s   eaa46437642aa67d3a0741d9b3857b5d735625e2dece1355a448a309df9f870f
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B08 | 665 | El valor pasó de 924 a 935 y volvió a 924 al revertir el cambio. Los tres intentos coincidieron con los informes de recursos y los cgroups. | 0 / 0 |
| B08 | 738, 739, 669, 679, 763, 793 | Pasaron los seis. En 679 cambió el cgroup pero PID 1 conservó el valor 924. | 0 / 0 |
| B07 | 170, 171, 186, 188 | Pasaron las dos sondas de métricas y las dos comprobaciones de Secrets. | 0 / 0 |
| B01 | 1068, 1069, 1070 | Pasaron los dos permisos y la denegación. | 0 / 0 |
| B09 | 862, 863, 457 | Los tres Pods desaparecieron de la API en estado Ready con el PID 1 original aún vivo. En 457 el mismo proceso seguía vivo cuatro minutos después. | 1 / 1 |

Hubo 14 éxitos y tres fallos individuales, sin omisiones, casos ausentes
ni repeticiones. Las mediciones independientes de PID 1 para Guaranteed,
BestEffort y Burstable con 8 MiB solicitados fueron −997, 1000 y 983.
Las dos rutas HTTPS de métricas superaron las 32 comprobaciones de
autorización, incluidos distintos nodos. El indicador de Pods en ejecución
pasó de 0 a 1 y volvió a 0.

El desmontaje salió con cero y eliminó invitados, discos, sockets,
credenciales y túneles. En `/var/tmp/lk13a-5b9a5099.ZXbaz0df/` se conservan
`REPORT.md`, `evidence/results.json` y `attempts/B09-01/grace-evidence.json`.
El SHA-256 del manifiesto de 866 archivos es
`f570d3c671f3c21b944d21c1dbaeea446ea4537eb3871b3045de93688b5504c9`.

#### Referencia B11

El mismo perfil de kubeadm en tres invitados nuevos superó 413, 415, 410,
412 y 417 al primer intento (ejecutor y verificador 0 / 0). Las nueve rutas
HTTP y UDP desde clientes Pod y hostNetwork a ClusterIP y NodePort llegaron
a los tres destinos identificados por nombre. Los registros de los destinos
coincidieron con 37 respuestas. Otros dos intentos desde Pods a ClusterIP
no tuvieron respuesta correspondiente. Los clientes apuntaban al NodePort
de otro nodo. El desmontaje eliminó los tres invitados, las credenciales,
el conmutador y el túnel y liberó los puertos.

Consulte `findings.md`, `redacted.json`, `B11-1-observation/backend-evidence.json`
y `SHA256SUMS` en `/var/tmp/lk-stock-b11.57rTkPKn/evidence/`.
El SHA-256 del JUnit fue
`1c688831f550c2679156f368c2e8ce85e2c12dbb2a2ea4bf0e57518acbe84a37`.
El SHA-256 del manifiesto fue
`11c678f78042de0a9483e2f8d40e58e0c33b505d2faf4a89dd6d1b3efbbaf522`.

#### Integrada · `9427be1d`

La compilación coincidió con el árbol `904891a1378e9930cf642a81417a327edd204929`.
Estas huellas identifican los binarios de los invitados pequeños.

```text
litek8s   c6d8061148ddfd4a2748e49410afa12a5fc30865f03581a1bb1b3ee955f4a1ca
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| Cambios de recursos recurrentes | 719–731, 734–747 | Pasaron las 27 pruebas. | 0 / 0 |
| Controles B08 | 669, 679, 763, 793 | Coincidieron las 12 mediciones de PID 1. | 0 / 0 |
| B11 | 413, 415, 410, 412, 417 | Solo pasó 413. Tanto HTTP como UDP desde el host solo llegaron al destino local por ClusterIP. UDP desde el Pod llegó a los tres por ClusterIP y luego falló en NodePort. También falló el acceso independiente al NodePort UDP. | 1 / 1 |

En este entorno pasaron 32 de 36 casos individuales. B06 no pudo iniciarse
con otros siete invitados y tres compiladores de Rust. Consulte `REPORT.md`,
`evidence/replay-final/runs.json`, `attempts/B11-01/verified-routes.log`
y `SHA256SUMS` en `/var/tmp/lk13a-test9427.HmQTtxrZ/`.

Otro entorno dirigió solicitudes a un único Pod remoto. Desde el host,
tanto TCP como UDP a ClusterIP fallaron tres veces con la dirección de
origen predeterminada y tuvieron éxito tres veces al emplear la puerta de
enlace local de Pods. La interfaz receptora de WireGuard registró 18
errores de trama por 18 paquetes perdidos con origen fuera del CIDR de
Pods del emisor. El NodePort TCP pasó 9/9, el UDP falló 9/9 y dos sondas
UDP adicionales recibieron ICMP de puerto inalcanzable. Las 68 sondas
figuran en `evidence/trials.csv`, junto con `REPORT.md` y `SHA256SUMS`
en `/var/tmp/lk13a-net9427.VlpjVqjp/`. Cada entorno liberó sus tres
invitados y sus 11 puertos.

En otro clúster con la misma compilación pasaron 14 de 18 ID distintos
individualmente. También pasó la repetición prevista de 449. Los nueve
ejecutores terminaron con las selecciones esperadas, sin omisiones ni
reintentos, y se volvieron a verificar los resultados a partir de los
informes conservados.

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B09 desalojo | 440 | El agente contabilizó 10 MiB de datos y 4 KiB de registros. Desalojó el Pod en 13,9 segundos. Se rechazó una conexión independiente. | 0 / 0 |
| B09 preStop | 844 | El agente indicó Running a los 22,7 segundos de los 30 de gracia. | 0 / 0 |
| B09 sondas | 862, 863 | Ambos desaparecieron de la API tras unos 1,1 segundos. Los mismos UID siguieron en fase Running en el nodo al menos otros 22,7 y 28,8 segundos. | 1 / 1 |
| B09 Services | 448, 449, 457 | En 448 un Pod llegó al NodePort de otro nodo. El caso 449 pasó. En 457 el Pod desapareció tras 6,1 segundos y siguió en fase Running en el nodo otros 293 segundos. | 1 / 1 |
| Drenaje recurrente | 449, 451 | Ambas políticas de tráfico interno usaron el destino en terminación que aún atendía tráfico. | 0 / 0 |
| B08 | 665, 738, 739 | Los valores de PID 1 fueron 924 → 935 → 924. Los dos cambios inválidos no provocaron reinicios. | 0 / 0 |
| B07 | 170, 171, 186, 188 | Pasaron las dos sondas y las dos comprobaciones de Secrets. | 0 / 0 |
| B01 | 1068, 1069, 1070 | Pasaron los dos permisos y la denegación. | 0 / 0 |
| Control de conformidad | PreStop should call prestop when killing a pod | Pasó de forma independiente. | 0 / n/a |

Tres controles aclaran estos resultados.

- El selector del Service de 440 nunca coincidió con el Pod. Su
  EndpointSlice estuvo vacío en todo momento. El primer control con dos
  Pods seleccionados falló porque el host usó la dirección de origen
  predeterminada. Al repetirlo con la puerta de enlace del puente de Pods
  se alcanzaron ambos antes del desalojo. Con el mismo límite de 5 MiB,
  el que escribió 2 MiB seguía atendiendo tráfico a los 24 segundos.
  Se desalojó al que escribió 10 MiB y su Service rechazó las conexiones.
- Los tokens reales con permisos exactos de `nodes/proxy` con y sin
  puerto dieron 200 para el inventario correspondiente. Las discrepancias
  de nombre, otro nodo y un permiso de `nodes/pods` dieron 403. Los
  puertos 80 y 10255 dieron 404 para un administrador.
- Tras los casos de Kubernetes se detuvo el concentrador LAN durante la
  preparación de una comparación con finalizador. Se reinició con los
  mismos invitados y UID. Coincidieron el primer intento y la repetición
  con todos los nodos Ready. A los 1,86 segundos el Pod sin finalizador
  devolvió 404 y el otro devolvió 200 con Ready en falso. Ambos seguían
  en fase Running en el nodo.

Se eliminaron los tres invitados y los nueve ejecutores y se liberaron
11 puertos. Fedora conserva `REPORT.md`, `evidence/replay-final/results.json`,
`attempts/B09-service-01/448-evidence.json`, `attempts/direct-02/`,
`attempts/grace-control-02/` y `SHA256SUMS` en
`/var/tmp/lk13a-combined.vCBnzDxO/`.

#### Integrada · `1a809a70`

La corrección de la confirmación de parada se ejecutó en un clúster
pequeño nuevo con el árbol `044ba9aefdd29cfeff197ecffb685bf7e6d5a821`
y las huellas de compilación correspondientes en todos los nodos.
Pasaron 17 de 18 ID de diagnóstico. El control de conformidad separado
pasó. Ningún ejecutor se interrumpió ni se repitió.

```text
litek8s   1c66dd2d7205a570a9f66bb970e9d9873260b327ae31dac04273c72d4e25f4ae
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B09 sondas | 862, 863 | Ambos Pods dejaron de estar listos en fase Running con PID 1 vivo y sin reinicios. La API los eliminó unos 26 y 19 segundos después. | 0 / 0 |
| B09 sin disponibilidad | 457 | El destino en terminación dejó de atender tráfico con PID 1 aún vivo. Dejaron de llegarle solicitudes nuevas del Service. | 0 / 0 |
| B09 NodePort Local | 448 | El Pod alcanzó la dirección de otro nodo y recibió HTTP 200. La prueba esperaba un error de conexión. | 1 / 1 |
| B09 preStop | 844 | El Pod siguió en fase Running durante preStop. La eliminación tardó 30 segundos. | 0 / 0 |
| B09 desalojo | 440 | Se desalojó al Pod que superó el límite. Se rechazó la conexión. Volvieron a pasar ambos controles con selectores coincidentes. | 0 / 0 |
| Drenaje recurrente | 449, 451 | Con la política Local solo el Pod local recibió cinco respuestas. Con Cluster ambos Pods recibieron cinco cada uno. | 0 / 0 |
| B08 | 665, 738, 739 | En 665 se observaron tres ID de contenedor distintos durante el cambio y su reversión. Se rechazaron ambos cambios inválidos. | 0 / 0 |
| B01 | 1068, 1069, 1070 | Pasaron los dos permisos y la denegación. | 0 / 0 |
| B07 | 170, 171, 186, 188 | Pasaron las dos sondas y las dos comprobaciones de Secrets. | 0 / 0 |
| Control de conformidad | PreStop should call prestop when killing a pod | Pasó de forma independiente. | 0 / n/a |

B06 solo tuvo una verificación preliminar sin conexión. La última muestra
detectó otras cuatro VM y compilaciones activas. Se liberaron todas las
VM propias, discos, credenciales, sockets y puertos. No se observaron
terminaciones por falta de memoria ni reinicios de servicios en los
invitados. Consulte `REPORT.md`, `B09-priority.md`, `evidence/outcomes.csv`
y `CONTENTS.sha256` en `/var/tmp/lk13a-verify.GnpCH3o7/`. El SHA-256
del manifiesto fue
`dbc9ceea320ee10dc63ae179ed4e84928004d9942fade86ad15b4ed3a13c4d98`.

#### Integrada · `39f851cb`

Un clúster pequeño nuevo ejecutó la compilación conjunta del árbol
`45f486890b94c4488abd111c8cf89175ed3bcec9`. Tras la reconstrucción
coincidieron los 3931 archivos y sus permisos.

```text
litek8s   06b6b7cde717a465c30f1b3df6045cfd98d2b4ae15c0841c0f3056adb12cdec4
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B11 HTTP desde el host | 410 | El host llegó a los tres destinos. El nodo de origen registró dos paquetes SNAT para los dos destinos remotos. Los contadores de los demás nodos no cambiaron. | 0 / 0 |
| B11 HTTP desde el Pod | 413 | Respondieron los tres destinos sin cambios en los contadores SNAT del host. | 0 / 0 |
| B11 UDP | 412, 415, 417 | Las solicitudes a ClusterIP desde el host y el Pod llegaron a los tres destinos. El primer paso fallido de los tres casos fue el NodePort UDP. Cada uno recibió cero respuestas en 39 intentos. | 1 / 1 |
| B09 sondas y destino sin disponibilidad | 862, 863, 457 | Ambos Pods de las sondas dejaron de estar listos unos 5,1 segundos después de iniciarse la eliminación, en fase Running sin reinicios. El destino no disponible dejó de atender tráfico. | 0 / 0 |
| Controles B09 | 844, 440, 449, 451 | El Pod de preStop siguió presente durante 30,1 segundos. Pasaron el desalojo y las dos políticas de destinos en terminación. | 0 / 0 |
| B01 | 1068, 1069, 1070 | Pasaron las tres comprobaciones de acceso al estado del nodo. | 0 / 0 |
| B07 | 170, 171, 186, 188 | Pasaron las cuatro comprobaciones de identidad y Secrets. | 0 / 0 |
| B08 | 665, 738, 739 | Tres instancias de PID 1 dieron 924 → 935 → 924. Los límites de cgroup coincidieron con el estado del Pod durante el reinicio y la reversión. Se rechazaron ambos cambios inválidos. | 0 / 0 |
| B09 NodePort Local | 448 | Un Pod de lk1 consultó el puerto de lk3 y recibió el nombre del único destino en terminación que seguía atendiendo tráfico en lk1. La comprobación falló porque la conexión tuvo éxito. | 1 / 1 |

Pasaron los 42 controles independientes HTTP y UDP, incluidas las
direcciones de origen y los contadores SNAT de los tres nodos. El tráfico
UDP del host a ClusterIP llegó a cada destino, con cuatro coincidencias
SNAT para cuatro paquetes remotos. Las solicitudes de Pods no cambiaron
los contadores. No había escucha UDP ni regla DNAT para el NodePort UDP
30001.

La comprobación de capacidad de B06 al terminar la batería salió con 2.
Otros cuatro invitados usaban unas dos CPU y el host indicó presión de
CPU. No se ejecutaron 343 ni 344. Se volvieron a verificar los informes
de los nueve ejecutores, incluidos los grupos fallidos. Coincidieron los
126 archivos archivados. El desmontaje salió con cero y liberó los
invitados, las credenciales y los 11 puertos. El último destino de 448
aún estaba en terminación al eliminar el entorno. No se observó el
momento de su salida definitiva.

La evidencia privada está en `/var/tmp/lk13a-39f851cb.iIDqDxLh/`.
Consulte `REPORT.md`, `evidence/results.json`, `evidence/448-check.log`,
`evidence/B06/capacity-343/gate.json` y `CONTENTS.sha256`.
El SHA-256 del manifiesto fue
`3b5d6031950652656f532b8b18ad4de5c72ccc43ccfac7dbc65ec046392e1345`.

### Comportamiento de Services pendiente

**B09 · 448.** El [caso de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L3156-L3238)
espera que falle la petición de un Pod al NodePort TCP Local de otro
nodo cuando solo el nodo de origen tiene un destino en terminación
que aún atiende tráfico. En `9427be1d` el Pod recibió HTTP 200 y el
nombre del destino esperado. El destino estaba en terminación, atendía
tráfico y no estaba listo. El contador TPROXY del puente de origen para
la dirección y el puerto del otro nodo aumentó en seis paquetes. La
respuesta por sí sola no demuestra que el nodo de destino reenviara
tráfico externo.

El [proxy integrado](../networking.md#services-loadbalancer-en-servidores-y-nodos)
mantiene los destinos de todo el clúster para clientes Pod de forma
deliberada. El [caso de aceptación S11](../../../compat/cases/S11-loadbalancer.sh)
exige acceso al otro nodo y aplicación de la política de salida con un
destino listo. Mantener 448 abierto. En `1a809a70` un Pod independiente
llegó al NodePort del otro nodo tanto con el destino listo como durante
la terminación mientras seguía atendiendo tráfico. Un invitado externo
recibió un reinicio de conexión del otro nodo y HTTP 200 del nodo del
destino. Con serving en falso, ningún NodePort devolvió HTTP aunque la
IP del Pod de destino siguió respondiendo. Repetir la matriz de clientes
Pod y externos con S11 antes de cambiar la política. Investigar de
inmediato si un cliente externo puede usar un nodo sin destino local o
si se selecciona un destino que ya no atiende tráfico.

**B11 · 412, 415, 417.** El proxy integrado admite UDP para ClusterIP.
La [selección de puertos de escucha](../../../src/kube/service.rs) publica
NodePorts solo para TCP. Las pruebas y capturas UDP muestran una
limitación real para los clientes de puertos UDP asignados. Mantener
estos ID abiertos. Una implementación general debe resolver conflictos
de puertos, conservación del origen, políticas Local y Cluster, afinidad,
NetworkPolicy y eliminación de flujos obsoletos al cambiar destinos y
Services. Verificar esos controles y repetir los cinco ID de B11 antes
de declarar la compatibilidad con NodePort UDP.

### Segundo punto de control

En `39f851cb` **pasaron 19 de 23 ID distintos**. Fallaron cuatro (412,
415, 417 y 448) y siguen bajo investigación. Los otros 2721 no tienen
intentos en vivo con esta compilación. **Siguen abiertos 2725**. No
hubo omisiones, casos ausentes, reintentos ni exclusiones aceptadas.
Los resultados de compilaciones anteriores, las comparaciones con
Kubernetes y los controles independientes quedan fuera del recuento.
No se ha repetido la batería de conformidad de 462 casos.

## 2026-12-28 · Desalojo, puertos del host y propiedad de Pods de StatefulSet

### Hallazgos y decisiones de publicación

Los [casos 109 y 112](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/disruption.go#L249-L330)
solicitan diez réplicas con un puerto exclusivo del host en un clúster
más pequeño. Ambos comprueban la causa `DisruptionBudget` en una sola
solicitud de desalojo. La prueba puede pasar aunque se reemplacen Pods
fallidos o se use un denominador incorrecto. Un control de cuota aparte
aísla el denominador. La evidencia no establece la causa de todos los
fallos históricos de 112.

| Investigación | Evidencia y corrección | Impacto y riesgo de regresión |
| --- | --- | --- |
| B12 · 112, presupuesto pendiente | Una solicitud anterior a la primera actualización de estado devolvía HTTP 429 sin causa. `838408e5` incluye nombre del presupuesto, causa y [espera sugerida de diez segundos](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/registry/core/pod/storage/eviction.go#L413-L432) si falta la generación observada o está obsoleta. | Publicar para que los clientes de drenaje distingan la denegación por presupuesto del límite de solicitudes. Riesgo bajo. Pueden esperar más antes de reintentar. |
| B12 · control de desalojos simultáneos | Al reconciliar entre la reserva y la eliminación se podía usar dos veces la única plaza libre. `ad7a70ce` excluye del cómputo de Pods sanos los que tengan reserva y programa una comprobación al primer vencimiento. | Publicar para prevenir interrupciones excesivas. Riesgo moderado. Una eliminación fallida puede retener capacidad dos minutos. La desaparición, eliminación o salida del selector libera la reserva. |
| B12 · presupuestos relativos | Con dos réplicas sanas de cuatro solicitadas y un mínimo del 50 % se permitía un desalojo por error. Las réplicas adicionales de un Deployment en actualización también inflaban el objetivo. `134b05c0` usa una vez cada [escala de controlador](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/disruption/disruption.go#L815-L972) verificada para mínimos porcentuales y ambos tipos de máximo de réplicas no disponibles. Los cambios de escala y propiedad provocan reconciliación. | Publicar para proteger la disponibilidad durante el drenaje. Riesgo moderado. La falta de réplicas o una referencia obsoleta pueden bloquear el desalojo y las réplicas adicionales sanas pueden permitir más. Cubre ReplicationController, ReplicaSet, Deployment y StatefulSet. Los Pods independientes y los demás controladores mantienen el recuento de Pods activos. Los mínimos enteros se conservan. |
| B12 · 109, 112 y 1097 | El planificador asignaba Pods con puertos en conflicto. La admisión del nodo los rechazaba y el ReplicaSet creaba sustitutos. `50e1cbd7` comprueba los [puertos explícitos del host](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/scheduler/util/utils.go#L240-L273) de los contenedores de aplicación y de inicio reiniciables. Las nominaciones y los Pods en terminación reservan puertos. La expropiación preserva los Pods ajenos al conflicto. | Publicar para evitar el agotamiento de recursos. Riesgo moderado. La carga en conflicto espera un puerto libre. Los protocolos distintos y las IP específicas diferentes pueden compartir número de puerto. La asignación directa conserva la [admisión en el nodo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/statefulset.go#L875-L927). |
| B13 · 145, orfandad | Al retirar la referencia al controlador no se encolaba trabajo para un conjunto inactivo. `450f2714` busca el padre de un ordinal canónico en el mismo espacio de nombres. | Publicar para asegurar la [readopción](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/statefulset.go#L190-L269) oportuna. Riesgo bajo. Siguen vigentes los controles de selector, propiedad y solicitudes de volumen. |
| B13 · 145, liberación | Al retirar las etiquetas desaparecía también el hash de revisión. La reconciliación eliminaba un Pod sano durante la actualización. `d8bf0553` retira solo la referencia de control antes de evaluar actualizaciones. Las pruebas conservan el Pod, el volumen solicitado y el otro propietario. | Publicar para evitar un reinicio accidental. Riesgo moderado. El Pod liberado ocupa el ordinal sin contar para la disponibilidad hasta que se restaure el etiquetado o se elimine. |

### Verificación local

En macOS arm64 con Rust 1.100.1 fallaron diez nuevas pruebas de regresión
antes de sus correcciones. Pasaron las repeticiones específicas de 2, 7
y 12 comprobaciones de presupuestos y desalojos, 25 y 26 de StatefulSet
y colas y 129 de planificación, agente y mantenimiento. Algunas se
repiten entre grupos. En `50e1cbd7`, `dev/cargo test` aprobó las 1808
pruebas activas con cinco omisiones preexistentes.

Clippy señaló una nueva aserción de prueba. El cambio exclusivo de pruebas
`b7cd647b` usa `expect_err` y volvieron a pasar las 1808 pruebas
activas. Con Rust 1.99.0 y las advertencias como errores quedan 282
diagnósticos. Todos coinciden por archivo y mensaje con el punto anterior.
Desapareció una clausura redundante.

Pasaron 38 pruebas de compatibilidad en Python sobre el archivo de la
revisión y 42 en el árbol de trabajo. El plan asigna cada uno de los
2744 ID una sola vez. Con el binario de Darwin fijado, las selecciones
sin clúster y los informes JUnit de simulación coincidieron en 61 entradas
de 12 grupos con repeticiones y cuatro controles de conformidad.
Cubren B06, B12–B16, las baterías de disponibilidad y planificación y
varios subconjuntos. El ejecutor de la revisión produjo los mismos filtros
que el árbol de trabajo para los 12 grupos. Registros privados en `target/spec13a/round3/`.

### Fedora amd64 · Kubernetes v1.37.3

Las siguientes ejecuciones usaron los clientes fijados antes, la semilla
137003 y un proceso de Ginkgo. Cada fila indica los códigos de salida
del ejecutor y del verificador de selección exacta. Las repeticiones y
los controles independientes no añaden ID.

#### Referencia integrada adicional · `39f851cb`

Un entorno pequeño nuevo de tres nodos usó las mismas huellas del
binario y del shim que el punto anterior. B06 siguió pendiente. El host
tenía otro invitado, carga de un minuto de 4,47, 25,81 CPU libres de 28
y presión de CPU del 0,84 % en diez segundos. No se ejecutaron 343 ni 344.

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B12 · 1 | 112 | HTTP 429. De 255 Pods creados fallaron 247. Dos llegaron a Ready. Máximo del muestreo de GET del espacio de nombres de 3937 ms. | 0 / 0 |
| B12 · 2 | 112 | HTTP 429. De 241 creados fallaron 233. Tres llegaron a Ready. GET máximo de 2821 ms. Un fallo indicó `NodePorts`. | 0 / 0 |
| B12 · 3 | 112 | HTTP 429. De 199 creados fallaron 191. Tres llegaron a Ready. GET máximo de 3094 ms. El conflicto era con el puerto TCP 5555. | 0 / 0 |
| B13 | 145 | La primera readopción agotó el plazo de 600 segundos. El conjunto recuperó el Pod solo al reducirse a cero durante la limpieza. | 1 / 1 |

Los tres presupuestos indicaban diez esperados, nueve requeridos y
cero interrupciones permitidas. Antes de cada intento había entre 25,31
y 25,82 CPU libres. En otro ReplicaSet con cuatro réplicas solicitadas y
dos listas por la cuota, el presupuesto indicaba dos esperadas. Para un
mínimo del 50 % exigía una sana y permitía el desalojo simulado (201).
Los mínimos del 75 %, del 100 % y de dos en valor absoluto dieron 429.
Sin presupuesto se obtuvo 201. Ambos UID de Pod permanecieron estables.

En 145, diecinueve capturas mostraron el mismo conjunto, el huérfano
listo y la solicitud vinculada de 10 GiB. Ambas etiquetas coincidían.
La prueba no llegó a retirar las etiquetas. El p95 de 677 GET
independientes del espacio de nombres fue de 1,672 ms. No se observó
falta de memoria en el kernel de los invitados. La limpieza salió con
código cero y liberó los tres invitados y los 11 puertos. Archivos
privados `REPORT.md`, `evidence/results.json` y `CONTENTS.sha256` en
`/var/tmp/lk13a-pdb39.lyvWEErp/`. SHA-256 del manifiesto
`40f4ad7df8c1c47954dd0933fe4ea2dbd52ce5b3f1755aaf68406058437d9ef9`.

El acumulado de `39f851cb` es de 20 éxitos distintos y cinco fallos
entre 25 ID. Los tres éxitos de 112 cuentan una vez. Siguen abiertos
los cuatro fallos de Services.

#### Referencia B12 y B13

Un nuevo clúster kubeadm coincidió con el perfil anterior de referencia
con Calico VXLAN y la revisión fijada de Kubernetes. Cada invitado Ubuntu
tenía dos vCPU, 4096 MiB y un disco de 32 GiB. Cada ejecución usó un
ejecutor y un espacio de nombres nuevos. Los tamaños de los invitados y
las sondas HTTP difieren de las ejecuciones integradas.

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B12 · 1 | 112 | HTTP 429 en 3,710 ms en el servidor. | 0 / 0 |
| B12 · 2 | 112 | HTTP 429 en 3,583 ms. | 0 / 0 |
| B12 · 3 | 112 | HTTP 429 en 3,839 ms. | 0 / 0 |
| B13 | 145 | El mismo UID de Pod se conservó durante la readopción, liberación y nueva readopción con una solicitud vinculada dinámicamente por local-path. | 0 / 0 |
| B12 máximo entero | 109 | HTTP 429 en 3,988 ms con una réplica no disponible permitida. | 0 / 0 |
| Planificación | 1097 | Tres Pods compartieron el puerto 54321 en un nodo con dirección o protocolo distintos. | 0 / 0 |

Los cuatro intentos de desalojo colocaron una réplica lista por nodo.
Siete quedaron en Pending a la espera de un puerto libre. Cada presupuesto
indicaba diez esperadas, tres sanas, nueve requeridas y cero interrupciones
permitidas. En 112 las 80 comprobaciones de disponibilidad dieron 200 en
14,79 ms o menos. El host tuvo una media del 84–85 % de CPU libre.

El control de cuota conservó los mismos dos Pods listos de cuatro
solicitados. Los mínimos del 50 % y del 75 % usaron cuatro esperados,
requirieron dos y tres respectivamente y devolvieron 429. El mínimo
absoluto de uno usó dos esperados y permitió un desalojo simulado (201).
La limpieza salió con cero y eliminó invitados, credenciales y escuchas.
Archivos privados `findings.md`, `outcomes.json`, `redacted.json` y
`SHA256SUMS` en `/var/tmp/lk-stock-b12-b13.MnLYhSpG/evidence/`.
SHA-256 del manifiesto
`b6a0a1888eed98aa49a539fd74e5aa7d34d413fb8527bba75557d7a549d9bf78`.

#### Compilación integrada conjunta · `50e1cbd7`

Se compiló el árbol `5ea0773ad7350236b2f12472d16acc678d38e250`.
Coincidieron los 3931 archivos y sus modos. El cambio posterior de
pruebas no afecta al código de publicación. Ambos clústeres pequeños
usaron los valores integrados predeterminados, crun y tres invitados
Ubuntu con una vCPU, 512 MiB y discos independientes de 8 GiB para el
sistema y los datos por invitado.

```text
litek8s   59179abacea2c7891bab3a4b3a476b452858ff68d2c1b6934d5aba9d8e882ac8
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| Planificación recurrente | 131, 135, 137, 1089, 1090, 1093–1098 | Pasaron los 11 casos, incluidos Jobs, distribución uniforme, condiciones de planificación, afinidad, taints, puertos del host y ubicación de volúmenes. | 0 / 0 |

En este entorno independiente, 1097 colocó tres Pods en lk1 con dos
direcciones TCP específicas y UDP en una de esas direcciones, todos
en el puerto 54321. Estuvieron listos a la vez sin reinicios. Esto solo
verifica la ubicación. Los dos avisos `FailedScheduling` eran los
previstos para 1093 y 1096. Desaparecieron los 32 UID de Pod y los
11 espacios de nombres. La limpieza salió con cero y liberó invitados y
puertos. Archivos privados `REPORT.md`, `evidence/per-id.json`,
`evidence/hostports.json` y `CONTENTS.sha256` en
`/var/tmp/lk13a-sched50.0a5CgewD/`. SHA-256 del manifiesto
`e79c1c1bc7faa14ca20467a8fd95e36b7cdb6245f1d5d76a5b2118c5dc3bec8b`.

En el otro clúster se ejecutó 112 en tres espacios de nombres distintos.
Cada observación registró exactamente diez Pods, tres listos, siete en
espera del puerto TCP 5555 y cero en Failed. El presupuesto del 90 %
exigía nueve réplicas sanas y no permitía interrupciones. Los 377 GET
del presupuesto devolvieron 200 con un p95 conjunto de 1,762 ms. La
referencia anterior muestreaba GET del espacio de nombres, por lo que
los tiempos no demuestran una mejora de velocidad.

El control de cuota independiente coincidió con Kubernetes. Con cuatro
réplicas solicitadas y dos listas, cada Pod recibió 429 con mínimos del
50 % o del 75 % y 201 con el mínimo absoluto de uno. Las seis simulaciones
conservaron los UID de Pod y el estado del presupuesto. En 145 el
huérfano coincidente recuperó su controlador. Al quitar las etiquetas
desapareció la referencia de control. Al restaurarlas se produjo la
segunda readopción. El Pod y la solicitud vinculada conservaron sus UID
originales.

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B12 · 1 | 112 | Desalojo denegado con la causa del presupuesto. | 0 / 0 |
| B12 · 2 | 112 | Misma denegación, sin sustituciones. | 0 / 0 |
| B12 · 3 | 112 | Misma denegación, sin sustituciones. | 0 / 0 |
| B13 | 145 | Pasaron las dos readopciones y la liberación. | 0 / 0 |
| Planificación | 1097 | Las distintas combinaciones de IP del host y protocolo compartieron el puerto 54321. | 0 / 0 |
| Disponibilidad | 106–111, 113–119 | Pasaron los otros 13 casos de interrupción, incluidos 109 con máximo entero y los controles de la política de Pods no sanos. | 0 / 0 |
| Disponibilidad | 102, 103, 105, 144, 149 | Pasaron la limpieza, el progreso y la propiedad de Deployment y la disponibilidad y actualizaciones por particiones de StatefulSet. | 0 / 0 |
| B14 | 0, 3, 5, 7 | El reflector se sincronizó por error con una caché vacía. Fallaron ambas comparaciones de listas. El informer de metadatos falló 301 comparaciones en 30,13 segundos. | 1 / 1 |

Pasaron los cuatro controles de conformidad independientes. Cubrieron
el bloqueo del desalojo hasta cambiar el presupuesto, la recreación
tras un fallo de admisión del nodo, IP y protocolos distintos y el
conflicto con la dirección comodín. No comenzó ningún caso B06. El host
tenía el 94,56 % de CPU libre frente al requisito del 95 %. La presión
de CPU y E/S fue de 1,63 y 0,16 de media en diez segundos. El control
de capacidad devolvió 2 sin otras máquinas virtuales ni compilaciones.

El primer intento de B14 registró 20 creaciones de Secret, cinco GET,
tres LIST y dos WATCH con éxito. Los contadores no identifican los
parámetros individuales ni demuestran el uso de una vía alternativa.
La preparación usó `./env` tras una búsqueda incorrecta y repitió una
comprobación de salida tras el código 141. Ambas correcciones precedieron
a las pruebas en vivo. La limpieza salió con cero. Se liberaron los 11
puertos y no hubo procesos eliminados por falta de memoria en los
invitados. Archivos privados `REPORT.md`, `evidence/final/lanes.csv`,
`evidence/final/B14-request-evidence.txt` y `CONTENTS.sha256` en
`/var/tmp/lk13a-50e1cbd7.NL59Sius/`. SHA-256 del manifiesto
`789502c4b00b56acf4e7834e13c1c0e3c41c87b7f0543608e79e0e164cdd53ec`.

Un clúster pequeño nuevo reprodujo B14 con los mismos binarios. Los 60
elementos sintéticos de las listas coincidían con sus GET individuales
en JSON, incluidas las marcas de tiempo y los campos de tipo. Las 16
sondas de observación terminaron en 6,272 ms o menos. El servidor usó
JSON incluso al solicitar protobuf. La observación en formato Table
devolvió cinco tablas con encabezados repetidos y un marcador Secret.

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| Repetición de listas e informer de B14 | 3, 5, 7 | Fallaron ambas comparaciones. El informer se sincronizó pero fallaron las 301 comparaciones. | 1 / 1 |
| Repetición del reflector de B14 | 0 | Tras rechazar cinco tablas, el reflector indicó sincronización por error. | 1 / 1 |

La limpieza retiró los invitados, las credenciales y las escuchas.
Archivos privados `REPORT.md`, `evidence/differences.json` y `CONTENTS.sha256`
en `/var/tmp/lk13a-watch50.5zf8JN3A/`. SHA-256 del manifiesto
`9316a4d144ab1fabe42be2105125d07cce8e0aceb379ce562b21c5690c88ad55`.

### Tercer punto de control

En `50e1cbd7` **pasaron 31 de 35 ID distintos**. Pasaron los 19 casos
de disponibilidad, los 11 de planificación y el 145. Los éxitos repetidos
de 112 y 1097 cuentan una vez cada uno. Quedaron abiertos 2713 ID con
cuatro fallos de B14 y 2709 sin intento en vivo en esta compilación.

## 2026-12-28 · WatchList y clientes tipados

#### Referencia B14

Se usaron el mismo perfil de referencia y la semilla fijados en un nuevo
clúster kubeadm de tres invitados con dos vCPU y 4096 MiB cada uno.

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B14 | 0, 3, 5, 7 | El reflector rechazó las tablas sin indicar sincronización. Pasaron ambas comparaciones de listas y el informer de metadatos. | 0 / 0 |

En JSON, los elementos de la lista de Secret omitían los campos de tipo.
Los de metadatos parciales los conservaban. Ambos flujos iniciales
devolvieron cinco altas seguidas de un marcador. Solo la primera tabla
tenía definiciones de columnas. La anotación del marcador estaba dentro
del objeto de la fila. La limpieza salió con cero y retiró todos los
recursos propios. Archivos privados `findings.md`, `summary.json`,
`redacted.json` y `SHA256SUMS` en
`/var/tmp/lk-stock-b14.Eft1Ea9q/evidence/`. SHA-256 del manifiesto
`79dd15535d426a0f042e7c399ede07ccc5f97fb0aa1cf2a3e37e415661b4a566`.

### Hallazgos y decisiones de publicación

Una prueba independiente con client-go v0.37.3 y los mismos datos,
nombres y versiones de recurso reprodujo ambas [comparaciones de listas](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apimachinery/watchlist.go#L140-L205).
El decodificador borra el tipo del objeto de nivel superior. Los elementos
anidados conservaban sus campos de tipo y la lista decodificada difería de
una serie de GET. Al retirar solo esos campos de las entradas de la lista
se recuperó la igualdad en los dos clientes tipados. El [cliente de metadatos](https://github.com/kubernetes/client-go/blob/v0.37.3/metadata/metadata.go#L220-L265)
solicita primero protobuf. Sus elementos tipados omiten los campos de tipo.

| Investigación | Evidencia y corrección | Impacto y riesgo de regresión |
| --- | --- | --- |
| B14 · 0 | El reflector podía rechazar todas las tablas, aceptar un marcador Secret sin transformar e indicar que una caché vacía estaba sincronizada. `3205acbc` devuelve el marcador en la [tabla negociada](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apimachinery/watchlist.go#L490-L503), con la anotación y revisión en la fila. | Publicar para evitar decisiones basadas en una instantánea vacía falsa. Riesgo bajo. Los clientes de Table deben leer la fila. Los errores conservan Status. |
| Control de Table · 2 | Cada fila repetía el esquema. `52ea94cb` envía los encabezados una vez por flujo y null en eventos posteriores. Dos observaciones independientes verifican el reinicio. | Publicar por compatibilidad y para reducir el tráfico. Riesgo bajo. Los consumidores deben conservar el primer encabezado. |
| B14 · 3 | `296fee1f` omite los campos de tipo de los elementos de listas integradas al servir en JSON una solicitud que prioriza protobuf. Las pruebas conservan las claves anidadas, la envoltura de la lista y el tipo de los objetos individuales. | Publicar para las comparaciones de caché de los controladores. Riesgo moderado. Algunos clientes podrían depender de los tipos explícitos. Los campos de tipo no contiguos aumentan el coste de serialización. |
| B14 · 5, 7 | `c5f33aed` aplica la proyección tipada a PartialObjectMetadataList. Una prueba compara los elementos con los metadatos del flujo y comprueba la ausencia del contenido de Secret. | Publicar para los informers de metadatos. Riesgo bajo. Las solicitudes de metadatos que priorizan JSON conservan los tipos explícitos. |

En `c5f33aed` el servidor seguía enviando JSON. Solo se usaba la proyección
tipada cuando protobuf aparecía primero sin ponderación. Los clientes
que priorizaban JSON seguían recibiendo tipos explícitos en los elementos
de las listas integradas normales. Kubernetes omitía esos campos. Los
objetos personalizados completos y los eventos decodificados por separado
conservaban los tipos.

En macOS arm64 las cuatro pruebas nuevas fallaron antes de sus respectivas
correcciones. Pasaron 29, 30, 31 y 43 comprobaciones en las ejecuciones
específicas sucesivas. En `c5f33aed` pasaron las 1812 pruebas activas de
Rust con cinco omisiones preexistentes. Clippy siguió indicando los
mismos 282 diagnósticos. Otras ocho selecciones sin clúster coincidieron
en ambos ejecutores, el binario fijado y los informes JUnit de simulación,
con 47 entradas incluidas las repeticiones.

Un control local con client-go v0.37.3 usó un servidor de la API desechable
de este árbol en la interfaz de bucle local. Los cinco Secret creados
coincidían con la lista tipada. Cinco GET de metadatos coincidían con la
lista de metadatos. El informer inició una sola observación y no recurrió
a otra lista. La caché coincidió antes y después de una actualización
que cambió la versión del recurso. Este control ejercita la respuesta
alternativa en JSON por separado de la batería de Linux.
El kubectl de Darwin fijado imprimió un encabezado y las cinco filas al
observar una lista de ConfigMap seguida de cuatro altas en vivo.

### Fedora amd64 · Kubernetes v1.37.3

#### Integrada · `c5f33aed`

El árbol candidato fue `b621dcfe9c441f99960b17af65e0bc60481d992e`.
Los tres invitados coincidían con la nueva compilación con Rust 1.100.1,
musl y PGO. Se conservaron la configuración integrada pequeña, clientes,
semilla y número de procesos.

```text
litek8s   4555fec62f82d6aeec8f7b637c962db07b84d2ad7399c2e55253f9465ff1bc42
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B14 | 0, 3, 5, 7 | Pasaron 0, 5 y 7, incluida la actualización en vivo. El caso 3 seguía fallando en `watchlist.go:153`. | 1 / 1 |
| Controles de flujo | 1, 2, 4, 6 | Pasaron el rechazo del reflector estándar, el flujo Table, la lista dinámica y el informer tipado. | 0 / 0 |
| Negociación de formato | 82–85 | Pasaron las cuatro combinaciones de observación y errores. | 0 / 0 |
| B12 | 112 | Diez Pods distintos, tres listos, ninguno en Failed y un 429. | 0 / 0 |
| B13 | 145 | Ambos UID permanecieron estables durante la liberación y las dos adopciones. | 0 / 0 |

El caso 0 observó diez segundos sin sincronización falsa. Los controles
independientes pasaron 247 aserciones, incluidas la reinicialización de
encabezados y la ubicación de la anotación del marcador. B06 devolvió
2 con otros cinco invitados, 25,06 CPU libres y presión excesiva. No se
ejecutó ninguno de los dos casos.

Tras las pruebas de Kubernetes terminaron el concentrador LAN y la réplica
de imágenes del host. La sonda adicional se detuvo al comprobar la propiedad.
Los auxiliares se reiniciaron en los mismos puertos libres y se volvieron a
verificar las identidades antes de la sonda. La limpieza salió con cero y
liberó los 11 puertos. No se registraron procesos eliminados por falta de
memoria en los invitados. Archivos privados `REPORT.md`, `evidence/final/outcomes.csv`,
`attempts/ID3-diagnostic-01/comparison.json` y `CONTENTS.sha256` en
`/var/tmp/lk13a-c5f33aed.EC5ykW0X/`. SHA-256 del manifiesto
`470d19c9ef802f64c2700f36f304bd93bce69f13b6939f2ae02bed1568e78845`.

Un segundo clúster nuevo usó las mismas huellas y valores integrados.

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| Planificación | 131, 135, 137, 1089, 1090, 1093–1098 | Pasaron los 11. Tres Pods con puerto compartido estuvieron listos a la vez en lk1 durante 1,896 segundos. | 0 / 0 |
| B12, repetición 1 | 112 | Diez Pods, tres listos, siete en Pending, sin fallos ni sustituciones, un 429. | 0 / 0 |
| B12, repetición 2 | 112 | Misma colocación y denegación. En ambas ejecuciones el presupuesto indicaba diez esperados, nueve deseados, tres sanos y cero interrupciones permitidas. | 0 / 0 |
| Disponibilidad restante | 102, 103, 105–111, 113–119, 144, 149 | Pasaron los 18. | 0 / 0 |

B06 volvió a dar 2 por otros invitados, compilaciones, pruebas y presión.
La limpieza salió con cero y liberó los invitados y 11 puertos. Archivos
privados `REPORT.md`, `evidence/112-details.json` y `CONTENTS.sha256` en
`/var/tmp/lk13a-schpdb-c5.s1z0gMpv/`. SHA-256 del manifiesto
`4acf1117f9002f86df47878691b976e6fa0f4828f0f2130bd6bfff9bfb5f7a1a`.

Entre los dos clústeres de `c5f33aed` pasaron 42 de 43 casos distintos.
El grupo B14 fallido conservó su resultado distinto de cero. Solo 39 ID
distintos tenían un grupo completo y verificación satisfactorios.

### Seguimiento del cliente JSON

El [entorno de pruebas](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/framework.go#L649-L654)
selecciona JSON explícitamente para el cliente del caso 3. El primer
control local usó la preferencia predeterminada por protobuf. Un segundo
control con la configuración del entorno reprodujo el fallo al comparar
CREATE y LIST tipados. En Fedora coincidieron el orden, los UID y los datos
de los cinco objetos. Solo diferían los campos adicionales `kind` y
`apiVersion` tras la decodificación.

**Publicar `a14df2be`** para los controladores JSON que comparan elementos
de la API principal v1. Las listas normales de esa API llevan el tipo en
la envoltura con ambas preferencias. Riesgo moderado. Los consumidores
directos de la API deben deducir el tipo de la colección. Se conservan los
metadatos parciales JSON, los objetos personalizados, las respuestas JSON
de APIs con grupo incluido DRA, los campos anidados, las lecturas de
objetos individuales y las observaciones. Hay que examinar el nivel
superior si otros campos separan los campos de tipo.

Con esta corrección pasaron las 98 pruebas específicas. Ambas
configuraciones de client-go coincidieron en los cinco Secret, los
metadatos y la actualización posterior. El kubectl fijado mostró los
cinco ConfigMap bajo un encabezado y los exportó con tipo, versión y datos.

Otro control local paginó siete de once ConfigMap y siete de once
PersistentVolumeClaim seleccionados por etiqueta. Tanto para los objetos
almacenados como para los proyectados se obtuvieron cuatro páginas de
dos, dos, dos y un elemento con ambas preferencias. Cada colección mantuvo
una sola versión de recurso. Los UID y el contenido coincidieron con GET
tras retirar los campos de tipo del nivel superior. Se conservaron las
claves anidadas `kind` y `apiVersion` de los datos del usuario.

En la primera ejecución completa de Rust de esta revisión pasaron 1700
pruebas de biblioteca pero la de reinicio del socket privado de Docker
indicó que el socket temporal seguía en uso. Pasó por separado y pasaron
las 1812 pruebas activas en la repetición completa con cinco omisiones
preexistentes. El primer fallo del socket sigue sin explicación.
Clippy indicó los mismos 282 diagnósticos.

#### Integrada · `a14df2be`

El árbol conjunto fue `c746a636f68d6b1dc28f235d94015b27d872314c`.
Coincidieron los 3931 archivos versionados y sus modos. Se usó el mismo
proceso de compilación con Rust 1.100.1, musl y PGO. Cada clúster nuevo
usó tres invitados Ubuntu con KVM, valores integrados predeterminados y
crun, una vCPU, 512 MiB y dos discos de 8 GiB por invitado. Se mantuvieron
los clientes, la semilla 137003 y un solo proceso de pruebas.

```text
litek8s   2cb4398ebd57e661291bb43e433d4ad660116f64ea7d771c29131e9e33d1cd24
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B14 | 0, 3, 5, 7 | El reflector rechazó el flujo Table sin indicar una sincronización falsa. Pasaron las dos comparaciones de listas y el informer de metadatos. | 0 / 0 |
| Controles de flujo | 1, 2, 4, 6 | Pasaron los cuatro controles, incluidos el cliente dinámico y el informer tipado. | 0 / 0 |
| Negociación de formato | 82–85 | Pasaron las cuatro combinaciones de observación y errores. | 0 / 0 |
| B12 | 112 | Se denegó el desalojo con la causa del presupuesto. | 0 / 0 |
| B13 | 145 | El Pod permaneció en Running durante las dos adopciones y la liberación. El Pod y la solicitud vinculada mantuvieron sus UID. | 0 / 0 |
| B14 · repetición aislada | 3 | El cliente JSON volvió a obtener los mismos cinco Secret. | 0 / 0 |

En la ejecución aislada de 3 el servidor registró cinco altas de Secret,
un LIST y ningún GET ni observación de Secret. En ambos intentos pasaron
las comprobaciones de consultas e igualdad. Pasaron los 247 controles
adicionales sobre 46 solicitudes. Los 37 eventos incluyeron dos marcadores
Table con la anotación de fin en la fila. Cada flujo Table envió un solo
encabezado. Los metadatos parciales en JSON conservaron los tipos
explícitos. Las cuatro preferencias de solicitud conservaron las claves
anidadas en los datos de Secret. El caso 112 generó diez Pods distintos,
tres listos y ninguno en Failed, con una respuesta HTTP 429.

La réplica de imágenes respondió en la segunda comprobación de disponibilidad.
B06 devolvió 2 con otros cinco invitados, el 94,72 % de CPU libre y presión
elevada. No hubo procesos eliminados por falta de memoria ni reinicios del
servicio en los invitados. La limpieza salió con cero y liberó los invitados,
las credenciales y 11 puertos. Archivos privados `REPORT.md`,
`evidence/final/outcomes.csv`, `evidence/final/query-assertions.csv`,
`evidence/final/watch-events.csv` y `CONTENTS.sha256` en
`/var/tmp/lk13a-a14df2be.w7am46Da/`. SHA-256 del manifiesto
`cc6fad09d8be249c6f8ed8b27083742a026dba75d8bc425b6567bd8d50be651b`.

El segundo clúster usó los mismos binarios del servidor y del shim.

| Grupo | ID | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| Planificación | 131, 135, 137, 1089, 1090, 1093–1098 | Pasaron los 11. En 1097 los tres Pods que compartían puerto estuvieron listos a la vez en lk1 durante 1,849 segundos. | 0 / 0 |
| B12, repetición 1 | 112 | Diez Pods distintos, tres listos, siete en Pending, ninguno en Failed, sin sustituciones y un desalojo denegado con 429. | 0 / 0 |
| B12, repetición 2 | 112 | Mismas cifras y denegación. En ambas ejecuciones el presupuesto indicó diez esperados, nueve requeridos, tres sanos y cero interrupciones permitidas. | 0 / 0 |
| Disponibilidad restante | 102, 103, 105–111, 113–119, 144, 149 | Pasaron los 18. | 0 / 0 |

La última comprobación de capacidad de B06 devolvió 2 por otro invitado,
CPU libre insuficiente y presión elevada de CPU y E/S. No se ejecutaron
343 ni 344. Los 574 UID observados tuvieron sus correspondientes eventos
de eliminación. La limpieza salió con cero y liberó los invitados, discos,
credenciales y 11 puertos. Archivos privados `REPORT.md`,
`evidence/112-details.json`, `evidence/B06-final/capacity/gate.json` y
`CONTENTS.sha256` en `/var/tmp/lk13a-schpdb-a14.ep7EmqiG/`. SHA-256 del
manifiesto `b0695544c2779dc9f9ca286df8dbf33c8a25726bc9d45ca48d1ba59c9b3b9cf7`.

### Cuarto punto de control

En `a14df2be` **pasaron 43 ID distintos en 46 ejecuciones** en dos
clústeres con configuración integrada. Fueron los 19 casos de disponibilidad,
11 de planificación, 145, 0–7 y 82–85. Se ejecutó 112 tres veces y
3 dos veces. No hubo casos seleccionados fallidos u omitidos, repeticiones
imprevistas ni exclusiones aceptadas. **Quedan abiertos 2701 ID** sin
resultado en vivo en esta compilación. Las ejecuciones anteriores, las
comparaciones con Kubernetes y los controles adicionales no suman éxitos.
Los cuatro controles de conformidad se ejecutaron en `50e1cbd7`. Sigue
pendiente la ejecución completa de los 462 casos de conformidad.

## 2026-12-28 · Volúmenes CSI vinculados y solicitudes de dispositivos

### Decisiones sobre asignación, cuota y estado

| Grupo | Reproducción y cambio | Evaluación para la publicación |
| --- | --- | --- |
| B15 · 1120, 1121 | El planificador rechazaba cada nodo sin el controlador de un PV vinculado. En `1f29e5da` solo un CSIDriver con `preventPodSchedulingIfMissing: true` exige el registro. Las pruebas cubren la omisión, los valores false y true, el despliegue parcial, la afinidad del volumen y la conexión. | Incluir para cargas que se asignan antes del inicio del complemento. Riesgo moderado. Un Pod puede reservar capacidad mientras espera el montaje. Dar preferencia a nodos aptos con registro. Mantener el aprovisionamiento diferido y las comprobaciones de conexión y montaje. |
| B15 · 1122 | Un controlador ausente y un conflicto de topología daban el mismo mensaje genérico. `267dd8a4` identifica el controlador que falta en el evento y la condición. Registrar el correcto desbloquea el Pod y crea una conexión. | Incluir para diagnosticar Pods bloqueados. Riesgo bajo para clientes que analizan el texto de eventos. Este cambio conserva los criterios de selección. |
| B16 · 59 | Una solicitud consumía cero dispositivos. Otra podía superar la cuota de la clase. `344320c1` contabiliza las solicitudes hasta su eliminación, con el máximo por clase de las alternativas y 32 para `All`. | Incluir para aplicar las cuotas antes de asignar dispositivos. Riesgo moderado. Las solicitudes existentes pueden consumir cuota incluso de clases que una alternativa nunca use. |
| B16 · 59 control de mutación | Una política de admisión elevaba de uno a dos los dispositivos tras comprobar un límite de uno. `ccf1cbff` comprueba la solicitud definitiva. El aumento devuelve 403 sin escribir. La reducción se acepta. | Incluir para impedir excesos y rechazos indebidos. Riesgo bajo. Los mutadores ven una creación que al principio excede el límite. Actualizar el estado no añade consumo. |
| B16 · 965, 966 y control 982 | Un conjunto de red completo no ofrecía dispositivos porque el planificador exigía un nombre de nodo fijo. `9cc60272` calcula la intersección de los requisitos de los ResourceSlice elegidos por solicitud. Las pruebas cubren exclusiones no válidas, exclusividad, reutilización y vinculación a un nodo fijo. | Incluir para desbloquear consumidores aptos. Riesgo moderado por la mayor reutilización y el coste de evaluar selectores. Conservar el selector de red para la autorización. Este perfil de planificación sigue sin admitir topología para todos los nodos o por dispositivo. |
| B16 · 967, 965, 966 | Un cliente tipado omitía listas vacías y el servidor interpretaba que la asignación había cambiado. `370c4bba` acepta la omisión de `devices.config` y `config[].requests` vacíos en la asignación y conserva el valor almacenado. | Incluir para que los controladores autorizados comuniquen el estado. Riesgo bajo. Las pruebas siguen rechazando cambios en los datos opacos y las solicitudes con nombre y verifican permisos y reservas. |

Las [pruebas de CSI](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_limit_scaling.go#L45-L145) ejercitan la [opción del planificador](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/scheduler/framework/plugins/nodevolumelimits/csi.go#L365-L390).
La [prueba de cuota](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apimachinery/resource_quota.go#L509-L551) usa el [evaluador de solicitudes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/quota/v1/evaluator/core/resource_claims.go#L225-L294).
Comparar el [generador de ResourceSlice](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/utils/builder.go#L745-L782) y los controles de
permisos de [red](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L3844-L4068) y [nodo local](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L4219-L4293) con el
[perfil DRA admitido](../dra.md).

### Verificación local

Las 11 pruebas de regresión que fallaron durante el desarrollo pasaron
en la compilación conjunta. Con Rust 1.100.1, `dev/cargo build` terminó
correctamente y `dev/cargo test` pasó 1.823 pruebas con cinco omisiones
previas. Con `--features ui-client` pasaron 1.939 con seis omisiones previas.
Clippy 1.99.0 con `--features ui-client --all-targets -- -D warnings`
siguió fallando. Los 282 diagnósticos coincidieron con los anteriores
por archivo, mensaje y frecuencia. Pasaron las pruebas de compatibilidad
de Python del espacio de trabajo (42) y del archivo del commit (38).
Ambas copias generaron filtros idénticos. La selección en modo de lista
y las dos fases JUnit de la versión fijada coincidieron con las 85
apariciones en 22 grupos, incluidos B06, B15, B16, B51, E01, E02,
subconjuntos y baterías recurrentes.

Una API aislada del repositorio con RBAC contabilizó una solicitud y
dos dispositivos, rechazó la solicitud siguiente y volvió a cero tras
la eliminación. El primer intento complementario usó entonces una
versión obsoleta del Node de prueba. Tras obtener el Node actual, la
repetición asignó dos Pods y reservó un dispositivo local y otro de red.
El cliente Go v0.37.3 escribió y leyó ambos estados dos veces sin cambiar
asignaciones ni reservas. Cinco escrituras no autorizadas devolvieron
HTTP 422. Se usó un Node sintético sin preparar dispositivos.

### Comparación con Kubernetes estándar en Fedora

Tres máquinas KVM con Ubuntu 24.04.5 ejecutaron kubeadm v1.37.3
(`f81a9c5f95912fd97b7c8aa4966301aeae84a253`), containerd 2.3.8,
runc 1.5.3 y Calico v3.33.1 VXLAN. Cada una tenía 2 vCPU, 4 GiB de
RAM y un disco de 32 GiB. El tamaño y el entorno de ejecución difieren
de los del perfil integrado. Comparar solo el comportamiento. Los
registros de controladores estaban vacíos. Las ejecuciones siguientes
usaron los clientes fijados en v1.37.3, semilla 137003 y un proceso.

| Grupo | IDs | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B15 | 1120–1122 | Todos los volúmenes de 1 GiB se vincularon antes de crear los Pods. Omitir la opción dio el valor predeterminado false. Ambos casos permisivos se asignaron a lk2. El valor true produjo el evento esperado de controlador ausente en los tres nodos. | 0 / 0 |
| B16 | 59 | El número de objetos y el uso de dispositivos gold pasaron de cero a uno y volvieron a cero. | 0 / 0 |
| B16 | 965–967 | Los dispositivos de red en lk3 rechazaron con 422 las escrituras del nodo y las que solo tenían permiso de estado. El controlador escribió y leyó el estado con dos permisos. El nodo asociado en lk2 hizo lo mismo para su dispositivo local. | 0 / 0 |

Los tres casos de estado alcanzaron la asignación y la reserva. La
preparación informó de la falta de registro del controlador como se
esperaba. La limpieza terminó con código cero y eliminó las máquinas,
el túnel, los discos y las credenciales. Las tres verificaciones en vivo
volvieron a pasar. Los archivos privados `evidence/redacted.json`,
`evidence/outcomes.json` y `evidence/SHA256SUMS` están en
`/var/tmp/lk-stock-b15-b16.3AjlWKmP/`. SHA-256 del manifiesto
`929207a51d5ab085c1a5e3c2beeb415897f17a84b706a35f53f6cff4fa88167a`.

### Comprobación adicional del perfil integrado · `a14df2be`

Dos clústeres nuevos reutilizaron el servidor y el shim verificados del
[cuarto punto de control](#cuarto-punto-de-control). Cada uno usó tres
máquinas KVM Ubuntu con 1 vCPU, 512 MiB de RAM, discos de 8+8 GiB,
crun 1.14.1, local-path como clase predeterminada y sin controladores
externos. B06 devolvió 2 a las 22:23 UTC. Había otra máquina, un 94,81 %
de CPU inactiva y una presión media de CPU de 1,54 en diez segundos.
No comenzó ninguna de las dos actualizaciones.

| Grupo | IDs | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B15 | 1120–1122 | Los tres agotaron los cinco minutos. Los dos primeros Pods siguieron sin asignar. El tercero se bloqueó correctamente pero el evento mencionaba la topología o el registro sin identificar el controlador. | 1 / 1 |
| B16 | 59 | En 305 segundos, 60 lecturas mostraron una solicitud y cero dispositivos gold. | 1 / 1 |
| B16 | 965–967 | 965 y 966 no se pudieron planificar en 82 segundos cada uno y no alcanzaron la comprobación de autorización. 967 reservó el dispositivo en lk1 y recibió 422 por asignación inmutable en el primer PUT de estado. | 1 / 1 |

B15 mantuvo los volúmenes estáticos vinculados en las 448 muestras
activas. No hubo conexiones ni montajes correspondientes. Un Pod
independiente se ejecutó sin PVC. Otros cuatro Pods con un volumen
vinculado reprodujeron el evento genérico sin CSIDriver, con spec
vacío, false y true. La primera consulta al espejo falló y la siguiente
tuvo éxito. Falló la comprobación del inventario posterior. Quedaron
tres StorageClasses no predeterminadas y tres PV liberados. Al eliminar
los seis objetos de prueba por UID y versión del recurso se recuperó el
entorno inicial. Los archivos privados `REPORT.md`, `attempts/B15-01/b15-cases.json`
y `CONTENTS.sha256` están en `/var/tmp/lk13a-b15-a14df2be.YNRnGkqZ/`.
SHA-256 del manifiesto
`d9411d03b2cff6771fb74ac64f74ea780bf6f91488136e248f5a9d1d31017e90`.

La comprobación independiente de B16 aceptó solicitudes por encima
de la cuota. Fijar el nombre del nodo en el ResourceSlice restableció
la asignación. No se capturó el cuerpo original de la petición de 967.
Dos identidades autorizadas recibieron 200 al conservar
`config[0].requests: []` y 422 al omitirlo. El nodo incorrecto recibió
una denegación de permisos diferente. Los archivos privados `REPORT.md`,
`attempts/controls-01/direct.jsonl`, `evidence/B16-*-01-results.json`
y `CONTENTS.sha256` están en `/var/tmp/lk13a-b16-a14.mdAvlwbq/`.
SHA-256 del manifiesto
`3e43a5aad840e9eaf18f378543cf579b66b65f2c1bb3b9dd98c0fb04656c2898`.

Ambas limpiezas terminaron correctamente y cada una liberó 11 puertos.
Con estos intentos, `a14df2be` pasó 43 de 50 casos distintos en 53 ejecuciones.

### Fedora amd64 · `1f29e5da`

La compilación de publicación con Rust 1.100.1, musl y PGO usó el árbol
`b99bd0aac99c22238059e48c9558dfcb5d0d4bab`. Tres clústeres integrados
nuevos usaron los tamaños de máquina, el entorno de ejecución y las
integraciones predeterminadas de la referencia. Otros clústeres usaron las
extensiones CSI y de proxy descritas más adelante. En cada uno se comprobaron el
servidor y el shim de la compilación. El comprobante privado
`/tmp/lk13a-1f29e5da-artifacts.location` tiene SHA-256
`cab2421f42b2f575ee341913b20219f0c2eab88371081343bdffef104f04ff47`.

```text
litek8s   42de383598fbb799efcac61b188f271af681248582f422afd3fca3105b0694de
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Grupo | IDs | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B15 | 1120–1122 | Ambos casos permisivos se asignaron a lk1. El evento requerido identificó el controlador ausente. El tercer Pod siguió sin asignar hasta que se eliminó el CSIDriver que exigía el registro. Todos esperaron la conexión sin registro, conexión ni montaje. | 0 / 0 |
| Planificación | 131, 135, 137, 1089, 1090, 1093–1098 | Pasaron los 11 en un segundo clúster. | 0 / 0 |
| Almacenamiento | 155–158, 2567–2571 | Pasaron los nueve, incluidas la protección del PVC y la denegación a un segundo Pod que usaba una solicitud en proceso de eliminación. | 0 / 0 |

La prueba original de B15 crea una clase y un volumen estático para un
controlador ausente. Tras 180 segundos quedaban tres clases y tres
volúmenes liberados. Las pruebas de planificación dejaron un volumen
Retain. La limpieza eliminó únicamente los siete objetos de prueba tras
comprobar su pertenencia y versión. Almacenamiento no dejó recursos.
Se eliminaron ambos clústeres y las máquinas cliente y se liberaron los
puertos. Los archivos privados `REPORT.md`, `evidence/results.json` y
`CONTENTS.sha256` están en `/var/tmp/lk13a-1f29e5da.tsO7bRQY/`.
SHA-256 del manifiesto
`d82bd92ff3642f7c008650059631f294a9be02c0513a18504c4d2b2ce67de998`.

#### Solicitudes de dispositivos sin complementos

Hubo una interrupción tras la selección sin conexión, antes de ejecutar
casos en vivo. Al reanudar se usaron la misma compilación verificada y
las cuatro selecciones.

| Grupo | IDs | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| B16 | 59 | Los dos contadores de cuota siguieron el ciclo de vida de la solicitud. | 0 / 0 |
| B16 | 965–967 | Pasaron las comprobaciones originales de denegación al nodo y de escritura de estado por el controlador y el nodo local. | 0 / 0 |
| DRA | 968, 975, 978–982 | Pasaron los siete. El [caso de nombres largos](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L3779-L3789) pasó en 4,13 segundos tras admitir selectores, sin cambiar la generación de nombres. | 0 / 0 |
| B51 | 935, 964, 969, 970, 972–974, 976, 977, 988 | Pasaron los diez casos restantes, incluidos permisos por nodo y cuota por número de objetos. | 0 / 0 |

JUnit omite los cuerpos HTTP intermedios y el detalle de la asignación
cuando la prueba pasa. Las comprobaciones complementarias del cliente
tipado cubren esos valores. El clúster no tenía controlador de nodo y
no acredita la preparación de dispositivos. Se eliminaron las cargas,
no hubo terminaciones por falta de memoria ni reinicios de servicios y
la limpieza liberó las máquinas y 11 puertos. Los archivos privados
`REPORT.md`, `evidence/case-results.csv` y `CONTENTS.sha256` están en
`/var/tmp/lk13a-dra-1f29.FSW4m3RS/`. SHA-256 del manifiesto
`30dc598dc71df69eb9c533a011b1cc37d64cd3d17a5017c5acce98f68a0ccbce`.

#### Controladores CSI registrados

La extensión usó tres máquinas KVM Ubuntu 24.04.5 con 2 vCPU, 4 GiB
de RAM, 48+8 GiB, crun 1.14.1 y sin intercambio. El controlador hostpath
1.15.0 predeterminado estaba registrado en lk2. Los siete PV usaron los
controladores hostpath 1.17.1 de las propias pruebas originales.
Local-path no era la opción predeterminada.

| Grupo | IDs | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| Ciclo de vida CSI · E01 | 1309, 1311, 1329, 1330, 1339 | Pasaron los subpaths de directorio y archivo, la verificación de tamaño y contenido, la persistencia y la recreación de dos volúmenes. Los dos Pods de 1330 leyeron los mismos 51 bytes en dos ciclos de publicación y retirada. | 0 / 0 |
| E02 control | 1299 | El segundo Pod recibió FailedMount mientras el primero tenía la solicitud y arrancó tras la eliminación. El proceso envolvente recibió SIGTERM durante la limpieza. | Interrumpido |

En 1299 tanto e2e como la verificación en vivo terminaron con código
cero. El proceso envolvente terminó con 143 sin registrar la salida del
ejecutor, por lo que se conserva como intento interrumpido. Su éxito
anterior sigue siendo útil para priorizar. Ambas verificaciones sin
conexión coincidieron. La limpieza de PVC tardó hasta 86,054 segundos.
Se liberaron los recursos, montajes, máquinas, discos, credenciales y
puertos. Los archivos privados `evidence/redacted.json`,
`evidence/csi-*/run/report/` y `evidence/SHA256SUMS` están en
`/var/tmp/lk-e01-csi.lPmd3kQf/`. SHA-256 del manifiesto
`8ff257a18fb1af65e84d63b92cace1f252f86cf907adfbf2f1c15adbbda1e655`.

#### Recuperación con kube-proxy externo

| Grupo | IDs | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| E31 | 468 | La [prueba original](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L1207-L1238) creó dos Services y reemplazó los tres Pods de kube-proxy. Ambos Services se recuperaron. El tráfico HTTP independiente a la ClusterIP funcionó desde cada nodo antes y después del reemplazo. | 0 / 0 |

La omisión anterior se debía a que hacían falta Pods de kube-proxy que
se pudieran eliminar. Iniciar tres máquinas pequeñas nuevas con crun y
red integrada, con `--service-dataplane=external` en todas desde el inicio.
Comprobar la API, las anotaciones de los nodos y la ausencia de cadenas
integradas de Services. Ejecutar en `kube-system` un DaemonSet con la
etiqueta `k8s-app=kube-proxy`, la
[configuración de reenvío externo](../kubernetes-integrations.md#reenvío-externo-de-tráfico-de-services),
permisos específicos para el proxy, acceso directo a la API, modo
iptables y `10.42.0.0/16`. El manifiesto de la imagen amd64 v1.33.13 fue
`171a0f7b9dc6ee8887456ace20d2bd4a278ea1656c6d029d4d1a750d9af949dd`.
Las seis instancias del proxy sincronizaron los ServiceCIDR. El ejecutor
etiqueta el perfil de aprovisionamiento como integrado. Acreditar este
resultado solo a E-proxy.

El proceso auxiliar de LAN privada se detuvo durante la preparación.
Se reiniciaron ese proceso y el espejo de imágenes antes de comprobar
el tráfico. La única ejecución en vivo duró 36 segundos según el
ejecutor. La limpieza retiró las máquinas, credenciales y procesos
auxiliares y liberó todos los puertos. Los archivos privados
`REPORT.md`, `proxy.yaml`, `evidence/replacement`,
`attempts/test-01/out/report/` y `CONTENTS.sha256` están en
`/var/tmp/lk468.ApORqfZ4/`. SHA-256 del manifiesto
`b02506cadec9408c68d469d0d10142128381b9676b6cbb158db6eec28a0f1ad9`.

### Seguimiento de almacenamiento P0

Ejecutar solo casos fallidos u omitidos y los controles específicos para
evaluar un cambio. Reservar las baterías completas para la ejecución
final. Se usaron las mismas herramientas v1.37.3, la semilla 137003 y
un proceso. Las selecciones individuales de 1211, 1212, 1300 y 468 y
la conjunta de 1211 y 1212 coincidieron en las dos fases JUnit en seco.

| Grupo | Reproducción y cambio | Evaluación para la publicación |
| --- | --- | --- |
| E04 · 1211 | Dos regresiones locales reprodujeron llamadas de limpieza para un volumen sin preparar y un segundo consumidor inexistente. `ef400e19` retira la nueva entrada del registro solo tras un [error definitivo de preparación](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/csi_client.go#L899-L922). | Incluir para evitar llamadas innecesarias al controlador y bloqueos de limpieza. Riesgo moderado si el controlador informa de un fallo mientras sigue trabajando. Una entrada previa, un montaje visible, una inspección fallida o un error incierto conservan la recuperación. |
| E02 · 1300 | Una solicitud ocupada provocaba un retorno anticipado antes de evaluar el [relevo por prioridad](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/readwriteoncepod.go#L134-L188). `c6a54670` comprueba si todos los titulares de menor prioridad pueden desalojarse en el mismo nodo apto. | Incluir para permitir el relevo por prioridad. Riesgo moderado de interrumpir un escritor en ejecución. Exigir registro del controlador, identidades de solicitudes válidas y liberación confirmada. Respetar la igualdad de prioridad, Never y las restricciones de asignación y proteger los Pods ajenos. |

Las 25 pruebas del agente CSI cubrieron el reinicio, la preparación
compartida y una preparación correcta tras tres tiempos de espera agotados.
Las 123 pruebas del planificador y del controlador CSI incluyeron una
nominación fallida antes de la corrección. Dos regresiones adicionales
detectaron desalojos pese a la ausencia del controlador o a un UID de
solicitud obsoleto durante el desarrollo. Las 12 comprobaciones específicas
pasaron juntas en `c6a54670`.

#### Referencia de escritura exclusiva · `1f29e5da`

| Grupo | IDs | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| E02 | 1300 | El Pod de prioridad 1000 con PreemptLowerPriority esperó 300 segundos sin nominación ni desalojo del titular de prioridad 0. Las 15 muestras mostraron el conflicto. | 1 / 1 |

La extensión CSI nueva usó hostpath 1.17.1 en lk3 y el controlador del
entorno en lk2. La limpieza eliminó al titular tras fallar la comprobación.
El primer montaje se retiró 61 ms antes de publicar el segundo. Entonces
arrancó el nuevo Pod. Se retiraron los recursos de prueba, montajes y
máquinas y se liberaron los puertos. Los archivos privados
`evidence/redacted.json`, `evidence/trace.json` y `evidence/SHA256SUMS`
están en `/var/tmp/lk-e02-1300.afzaXrra/`. SHA-256 del manifiesto
`7b088c10f419db36ee2e6fb0c4cc6931eda571116fbeb4823491c75cc8320271`.

#### Referencia de simulación CSI · `1f29e5da`

La primera comprobación de capacidad devolvió 1 al aparecer un
compilador. Una espera dedicada a la capacidad terminó con 143 tras
45 muestras. Ninguna inició la prueba. La comprobación siguiente
pasó. En la única ejecución en vivo, el proxy falló al comprobar
hostPath. Crear el directorio vacío `/var/lib/kubelet/pods` propiedad
de root que faltaba en las tres máquinas pequeñas desechables permitió
el registro. La prueba solo usó el simulador integrado de Kubernetes.

| Grupo | IDs | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| E04 | 1211, 1212 | En 1211 hubo dos respuestas InvalidArgument y luego una llamada inesperada para retirar la preparación. En 1212 hubo tres respuestas DeadlineExceeded y 146 pares correctos de preparación y publicación. El Pod no llegó a Running en 300 segundos. | 1 / 1 |

Los 429 registros RPC coincidieron entre JUnit y el registro e2e.
En 1212 las 1220 muestras del registro mostraron directorios sin montajes
en las rutas de preparación y destino. La limpieza retiró la publicación
y la preparación correctamente. El [simulador original](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi-test/mock/service/node.go#L200-L234)
registra una ruta. El [manifiesto del proxy](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/testing-manifests/storage-csi/mock/csi-mock-proxy.yaml#L109-L114)
explica por qué no aparece el montaje. Conservar la [comprobación de montaje del nodo](../../../src/kube/agent/csi/subpath.rs#L37-L61).
Permitir que una carga escribiera en un directorio normal podría causar
pérdida de datos. Revisar 1212 cuando el entorno permita combinar tiempos
de espera inyectados en la preparación con un montaje de publicación real.

Se eliminaron los recursos y las máquinas y se liberaron los 11 puertos.
Los archivos privados `REPORT.md`, `redacted.json`,
`attempts/E04-03/out/report/` y `CONTENTS.sha256` están en
`/var/tmp/lk13a-e04-1f29e5da.JpFNGepc/`. SHA-256 del manifiesto
`7e712143c397ed4af071da5b453ab02967af74bbaddc9d80f37e27227db6d751`.

#### Repetición de simulación CSI · `ef400e19`

Dos entornos pequeños nuevos usaron el mismo perfil y el árbol de
publicación verificado `c54bae8ecf6b7787b4a294eb6a9c739ea90e661f`.

```text
litek8s   60505580dd47c43d503998fdf6879c29a7b8e05021bd85ec54662ae1b5329526
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Grupo | IDs | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| E04 | 1211, 1212 | 1211 pasó. En 1212 se repitieron los tres tiempos de espera agotados, 146 pares correctos de preparación y publicación, ningún montaje visible y 300 segundos esperando a Running. El conjunto falló. | 1 / 1 |
| E04 aislado | 1211 | Volvió a pasar. En ambos intentos, tras dos respuestas InvalidArgument no hubo llamadas para publicar, retirar la publicación ni retirar la preparación. | 0 / 0 |

El primer observador falló durante la preparación de la prueba conjunta.
Su sustituto capturó todas las RPC de volumen de la carga y coincidió
con el registro del fallo original. El observador independiente terminó
con código cero. En 1212 el mensaje de espera indicó el error de montaje.
Ninguna API de eventos mostró FailedMount. Investigar por separado la
notificación de eventos con un controlador que falle en un montaje real.
La falta del evento no causó la espera a Running.

Se liberaron ambos entornos y 22 puertos. Se verificaron las 9431 entradas
del manifiesto. Los archivos privados `REPORT.md`, `attempts/E04-01/out/report/`,
`standalone/attempts/E04-01/out/report/` y `CONTENTS.sha256` están en
`/var/tmp/lk13a-ef400e19.3oURnX3x/`. SHA-256 del manifiesto
`1130fe09081cb9f78a41bb015d7b08c9748f056d3e719dbe66fee6d98c725071`.

#### Repetición de escritura exclusiva · `c6a54670`

La compilación de Fedora coincidió con el árbol Git
`5fef042898b3893c4280e6de17e0c892e4ea6905`, verificado localmente
con `c6a54670`. Se transfirió el parche de código sin los metadatos del
commit. Las tres máquinas nuevas coincidieron con el servidor Rust
1.100.1 musl PGO y el mismo shim. La misma extensión CSI ejecutó solo
el caso en serie.

```text
litek8s   bcad2bb278dd5c4c6b47cfc2ad95ece29647ba4b15d98ca6da3a15ccfe821215
shim      e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4
```

| Grupo | IDs | Observaciones | Ejecutor / verificador |
| --- | --- | --- | --- |
| E02 | 1300 | El Pod de prioridad 1000 desalojó al de prioridad 0. El Pod de menor prioridad recreado esperó a que se eliminara el nuevo titular antes de ejecutarse. | 0 / 0 |

La prueba desplegó su propio controlador en lk2. Tres ciclos consecutivos
de publicación y retirada y las observaciones de los montajes en las
máquinas no mostraron escritores simultáneos. La eliminación del PVC
tardó 86,055 segundos. El PV se liberó y se eliminó. Se retiraron los
recursos y las máquinas. Los archivos privados `evidence/audit.log`,
`evidence/1300/run/report/` y `CONTENTS.sha256` están en
`/var/tmp/lk13a-c6a54670.uMWMuHqd/`. SHA-256 del manifiesto
`8f4abb2a103dee84f5fddd45aee70fab60756ecc1ad905186d9a021a3cfcb6a0`.

#### Capacidad para la actualización

A las 23:43 UTC la comprobación de B06 para 343 devolvió 2. Había
otras tres máquinas. La CPU inactiva fue del 93,48 %, la carga de un
minuto de 2,58 y la presión de CPU de diez segundos de 1,43. No se creó
ninguna máquina para la actualización. El caso 344 ya tenía un éxito
histórico y se dejó fuera del diagnóstico. Los archivos privados
`evidence/B06/initial/gate.json` y `CONTENTS.sha256` están en
`/var/tmp/lk13a-b06-343.NiIg6466/`. SHA-256 del manifiesto
`e1d0b8e59a541b9e61712e296e3adccb45d5624ab8ec863ced135eacf24dc262`.

### Quinto punto de control

**906 de 2744 casos tienen un éxito verificado entre revisiones de litek8s.**
Reservarlos durante el diagnóstico. La campaña tiene 158 éxitos distintos.
De ellos, 113 coinciden con los [861 éxitos históricos acreditados](../../../compat/NONCONFORMANCE.md)
y 45 son nuevos. El total incluye 54 de las primeras 69 comprobaciones.
El caso 1534 sigue sin verificar porque la ejecución original omitió el
aprovisionamiento. El intento interrumpido de 1299 no suma un éxito a la
campaña.

| Ámbito | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrado | 763 | 407 | 1170 |
| Ampliado | 143 | 156 | 299 |
| Subtotal planificado | 906 | 563 | 1469 |
| Revisión | 0 | 1275 | 1275 |

Entre los casos sin éxito, **89 casos P0 del plan** fallaron previamente.
Otros 99 casos P0 con fallos u omisiones requieren revisión antes de
seleccionarlos, incluidas 81 omisiones. Estas cifras usan el resultado
evaluado de amd64 y los informes de ejecuciones completas de la campaña,
contando cada ID una vez. Las comprobaciones de capacidad, las comparaciones
con Kubernetes estándar y las selecciones en seco no suman éxitos.

Por compilación, en `1f29e5da` pasaron 50 casos, fallaron 1211, 1212
y 1300 y hubo un intento interrumpido de 1299. En `ef400e19` pasó 1211
por separado y siguió fallando 1212. En `c6a54670` se ejecutó en vivo
únicamente 1300 y pasó. **Quedan 2743 IDs sin verificar en esa compilación.**
No se han aceptado omisiones ni exclusiones para la publicación.

## 2026-12-29 · Admisión de Pods, certificados de cliente y grupos suplementarios

Solo se seleccionaron fallos y omisiones P0. El binario fijado de v1.37.3
coincidió con el catálogo y los nombres de JUnit en seco para cada
selección, con semilla 137003 y un ejecutor. Las pruebas en vivo usaron
máquinas KVM aisladas con Ubuntu x86-64 en Fedora. El entorno integrado
usó tres nodos crun con una vCPU, 512 MiB y discos de sistema y datos
de 8 GiB cada uno. El entorno estándar usó tres nodos kubeadm con dos
vCPU, 4096 MiB y 32 GiB de disco cada uno. Las salidas corresponden
al ejecutor y a la comprobación exacta del catálogo, en ese orden.

### Referencias y controles

| Compilación | ID | Observación | Salidas |
| --- | --- | --- | --- |
| Estándar v1.37.3 | 169 | El administrador aprobó la solicitud. El certificado emitido autenticó la segunda solicitud como `tester-csr`. | 0 / 0 |
| Estándar v1.37.3 | 832, 833 | Ambos Pods fallaron como se esperaba, con `PodOSNotSupported` y `OutOfcpu`. El planificador y el nodo observaron la generación 1. | 0 / 0 |
| Estándar v1.37.3 | 902–904 | Todos los nodos anunciaron compatibilidad. El estado coincidió con `id -G`. Strict excluyó 50000 y conservó 1000 y 60000. | 0 / 0 |
| `c6a54670` | 169 | La creación y la aprobación funcionaron. Se agotó el plazo de emisión. | 1 / 1 |
| `c6a54670` | 832, 833 | 832 quedó en Pending con `CreateContainerConfigError`. En 833 la aserción obtuvo generación cero y se detuvo antes de la asignación. | 1 / 1 |
| `c6a54670` | 303, 305 | Ninguna sonda UDP recibió la primera respuesta. No se llegó a cambiar el puerto ni a sustituir el servidor. | 1 / 1 |
| Estándar v1.37.3 | 303, 305 | Ambos se recuperaron tras siete intentos iniciales fallidos. NodePort llegó a 8080 y después a 9090. ClusterIP llegó a ambos servidores por turno. | 0 / 0 |

### Repeticiones integradas

| Compilación | ID | Observación | Salidas |
| --- | --- | --- | --- |
| `80c3d9e2` | 832, 833 | Ambos pasaron. Los Pods pasaron de Pending a Failed con los motivos previstos y generación observada 1. Las trazas de las máquinas confirmaron que las cargas no se ejecutaron. El rechazo por CPU conservó la clase Burstable. | 0 / 0 |
| `80c3d9e2` | 2223, 2229 | En ambos casos de directorio local los contenedores de inicio y principales terminaron con código cero. | 0 / 0 |
| `80c3d9e2` | 2291, 2298, 2303, 2304 | Pasaron los cuatro casos tmpfs, incluida la eliminación intencionada con un auxiliar en ejecución en 2291. Los seis volúmenes estáticos de ambos grupos se enlazaron, se liberaron y se eliminaron. | 0 / 0 |
| `80c3d9e2` | 1871–1874 | Las cuatro inicializaciones de emptyDir funcionaron y los contenedores principales quedaron bloqueados con `CreateContainerConfigError`. No hizo falta cambiar el almacenamiento. | 0 / 0 |
| `35473959` | 902–904 | Los tres nodos anunciaron compatibilidad con la política de grupos. Estado, registros y exec coincidieron en 1000, 50000, 60000 sin especificar política y con Merge, y 1000, 60000 con Strict. | 0 / 0 |
| `a7741550` | 169 | A las 01:29:31 UTC `system:admin` creó la solicitud. Se aprobó y se emitió el certificado a las 01:29:36. El cliente creó otra solicitud como `tester-csr` a las 01:29:41. Ambas se eliminaron. | 0 / 0 |

Las comprobaciones inicial y final de capacidad de B06 devolvieron 2.
La última aún detectó una máquina ajena, 26,176 de 28 CPU en reposo,
carga de 2,489 y presión de CPU de 1,25. El caso 343 no llegó a iniciarse
y no hay proporción de éxitos de la actualización. Ninguna comprobación
suma un resultado. Se retiraron todos los entornos de prueba.

### Alcance y decisiones de publicación

**Admisión de Pods.** Una asignación directa puede omitir los filtros
del planificador. En las pruebas locales del nodo ambas cargas arrancaron
antes de las correcciones. `f29a4b5d` rechaza el sistema operativo
incompatible antes de crear el entorno del Pod. `c0cbe59b` registra la
generación evaluada por el planificador y descarta reintentos obsoletos.
`3bdfab49` rechaza demandas de CPU superiores a la CPU asignable de todo
el nodo. `80c3d9e2` permite al nodo comunicar el rechazo en asignaciones
forzadas y conserva los controles de reservas, presión y presupuestos de
máquinas virtuales. Publicar juntos los cambios de CPU. Si el nodo pierde
la conexión, el Pod puede seguir consumiendo capacidad contable un tiempo.
Las comprobaciones de [sistema operativo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/pod_admission.go#L40-L72)
y [CPU](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/pod_admission.go#L39-L140)
exigen motivos de fallo terminales. La de CPU también compara la
generación y la clase de QoS antes y después del rechazo.

**Grupos suplementarios.** Pasar 902–904 de H01 a B62 en nodos integrados
con crun sin otros entornos de ejecución. Las [pruebas originales](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/security_context.go#L758-L915)
comparan las credenciales declaradas, los registros y exec. `92a58fcf`
impide que los Pods con Strict hereden grupos de la imagen. `ab4ea16b`
informa de las credenciales iniciales del proceso OCI iniciado y negocia
la compatibilidad al registrar el nodo. Publicar el aislamiento junto
con el anuncio correcto de la capacidad. Los procesos actuales conservan
sus credenciales hasta que se vuelvan a crear. La selección explícita
`uid:gid` al estilo de Docker mantiene el comportamiento anterior con Merge.
Los nodos mixtos con máquinas virtuales, Docker o CRI externo no anuncian
esta capacidad.

**Certificados de cliente.** El [caso 169](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/auth/certificates.go#L61-L189)
exige autenticación con la clave solicitada. `3564f75f` registra el
solicitante efectivo y protege la especificación. `41ca77c0` separa la
aprobación de la firma. `35473959` firma una petición de cliente verificada
con un único CN solo durante una aprobación nueva con versión, aplicando
RBAC. El usuario también necesita permisos de firma y de actualización del
estado. La vigencia máxima es de una hora con 60 segundos de antelación.
Quedan excluidos grupos, nombres de sistema reservados, extensiones y
aprobaciones anteriores. `b272713e` restaura el estado tras las mutaciones
ordinarias de webhooks. `52932bfb` rechaza versiones obsoletas y futuras
antes de admitir un parche. `d8be6351` aplica la admisión de estado a la
publicación antes de la escritura conjunta. `a7741550` valida las cadenas
de certificados y los valores de las condiciones.

Publicar los cambios de identidad y permisos. Revisar las concesiones
existentes al actualizar. La emisión por la CA conlleva riesgo alto.
Revisar la interacción con firmantes externos antes de publicarla.
Revertir los cambios no revoca los certificados emitidos. Las pruebas
específicas cubren la aprobación delegada, la denegación de publicación,
las revisiones simultáneas, la posesión de la clave y la validación por
la CA de clientes.

**UDP.** En 303 la regla de ClusterIP y EndpointSlice seleccionaron 8080.
El nodo carecía de escucha y regla de NodePort UDP. En 305 EndpointSlice
y la regla seleccionaron el primer servidor. Las máquinas carecían de la
herramienta conntrack y de las tablas de traducción de procfs. Otra carga
en `c6a54670` aisló un fallo tras reemplazar el servidor. Los dos
puertos de origen iniciales recibieron 18 y 10 respuestas del primer
servidor y ninguna del sustituto. Un puerto nuevo recibió 11 respuestas
y fue el único flujo contabilizado por la nueva regla DNAT. Tras 137
segundos de inactividad los tres puertos recibieron respuestas. Esto
apunta a traducciones UDP obsoletas. El silencio inicial en la prueba
del catálogo sigue sin explicación.

Mantener abiertos ambos casos. Verificar las tuplas de origen y respuesta
antes de retirar cualquier traducción. Proteger otros Services, los
destinos que siguen atendiendo tráfico y los protocolos distintos de UDP.
Conservar los [requisitos de NodePort UDP](#comportamiento-de-services-pendiente).

En `a7741550` pasaron 294 pruebas específicas de Rust. Las herramientas
de compatibilidad superaron 42 pruebas. Cada uno de los 2744 ID conserva
una única asignación.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `c6a54670` | `5fef042898b3893c4280e6de17e0c892e4ea6905` | `bcad2bb278dd5c4c6b47cfc2ad95ece29647ba4b15d98ca6da3a15ccfe821215` |
| `80c3d9e2` | `7822717629888460258e220e6ee2613db0a2ce79` | `31890d7c8523df5bb064acac345c2ee7966ce025615bb83ca26b0eb2bd67a19e` |
| `35473959` | `b3f67aadfb5cfc0005267df1ede1d91460c1faee` | `aaa92ffabd53f13be40c53f1e670e79ac0eba96a28fdee24538d5ba7aebcad8e` |
| `a7741550` | `7f5a3074e12fbf4b0ce4d17fdc97f1f071bf1e9a` | `967cd7067e6eda98e557b7cca54082fe897d2ce1c1bcb84bfe42026a67293362` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| Estándar 169, 832, 833 | `/var/tmp/lk-stock-p0.rGdUh56f/evidence/SHA256SUMS` | `59c1c7337e3ab7213ffeeeb5b786e2cdecf8708dee63ca035d4d005467763fb5` |
| Estándar 902–904 | `/var/tmp/lk-stock-groups.axMHNCC6/evidence/SHA256SUMS` | `45226928afb082a6ab5ad078652039e08674d8b96d2e00015ae373f53e235dc2` |
| `c6a54670` B06, 169, 832, 833 | `/var/tmp/lk13a-retry.kAYzGwzH/CONTENTS.sha256` | `1eaa8d3757eb3521eac8f56672f4d9bed8a4dda14ab6df690386f0428ee2a8a4` |
| `c6a54670` 303, 305 | `/var/tmp/lk13a-udp.uB25N7bL/CONTENTS.sha256` | `176f43654b1602d8bbe4a8f4ae4e2e5a96cd0ece5f11d0b7573b9f26318c0fd3` |
| `80c3d9e2` 832, 833 | `/var/tmp/lk13a-80c3d9e2.2JFPnFJ3/CONTENTS.sha256` | `912eea227581a4e45f7a8c8537529bea3ff3aa76f70f4a32b143c2491f3be4cd` |
| Estándar 303, 305 | `/var/tmp/lk-stock-udp.0DpYkSL1/evidence/SHA256SUMS` | `7ee3c0d63e2292387ba448cfd5376ca21a26d560c83adea51413e4a42a51bd11` |
| `80c3d9e2` B17 | `/var/tmp/lk13a-b17-80c3d9e2.mJ7QhFOn/CONTENTS.sha256` | `225120600214c22a290d02d683120474583d23ec275ac7eb1897fce8608fd5ca` |
| `c6a54670` UDP | `/var/tmp/lk13a-flow.RTFyNGIL/CONTENTS.sha256` | `2ef5e1189bb03ac30a777314e94790664e989ff59616f6b8088b5f8d922a4e4b` |
| `35473959` 902–904 | `/var/tmp/lk13a-p0.M8Dj1LRk/CONTENTS.sha256` | `1a0c970008cf0d7d762d3cfbc25681f927235ec43df5866a694983a3a6d6d461` |
| `a7741550` 169 | `/var/tmp/lk13a-a7741550.VPMppU2F/CONTENTS.sha256` | `c31bade85c22bbbba2195b63428b98dbb2ec7fe21132cf7360c5a67b326f3592` |
| B06 · 343 | `/var/tmp/lk13a-b06.WFLZPoFg/CONTENTS.sha256` | `a044c9f5dd0de5d3005839055cb19cf143a0cde45ae5b2f8fc71722b004b7179` |

### Sexto punto de control

**922 casos distintos han pasado entre revisiones de litek8s.**
Esta ronda añadió 16 casos a la unión del histórico y la campaña. De los
174 éxitos de la campaña, 113 coinciden con los 861 éxitos históricos
acreditados. Reservarlos hasta la verificación final. Los
[resultados históricos](../../../compat/NONCONFORMANCE.md) siguen intactos.

| Ámbito | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrado | 779 | 394 | 1173 |
| Ampliado | 143 | 156 | 299 |
| Subtotal planificado | 922 | 550 | 1472 |
| Revisión | 0 | 1272 | 1272 |

La cola P0 del plan tiene 76 fallos y 0 omisiones anteriores sin un
éxito registrado. Otros 96 casos P0 en revisión incluyen 18 fallos
y 78 omisiones.

De los 16 nuevos éxitos, 12 corresponden a `80c3d9e2`, tres a `35473959`
y solo 169 a `a7741550`. **Quedan 2743 casos sin verificar en esa última
compilación.** Los resultados anteriores solo orientan la priorización.
No se han aceptado omisiones ni exclusiones para la publicación.

## 2026-12-29 · Reemplazo de destinos UDP y parámetros sysctl del nodo

Esta ronda usó selecciones exactas del catálogo v1.37.3, semilla 137003
y un proceso de prueba. Los códigos de salida corresponden al ejecutor
y al verificador de selección en vivo. Solo cuentan las ejecuciones
exitosas de litek8s. El control de reposo B06 salió con código 2 por
actividad en Fedora. No se inició la actualización de 343.

### Observaciones de flujos UDP

| Compilación | Casos | Observación | Salidas |
| --- | --- | --- | --- |
| `a7741550` | 305, 306, 307 | Los clientes ClusterIP, hostNetwork y Local recibieron 7, 7 y 11 respuestas del primer destino, respectivamente, y ninguna de su reemplazo. | 1 / 1 |
| Stock v1.37.3 | 306, 307 | Ambos clientes recibieron respuestas de los dos destinos. Cada uno registró un fallo transitorio durante el reemplazo. En 306 también hubo un fallo tras diez respuestas del reemplazo. | 0 / 0 |
| `ea638305` | 305, 306, 307 | Los tres clientes llegaron a ambos destinos desde el puerto 12345. Cada reemplazo recibió un ID de flujo nuevo. | 0 / 0 |

Los invitados integrados admitían consultas de solo lectura de
conntrack mediante netlink de netfilter. En cada fallo ya existía la
nueva regla DNAT, pero la tupla UDP original seguía apuntando al destino
eliminado. No se repitió el fallo de la primera respuesta de 305. La
[ejecución estándar anterior](#referencias-y-controles) ya cubrió 305.

En la nueva compilación los registros del kernel confirmaron respuestas
de destinos listos para los tres casos. Los dos destinos de 307 eran
locales a lk2. El filtro de registros del cliente omitió los nombres
del DaemonSet de 307. No se registraron errores de limpieza de
conntrack ni falta de memoria en los invitados.

### Comprobaciones del nodo y de volúmenes locales

| Compilación | Casos | Observación | Salidas |
| --- | --- | --- | --- |
| Estándar v1.37.3 | 930 | El Pod falló con `SysctlForbidden` y generación observada 1. | 0 / 0 |
| Estándar v1.37.3 | 559 | Pasaron la matriz de montajes y la búsqueda de kubelet. | 0 / 0 |
| `a7741550` | 559 | Pasaron las 20 comprobaciones en Pods. Las finales en el espacio de nombres no se iniciaron porque `pidof kubelet` salió con código 1. | 1 / 1 |
| `a7741550` | 2105, 2112, 2117, 2118 | Pasaron los cuatro casos locales de subPath con `dir-bindmounted`, incluidos el desmontaje tras eliminar y las rutas de solo lectura. | 0 / 0 |
| `a7741550` | 2179, 2186, 2191, 2192 | Pasaron los cuatro casos de `dir-link` con enlaces simbólicos verificados. | 0 / 0 |
| `a7741550` | 2142, 2149, 2154, 2155 | Pasaron los cuatro casos de `dir-link-bindmounted` con enlaces y montajes de enlace verificados. | 0 / 0 |
| `a7741550` | 2067, 2074, 2079, 2080 | Pasaron los cuatro casos de `blockfs` con ext4 en dispositivos de bucle. No quedaron montajes de prueba, asociaciones de bucle, PV ni solicitudes. | 0 / 0 |
| `ef019683` | 930 | Pending → Failed con `SysctlForbidden` y generación observada 1. No se inició ningún contenedor en los invitados. | 0 / 0 |

Un Pod BusyBox independiente con IPC privado fijó `kernel/shm_rmid_forced`
en 1, leyó 1 y salió con código 0. Se eliminaron todos los entornos de prueba.

Tras la limpieza el control B06 volvió a salir con código 2. Sin otros
invitados ni compilaciones, Fedora tenía 26,521 de 28 CPU libres, carga
2,133 y presión de CPU de 1,79 en diez segundos. Ninguno de los dos
controles cuenta como ejecución de 343.

### Controles independientes y evaluación para publicación

Dos controles en `a7741550` salieron con código 0 sin cambiar el recuento del catálogo.

- [559](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/mount_propagation.go#L88-L210) usa [una búsqueda por nombre de proceso](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/kubelet.go#L794-L808).
  Con el espacio de nombres de montaje del agente real coincidieron
  las 20 comprobaciones de Pods y las cinco del agente. Se completaron
  los cinco montajes y desmontajes. Conservar el fallo original y las
  reglas de propagación actuales.
- [467](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L1240-L1278) requiere Pods del servidor de API que se puedan eliminar.
  Al reiniciar el servidor integrado su PID pasó de 2143 a 2955.
  Recuperó la salud en 0,679 segundos. La VIP y los UID originales
  siguieron estables. Un segundo Service obtuvo otra VIP. Los clientes
  normales y hostNetwork recibieron las 240 respuestas previstas.
  Cada Service alcanzó sus propios tres destinos. Mantener la omisión
  original en revisión.

[912](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/security_context.go#L128-L174)
comprueba los identificadores subordinados de kubelet antes de crear
cuatro Pods. El [entorno de ejecución](../../../src/kube/agent/runtime.rs)
rechaza `hostUsers=false`. Instalar solamente la herramienta de consulta
dejaría el requisito de aislamiento sin cubrir. Mantener 911 y 912 en
revisión hasta disponer de espacios de nombres de usuario reales.
Ninguno de los dos se ejecutó en esta ronda.

**UDP · `ea638305`.** Publicar para evitar que los clientes activos sigan
enviando tráfico indefinidamente a destinos eliminados. El agente Linux integrado reconcilia los flujos
obsoletos tras aplicar las reglas de Service. Comprueba ambas tuplas
y elimina solo con la tupla original y el ID del kernel. Conserva los
destinos que siguen sirviendo entre nodos y durante la terminación.
El riesgo de regresión es moderado porque una coincidencia errónea
podría interrumpir un flujo válido. Sin soporte del kernel se mantiene
la recuperación por caducidad. Este cambio no publica NodePorts UDP.

**Sysctl · `ef019683`.** La [comprobación de 930](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/sysctl.go#L162-L181)
exige un rechazo terminal. Antes el agente de prueba alcanzaba Running
con un entorno simulado. Publicar la validación del nodo para excluir
parámetros no autorizados de entornos nuevos y de reemplazo. Comprueba
el kernel y los espacios de nombres compartidos incluso con Pod Security
privilegiado. Respeta los entornos en ejecución. El riesgo de
incompatibilidad es moderado para quienes dependían de parámetros sin
validar. Pasaron las 159 pruebas específicas distintas de Rust.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `a7741550` | `7f5a3074e12fbf4b0ce4d17fdc97f1f071bf1e9a` | `967cd7067e6eda98e557b7cca54082fe897d2ce1c1bcb84bfe42026a67293362` |
| `ea638305` | `82a83fef4a691aff8699d554945129230e0696cc` | `3372142ecd535c4d2ea45f01a9240259e7efefb29141c8e484fc95afadbabdfa` |
| `ef019683` | `5c48b45be109283a9f041cceb97792b3622fdf16` | `2ba0638ec6458888abc9a78e0ce83dc21fb786167f9b97a83139ede8c0904370` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| `a7741550` 305–307, B06 | `/var/tmp/lk13a-a774-udp.Z5W5yRQZ/CONTENTS.sha256` | `aecb9e0fc07405795e6515d758c929d0a2550c7c34c58589c36e38dfa6f68984` |
| Estándar 306, 307 | `/var/tmp/lk-stock-udp-local.gncQXvkX/evidence/SHA256SUMS` | `9368c8523481bc4ecd97ee1950d82d0284649ce5c8e5ad2a3fcb7aba5c067bf0` |
| Estándar 930, 559 | `/var/tmp/lk-stock-node.eaXemgSN/evidence/SHA256SUMS` | `a85552c623725e706fca2923b08006cc2d15225afe6789ab5d44bf025a9e97c0` |
| `a7741550` 559, 2105, 2112, 2117, 2118 | `/var/tmp/lk13a-b17.lBpPpTwm/CONTENTS.sha256` | `a134d79d606b87798eddc7ffe691459d1cd5c18445882a7e97e21b6bc87b3194` |
| `a7741550` 559, 467 | `/var/tmp/lk13a-controls.bPsM9y19/CONTENTS.sha256` | `f2cb8858f0c43f43ce02408919ca26042d0e1aa7fda6d6051146c21c2f822272` |
| `a7741550` 2067, 2074, 2079, 2080, 2142, 2149, 2154, 2155, 2179, 2186, 2191, 2192 | `/var/tmp/lk13a-b17more.E1177hXV/CONTENTS.sha256` | `8c9ec860eea72f63d56a0b6af1939ca3f23be7dbe1798b81408037c066a14a86` |
| `ea638305` 305–307 | `/var/tmp/lk13a-ea638305.nOENidVD/CONTENTS.sha256` | `0733dc44d42f4e98f58ed9d754812aecc3db1e0ce726569323ff7b4bd8ad5963` |
| `ef019683` 930 | `/var/tmp/lk13a-ef019683.9Cd7b4qq/CONTENTS.sha256` | `232cc74ea0e69fd87c995ea55e5371b073e61e2f9ef1695b3bf76f2dbfc727bd` |
| B06 · 343 | `/var/tmp/lk13a-b06final.PgZbI6m9/CONTENTS.sha256` | `24dcd3c935a7fb1b6875a108184080c9e654ede5384021a9b874420007df5a29` |

### Séptimo punto de control

**942 casos distintos han pasado entre revisiones de litek8s.** Esta
ronda añadió 20 casos P0 con fallos anteriores. De los 194 éxitos de la
campaña, 113 coinciden con los 861 [éxitos históricos](../../../compat/NONCONFORMANCE.md)
acreditados.

| Ámbito | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrado | 799 | 374 | 1173 |
| Ampliado | 143 | 156 | 299 |
| Subtotal planificado | 942 | 530 | 1472 |
| Revisión | 0 | 1272 | 1272 |

La cola P0 del plan tiene 56 fallos anteriores sin éxito registrado,
34 integrados y 22 ampliados. No quedan omisiones P0 del plan sin
éxito registrado. En revisión siguen 18 fallos P0 y 78 omisiones P0.

Los 16 éxitos de almacenamiento corresponden a `a7741550`, los tres
de UDP a `ea638305` y solo 930 a `ef019683`. **Quedan 2743 casos sin
verificar en la última compilación.** No se han aceptado omisiones
ni exclusiones para la publicación.

## 2026-12-29 · Volúmenes locales, clases predeterminadas y AppArmor

Cada selección usó v1.37.3, semilla 137003 y un solo trabajador. Los
códigos corresponden al controlador de pruebas y a `--check-live`.
Las ejecuciones de kubeadm estándar sirven de control. B06 se detuvo
con código 2 por presión de CPU y actividad de escritorio en Fedora.
El caso 343 no llegó a iniciarse.

### Comparaciones de almacenamiento

| Compilación | Casos | Observación | Códigos |
| --- | --- | --- | --- |
| `ef019683` | 2618–2620 | Todos los primeros Pods arrancaron con volúmenes enlazados. Los directorios con montaje bind conservaron el GID 0 en vez de 1234. | 1 / 1 |
| `ef019683` | 2604–2606 | Mismo fallo en dispositivos de bucle con formato ext4. Ningún grupo llegó a las comprobaciones del segundo Pod. | 1 / 1 |
| `ef019683` | 2618 | Aislado en lk2, el origen y el montaje del Pod tenían el mismo dispositivo e inodo, modo 0755 y GID 0. | 1 / 1 |
| Estándar v1.37.3 | 2618–2620 | Modo 2775. Tras la eliminación, el siguiente usuario obtuvo 4321. El usuario único y los simultáneos obtuvieron 1234. | 0 / 0 |
| Estándar v1.37.3 | 2604–2606 | Las mismas transiciones de grupo en ext4, modo 2777. | 0 / 0 |
| `ef019683` | 2674 | Sin clase predeterminada, el PVC siguió en la revisión 165 en 39 muestras tras aparecer la nueva clase en 166. Agotó los 120 segundos. | 1 / 1 |
| Estándar v1.37.3 | 2674 | El PVC recibió `test-default-sc` en unos ocho segundos. Ambos entornos en serie restauraron la clase predeterminada original y añadieron su anotación beta. | 0 / 0 |
| `ef019683` | 1893, 1914 | Los contenedores de inicio terminaron con código 0. El enlace roto de subPath impidió el arranque de las cargas con `CreateContainerConfigError`. El directorio padre externo no se supervisó directamente. | 0 / 0 |

### Repeticiones específicas y controles adicionales

| Compilación | Casos | Observación | Códigos |
| --- | --- | --- | --- |
| `22b2ee52` | 2674 | El mismo PVC pasó de Pending sin clase en la revisión 161 a tener clase en 163, justo después de aparecer la predeterminada en 162. La limpieza restauró local-path. | 0 / 0 |
| `ef019683` | 502 | Los núcleos de Ubuntu admitían AppArmor. El perfil se cargó en modo obligatorio, pero el Pod solo conservó la anotación. La escritura prohibida tuvo éxito. | 1 / 1 |
| Estándar v1.37.3 | 502 | Tanto la anotación como el perfil Localhost correspondiente estaban presentes en el contenedor del Pod. La comprobación de aplicación pasó. | 0 / 0 |
| `ef019683` | 1349 | El controlador de prueba preparó y publicó la solicitud sin uso en modo lectura y escritura en lk2. El Pod no solicitó montaje ni dispositivo. Quedaron directorios CSI vacíos hasta el desmontaje del entorno. | 1 / 1 |
| Estándar v1.37.3 | 1349 | La solicitud se enlazó y el volumen se conectó. Tres muestras del Pod en ejecución confirmaron la ausencia de directorio de publicación, montaje y dispositivo. El socket del complemento persistió hasta destruir el huésped. | 0 / 0 |
| `b1bcee6d` | 2618–2620 | Directorios con montaje bind. | 0 / 0 |
| `b1bcee6d` | 2604–2606 | Dispositivos de bucle con formato ext4. | 0 / 0 |
| `b1bcee6d` | 2639–2641 | Directorios simples. | 0 / 0 |
| `b1bcee6d` | 2632–2634 | Enlaces simbólicos a directorios. | 0 / 0 |
| `b1bcee6d` | 2625–2627 | Montajes bind de destinos de enlaces simbólicos a directorios. | 0 / 0 |
| `b1bcee6d` | 2653–2655 | tmpfs. | 0 / 0 |
| `767e238d` | 502 | La anotación se tradujo en un perfil Localhost del contenedor. El perfil del proceso coincidió, la escritura prohibida falló y la permitida se completó. No hubo una entrada de auditoría separada de denegación. | 0 / 0 |
| `767e238d` | 1349 | El Pod quedó listo en lk3. El volumen se conectó, sin llamadas de preparación ni publicación y sin montaje ni dispositivo en cinco muestras. | 0 / 0 |

Para los seis tipos de volumen local, un Pod obtuvo el GID 1234, dos
Pods simultáneos compartieron el mismo inodo con GID 1234 y el siguiente
Pod tras la eliminación obtuvo 4321. Se enlazaron y eliminaron los 18
pares PV/PVC. Entre la segunda y la tercera selección se detuvieron la
réplica privada del registro y el concentrador de red. Se restauraron
ambos y se verificaron el UID del clúster, los hashes de los huéspedes
y su disponibilidad antes de continuar. Ninguna prueba se interrumpió.

Las comparaciones de 502 usaron huéspedes Ubuntu con AppArmor activo y
la opción del ejecutor de `1d4a5fc9`. En 1349 litek8s usó el perfil CSI
con 48 GiB, el controlador predeterminado del repositorio en lk2 y otro
controlador de prueba de Kubernetes. El control estándar solo necesitó
el controlador de prueba.

### Verificación del grupo de montaje CSI

| Compilación | Casos | Observación | Códigos |
| --- | --- | --- | --- |
| Estándar v1.37.3 | 1124 | El controlador anunció la capacidad. Ambas peticiones incluyeron el GID 10284 del Pod. | 0 / 0 |
| Estándar v1.37.3 | 1123 | El controlador carecía de la capacidad. Ninguna petición incluyó el GID 2036 del Pod. | 0 / 0 |
| `b1bcee6d` | 1124 | Las nueve respuestas anunciaron soporte. Las 146 peticiones de preparación y las 146 de publicación omitieron el GID 12132. No apareció ningún montaje en 1829 muestras. El Pod agotó los 300 segundos. | 1 / 1 |
| `9b7aa232` | 1124 | Los 146 pares de preparación y publicación incluyeron el GID 8840. No apareció ningún montaje. El Pod siguió en Pending durante 300 segundos. | 1 / 1 |
| `9b7aa232` | 1123 | Sin la capacidad, los 147 pares omitieron el GID 8850. No apareció ningún montaje. Se agotó el mismo plazo. | 1 / 1 |

Ambos Pods de referencia llegaron a Running **sin montaje CSI** en
635 muestras entre las dos pruebas. Ambos terminaron con código 137
al eliminarlos, sin falta de memoria del huésped. En litek8s el proxy
simulado necesitó un directorio vacío `/var/lib/kubelet/pods` propiedad
de root en los huéspedes desechables. El observador pasivo original
decodificó la dirección equivocada para los campos de capacidades.
La captura corregida confirmó 97 pares y los registros iniciales de
Ginkgo y JUnit coincidieron en las 383 llamadas RPC.
En la repetición también se corrigió la dirección del observador. Los
registros de Kubernetes confirmaron cada solicitud y ambos entornos
se limpiaron correctamente.

La [comprobación de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_fsgroup_mount.go#L53-L82)
espera a Running antes de inspeccionar el grupo. El [simulador](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi-test/mock/service/node.go#L200-L234)
registra la ruta. Aceptar el directorio vacío como volumen podría
dirigir las escrituras de la aplicación al almacenamiento equivocado.
Conservar el requisito de montaje y repetir la comprobación con un
controlador que proporcione un montaje real.

### Evaluación de almacenamiento y AppArmor para la publicación

- `22b2ee52` [asigna la nueva clase predeterminada](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/volume/persistentvolume/pv_controller.go#L965-L1001) a las solicitudes en espera. Conviene publicarlo para evitar esperas indefinidas. Un cambio de clase examina las solicitudes y puede iniciar el aprovisionamiento. Respeta las opciones explícitas, incluida `""`, los enlaces y las reservas existentes.
- `b1bcee6d` aplica [la propiedad en el primer montaje](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/local/local.go#L553-L628) de sistemas de archivos locales estáticos con escritura. Conviene publicarlo para el acceso sin privilegios de root. Es el cambio de mayor riesgo porque los permisos persisten y recorrer un directorio grande retrasa el inicio. Usar [raíces de volumen](../local-volumes.md) dedicadas y de confianza. El recorrido omite enlaces simbólicos internos, montajes anidados y archivos con varios enlaces físicos. Los usuarios activos comparten la inicialización por dispositivo e inodo.
- `1d4a5fc9` permite indicar la distribución de los nodos. Seleccionar `--node-os-distro=ubuntu` solo tras comprobar los huéspedes. La [condición de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/skipper/skipper.go#L203-L209) omite Debian, la opción predeterminada. Conviene publicarlo por reproducibilidad, con riesgo bajo. Las invocaciones existentes conservan sus valores predeterminados.
- `4b935fb6` [copia las anotaciones válidas](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/registry/core/pod/strategy.go#L973-L1031) al perfil del contenedor durante la creación. Conviene publicarlo porque se perdía una restricción solicitada. Riesgo moderado para campos contradictorios, anotaciones no válidas y nodos sin el perfil solicitado. Editar después los metadatos del Pod no cambia el aislamiento.
- `767e238d` [omite solicitudes sin uso](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/volumemanager/populator/desired_state_of_world_populator.go#L286-L300) antes de consultarlas. Conviene publicarlo para evitar montajes innecesarios. El riesgo principal es la llegada de un consumidor posterior. Las peticiones de montajes y dispositivos de contenedores de inicio, normales y efímeros siguen activando la preparación.
- `9b7aa232` envía el grupo del Pod en las peticiones CSI de [preparación](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/csi_attacher.go#L366-L384) y [publicación](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/csi_mounter.go#L251-L262) para sistemas de archivos con controladores que anuncian `VOLUME_MOUNT_GROUP`. Conviene publicarlo para el acceso de grupo. El anuncio incorrecto de capacidades y los grupos distintos que comparten una preparación suponen un riesgo moderado. Se conservan la [verificación del montaje](../../../src/kube/agent/csi/subpath.rs#L37-L61) y los [límites documentados](../kubernetes-integrations.md) para los demás controladores.

Las 423 pruebas específicas de Rust pasaron juntas en `9b7aa232`.
También pasaron las 26 pruebas del ejecutor en Python. En Linux musl
pasaron seis pruebas de almacenamiento en `b1bcee6d` y las 11 pruebas
seleccionadas en `9b7aa232`.
La prueba de socket Unix
capturó ambas peticiones CSI, incluido el GID cero explícito y la
omisión cuando faltaba el grupo o la capacidad.

### Control independiente de propiedad local

En `b1bcee6d`, cinco Pods usaron un PV estático ext4 en lk2 con crun.
El UID 20000 con GID suplementario 1234 carecía de acceso al principio.
Con la solicitud de escritura, los modos de la raíz y del directorio
cambiaron de 0700 a 2770 y el de un archivo de 0600 a 0660. El proceso
lo leyó y modificó y creó un archivo con propietario 20000:1234.
El destino externo de un enlace simbólico, un archivo con varios
enlaces físicos y un montaje bind anidado conservaron propietarios,
modos y datos originales.

Un segundo Pod activo que solicitó 4321 mantuvo el grupo 1234. Una
solicitud de solo lectura conservó la propiedad y denegó escrituras.
Al coincidir la raíz, `OnRootMismatch` dejó un archivo en 0:3210 con
modo 0600. `Always` lo cambió a 0:1234 con modo 0660. El inventario y
la limpieza pasaron. Este control no añade éxitos al catálogo.

### Revisión de omisiones de almacenamiento

Se comprobaron las condiciones de las 59 omisiones P0 de H04 en el código
de v1.37.3 y las capacidades de los controladores [en árbol](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/in_tree.go#L438-L1308) y
[CSI](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi.go#L152-L175). Se mantienen en revisión, sin nuevas ejecuciones,
éxitos ni excepciones de publicación.

| Casos | Prueba | Motivo |
| --- | --- | --- |
| 1877, 1888, 1899, 1910, 1920, 1931 | [subpath.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/subpath.go#L408-L440) | Los controladores emptyDir y hostPath carecen de origen en línea de solo lectura. |
| 2094–2097, 2131–2134, 2168–2171, 2205–2208, 2242–2245, 2318–2321 | [multivolume.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/multivolume.go#L141-L270) | La prueba remite los modos mixtos al patrón de bloque y excluye los volúmenes preaprovisionados en los demás pares. |
| 2101, 2102, 2138, 2139, 2175, 2176, 2212, 2213, 2249, 2250, 2325, 2326 | [multivolume.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/multivolume.go#L325-L382) | El controlador local integrado no ofrece clones ni instantáneas. |
| 1256, 1258, 1336–1338 | [multivolume.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/multivolume.go#L170-L270) | CSI hostpath usa un solo nodo. Las dos variantes mixtas de sistema de archivos se remiten a las de bloque. |
| 1266, 1291 | [provisioning.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/provisioning.go#L480-L492) | Se excluyen el modo de bloque o el cambio de tamaño desde una instantánea. |
| 1272, 1297 | [provisioning.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/provisioning.go#L244-L253) | El controlador no ofrece ReadOnlyMany. |
| 1344 | [multivolume.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/multivolume.go#L325-L334) | El patrón de sistema de archivos deja SnapshotType vacío. |
| 1351, 1354, 1356, 1358, 1376, 1378 | [snapshottable.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/snapshottable.go#L153-L255) | Cada patrón de instantánea se enfrenta a la variante opuesta, persistente o efímera. |
| 1360 | [ephemeral.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/ephemeral.go#L183-L186) | La prueba de solo lectura excluye el bloque sin formato. |

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `ef019683` | `5c48b45be109283a9f041cceb97792b3622fdf16` | `2ba0638ec6458888abc9a78e0ce83dc21fb786167f9b97a83139ede8c0904370` |
| `22b2ee52` | `4bd687f64b37faecc7362067d27bec19f4540fee` | `7d7aa3ce6ebd2eccf967f7a54a1622191145cf4dd56b9a0feefe82dd1b9fba6e` |
| `b1bcee6d` | `09244017cc00302460767c8623cfa955dfe098d7` | `9a2e05f20548f3ca299f899d390882f51a0fa54bb6fc529be0906f0c9fa5758b` |
| `767e238d` | `c8668078319f49c4f388fdca3a7b588de4ad275b` | `adfffcdfa0656158b2bbecf43a0dd1216c97813b4ede2af60317d236df718396` |
| `9b7aa232` | `e258fe2f05d4b012539f2032a79410aa2236adb6` | `5d04c205a5afc47b8701122f57029250bf810e09acc89d0c93ea9efc854e78fb` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| `ef019683` 2618–2620, 2604–2606, B06 | `/var/tmp/lk13a-r7.1aggZASd/CONTENTS.sha256` | `01e496bc81fc6da042b51ae5f59795292f49d6d0cda755178b1aa229e1d36d68` |
| `ef019683` 2618 | `/var/tmp/lk13a-2618.raY67Fd4/CONTENTS.sha256` | `2f259fee5deefcf58382b8ce9e0fc744d7d6402f7d51c56be35519ac70cd7f97` |
| `ef019683` 2674 | `/var/tmp/lk13a-b55-ef019683.GxA0Jaty/CONTENTS.sha256` | `4f8f393ae045c03ece2c3d36543a6744e6c7afd8fee477aa0a594f5afb5cf1f0` |
| `ef019683` 1893, 1914 | `/var/tmp/lk13a-subpath.WP0i6ZVB/CONTENTS.sha256` | `47857abe1d703360940b45fb50cbf42dab8f7cf0fe998b731b4c9f8a2f428059` |
| `ef019683` 502 | `/var/tmp/lk13a-502.PYi4MgCd/CONTENTS.sha256` | `23c37fc54e07bc8e8b741ee26fbbb77e95a3017bb48ce6bc729bd18321acfee7` |
| `ef019683` 1349 | `/var/tmp/lk-e03.ASDMxu1e/CONTENTS.sha256` | `059c114e3046cce40a01dee41ef778424946e3e9fe8ae0e71f08c54b8b728680` |
| Estándar 2618–2620, 2604–2606 | `/var/tmp/lk-stock-fs.jnSw4m11/evidence/SHA256SUMS` | `700c80a060176e0015c48d2b35c8de0d2f899b1bfcc95fd547aa5176874968ec` |
| Estándar 2674 | `/var/tmp/lk-stock-sc.837mLapn/evidence/SHA256SUMS` | `402c3b52a123889bac75dbb4eff1fe188c00f3d60b8af410d45195f9c671997b` |
| `22b2ee52` 2674 | `/var/tmp/lk13a-22b2ee52.CMm8zT2T/CONTENTS.sha256` | `f79ed5d3f9697a3516053a2dc3b3efe6e8f6cad0cbc29c3401be78b9d5e645a5` |
| `b1bcee6d` Linux | `/var/tmp/lk-r7-unit.r4MhG2h1/evidence/SHA256SUMS` | `6b70644a05db5f29df9f649cd479d2b92e9751a82ceba1dc1630972fa8421a18` |
| Estándar 502, 1349 | `/var/tmp/lk-stock-502-1349.43gfoahd/evidence/SHA256SUMS` | `8e3e5f76e3a66a3d093d946788f519a643494fa2878eb6a18a98e626a473517b` |
| `b1bcee6d` B17, B18 | `/var/tmp/lk13a-b1bcee6d.CVf3YBlv/CONTENTS.sha256` | `909b1798dbc3e877f5fdbc4a120d0eae68853aa02a23c7f46a253d0266c7919f` |
| `767e238d` 502 | `/var/tmp/lk13a-767e238d.dR7LZqjR/CONTENTS.sha256` | `2a362dfc6e182d5e8505f8e6cdc8802d58d3d211a513a4ebd9461d628cbe4a8e` |
| Estándar 1124, 1123 | `/var/tmp/lk-stock-e09.tnLZJWgJ/evidence/SHA256SUMS` | `5dc3c886dec5af7149009546ec9c59656f42ef0ba17827ffdf64c29d13138990` |
| `b1bcee6d` 1124 | `/var/tmp/lk13a-e09-b1bcee6d.VO4qzF5K/CONTENTS.sha256` | `70520671dd8994f862030fd6e519b85dc3498e0b5d8cee6bdc78e06bd316714b` |
| `9b7aa232` Linux | `/var/tmp/lk-9b7aa232-unit.Z9p8UEpI/evidence/SHA256SUMS` | `975733812f56188f10fb0a7d616dae7fab2fd6237d8866477c732924021775ab` |
| `767e238d` 1349 | `/var/tmp/lk13a-e03-767e238d.kc5v9Z20/CONTENTS.sha256` | `d8165fa9de99c410af09849982e493ccb55b3190e6487016ace1a345584d22bb` |
| `b1bcee6d` ext4 | `/var/tmp/lk13a-owner-b1bcee6d.UPoA1pzB/CONTENTS.sha256` | `70b4340e4621b8c64f525460e33cca6ea3ebc38fb68389a64c85b83f5d4ff6dd` |
| `9b7aa232` 1124, 1123 | `/var/tmp/lk13a-9b7aa232.SJXxwyzm/CONTENTS.sha256` | `c21cd294c78b39321d859256f9fca7d317c3d09479b72ecdb94bbc90420b9f5b` |

### Octavo punto de control

**965 casos distintos han pasado entre revisiones de litek8s.** Esta
ronda añadió 23 casos P0 con fallos anteriores. De los 217 éxitos de la
campaña, 113 coinciden con los 861 [éxitos históricos](../../../compat/NONCONFORMANCE.md)
acreditados.

| Ámbito | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrado | 821 | 352 | 1173 |
| Ampliado | 144 | 155 | 299 |
| Subtotal planificado | 965 | 507 | 1472 |
| Revisión | 0 | 1272 | 1272 |

La cola P0 del plan tiene 33 fallos sin éxito registrado, 12 integrados
y 21 ampliados. No quedan omisiones P0 del plan sin éxito registrado.
En revisión hay 18 fallos P0 y 78 omisiones P0. No se ha aceptado
ninguna exclusión para la publicación.

Esta ronda verificó dos éxitos nuevos en `ef019683`, uno en `22b2ee52`,
18 en `b1bcee6d` y dos en `767e238d`. Son resultados acumulados.
Solo 1124 y 1123 se ejecutaron en `9b7aa232`. Ambos fallaron y quedan
2742 casos sin verificar en esa compilación.

## 2026-12-29 · Publicación CSI e identidad de las solicitudes DRA

La comprobación de inactividad de Fedora para 343 terminó con código 2
antes de iniciar las máquinas. Midió 26,537 CPU libres frente al mínimo
de 26,6 y una presión de CPU del 1,95 % frente al límite del 0,1 %.
No había compilaciones ni otras máquinas virtuales activas.

### Comprobaciones de conexión y propiedad

Cada selección en vivo usó un ID, v1.37.3, la semilla 137003 y un
trabajador. Los códigos son los del ejecutor y de `--check-live`.
Las pruebas con kubeadm estándar sirven de comparación. Los cinco Pods
llegaron a Running sin que mountinfo mostrara un montaje CSI de
preparación o publicación.

| Compilación | ID | Observación | Códigos |
| --- | --- | --- | --- |
| Estándar v1.37.3 | 1177 | Con `attachRequired=false` no apareció ningún VolumeAttachment. | 0 / 0 |
| Estándar v1.37.3 | 1178 | Sin objeto CSIDriver, se confirmó la conexión y el objeto se eliminó durante la limpieza. | 0 / 0 |
| Estándar v1.37.3 | 1203 | Con File el directorio de publicación y el archivo tenían el GID solicitado, 18830. | 0 / 0 |
| Estándar v1.37.3 | 1197 | File dio el GID 14374. Tras el cambio a None, el nuevo Pod pidió 8662 y se observó el GID 0 en disco. | 0 / 0 |
| `9b7aa232` | 1177 | No hubo conexión, como se pidió. Tras 150 pares de llamadas de preparación y publicación correctas, el Pod seguía Pending a los 300 segundos. | 1 / 1 |
| `9b7aa232` | 1178 | Se creó el objeto, se conectó el volumen, se desconectó y se eliminó el objeto. Se agotó el mismo plazo tras 149 pares de llamadas correctas. | 1 / 1 |
| `9b7aa232` | 1203 | En lk1 recién instalado, el controlador exigió un hostPath Directory en `/var/lib/kubelet/pods`. No existía. Se agotó el plazo de registro antes de crear una solicitud o publicar el volumen. | 1 / 1 |
| `4bf52f4f` | 1203 | Al crear manualmente el directorio vacío como root con modo 0750 en los tres invitados se logró el registro y aprovisionamiento. El montaje quedó en el espacio de nombres del complemento. El Pod que pidió el GID 4907 agotó el plazo de 300 segundos. La validación del invitado se detuvo antes de confirmar la limpieza del socket. El vaciado de la API y el desmontaje del entorno tuvieron éxito. | 1 / 1 |
| `a0e9e2b0` | 1203 | El nodo creó el directorio automáticamente. El registro y la publicación en lk3 tuvieron éxito. El montaje quedó en el espacio de nombres del complemento. El Pod que pidió el GID 1674 agotó el plazo antes de comprobar la propiedad. | 1 / 1 |
| `a0e9e2b0` | 1197 | La configuración automática volvió a funcionar. Las 30 muestras mostraron la publicación solo en el complemento. El Pod que pidió el GID 19376 agotó el plazo antes del cambio a None. | 1 / 1 |

Ambos entornos nuevos verificaron propietario root y modo 0750 en los
tres nodos. Ambos Pods esperaron 300 segundos. El directorio subyacente
conservó el GID 0 y el modo 0755. Las dos validaciones posteriores
fallaron porque el controlador simulado dejó `csi.sock` en lk3 después
de anular el registro. El vaciado de la API y la eliminación del entorno
tuvieron éxito. Se liberaron todos los discos y puertos reservados.

La [prueba de conexión](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_attach_volume.go#L46-L109)
espera a que el Pod llegue a Running antes de consultar el objeto.
La publicación era visible dentro del controlador, pero el montaje
no llegó al nodo. El [manifiesto de prueba](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/testing-manifests/storage-csi/mock/csi-mock-driver.yaml#L86-L107)
omite la propagación bidireccional. Aceptar solo el éxito de la RPC
permitiría al Pod escribir en un directorio vacío del host en lugar
del volumen. Se conserva la comprobación del montaje. En 1178 el nombre
generado también difería del calculado por la prueba. Se conservan
los [nombres únicos](../../../src/kube/controllers/csi.rs#L480-L485)
para impedir que parches tardíos de estado modifiquen un objeto nuevo.

### Propiedad en volúmenes CSI reales

Para [1203 y 1197](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_fsgroup_policy.go#L48-L185),
el control independiente usó `hostpath.csi.k8s.io` en lk2 con
solicitudes RWO distintas de sistemas de archivos con escritura y
sin fsType en el PV. El controlador no anunció `VOLUME_MOUNT_GROUP`.
Las medidas del invitado y el Pod coincidieron en montajes ext4 reales.
La carga pidió el GID 1234. La comparación terminó con código 1 antes
del cambio y 0 después.

| Revisión | Política | GID / modo raíz | Subdirectorio | Archivo |
| --- | --- | --- | --- | --- |
| `9b7aa232` | File y después None | 0 / 0755 | 0 / 0755 | 0 / 0644 |
| `4bf52f4f` | File | 1234 / 2775 | 1234 / 2755 | 1234 / 0644 |
| `4bf52f4f` | None y después predeterminada | 0 / 0755 | 0 / 0755 | 0 / 0644 |
| `4bf52f4f` | OnRootMismatch inicial | 1234 / 2775 | 1234 / 2755 | 1234 / 0644 |
| `4bf52f4f` | OnRootMismatch al volver a montar | 1234 / 2775 | 1234 / 2755 | 3210 / 0600 |

Se conservaron los permisos y el grupo modificados a propósito porque
la raíz ya coincidía. Se restauró la política del controlador y se
eliminaron los volúmenes. Estos controles no cuentan como éxitos de
las pruebas originales.

Con `a0e9e2b0` los tres invitados crearon el directorio de Pods antes
del registro del controlador. Un proceso con UID y GID principal 10001,
grupo suplementario 1234, sin capacidades y con `NoNewPrivs=1` creó un
directorio y un archivo con GID 1234 y leyó los datos con File. Con
None en otro volumen nuevo, la raíz mantuvo GID 0 y modo 0755. Se
denegaron la creación del directorio y la escritura directa.

### Preparación y limpieza de DRA

| Compilación | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `9b7aa232` | 1011 | El controlador anunció ambas versiones. El Pod se ejecutó con device-0 por v1beta1. Falló la comprobación del entorno. La limpieza normal liberó el dispositivo. | 1 / 1 |
| Estándar v1.37.3 | 1011 | La misma variable figuraba al final de la configuración OCI, pero le seguía otra línea en la salida de exec. Hubo tres fallos inyectados al liberar recursos por v1 y dos advertencias en el nuevo Pod antes de recuperarse. | 0 / 0 |
| `4bf52f4f` | 1011 | La preparación y liberación por v1 tuvieron éxito. La ejecución directa vio el marcador y la variable esperada seguida de LF al final. Volvió a fallar la comprobación inicial antes de la eliminación forzada. | 1 / 1 |

Ambos informes iniciales muestran `user_a=b` al final. La
[función de ejecución](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/pod/exec_util.go#L82-L85)
recorta los espacios y saltos de línea finales y luego la
[comprobación del entorno](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/utils/builder.go#L552-L590)
exige un salto de línea tras el valor. La prueba inicial carecía de
los bytes originales. En la repetición se verificó el LF final por
separado. Una reproducción en Go con dos líneas encontró la cadena en
ambos órdenes antes del recorte y solo si la variable iba primero
después del recorte. Se mantiene el orden del entorno. Ninguna ejecución
de litek8s llegó
a la [eliminación forzada y sustitución](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L512-L588).
Se conserva la protección hasta confirmar la limpieza. Liberar la
reserva antes podría exponer el dispositivo a otro consumidor.

### Cambios y riesgos

- `b7224815` aplica la [política de grupo CSI](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/csi_mounter.go#L474-L506) en sistemas de archivos Linux verificados con escritura cuando el controlador no gestiona el grupo. En la regresión faltaba la decisión en el contexto de publicación. Se recomienda para el acceso sin privilegios. Riesgo moderado por los permisos persistentes y la demora en árboles grandes. Se conservan los [límites del recorrido](../kubernetes-integrations.md) y se omiten los volúmenes delegados o de solo lectura.
- `56b31a0b` prefiere el [servicio estable DRA](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/cm/dra/plugin/dra_plugin.go#L45-L57). La regresión con sockets rechazaba el registro exclusivo de v1. El controlador inicial ofrecía ambas versiones y usaba beta, lo que habría evitado el fallo inyectado en v1. Se recomienda para controladores estables. Puede fallar si se anuncia una implementación defectuosa de v1. No se repiten solicitudes de resultado incierto por otra versión.
- `4bf52f4f` bloquea [la solicitud de reemplazo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/cm/dra/manager.go#L350-L368) si el nodo aún debe limpiar otro UID con el mismo nombre en ese espacio de nombres. Antes la regresión tras reinicio llegaba a buscar el controlador. Se recomienda para evitar preparaciones simultáneas. Una entrada antigua del [registro](../dra.md) puede retrasar la reutilización hasta completar la limpieza. Se respeta el uso compartido del mismo UID y no se afectan otros espacios de nombres.
- `a0e9e2b0` crea [el directorio de Pods de CSI](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/kubelet.go#L1673-L1691) antes del registro. En un nodo nuevo 1203 necesitaba ese directorio para iniciar el controlador que lo crearía en la primera publicación. La regresión reprodujo su ausencia. Se recomienda para el inicio de controladores. Riesgo bajo a moderado al actualizar rutas inseguras. El agente verifica propietario, permisos y enlaces simbólicos, conserva el contenido y no modifica nodos que solo usan DRA. Las rutas inseguras desactivan CSI automático e impiden el inicio con CSI explícito.

Pasaron las 127 pruebas locales seleccionadas y 22 en Linux. Los grupos
se solapan. Cubren la política y el rechazo de montajes CSI, la
negociación DRA, la limpieza tras reinicio y el texto de la advertencia
de conflicto.

### Controles de reinicio H03

Los [casos de subPath](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/subpath.go#L340-L366)
y las [pruebas de recuperación de volúmenes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/utils/utils.go#L89-L127)
usan [systemctl por SSH](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/utils/pod.go#L108-L147)
para controlar un kubelet independiente. Los controles de `9b7aa232`
usaron el agente real de litek8s en lk2 y solicitudes hostpath CSI
nuevas. No se les atribuye ningún éxito en el catálogo.

En 1335 el nuevo PID y un nuevo latido confirmaron el reinicio y el
mismo contenedor leyó datos idénticos. En 1318 y 1317 la API recibió
la eliminación con o sin plazo de gracia mientras el agente estaba
detenido. Sin plazo, el Pod quedó protegido hasta la limpieza.
Al reiniciar desaparecieron los montajes de publicación y de subPath.
Los tres controles terminaron con código 0, sin obligaciones pendientes
en el registro ni objetos de almacenamiento.

Se verificaron los dispositivos de bucle de solicitudes de bloques
independientes de 64 MiB. En 1255 el mismo Pod y contenedor recuperaron
los 64 bytes después de un nuevo latido del agente y una espera de
20 segundos. Tras la eliminación con plazo en 1253 y sin plazo en 1254
con el agente detenido, no quedaron dispositivos, anclajes, montajes
ni entradas en el registro al recuperarse. Los tres terminaron con código 0.

En [1238](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_kubelet_restart.go#L47-L105),
el PVC protegido siguió en eliminación y conectado al Pod en ejecución
durante 61,9 segundos tras recuperar el latido. Las 370 muestras previas
a la eliminación del Pod conservaron el montaje y el inodo de control.
Falló una ejecución durante la reconexión y luego coincidieron 63
lecturas. El montaje desapareció después de eliminar el Pod. El controlador
no registró llamadas individuales, por lo que no se verificó el momento
exacto de NodeUnpublishVolume.

Para [1331–1334](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/disruptive.go#L209-L279),
el Pod sustituto pidió el mismo volumen ReadWriteOncePod con el agente
detenido. Se probaron la eliminación con y sin plazo de gracia y, para
cada una, niveles SELinux solicitados iguales y diferentes. Cada
sustituto recuperó los datos. En 1465 muestras no se observaron
consumidores ni montajes simultáneos. Los cuatro controles de ciclo
de vida terminaron con código 0. SELinux estaba inactivo en los
invitados y no se comprobó la aplicación de las etiquetas.

### Notas de los entornos

Las ejecuciones usaron invitados amd64 KVM desechables y en litek8s
se usó crun integrado. Antes de iniciar las pruebas se interrumpió la
preparación por una suma de verificación incorrecta del ejecutor en
1011 y por la validación previa del observador en 1203. Se corrigieron
en entornos nuevos. Se restauraron el concentrador de red y la réplica
antes de los controles iniciales de propiedad y reinicio del sistema
de archivos. También se reiniciaron los procesos auxiliares de red
antes del control sin privilegios. Se eliminaron todos los entornos,
incluidos los de los intentos interrumpidos.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `9b7aa232` | `e258fe2f05d4b012539f2032a79410aa2236adb6` | `5d04c205a5afc47b8701122f57029250bf810e09acc89d0c93ea9efc854e78fb` |
| `4bf52f4f` | `2b77a765d24f1741e9a9ff88f471e5cc8aa79f44` | `159ed65d7c03e13a2702e9b805ceb187bc5bb202b144f3e33251c1fbd699b11c` |
| `a0e9e2b0` | `0e4bed9d9a508584d3bc8d5fd51c1a80b2756423` | `f9789c091d78b653e4dd3aca363ebe7738deba90ae0f965dcc9f94ca40d09c40` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| B06 343 | `/var/tmp/lk-r8-b06.cvMJmJDW/CONTENTS.sha256` | `5027e2767fe89f6ad4de20f56bb982ce666e75ed0e4e0d62ad474f7f70b58ce5` |
| E-CSI 9b7aa232 | `/var/tmp/lk13a-fsgroup-csi.YMbYwn5K/CONTENTS.sha256` | `ef7ca0e69700de16ddf788406b1e7e4cf4e1a5b45a1fc2183b1af9d8bb123376` |
| E10 1011 | `/var/tmp/lk13a-dra1011-9b7aa232.Xe1rxLxV/CONTENTS.sha256` | `edfa9422c08004a0dbe6653e2d38494d411577681a530a07185d632a35ccb597` |
| Estándar 1177, 1178, 1203, 1197 | `/var/tmp/lk-stock-attach-fsg.IxDBEI28/evidence/SHA256SUMS` | `083c81502e8308d534db3f81002deea4071b7aad8198fbaa8858037a053d11b1` |
| E09 1177, 1178 | `/var/tmp/lk-attach.QCmuCnmY/CONTENTS.sha256` | `821f11525502f4db18b0465374b4aff48bbaaec4ff39d6995012e6139f5ff93f` |
| Linux 4bf52f4f | `/var/tmp/lk-4bf52f4f-unit.jxc9FAlQ/evidence/SHA256SUMS` | `a8d3c9f71d45d3afb7faf5836c8f5641da8f786cd1d301f637e3d30c41c9dba9` |
| Estándar 1011 | `/var/tmp/lk-stock-dra1011.NHDwThds/evidence/SHA256SUMS` | `42dc53bb31b2a07d39346bbc580477581147dbea68108c2e32ba3ac3fb19ff97` |
| H03 1335, 1318, 1317 | `/var/tmp/lk-h03.GfGSABfH/CONTENTS.sha256` | `c04e30948cd95b29a65cb0147e9aa9af48b232274778b1f98849fcc650de5542` |
| E09 1203 | `/var/tmp/lk13a-e09-1203.XcWdQC2T/CONTENTS.sha256` | `c49c1a60833249ed2b08197330a62b681b74b2bb353a1941e9b90b7c438daf41` |
| E-CSI 4bf52f4f | `/var/tmp/lk13a-4bf52f4f.Ifl0oqse/CONTENTS.sha256` | `8fb5d758cbbd8cef1e6a3138ac8e2fdccedfd1818253607f2cd10497b17cb3d4` |
| H03 1255, 1253, 1254 | `/var/tmp/lk-block.OTCLoGrq/CONTENTS.sha256` | `c2cb0d34f8258db6429d9523bea9e7ad82aca1bd5001f0b82c57963c72ea6352` |
| E10 1011 4bf52f4f | `/var/tmp/lk13a-1011-4bf52f4f.vleUBzTR/CONTENTS.sha256` | `2d6b5376163787a9cbc478b501766443751f3f8336381f1a780a7dd8535fad7d` |
| H03 1238 | `/var/tmp/lk-1238.sD3WKSRm/CONTENTS.sha256` | `d109a6e13c77f6f4e76ca4442604add55e2f4094472bbc88c538e64b79789145` |
| E09 1203 4bf52f4f | `/var/tmp/lk1203.yHk3O6vv/CONTENTS.sha256` | `26808752b76736eb65d2209c1f8304081c58600ab83231be2be3c31abfbb5358` |
| Linux a0e9e2b0 | `/var/tmp/lk-a0e9e2b0-unit.wGqQtkCp/evidence/SHA256SUMS` | `bbdb94cc1e4472089f64e9a9586d7a8724ccee2f9807966aa610aaf557aaad34` |
| Build a0e9e2b0 | `/var/tmp/lk13a-a0e9e2b0.pu5IfjTz/CONTENTS.sha256` | `4286bf827484b9c831b4328dfb6eea89a037991a88dc791bd62f9f8ce386f070` |
| H03 1331–1334 | `/var/tmp/lk-rwop.JARvpED9/CONTENTS.sha256` | `70282ca00413999c55e29ef5a96c758da99f5ad1e827efcb97b5e4a53b6345dc` |
| E-CSI a0e9e2b0 | `/var/tmp/lk-real-a0e9e2b0.MTvCTgns/CONTENTS.sha256` | `1ef3693c0e40bc6a633b299815f191aa145052f887f1812d9a87803fdb8d8718` |
| E09 1203 a0e9e2b0 | `/var/tmp/lk1203-a0.OEV8UEzl/CONTENTS.sha256` | `2143aade1055321b8d372928dda51713a4d50214384f581627c809408d9dc2b3` |
| E09 1197 a0e9e2b0 | `/var/tmp/lk13a-e09-1197.fiPtFACr/CONTENTS.sha256` | `931cf955439ce2d37423993d5ae9bb390ede30d8a2b1101505dcd3e2385aaee4` |

### Noveno punto de control

**965 casos distintos han pasado entre revisiones de litek8s.** Esta
ronda no añadió éxitos en las pruebas originales. De los 217 éxitos de
la campaña, 113 coinciden con los 861 [éxitos históricos](../../../compat/NONCONFORMANCE.md)
acreditados.

| Ámbito | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrado | 821 | 352 | 1173 |
| Ampliado | 144 | 155 | 299 |
| Subtotal planificado | 965 | 507 | 1472 |
| Revisión | 0 | 1272 | 1272 |

La cola P0 del plan tiene 33 fallos sin éxito registrado, 12 integrados
y 21 ampliados. No quedan omisiones P0 del plan sin éxito registrado.
En revisión hay 18 fallos P0 y 78 omisiones P0. No se ha aceptado
ninguna exclusión para la publicación.

Esta ronda fallaron cinco ID P0 distintos en litek8s. Los cinco
pasaron en Kubernetes estándar. En `a0e9e2b0` solo se ejecutaron 1203
y 1197. Quedan 2742 casos sin verificar en esa compilación. Los once
controles de almacenamiento H03 mantienen abiertas las omisiones originales.

## 2026-12-29 · Credenciales de cargas CSI y protección de clases

La primera comprobación de inactividad de Fedora para 343 terminó con
código 2. Otra máquina virtual usaba 2,818 CPU. Había 24,096 CPU libres
frente al mínimo de 26,6. La presión de CPU llegó al 0,52 % frente al
límite del 0,1 %. No se inició el entorno de prueba.
Tras el desmontaje ya no había máquinas virtuales, compilaciones ni
pruebas activas. La segunda comprobación registró 26,608 CPU libres y
presión de CPU del 1,97 %. Terminó con código 2. Ninguna comprobación
cuenta como intento de la prueba.

### Entrega de tokens CSI

Cada selección de v1.37.3 usó un ID, un ejecutor y la semilla 137003.
Los códigos corresponden al ejecutor y a `--check-live`. La [prueba original](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_service_account_token.go#L37-L103)
espera el arranque del Pod antes de [verificar los campos de publicación](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/base.go#L995-L1061).
La clave es `csi.storage.k8s.io/serviceAccount.tokens`. Los dos casos
positivos solicitan 600 segundos. El negativo omite el objeto CSIDriver.

| Compilación | ID | Observación | Códigos |
| --- | --- | --- | --- |
| Estándar v1.37.3 | 1217 | Tres publicaciones con la clave solo en secretos. | 0 / 0 |
| Estándar v1.37.3 | 1218 | Tres publicaciones con la clave solo en el contexto del volumen. | 0 / 0 |
| Estándar v1.37.3 | 1219 | Una publicación sin la clave. | 0 / 0 |
| `a0e9e2b0` | 1217 | Sin clave en 149 publicaciones registradas. Sin captura independiente de los secretos. | 1 / 1 |
| `a0e9e2b0` | 1218 | Sin clave en 104 contextos de publicación registrados. El simulador omitió el mapa de secretos. | 1 / 1 |
| `a0e9e2b0` | 1219 | Sin clave en 148 publicaciones registradas, como se esperaba. | 1 / 1 |
| `8f949a59` | 1217 | Clave solo en secretos en las 148 publicaciones registradas. | 1 / 1 |
| `8f949a59` | 1218 | Clave en los 112 contextos de publicación registrados. Los registros omitieron los secretos. | 1 / 1 |
| `8f949a59` | 1219 | Sin clave en 150 contextos de publicación registrados. Los registros omitieron los secretos. | 1 / 1 |

En los seis intentos de litek8s funcionaron el registro y la conexión.
Todos agotaron 300 segundos en la línea 86 con el Pod en Pending. El
controlador veía el montaje y el nodo solo veía un directorio. El
[despliegue simulado](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/testing-manifests/storage-csi/mock/csi-mock-driver.yaml#L86-L107)
omite la propagación bidireccional. Se mantiene la comprobación del
montaje en el nodo para evitar escrituras en un directorio vacío del
host. Repetir estos tres casos cuando el nodo vea la publicación real.
Ningún registro de preparación mostró la clave. Los reintentos durante
el arranque del Pod no demuestran la renovación periódica.

En 1217 con la corrección faltó un archivo de simulación para una
verificación auxiliar. Se comprobaron el catálogo y JUnit por separado.
Un entorno de 1219 carecía de un script de verificación y se detuvo
antes de la selección. Se ejecutó el caso una vez en un entorno nuevo.
En 1217 y 1218 los sockets residuales hicieron fallar las comprobaciones
posteriores en ambas compilaciones. La limpieza de la API y el desmontaje
terminaron correctamente.

### Rotación de tokens con CSI real

Los controles E-CSI independientes usaron `hostpath.csi.k8s.io` en lk2.
Cada uno usó un PVC RWO nuevo, un PV vinculado y un montaje ext4 real.
La escritura y lectura de un archivo funcionaron. La ServiceAccount
dedicada no tenía roles asignados ni montaje automático de tokens.
La API conservó el destinatario de prueba, distinto al de la API,
los 600 segundos de vigencia y el modo de entrega solicitado. Un
intermediario transparente en la máquina virtual comprobó la presencia
de los campos. La rotación se verificó en memoria sin guardar los tokens.

| Compilación | Configuración | Preparaciones | Publicaciones | Clave en secretos | Clave en contexto | Código |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `a0e9e2b0` | Sin solicitudes | 1 | 1 | 0 | 0 | 0 |
| `a0e9e2b0` | Secretos | 1 | 1 | 0 | 0 | 1 |
| `a0e9e2b0` | Contexto | 1 | 1 | 0 | 0 | 1 |
| `8f949a59` | Sin solicitudes | 1 | 1 | 0 | 0 | 0 |
| `8f949a59` | Secretos | 1 | 2 | 2 | 0 | 0 |
| `8f949a59` | Contexto | 1 | 1 | 0 | 1 | 0 |

Ninguna preparación llevó la clave. En 75 segundos el caso de secretos
inicial no repitió la publicación. Con la corrección, el controlador
recibió un token distinto tras 60,019 segundos con el mismo Pod,
contenedor, montaje y archivo. Se restauraron la política y el socket.
Se eliminaron los montajes de la carga y los objetos de almacenamiento.
Quedaron directorios vacíos hasta eliminar las máquinas virtuales.
El control negativo conservó el controlador registrado sin solicitudes
de tokens. Estas comprobaciones demuestran la entrega y renovación
reales por separado de las tres pruebas con el simulador.

### Protección de VolumeAttributesClass

Las [pruebas de bloques y sistemas de archivos](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volume_modify.go#L276-L385)
exigen protección desde la creación, durante la modificación del PVC
y mientras un PV retenido use la clase. El [controlador de cada prueba](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi.go#L291-L306)
usa hostpath 1.17.1 con ControllerModifyVolume, provisioner 6.3.0
y resizer 2.2.0. Ambos componentes habilitaron VolumeAttributesClass.
Cada intento se ejecutó por separado en el entorno E-CSI.

| Compilación | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `a0e9e2b0` | 1276 | Se aprovisionó el PV de bloques. Faltó protección en ambas clases. Falló en la línea 288 antes de crear el Pod. | 1 / 1 |
| `a0e9e2b0` | 1321 | Se vinculó el PV de sistema de archivos. Mismo fallo en la línea 288. | 1 / 1 |
| `37fb0b32` | 1276 | Ambas clases protegidas al crearlas. El Pod usó el dispositivo `7:0` en `/mnt/volume1`. Pasaron la modificación y la retención. | 0 / 0 |
| `37fb0b32` | 1321 | Ambas clases protegidas al crearlas. El Pod montó el sistema de archivos. Pasaron la modificación y la retención. | 0 / 0 |

En ambas repeticiones el PVC pasó por InProgress hasta alcanzar la clase
solicitada. La clase se conservó al eliminar el PVC y retener el PV.
Desapareció tras eliminar el PV. Pasaron la verificación en vivo, la
validación estricta, la revisión del entorno y el desmontaje. No quedaron
volúmenes, conexiones ni clases de prueba. Quedaron sockets inactivos
hasta eliminar las máquinas virtuales. Se trasladan 1276 y 1321 de H01 a
E37 y E38 respectivamente. Ambas selecciones exactas pasaron la validación
sin clúster antes y después del traslado.

Los controles independientes de la API usaron un PVC Pending y un PV
Retain sin vincular y sin carga. En `a0e9e2b0` ambas clases habían
desaparecido tras cinco segundos pese a mantenerse las referencias.
En `37fb0b32` hubo primero un fallo de permisos del lanzador. En un
entorno nuevo se mantuvieron las dos clases en eliminación con el
finalizador tras cinco segundos. GET devolvió 404 antes de 5,5 segundos
tras retirar cada referencia. Ambos controles terminaron con código 0.

### Evaluación para la publicación

- `05d57188` aplica la [validación de solicitudes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/apis/storage/validation/validation.go#L559-L582) en la admisión y antes de la emisión. La prueba aceptaba destinatarios predeterminados duplicados. Conviene publicarlo para evitar entregas ambiguas. Riesgo bajo para controladores válidos. Una configuración antigua incorrecta puede bloquear la publicación del volumen.
- `773631e1` entrega las [credenciales del Pod](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/csi_mounter.go#L363-L421) en el campo elegido al publicar sistemas de archivos persistentes e integrados. Tres pruebas detectaron la ausencia de tokens y un atributo suplantado que llegaba a la preparación. Conviene publicarlo para montajes autenticados. Riesgo moderado porque el contexto del volumen puede aparecer en los registros. [Limita la administración de controladores](../kubernetes-integrations.md) y usa secretos de preferencia. Actualiza el servidor y el agente.
- `8f949a59` renueva las publicaciones existentes de sistemas de archivos solo si lo solicita el controlador. Dos pruebas detectaron que se ignoraba la opción. Conviene publicarlo para evitar que caduquen las credenciales de Pods de larga duración. Riesgo moderado por la latencia y las llamadas adicionales. Los controladores deben admitir publicaciones repetidas del mismo montaje. Si fallan, se conserva la publicación y se reintenta a los diez segundos.
- `37fb0b32` protege [todas las referencias a la clase](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/volume/vacprotection/vac_protection_controller.go#L428-L453). Faltaba el finalizador en la prueba de creación. Conviene publicarlo para conservar la clase durante la modificación y la retención del PV. Riesgo moderado por la demora al eliminar y las búsquedas periódicas durante el bloqueo. Revisa las referencias obsoletas antes de eliminar volúmenes retenidos.

Pasaron juntas las 146 pruebas específicas de Rust en el árbol final.
En Linux pasaron ocho pruebas en `8f949a59` y diez en `37fb0b32`,
incluidas las dos de protección de clases. Se aplazó la batería completa.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `a0e9e2b0` | `0e4bed9d9a508584d3bc8d5fd51c1a80b2756423` | `f9789c091d78b653e4dd3aca363ebe7738deba90ae0f965dcc9f94ca40d09c40` |
| `8f949a59` | `880d7e67740506de151449fa18f377426f234ae3` | `1d84ce69321cecb76bd0e6ab8e818aaf78f0166ca3f7475e3201ab61756bba44` |
| `37fb0b32` | `6a853776ebc5abb482855b29cbf4348d8476ab1c` | `730e0c23dcbef948ccc91c32bbc867bd34887f8def5e8426a21d690753beb3ab` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| B06 343 | `/var/tmp/lk-r9-b06.jgdm3Cxo/CONTENTS.sha256` | `2d0c5579d6925a4d39a814f2394a66602f5812ecfe507ec3073bae82a6235a1d` |
| Estándar 1217–1219 | `/var/tmp/lk-stock-token.JtBLJBKF/CONTENTS.sha256` | `f41b9d90cfc1984263e4c175bcf3d0fcf421d7793e55e8bbdd997a6f7ebfcac2` |
| E06 1217 a0e9e2b0 | `/var/tmp/lk1217.bllzu4By/CONTENTS.sha256` | `2736dd70a5221c976d98f9ba0a87ecd031a3707dc102234af793b40fb00cd98b` |
| E09 1218 a0e9e2b0 | `/var/tmp/lk13a-r9-1218.7rv8ilIb/CONTENTS.sha256` | `c5478534ea3c3b9e1034375f6e64ec221c103e20ce6af93882ad5c038a6635fd` |
| E06 1219 a0e9e2b0 | `/var/tmp/lk-1219.IBdXKTRn/CONTENTS.sha256` | `8a691fb0ba921155cb9c6d5edd2ed22fc7fe700a7b6358d00dc785e9b80b3efb` |
| E-CSI a0e9e2b0 | `/var/tmp/lkidentity.3imdfmR5/CONTENTS.sha256` | `c5e3e42c49d3fbd1b07c0b7a887ed504cefb7ad8a883c8014953fb91f92f5066` |
| Linux 8f949a59 | `/var/tmp/lk-8f949a59-unit.bNYc3T6P/CONTENTS.sha256` | `2fe930663289985a8329a9363ab273cf7c97b7aac7c6e233a543032df16210fc` |
| PGO 8f949a59 | `/var/tmp/lk13a-8f949a59.3McYlaRJ/CONTENTS.sha256` | `700e88e1b9c54ea581c9923bf623911d0d6c8f0a60a933305e1b2c82828d36f9` |
| E06 1217 8f949a59 | `/var/tmp/lk1217-fixed.AD6aC8Ph/CONTENTS.sha256` | `16133fd06b15c461a1dc2dc4769731dbfe61f9487e21c91a8fb28ef577edd687` |
| E09 1218 8f949a59 | `/var/tmp/lk13a-8f949a59-1218.FDgToUV9/CONTENTS.sha256` | `60d7e5231536bb1ff636e626e8fbdf734bd2e0f976c0ab9d8b0779a45e2623d6` |
| E06 1219 8f949a59 | `/var/tmp/lk-1219-8f949a59.lHaazd3Q/CONTENTS.sha256` | `e830e7b09d915bf8017027913f939c82af0807572f3c6bb2b5265e9b5de6068e` |
| E-CSI 8f949a59 | `/var/tmp/lkidentity-8f.wtTu86Td/CONTENTS.sha256` | `83398f3083814a81d0cbb39ca5968baae6a52684c8f66a436d928c928db5e4d8` |
| VAC a0e9e2b0 | `/var/tmp/lk-vac-a0.gbHSIJj3/CONTENTS.sha256` | `72aeb52f296e0b1bde256f5fe267e2d4b73cdd2ee8653e1fc202e7f511e70406` |
| H01 1276 a0e9e2b0 | `/var/tmp/lk-1276-a0.poj5GIoh/CONTENTS.sha256` | `d94cd00b34e9626abad2314a8a3886969b8c97c5f56f7a87a380ef918624f1a1` |
| H01 1321 a0e9e2b0 | `/var/tmp/lk1321.RRFLyae9/CONTENTS.sha256` | `0f13f5448d6d79bfbd7736aadcc20d2c4f2cd8f8e03c84d4706c13adefdecd44` |
| Linux 37fb0b32 | `/var/tmp/lk-37fb0b32-unit.tRLuHhzZ/CONTENTS.sha256` | `07fe162fc3daaaa9f50f8b200d8b2788000a1582fd4d0bce68b8bec825b5a056` |
| PGO 37fb0b32 | `/var/tmp/lk13a-37fb0b32.KsjliXy7/CONTENTS.sha256` | `f75e92182697e2dd7725f4fb0bea2fad9b917de1e1abbac40467a016ec24e2c2` |
| VAC 37fb0b32 | `/var/tmp/lk-vac-37.hz6Q6JMs/CONTENTS.sha256` | `61622c1b739b8039efee8cf1c528a7b6c1543eb74343c4421e1786b8f5227b26` |
| H01 1276 37fb0b32 | `/var/tmp/lk13a-37fb0b32-1276.Rp4k6SoG/CONTENTS.sha256` | `8a6e343c4198184e8de63f51f7f82367e489fa4fc90b87ec425ea84a94aac092` |
| H01 1321 37fb0b32 | `/var/tmp/lk1321-37.VAkgAkht/CONTENTS.sha256` | `f2a60b1138326d16eeb7d8b0d19841b1c21f7a41ecc20199fc1d124776b5d3b4` |
| B06 343 37fb0b32 | `/var/tmp/lk-r9-343.GzhYkXtB/CONTENTS.sha256` | `b7878d645b8c8f283142b5cb633bca4fb1653dafbce6d6c287e5f849164240dd` |

### Décimo punto de control

**967 casos distintos han pasado entre revisiones de litek8s.** Los
dos éxitos nuevos son 1276 y 1321. De los 219 éxitos de la campaña,
113 coinciden con los 861 [éxitos históricos](../../../compat/NONCONFORMANCE.md)
acreditados.

| Ámbito | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrado | 821 | 352 | 1173 |
| Ampliado | 146 | 155 | 301 |
| Subtotal planificado | 967 | 507 | 1474 |
| Revisión | 0 | 1270 | 1270 |

La cola P0 del plan tiene 33 fallos sin éxito registrado, 12 integrados
y 21 ampliados. No quedan omisiones P0 del plan sin éxito registrado.
En revisión hay 16 fallos P0 y 78 omisiones P0. No se ha aceptado
ninguna exclusión para la publicación. En `37fb0b32` solo se ejecutaron
las pruebas originales 1276 y 1321. Quedan 2742 casos sin verificar en
esa compilación.

## 2026-12-29 · Volúmenes efímeros genéricos y cambios de conexión CSI

El control B06 para 343 terminó con código 2 antes del arranque. Otras
dos máquinas virtuales usaban 1,813 CPU. Fedora registró 25,177 CPU
libres frente al mínimo de 26,6 y un 0,75 % de presión de CPU frente
al límite del 0,1 %.

### Cambios de conexión CSI

Cada [prueba original con el simulador](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_attach_volume.go#L64-L225)
usó un ID, v1.37.3, semilla 137003 y un ejecutor. Los códigos
corresponden al ejecutor y a `--check-live`. La referencia usó kubeadm
estándar. Las ejecuciones de litek8s usaron el entorno integrado con
crun y el controlador de la prueba.

| Compilación | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `37fb0b32` | 1176 | Sin CSIDriver existía una conexión sin estado de conexión, error ni evento FailedAttachVolume. La consulta del nombre calculado devolvió NotFound en la línea 199. | 1 / 1 |
| `37fb0b32` | 1181 | La conexión se completó. Solo el controlador vio el montaje. La línea 134 agotó 420 segundos esperando el nombre calculado. | 1 / 1 |
| `37fb0b32` | 1180 | El Pod asignado rechazó el origen efímero. No apareció ninguna PVC, PV ni conexión. El arranque agotó 300 segundos en la línea 88. | 1 / 1 |
| Estándar v1.37.3 | 1176 | FailedAttachVolume tras 120 segundos. El Pod arrancó al aparecer el controlador con la conexión desactivada. | 0 / 0 |
| Estándar v1.37.3 | 1181 | El controlador cambió de true a false. La conexión desapareció unos 55 segundos después. | 0 / 0 |
| Estándar v1.37.3 | 1180 | La PVC generada tenía al Pod como controlador y se vinculó. El consumidor montó el volumen conectado. | 0 / 0 |
| `903250ae` | 1180 | El Pod controlaba la PVC vinculada. Se resolvió un error de conexión inicial. Solo el controlador vio el montaje y el consumidor agotó el tiempo en la línea 88. | 1 / 1 |

Los tres nombres estándar coincidieron con los hashes previstos. Las
dos primeras limpiezas pasaron. Tras 1180 quedaron un PV Released y
una conexión en proceso de borrado en el entorno de referencia. La
limpieza final terminó con código 1. Las cuatro selecciones de litek8s
limpiaron los objetos de la API pero dejaron un socket del simulador y
falló la verificación del entorno. El desmontaje liberó las máquinas y
los puertos en todos los entornos. Ningún cambio de política llegó a
ejecutarse en las pruebas originales de litek8s. Mantener el control
de montaje del nodo para evitar sustituir el volumen por un directorio
vacío.

### Controles con CSI real

En ambas compilaciones el control RWO explícito montó el volumen y leyó
el archivo escrito. En `37fb0b32` la misma plantilla de 64 MiB en un Pod
no produjo ninguna PVC en 45 segundos. Se asignaron tanto el Pod positivo
como el que coincidía con una PVC ajena. Ninguno montó datos.

En `903250ae` el controlador generó la PVC con el propietario, la
etiqueta, la anotación y el tamaño correctos. Al eliminar el Pod se
eliminó su almacenamiento. La colisión quedó sin asignar durante 45
segundos con FailedScheduling. Ambas compilaciones conservaron las
identidades de la PVC y del PV ajenos, el identificador del volumen,
el inodo y el contenido de control. En la compilación corregida un
intérprete de preparación terminó con código 143 durante la limpieza.
Se reiniciaron los auxiliares tras verificar la propiedad. Pasaron el
desmontaje y el control de puertos. Estos controles no acreditan casos
de la suite original.

### Instantáneas de volúmenes efímeros genéricos

Los dos [patrones de instantánea](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/snapshottable.go#L154-L249)
tenían 159 entradas sin motivo en la muestra de CI. La prueba espera
el éxito del Pod de origen y toma una instantánea de su PVC generada.
Comprueba los campos, el arranque tras restaurar y la política de borrado
del contenido. Omite expresamente la comparación de bytes. Cada entorno
E-CSI nuevo usó una clase CSI predeterminada, los CRD y el controlador
de instantáneas v8.2.0, el controlador hostpath v1.17.1 de la prueba
original y su snapshotter v8.6.0.

| Compilación | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `37fb0b32` | 1357 | Delete. Sin PVC de origen ni montaje en lk3. La línea 173 agotó 900 segundos. | 1 / 1 |
| `37fb0b32` | 1359 | Retain. Mismo fallo en lk1. Un socket del controlador persistió hasta el desmontaje. | 1 / 1 |
| `903250ae` | 1357 | Ambas PVC controladas por sus Pods se vincularon y montaron. Instantánea Ready. Se eliminaron el contenido y la clase. Dos PVC seguían en proceso de borrado en la última muestra. | 0 / 0 |
| `903250ae` | 1359 | Se montó la restauración. El contenido retenido persistió hasta cambiar a Delete. Quedaron dos PV Released. | 0 / 0 |
| `903250ae` | 1357 | Repetición con 240 segundos de espera. Las PVC desaparecieron a los 43 y 50 segundos. Persistieron ambos PV Released. | 0 / 0 |

En la primera ejecución corregida con Delete, la preparación terminó
con código 143 y se reanudó tras verificar la propiedad antes de desplegar
el controlador. La limpieza repetida terminó con código 2 y el resultado
global fue 1. En ambos PV solo quedó el finalizador del aprovisionador
externo. No acreditar ninguna de las dos instantáneas hasta verificar la
limpieza completa. Conservar el finalizador para proteger los datos.

### Recuperación de la preparación CSI

Cada [prueba de preparación](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_node_stage_error_cases.go#L49-L202)
tuvo 23 éxitos en las tareas lentas de la muestra. El simulador original
carece de propagación bidireccional. Ambos Pods agotaron 300 segundos
en la línea 179. Cada traza contenía una llamada de retirada de
publicación y otra de desmontaje del área de preparación. Pasaron la
limpieza de la API y el desmontaje.

| Compilación | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `903250ae` | 1210 | Pasaron los 151 pares de preparación y publicación. Solo el controlador vio el montaje. Un socket residual en lk2 impidió verificar el entorno. | 1 / 1 |
| `903250ae` | 1213 | Tres respuestas InvalidArgument seguidas de 146 pares correctos. Faltó el montaje en el nodo. Pasó la verificación del entorno. | 1 / 1 |

### Vinculación inmediata y aislamiento

Las [pruebas efímeras](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/ephemeral.go#L183-L345)
tuvieron 44 éxitos por ID en la muestra de CI. Faltaba acreditar el
almacenamiento real en los resultados previos. Los tres casos verificaron
cuatro cadenas completas de UID de Pod, PVC, PV y conexión con montajes
ext4 reales.

| Compilación | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `903250ae` | 1365, 1366, 1369 | Solo lectura en lk3, lectura y escritura en lk2 y dos Pods simultáneos con PVC, volúmenes, identificadores y raíces de montaje distintos. | 0 / 0 |

La prueba de dos Pods comprobó la ausencia en el segundo montaje del
archivo creado en el primero. Desaparecieron los objetos de la carga
y los montajes. Quedaban tres entradas de socket antes de descartar
las máquinas. Pasaron las comprobaciones estrictas, la verificación
del entorno y el desmontaje.

### Correcciones y evaluación para publicación

- `e5158dcf` cierra una vía de lectura del nodo detectada al investigar
  1180. Una prueba obtuvo una PVC ajena por coincidencia del nombre
  generado. Ahora la consulta de PVC y PV exige el espacio de nombres
  del Pod y su UID de controlador. Pasaron las 41 pruebas específicas.
  Conviene publicar este cambio por separado. El riesgo es bajo porque
  las referencias explícitas a PVC no cambian.
- `903250ae` implementa el [ciclo de vida de la PVC efímera genérica](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/volume/ephemeral/controller.go#L244-L309).
  La prueba inicial falló por falta de PVC. El controlador copia la
  plantilla mediante admisión y cuotas de PVC, comprueba la revisión
  del Pod al crear la PVC y delega su borrado en la recolección de
  objetos dependientes. La planificación, la vinculación y la
  publicación verifican la propiedad. Las 280 pruebas incluyeron rechazo
  por cuota, recuperación tras colisión, resincronización y limpieza.
  Pasaron ocho pruebas específicas en Linux. Conviene publicarlo para
  cargas que necesitan almacenamiento temporal aprovisionado. El riesgo
  es moderado. Los Pods pendientes pueden asignar discos al actualizar.
  Revisar las cuotas y las políticas de recuperación y actualizar juntos
  el servidor y los agentes.
- `41838ecf` añade cobertura para 1176 y 1181. La prueba cubre tanto
  un controlador tardío como el reemplazo de uno que exigía conexión.
  La publicación continúa sin metadatos obsoletos cuando la conexión
  pasa a ser opcional. La conexión existente se conserva hasta que el
  nodo confirma la limpieza. Los nombres únicos protegen al reemplazo
  frente a escrituras tardías de estado. Pasaron las 281 pruebas
  específicas. Esta prueba no añade riesgo en ejecución y ninguno de
  los dos casos originales se acredita como aprobado.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `37fb0b32` | `6a853776ebc5abb482855b29cbf4348d8476ab1c` | `730e0c23dcbef948ccc91c32bbc867bd34887f8def5e8426a21d690753beb3ab` |
| `903250ae` | `08aafa9977848ed563b530ce945a26a3df20c564` | `8ab23390eef4b00d2cb23c698abf3296db678d5cd606a5c0b43821df94a9f82f` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| B06 343 | `/var/tmp/lk-r10-343.rE2JHy0l/CONTENTS.sha256` | `8ddcf7954513cb50dd4b0ef79b68ea3b64280f6865aa3fd6e6b9337925a54935` |
| Estándar 1176, 1181, 1180 | `/var/tmp/lk-stock-r10.bEEBri85/CONTENTS.sha256` | `6fc1a1de12a5d259fead5989a3ba695cbd1f1ce85e9fd0b9b6879a45c7bc5e1d` |
| E09 1176 37fb0b32 | `/var/tmp/lk1176.IUnuGHJh/CONTENTS.sha256` | `575c4e0a7712c4636b6e7736776ffc34c8636ab3dccc3224ca07e7cebd8ae7b1` |
| E09 1181 37fb0b32 | `/var/tmp/lk1181.8xBEUeLv/CONTENTS.sha256` | `4d3413c85ca9c658bc3e1a53b7382593d88f41d048e1fad83ea041ed9369fa66` |
| E09 1180 37fb0b32 | `/var/tmp/lk13a-37fb0b32-1180.TwQAockj/CONTENTS.sha256` | `643874700888c83c39b3dd0233922a485b7779356e39b1763d25cec0f3333d4e` |
| E-CSI 37fb0b32 | `/var/tmp/lkephemeral.FfVZjUVm/CONTENTS.sha256` | `66e8b99be140e086b7417f2fab4560474a648015f3f2fa270698c76213523204` |
| Linux 903250ae | `/var/tmp/lk-903250ae-unit.y7rSQEcs/CONTENTS.sha256` | `c592124abc20a31882474f5608b6fc2ef8ed53abf0f12d04dd1c6b634977256a` |
| PGO 903250ae | `/var/tmp/lk13a-903250ae.uJT9XnEb/CONTENTS.sha256` | `0a46c45484b283aebcc6d9e445aa3ed1041d56fa20589ad6970afe2748f69735` |
| H01 1357 37fb0b32 | `/var/tmp/lk1357.wh2rZDWj/CONTENTS.sha256` | `7ef639980b56689919ab83310a9c77c833fa9ecd643bd07aac842adaa6384489` |
| H01 1359 37fb0b32 | `/var/tmp/lk1359.lENAFdn4/CONTENTS.sha256` | `881862d7ab98f317e88be6f5f7f9453d87f1515c4d595ddd0cab31b44cd0d982` |
| E09 1180 903250ae | `/var/tmp/lk13a-903250ae-1180.sMmGMEli/CONTENTS.sha256` | `288fe1168fadc3b0ee478a79aeb5286f143bdaf0fb8d92b6105dcc6cdd6f80fe` |
| E-CSI 903250ae | `/var/tmp/lk-eph-903250ae.xYxqEk7J/CONTENTS.sha256` | `9e477b1f1a997d31efe2c1f45fcc727de5bdb2308053da2e7e954ef9999bc1c2` |
| H01 1357 903250ae | `/var/tmp/lk1357-fixed.Lq7YwCje/CONTENTS.sha256` | `6b1071686c57d434bb740c72ac0001394ea8dfd4db9146dd562669d0db7c89f8` |
| H01 1359 903250ae | `/var/tmp/lk1359-903250ae.QFVcmigW/CONTENTS.sha256` | `4e87aac0053cd403253ef3580cb76aaa7353264147232a16f69a750504f4a305` |
| E09 1210 903250ae | `/var/tmp/lk13a-903250ae-1210.4nHCd779/CONTENTS.sha256` | `fd6acc31e9c56fd2b0ac592e9d3eb41bde51b5a78842334ffddfe37fd6004518` |
| E09 1213 903250ae | `/var/tmp/lk1213.cehY3uP5/CONTENTS.sha256` | `d820adb261731150ac7c8693fac316e9f44e3aa11c03d453c6d24efbf8bb4168` |
| CSI 1357 drain 903250ae | `/var/tmp/lk1357-drain.fQt26SeZ/CONTENTS.sha256` | `4a6cc4dd385a9f23df4368045a9487e7a10dfeafa9ae765970cd009f6d58f486` |
| CSI 1365,1366,1369 903250ae | `/var/tmp/lk-r11-immediate.jAjUjqgj/CONTENTS.sha256` | `8f3ad6fe1e88706af517cf5320243c541eb07c1e31ef2704e0fc6ed4d7c09559` |

### Undécimo punto de control

**970 candidatos distintos de litek8s, 720 exclusiones y 1054 casos abiertos.**
Los tres nuevos son 1365, 1366 y 1369. De los 222 éxitos de la campaña,
113 coinciden con los 861 [éxitos históricos](../../../compat/NONCONFORMANCE.md)
acreditados. El plan conserva la ruta original incluso para las exclusiones.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrado | 821 | 352 | 1173 |
| Ampliado | 149 | 155 | 304 |
| Subtotal planificado | 970 | 507 | 1477 |
| Revisión | 0 | 1267 | 1267 |

La [revisión de alcance](#candidatos-de-regresión-y-alcance) deja abiertos
49 fallos P0 y 12 omisiones P0. El plan incluye 12 fallos integrados y
21 ampliados. Quedan en revisión 16 fallos y 12 omisiones tras 66 decisiones
de alcance sobre casos P0 omitidos. Las instantáneas y el simulador no
suman éxitos. El control de conformidad independiente sigue sin cambios.

## 2026-12-29 · Limpieza de almacenamiento y fallos de Jobs

Cada selección usó Kubernetes v1.37.3 sin cambios, un proceso y la semilla
137003. Los dos códigos de cada fila corresponden al ejecutor y a
`--check-live`. En Fedora se usaron tres invitados aislados con crun,
1 CPU y 512 MiB cada uno. Los invitados CSI tenían discos de 48+8 GiB y
una clase CSI predeterminada. En las pruebas de bloque y de sistemas de
archivos con vinculación tardía falló la verificación de la nueva imagen
descargada. Se usó la copia en caché con el resumen fijado.

### Dispositivos de bloque efímeros y vinculación tardía

La [suite de volúmenes efímeros](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/ephemeral.go#L183-L345)
registró 44 éxitos de referencia por ID. Las once solicitudes tenían el
UID exacto del Pod controlador, un PV vinculado y la asociación y montaje
o dispositivo del controlador de la prueba. Los casos de bloque comprueban
la publicación del dispositivo y omiten la comparación de archivos visibles.

| Versión | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `e67c45d9` | 1361, 1363, 1364 | Un dispositivo de bucle de escritura en lk2, dos en un Pod en lk3 y dispositivos distintos en dos Pods en lk1. Se liberaron los cinco. | 0 / 0 |
| `e67c45d9` | 1370, 1371, 1373, 1374 | Montajes de solo lectura y de escritura, dos volúmenes en un Pod y dos solicitudes independientes en lk2. El segundo Pod no vio el marcador del primero. | 0 / 0 |

Los objetos se eliminaron sin intervención. Quedaron tres y cuatro rutas
de sockets respectivamente hasta destruir los invitados desechables.
Se liberaron todos los procesos y puertos de la prueba.

### Limpieza de instantáneas tras la vinculación

Los [intentos iniciales](#instantáneas-de-volúmenes-efímeros-genéricos)
dejaron volúmenes Released tras detenerse el controlador. Se repitieron
ambas políticas en entornos E-CSI nuevos con CRD y controlador de
instantáneas v8.2.0. Las pruebas instalaron hostpath v1.17.1 y snapshotter
v8.6.0. Las cuatro solicitudes tenían el Pod propietario correcto y montajes
CSI reales en lk3.

| Versión | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `f73e68af` | 1357 | Delete. Instantánea lista y origen correcto de restauración. La primera comprobación no encontró objetos ni montajes de prueba en 1,266 s. | 0 / 0 |
| `f73e68af` | 1359 | Retain. El contenido sobrevivió a la eliminación de la instantánea hasta cambiar a Delete. La primera comprobación no encontró objetos ni montajes en 33 espacios de nombres de montaje en 1,242 s. | 0 / 0 |

Los PV, PVC y asociaciones de origen y restauración desaparecieron sin
forzar la eliminación. En cada ejecución quedó una ruta de socket del
controlador hasta destruir el invitado. Ninguna prueba compara los bytes
restaurados.

### Ampliación de sistemas de archivos y límite de bloques

| Versión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `f73e68af` | 1362, 1367, 1372 | El API rechazó la ampliación de 1362 en ephemeral.go:262. Ambos casos con sistema de archivos montado pasaron con FileSystemResizeSuccessful y capacidad de 1 a 1025 MiB. | 1 / 1 |

1362 llegó a un Pod en ejecución con un dispositivo de bloques de 1 MiB
(7:0). Se mantiene la restricción a sistemas de archivos. El
[controlador](https://github.com/kubernetes-csi/csi-driver-host-path/blob/v1.17.1/pkg/hostpath/controllerserver.go#L717-L755)
de hostpath v1.17.1 actualiza los metadatos de tamaño y el
[nodo](https://github.com/kubernetes-csi/csi-driver-host-path/blob/v1.17.1/pkg/hostpath/nodeserver.go#L435-L484)
comprueba la ruta. Una capacidad declarada mayor por sí sola no demuestra
que el dispositivo haya crecido. Se liberaron los seis PVC, tres PV, tres
adjuntos, seis espacios de nombres, montajes y dispositivos de bucle.
Quedaron tres rutas de sockets hasta el desmontaje del entorno. Solo
se acreditan 1367 y 1372.

### Referencia del controlador de Jobs

Cada [caso de Job](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/job.go)
registró 44 éxitos de referencia. B19 ejecutó los cuatro ID juntos.
Se eliminaron los cuatro Jobs y los ocho Pods durante la limpieza.

| Versión | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `903250ae` | 121, 133, 134, 139 | Fallaron los cuatro. El controlador integrado creó dos Pods para un gestor externo. Cuatro Pods indexados carecían de contadores y failedIndexes era 0-1. El reemplazo se solapó con la eliminación durante 5,34 s. Un Job suspendido omitió ready durante 900 s. | 1 / 1 |

### Auditoría del alcance de regresión

Las 298 decisiones nuevas conservan los resultados originales y anotan
el requisito de reapertura en el [registro de alcance](../../../compat/nonconformance-scope-v1.37.3.csv).

- 38 casos necesitan un SSD SCSI de GCE con sistema de archivos. Para 34,
  los 22 informes seleccionados por ID registraron esa omisión exacta.
  Cuatro también requieren SELinux. La condición existe en v1.33.13 y v1.37.3.
- 42 combinaciones de NFS e iSCSI integrados no alcanzan la comprobación
  por las capacidades del controlador o el patrón de la prueba.
- 91 casos requieren un complemento de registro, espacios de nombres de
  usuario, SELinux activo o métricas de volúmenes y detección de conflictos.
  Los controles 1331–1334 demostraron recuperación con SELinux inactivo.
  El control negativo sin etiqueta 1137 sigue abierto.
- Nueve dependen del proceso kubelet por nombre, su diario, kube-proxy
  o las cadenas KUBE-* del cortafuegos. En 559 pasaron las cinco
  comprobaciones independientes en el espacio de nombres del agente real,
  pero falló la búsqueda del proceso original.
- 71 necesitan funciones opcionales. Se revisaron los [valores predeterminados](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/features/kube_features.go)
  y las rutas locales del API y del agente para UID de archivos de volúmenes
  atómicos, elección coordinada, API de Workload y PodGroup, contabilidad
  de recursos DRA, estado de grupos y llamadas opcionales al nodo. El
  control 1001 sin modo explícito sigue abierto.
- 47 necesitan operaciones de almacenamiento fuera del perfil documentado.
  Cuatro amplían dispositivos de bloques (1250–1252 y 1362). Los otros 43
  requieren dispositivos de bloques locales o formateo. Siguen abiertos
  los controles negativos 2025, 2026, 2064 y 2065.

### Correcciones de almacenamiento y evaluación para publicación

- `e67c45d9` rompe un ciclo de eliminación reproducido con un finalizador
  en primer plano durante la auditoría de volúmenes efímeros. Sin plazo de
  gracia y tras liberar CSI, el Pod propietario deja de retener la solicitud
  generada. Las referencias explícitas siguen protegiendo el almacenamiento.
  El bloqueo se reprodujo en una prueba específica. Se recomienda publicar
  para evitar limpiezas bloqueadas. Riesgo moderado si se libera antes de
  tiempo. Pasaron las 65 comprobaciones específicas.
- `0f663467` retira una reserva CSI pendiente cuando aparecen los UID
  exactos del Pod asignado y de la solicitud. Conserva las demás reservas
  y el finalizador del aprovisionador externo. Se recomienda publicar para
  evitar volúmenes abandonados al detener controladores temporales. La
  escritura adicional y la recuperación anticipada conllevan riesgo moderado.
  Pasaron las 191 comprobaciones específicas.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `903250ae` | `08aafa9977848ed563b530ce945a26a3df20c564` | `8ab23390eef4b00d2cb23c698abf3296db678d5cd606a5c0b43821df94a9f82f` |
| `e67c45d9` | `f8ae25f897085c9a90b2ac84554067c53e861318` | `cf5abc06d70611841e626865688f9851b9c1a5e5d6f063a6473d47c46d1c1b5c` |
| `f73e68af` | `e4f5e7ce638701b45936a1340a1e8fcb2d0396fd` | `b3bc4a81b2817c4a2ee674129618ed8dfc3f07583a79af84f1f1358a516b833e` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| B19 121,133,134,139 903250ae | `/var/tmp/lkb19.GHmw54QI/CONTENTS.sha256` | `6398ecb3ed47ea3fd812e5147ad7d60708d1823190b3bc05f9b961463f39db06` |
| PGO e67c45d9 | `/var/tmp/lk13a-e67c45d9.wVzgQ4EP/CONTENTS.sha256` | `fcfc51642b32c2a86bfe80232d65638b3db9367ec497022ae4ea3c86619f593b` |
| CSI 1370,1371,1373,1374 e67c45d9 | `/var/tmp/lk13a-e67c45d9-late.HhsI9fx1/CONTENTS.sha256` | `9368fb7206f8956818ca7980cf978df8a008e3a755c674c3e4fd277a8f8ce8ba` |
| CSI 1361,1363,1364 e67c45d9 | `/var/tmp/lk-r11-block.Q2CSPxUS/CONTENTS.sha256` | `60d8d1221ce6cc3f1db701ec9b3015a741e4c407c42138f2f28e77f76ae34b8c` |
| PGO f73e68af | `/var/tmp/lk13a-f73e68af.p05JmxAh/CONTENTS.sha256` | `eb82c4dfc1474d4db8e5505d15327fb6ba203b92abe28eb21f387c72f1f0479b` |
| CSI 1357 drain f73e68af | `/var/tmp/lk1357-f73.hDiN4C52/CONTENTS.sha256` | `9bf86e41ba463d35fcc6b9eccf6fa4bf30ad5cf2941d848177effdbbb3dae99b` |
| CSI 1359 drain f73e68af | `/var/tmp/lk1359-f73.HBZCGUJK/CONTENTS.sha256` | `672974fe506390b1cf47c7b711fdd09b87def5740ecd3e736ae1a6b0c2ed6c4c` |
| CSI 1362,1367,1372 f73e68af | `/var/tmp/lk-expand.Gemm03hT/CONTENTS.sha256` | `f2eb734180b76ea0cd89f654f8b4167da9c2d9c9b3c1be8fa958e76acbf2e44f` |

### Duodécimo punto de control

**981 candidatos distintos de litek8s, 1018 exclusiones y 745 casos abiertos.**
Los nuevos candidatos son 1357, 1359, 1361, 1363–1364, 1367 y 1370–1374.
De los 233 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md) acreditados.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrado | 821 | 352 | 1173 |
| Ampliado | 160 | 155 | 315 |
| Subtotal planificado | 981 | 507 | 1488 |
| Revisión | 0 | 1256 | 1256 |

La [revisión de alcance](#candidatos-de-regresión-y-alcance) deja abiertos
28 fallos P0 y siete omisiones P0. Siete fallos usan entornos integrados,
20 usan entornos ampliados y uno sigue en revisión con las siete omisiones.

## 2026-12-29 · Correcciones de controladores y reversión de recursos

Cada ejecución integrada en Fedora usó tres máquinas crun nuevas con
1 CPU, 512 MiB y dos discos de 8 GiB cada una. Las dos salidas corresponden
al ejecutor y a `--check-live` para v1.37.3 con un trabajador y semilla
137003. Se liberaron los objetos, los procesos y los 11 puertos del entorno.

### Repetición de casos de Job

Tras los [cuatro fallos](#referencia-del-controlador-de-jobs), se observaron
las [comprobaciones de Job](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/job.go)
y los UID de Pod durante la reconciliación.

| Revisión | IDs | Evidencia | Salidas |
| --- | --- | --- | --- |
| `18245ff7` | 121, 134, 139 | Se conservó el gestor externo sin estado ni Pods. Active/failed/terminating pasó de 0/0/1 a 1/1/0 con sustitución tras 5,51 s. Ready pasó de 0 por 1 y 2 y volvió a 0. | 0 / 0 |
| `d715b365` | 133 | Ambos índices tuvieron contadores 0 y 1. Cuatro Pods terminaron con código 1. El valor final de failedIndexes fue `0,1`. | 0 / 0 |

134 pasó las [comprobaciones de estado del Job](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/job.go#L500-L550).
El evento de borrado aún mostraba Running para el Pod original. No se
observó una fase terminal Failed en el propio Pod.

### Borrado predeterminado de ReplicationController

La [prueba del recolector](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apimachinery/garbage_collector.go#L446-L485)
también existía en v1.33.13 y tuvo 44 éxitos de referencia. La inspección
del binario confirmó la precondición de UID sin política de propagación.
La [estrategia de core/v1](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/registry/core/replicationcontroller/strategy.go#L58-L72)
deja huérfanos a los dependientes. Se siguieron los dos UID originales
de Pod en cada intento.

| Revisión | ID | Evidencia | Salidas |
| --- | --- | --- | --- |
| `f73e68af` | 40 | Ambos Pods conservaron la referencia y desaparecieron en los 5 ms posteriores al borrado del controlador. No quedaba ninguno a los 30 s. | 1 / 1 |
| `bc156823` | 40 | Se retiraron ambas referencias. Los dos Pods originales seguían presentes a los 30 s sin sustitución ni adopción. | 0 / 0 |

### Controles de reinicio de contenedores

Las [pruebas de redimensionamiento](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/pod_resize.go#L85-L255)
ya incluían reinicios en v1.33.13. Cada caso tuvo 24 éxitos exactos en CI.
Se verificaron cgroup v2, puntuación OOM, reinicios, estado y disponibilidad
tras la reversión.

| Revisión | IDs | Evidencia | Salidas |
| --- | --- | --- | --- |
| `18245ff7` | 751, 767, 780, 784 | CPU 20→25→20m o memoria 35→40→35 MiB. Cada aplicación se reinició dos veces. El contenedor de inicio se reinició dos veces en 780 y ninguna en 784. | 0 / 0 |

Se eliminaron los recursos extendidos temporales. Los recursos son del
contenedor. Cambiar los del Pod requiere admisión y gestión de cgroups
independientes.

### Evaluación para publicación

- `4783fa24` delega los Job con managedBy personalizado y valida el gestor
  inmutable. Publicar para evitar trabajo duplicado. Los usuarios que ya
  usan un valor personalizado necesitan su controlador activo. Pasaron
  las 60 pruebas específicas.
- `28cb697e` escribe cero en ready al suspender. Publicar para reflejar
  el estado correcto. Riesgo bajo. Pasaron las 21 pruebas de Job.
- `f73e68af` incluye el número de fallos por índice desde el primer Pod
  con cero. `d715b365` separa los pares adyacentes como el
  [formateador original](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/job/indexed_job_utils.go#L165-L179).
  Publicar por los metadatos de reintentos y la interoperabilidad.
  Riesgo bajo para clientes que comparan cadenas. El recuento aún
  depende del historial conservado. Pasaron 61 y 48 pruebas específicas.
- `d5453c87` reserva la plaza durante el borrado con sustitución Failed.
  `18245ff7` guarda los UID fallidos antes de liberar el finalizador de
  seguimiento y luego los suma al total. Publicar para evitar solapamientos
  y respetar el límite de reintentos. Riesgo moderado por escrituras
  adicionales y retraso del borrado si falla la actualización de estado.
  Sin periodo de gracia puede faltar el código de salida. Pasaron 67 y
  66 pruebas específicas.
- `bc156823` usa el finalizador de orfandad al borrar por nombre un
  ReplicationController core/v1 sin opción explícita. Publicar para
  prevenir la pérdida de Pods. Riesgo moderado para clientes que esperaban
  borrado en cascada por omisión. Solicitar Background o Foreground
  explícitamente. Pasaron las 30 pruebas específicas.

### Almacenamiento y funciones opcionales

Los [controladores integrados](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/in_tree.go#L102-L386)
ya incluían iSCSI y NFS en v1.33.13. La versión fijada registra NFS v3
por separado. Los 61 casos de iSCSI carecían de resultado específico en
toda la muestra de CI. Cada caso de NFS pasó entre 22 y 44 veces. Las
149 exclusiones requieren [almacenamiento nativo no admitido](../kubernetes-integrations.md#orígenes-de-volumen-no-admitidos)
o vinculación, incluso para PVC sin usar y controles negativos estáticos.
`f34bfdcc` permite seleccionar por separado 2328 y 2391. Comprueban el
[rechazo dinámico](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volumemode.go#L260-L295)
antes de la vinculación. Exigir prueba del rechazo además de Pending.

Las otras 18 decisiones requieren funciones opcionales del nodo, controlador,
API o almacenamiento. Los 159 informes carecían de resultado específico por
caso. Mantener separados gRPC en texto claro 854, salud desactivada 1112 y
operaciones predeterminadas del nodo 1001.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `f73e68af` | `e4f5e7ce638701b45936a1340a1e8fcb2d0396fd` | `b3bc4a81b2817c4a2ee674129618ed8dfc3f07583a79af84f1f1358a516b833e` |
| `18245ff7` | `884a2c6388026dde9157af2c99e87d986edb4098` | `af640f39c686b90c71699ab0af40fa3fa6f3ecd9e8a0ac510ca3f63ba4e95731` |
| `d715b365` | `3563ee87c98c0fef6e30e7543afd4d585be2dbef` | `385de64942c91454b19cc3ba5184fa3584f422f5310a2dbe1be4bca952425a90` |
| `bc156823` | `b1c2a56f33c83878f76dd1f33f19e97c10a55d8a` | `65c1299283d3abe280b579ef0bba2141987470490cc0a4eeea0955960f0d0d3f` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| B18 40 f73e68af | `/var/tmp/lk40.HtxMLCVS/CONTENTS.sha256` | `c0688a14dbbbf8d674fde9de99a93d18d66f638900e660d0be9da53359deb62e` |
| PGO 18245ff7 | `/var/tmp/lk13a-18245ff7.IvNNqeoK/CONTENTS.sha256` | `19554207d8a3d9a65e40a339010ece68c92d093c966d09e2b3c8d8c7645caa56` |
| B19 121,134,139 18245ff7 | `/var/tmp/lk-b19.hUdgzqlI/CONTENTS.sha256` | `cec56c7eeef10b7b7d755f81613c28600f8b687ee8d9a6dcb0a70a30c4d2e3f0` |
| PGO d715b365 | `/var/tmp/lk13a-d715b365.wzPVrsqn/CONTENTS.sha256` | `9b65846bd318e10ef956529aaf14e42f40084e560a9cec27674e008349a12270` |
| B19 133 d715b365 | `/var/tmp/lk-b19-133.FlpOWqh5/CONTENTS.sha256` | `445f8a974e24b461a96a85e915a3e2b0327c61ab5e4c2fffd8774cae5f04abcc` |
| Resize 751,767,780,784 18245ff7 | `/var/tmp/lk-resize.XidRBIkV/CONTENTS.sha256` | `7264e8f09d7dd8f0722ba3e8baa6d6e6dabd8fd159d643914e8dc065137155e5` |
| PGO bc156823 | `/var/tmp/lk13a-bc156823.RIPf5l87/CONTENTS.sha256` | `4ba67f853a7f9af3c5c22fd174eb0edd410ae2bc0fc8aebd9926b2185d29d2f1` |
| B18 40 bc156823 | `/var/tmp/lk40-bc156823.LPQy8Pp1/CONTENTS.sha256` | `1bf93b379ef016ec3c61eaa7058725f62a6f6e490918fa0122dd3f381ed25bfc` |

### Decimotercer punto de control

**990 candidatos distintos de litek8s, 1185 exclusiones y 569 casos abiertos.**
Los nueve nuevos son 40, 121, 133, 134, 139, 751, 767, 780 y 784. De los
242 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md) acreditados. La revisión
de los 1777 casos iniciales registra 23 éxitos nuevos y 1185 exclusiones.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrado | 830 | 343 | 1173 |
| Ampliado | 160 | 155 | 315 |
| Subtotal planificado | 990 | 498 | 1488 |
| Revisión | 0 | 1256 | 1256 |

## 2026-12-29 · Recursos de contenedores, sondas y montajes simulados

Cada ejecución en Fedora usó tres máquinas nuevas con crun, 1 CPU,
512 MiB y dos discos de 8 GiB por máquina. Las salidas son las del
ejecutor v1.37.3 y el verificador exacto, con un proceso y semilla
137003. Se liberaron todos los procesos y los 11 puertos.

### Redimensionamiento y reversión de contenedores

El redimensionamiento de contenedores era beta en v1.33.13. La nueva
[serie de recursos del Pod](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/pod_level_resources_resize.go)
también incluye casos sin solicitudes ni límites a nivel de Pod. La
primera selección tuvo 24 éxitos de referencia por caso y la segunda 23.
Cada aplicación se reinició una vez por cambio y recuperó la disponibilidad.
Ambas selecciones superaron los controles de CPU, memoria, OOM y limpieza.

| Revisión | IDs | Evidencia | Salidas |
| --- | --- | --- | --- |
| `18245ff7` | 748, 749, 750, 752, 753, 754, 755, 756, 757, 758, 761, 762, 766, 768, 781, 782, 783, 785, 786, 787, 788, 789, 790, 794, 795 | Tres contenedores de inicio se reiniciaron dos veces. Otros ocho conservaron su identidad. | 0 / 0 |
| `d715b365` | 576, 577, 578, 579, 586, 587, 588, 589, 596, 597, 598, 606, 607, 609, 636, 637, 638, 639, 640, 641, 649, 650, 651, 652, 653, 663, 664, 668, 677 | Cuatro contenedores de inicio se reiniciaron dos veces y diez no cambiaron. Se comprobaron 129 generaciones. | 0 / 0 |

Los 69 casos que cambian los recursos del Pod requieren aplicarlos al
cgroup padre y asignarlos con seguridad. La estrategia de redimensionamiento
rechaza estos cambios explícitamente. Mantener separados el control de
creación 702 y el orden de solicitudes diferidas 717.

### Sondas de actividad gRPC

Las [sondas TLS](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/container_probe.go#L580-L630)
amplían las comprobaciones sin cifrar de v1.33.13. Las 159 entradas de CI
por caso quedaron sin especificar. Ambos destinos usaron TLS en el puerto 5000.

| Revisión | IDs | Evidencia | Salidas |
| --- | --- | --- | --- |
| `d715b365` | 854, 856 | 23 conexiones TCP por caso, sin datos ni reinicios. Ambas agotaron el tiempo. | 1 / 1 |
| `9a5ae91b` | 854, 856 | La sonda sin cifrar falló a los 14,98 s. Check por TLS funcionó a los 15,01 s y falló a los 25,12 s tras la transición a los 20 s. Un reinicio por caso. | 0 / 0 |

La secuencia TLS se basa en tiempos y ciclo de vida. No se descifró la
respuesta. El observador inicial produjo una excepción al cerrarse tras
ambas eliminaciones. La limpieza se verificó por separado.

### Evidencia de montaje y rechazo

[1177](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_attach_volume.go#L74-L105)
tuvo 44 éxitos de referencia. Ambos intentos usaron el [entorno ampliado](#montajes-del-simulador-csi-desplegado).
Consumidor, nodo y controlador compartían raíz del montaje, dispositivo
e inodo. Ambas verificaciones iniciales detectaron un socket inactivo.

| Revisión | IDs | Evidencia | Salidas |
| --- | --- | --- | --- |
| `18245ff7` | 1177 | Primer intento. Sin adjuntos en 168 listas. Se vació la API pero quedó el socket. | 0 / 0 |
| `18245ff7` | 1177 | Segundo intento. Sin adjuntos en 175 listas. Los tres huéspedes superaron las verificaciones tras la limpieza controlada del socket. | 0 / 0 |
| `18245ff7` | 2328, 2391 | Aprovisionadores NFS v3 y v4.0 listos, solicitudes Pending durante 300 s cada una. Sin rechazo explícito de Block. | 0 / 0 |

Solo se acredita el segundo intento de 1177. Los dos casos NFS siguen
abiertos. Se usó el selector `f34bfdcc`. Solo estaba presente la anotación
estable y el binario solo contenía la clave beta. Verificar que el rechazo
corresponda a la solicitud tras `79514f40`.

### Decisiones de alcance

El [perfil DRA](../dra.md) carece de las capacidades necesarias para
27 casos con diez éxitos en CI cada uno. v1.33.13 ya probaba marcas de
dispositivos, solicitudes priorizadas y API beta. La traducción de recursos
extendidos y la capacidad consumible llegaron en 1.34 y los mensajes de
estado personalizados en 1.36. Mantener separados la precedencia del
complemento, los nombres inválidos y las solicitudes sencillas v1beta1.
Las otras 19 exclusiones corresponden a consumidores del simulador CSI
integrado. Ambas versiones crean un directorio en la RPC sin un montaje
real. La política para el controlador desplegado no les sirve.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `18245ff7` | `884a2c6388026dde9157af2c99e87d986edb4098` | `af640f39c686b90c71699ab0af40fa3fa6f3ecd9e8a0ac510ca3f63ba4e95731` |
| `d715b365` | `3563ee87c98c0fef6e30e7543afd4d585be2dbef` | `385de64942c91454b19cc3ba5184fa3584f422f5310a2dbe1be4bca952425a90` |
| `9a5ae91b` | `9dd5331a5f590eea2870498ea8e69852e12f1d0d` | `57e2248d828d07263465f1956485afcb9cb02983479be87627f0784bf84d3ab3` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| 25 · 18245ff7 | `/var/tmp/lk-resize25.WPTcHoqF/CONTENTS.sha256` | `c1c079ee06f76ab5024126b44964903ecbe38e35f4cd4c2260200cee1fae02f9` |
| 29 · d715b365 | `/var/tmp/lk-resize-29.TbT1kFPe/CONTENTS.sha256` | `54a1d05967f4ad4384c17155bc1e23d50638a8403a234b29d36742ae083c998a` |
| 854,856 d715b365 | `/var/tmp/lk-probe-854-856.kWD9MzLh/CONTENTS.sha256` | `e5456e6ad28b296db9bf1e195cbc244a68e837d2ee88c67839f4f988fac26e80` |
| PGO 9a5ae91b | `/var/tmp/lk13a-9a5ae91b.zBkrCQEX/CONTENTS.sha256` | `936fe70a666228c9f09e965ba078b32af997b02b5143fa86ae1c54288e2b88ad` |
| 854,856 9a5ae91b | `/var/tmp/lkprobe-9a5ae91b.j1LEDDqe/CONTENTS.sha256` | `da6f0cf01e8d47d518047ab8d071d379d4720f5ca0374d149acaca6b7e8bd707` |
| 1177 MAP 1 | `/var/tmp/lk-map.tcQWUWsg/CONTENTS.sha256` | `b1010a99a108917e39792dc364d1b60901502af9c1d09b295b2dd0a8fd21b7c9` |
| 1177 MAP 2 | `/var/tmp/lk-1177.TGYs6sWp/CONTENTS.sha256` | `e391136462defec36dd9e1cec091a34ac87b188795c61bdaca2ccb1cc46980ae` |
| 2328,2391 18245ff7 + f34bfdcc | `/var/tmp/lknfs.Y72UWy80/CONTENTS.sha256` | `784408fb48caf05e26f9fe79a00d37188a44c8f3bf49148f8ee77969cf35bc62` |

### Decimocuarto punto de control

**1047 candidatos distintos de litek8s, 1300 exclusiones y 397 casos abiertos.**
De los 299 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1777 casos
originales, 80 tienen éxitos nuevos y 1300 tienen decisiones de alcance.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrado | 886 | 289 | 1175 |
| Ampliado | 161 | 154 | 315 |
| Subtotal planificado | 1047 | 443 | 1490 |
| Revisión | 0 | 1254 | 1254 |

## 2026-12-29 · Diagnósticos de admisión y pruebas con controladores

Las selecciones de v1.37.3 usaron máquinas nuevas con crun en Fedora
x86-64 (tres nodos, una CPU, 512 MiB y dos discos de 8 GiB por nodo),
semilla 137003 y un proceso. Los pares indican los códigos de salida
del ejecutor y del verificador exacto en vivo. Se comprobó la limpieza aparte.

### Admisión y DRA

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `8dff3155` | 983 | Tanto ResourceClaim como su plantilla devolvieron 422 antes de autorizar el espacio de nombres y 201 después. | 0 / 0 |
| `8dff3155` | 989 | Un monitor Ready en lk3 y ninguno mal ubicado. La solicitud administrativa generada recibió device-0 y la reserva del Pod correcto. | 0 / 0 |
| `ad7a0a3a` | 80, 81, 443 | Las cuatro políticas observaron la generación 1. El NodePort válido 30000 se mantuvo tras los rechazos. | 0 / 0 |

Ambas versiones incluyen la [etiqueta de administración](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L3734-L3776)
y el [monitor](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L591-L633).
Pasaron 54 y diez veces en CI respectivamente. El bucle de 983 dependía
del mensaje exacto corregido en `ed370ebf`. El controlador desactiva la
integración con kubelet. El caso 989 usó DRA v1 y CDI y completó la preparación
y la liberación. No demostró uso concurrente ni inspeccionó el entorno del
proceso. Ambos entornos se limpiaron automáticamente.

En [80 y 81](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apimachinery/validatingadmissionpolicy.go#L142-L309)
las políticas correctas tenían comprobación de tipos vacía. La política
incorrecta del CRD señaló tipos entero y cadena incompatibles y maxRetries
sin definir. La de recursos integrados señaló ambas incompatibilidades en
los campos previstos. Ambas pruebas pasaron 44 veces en CI. [443](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L1664-L1692)
comprobó el diagnóstico de rango al crear y actualizar tras `32104332`.
El informe conserva las aserciones sin los cuerpos de las respuestas de
rechazo. Se eliminaron el CRD, las políticas, el Service, el EndpointSlice
y los espacios de nombres.

### Limpieza de instantáneas e identidad del Pod

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `18245ff7` | 1223, 1224 | Ambas pasaron al octavo intento de CreateSnapshot. La primera limpieza de la API terminó con código 2 por una clase de 1224. | 0 / 0 |
| `18245ff7` | 1224 | Se reprodujo la clase residual. La limpieza con verificaciones restauró el estado inicial. | 0 / 0 |
| `18245ff7` | 1241, 1242 | El volumen en línea en lk3 y el PVC en lk2 llegaron a Ready. Dos sockets inactivos requirieron limpieza verificada. | 0 / 0 |

E27 añade las tres API de instantáneas y el controlador v8.2.0.
Las dos [pruebas de instantáneas](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_snapshot.go#L103-L285)
existen en v1.33.13. Los 159 informes por caso no indicaban resultado.
La primera mantuvo la protección de origen del PVC en terminación unos
128 segundos y protegió el contenido durante la eliminación. La segunda
no guarda su clase para la limpieza del marco. Verifique por separado
las referencias del Secret de eliminación y que contenga datos sin registrar
sus valores. Se acredita la repetición limpia de 1224. Tras desaparecer
el espacio de nombres y el controlador, compare con el estado inicial.
Exija el UID observado de la única clase, resourceVersion sin cambios,
atribución al controlador y espacio de nombres, sin referencias,
finalizadores ni fecha de eliminación. Elimine una vez con precondiciones
de UID y resourceVersion y verifique el inventario. Deténgase ante diferencias.

Para la [información del Pod](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_workload.go#L73-L159)
ambas versiones usan un controlador desplegado. El entorno ampliado
demostró montajes visibles en el nodo y coincidencia de nombre, espacio
de nombres, UID, cuenta de servicio y marca efímera al publicar. Ambas
rutas de retirada coincidieron. La validación inicial terminó con código 1.
Use el procedimiento de 1177 para cada controlador dado de baja. Los tres
controles originales de las máquinas y el desmontaje terminaron después
con código 0. Son resultados exclusivos del entorno ampliado.

### Validación en vivo pendiente

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `d715b365` | 717 | En lk1 el Pod 4 recibió 666m y el Pod 2 siguió en 62m pese a su prioridad 1000. La API y los cgroups coincidieron. La prueba en serie agotó el plazo a los 312,57 s. | 1 / 1 |

La [prueba de orden](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/pod_resize.go#L821-L1042)
no estaba en v1.33.13 y pasó 22 veces en CI. Se limpió la API y quedaban
cuatro cgroups en la última muestra antes de apagar las máquinas.
`bb0d916c` reserva capacidad para reintentos viables anteriores según
prioridad, QoS Guaranteed y antigüedad. La reproducción local falló antes
de la corrección y después pasaron 12 pruebas. Exija el orden 2, 3, 4, 5.

Quedan pendientes las pruebas de admisión y ejecución de hostnameOverride
(`3bdbe02a`, `46120bc2`), los límites de entorno (`c313ba16`) y la
IngressClass predeterminada (`9e743b71`). Los casos de cuota 57, 58 y
64 pasaron 53 veces cada uno en CI. `37085b43` contempla afinidad entre
espacios de nombres. `aaebf496` contabiliza clases de volumen referenciadas
y `0ef1140f` inicializa la clase confirmada al enlazar. El controlador
externo de redimensionamiento controla los cambios posteriores. Pasaron
51 pruebas específicas. Para 92, `7ea47caf` elimina referencias a Jobs
desaparecidos y registra MissingJob.

Los controles con dispositivos de bucle de `cf4f48d2` exigen solicitudes
Filesystem enlazadas. Para 2064, `65b7947d` rechaza volumeDevices antes
de preparar el almacenamiento. La reproducción anterior devolvía una ruta
preparada. Después pasaron las 22 pruebas de volumen. Exija el error de
modo concreto y compruebe que no se preparó el volumen sin uso en 2065.
Las solicitudes Block locales siguen sin soporte.

### Decisiones de alcance

El [registro de alcance](../../../compat/nonconformance-scope-v1.37.3.csv)
conserva los requisitos concretos, las fuentes y las condiciones para
reabrir cada caso. Ambas versiones incluyen estas familias.

- `855adcac` separa 13 casos de clientes NFS nativos y siete de subPath
  obsoleto que requieren tanto los montajes de kubelet como detección
  real por CRI. Siguen abiertos los controles de fecha del PV y rechazo dinámico.
- `0df14721` separa 23 casos, incluidos DNS configurable, limpieza del
  proveedor, métricas del planificador, servicios del nodo, densidad,
  espacios de nombres de usuario, interrupciones de NFS y enrutamiento
  por nodo o zona. Los siete de enrutamiento tuvieron 44 omisiones
  explícitas cada uno en CI. Faltaría selección de destinos incluso con
  nodos etiquetados.
- Una selección local de subPath se interrumpió sin resultados utilizables
  para 2068–2071, 2106–2109, 2143–2146, 2180–2183, 2217, 2219, 2220 y
  2292–2295. Se liberaron las máquinas y los puertos. Los 23 siguen abiertos.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `8dff3155` | `4c18cdea3f9b6400150b51913d831c728476c807` | `d3787b8396745b1b0b6bce0a84642c0f23cca4f5d783c2d472300da12474e582` |
| `ad7a0a3a` | `3106aac7e8243531c8a186449f2d3b1c393cccb3` | `5fd1737cb183bd319fc9619b48dc01bbe9976a04c2e6603d7af5e22c65faacbb` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| E27 1223,1224 18245ff7 | `/var/tmp/lkE27.SbK2L9Qn/CONTENTS.sha256` | `653b57bf71b481039fc36d92e54c76696617d5f12d24b62435e293242a2a6914` |
| E27 1224 18245ff7 | `/var/tmp/lk1224.6rugSqMm/CONTENTS.sha256` | `7690268b16c9c51dc879fc9d73c346aa909cc3c2b84cf91a86f5ebbd62f6e132` |
| PGO 8dff3155 | `/var/tmp/lk13a-8dff3155.GDoT5iKE/CONTENTS.sha256` | `821a76d9eaaedabd3d78e9a0faa44fc4da0ecc08d7cd5db1eadab257edcaa112` |
| 983 8dff3155 | `/var/tmp/lk983.lyfK75ut/CONTENTS.sha256` | `266700178da950b7f0ccd0219c4e0bb3e41a395b580e39b2f73aafa363ad50a2` |
| 989 8dff3155 | `/var/tmp/lk989.6c2sbLaC/CONTENTS.sha256` | `d54acc10fe7c487ac95504765e5540f44021a2b2f1e3b765952e359dc0105e21` |
| 717 d715b365 | `/var/tmp/lk-717.a15R1avk/CONTENTS.sha256` | `f48b4d182be2f7ae0a0dc4fd1be705378f30f55c963799a1ec3497aaa580cbca` |
| 1241,1242 18245ff7 | `/var/tmp/lk-workload.iYC7ZH7B/CONTENTS.sha256` | `e47c14b2c27cb828532e1fc19f4e745b737dbe1845d680460b467f97a27ba21b` |
| PGO ad7a0a3a | `/var/tmp/lk13a-ad7a0a3a.YDtmR5En/CONTENTS.sha256` | `bb0c196cdf4a7c4aa0273d8c746d332b9af4b7cf77b57c9e1aa7376e9b69016c` |
| 80,81,443 ad7a0a3a | `/var/tmp/lkvap-ad7a0a3a.Gck7MAbk/CONTENTS.sha256` | `dcbaf5647efa69e823d2d0038b4e22d6d99df523c6c06464aa8ff8f41d2f5c76` |

### Decimoquinto punto de control

**1.056 candidatos distintos de litek8s, 1.343 exclusiones y 345 casos abiertos.**
De los 308 casos aprobados en la campaña, 113 coinciden con los 861
[históricos](../../../compat/NONCONFORMANCE.md). De los 1.777 originales,
89 tienen nuevos resultados positivos y 1.343 tienen decisiones de alcance.

| Ruta | Con éxito | Sin éxito registrado | Total |
| --- | ---: | ---: | ---: |
| Integrada | 890 | 293 | 1.183 |
| Ampliada | 166 | 150 | 316 |
| Subtotal planificado | 1.056 | 443 | 1.499 |
| Revisión | 0 | 1.245 | 1.245 |

## 2026-12-29 · Almacenamiento local y ciclo de vida de los nodos

Estas selecciones de v1.37.3 usaron un proceso, la semilla 137003 e
invitados privados nuevos en Fedora. La configuración habitual fue de
tres nodos crun con una CPU, 512 MiB y dos discos de 8 GiB por nodo.
Los pares de códigos corresponden al ejecutor y al verificador en vivo.
La limpieza se registra por separado.

### Volúmenes locales y controles de NFS

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `d715b365` | 2073, 2075, 2076, 2077, 2078, 2111, 2113, 2114, 2115, 2116, 2148, 2150, 2151, 2152, 2153, 2185, 2187, 2188, 2189, 2190, 2222, 2225, 2226, 2227, 2297, 2299, 2300, 2301, 2302 | 29 enlaces estáticos y consumidores distintos. Coincidieron las 35 lecturas, incluidas las de seis montajes dobles. | 0 / 0 |
| `d715b365` | 2085, 2123, 2160, 2197, 2234, 2309 | La preparación con escritura funcionó. Cada montaje de solo lectura rechazó la escritura con código 1 y el archivo quedó ausente. | 0 / 0 |
| `ad7a0a3a` | 2328, 2391 | Los aprovisionadores NFS v3 y v4.0 rechazaron Block explícitamente tras 4.002 y 5.978 segundos. | 0 / 0 |

Los [casos de subPath](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/subpath.go#L193-L338)
también aparecen en v1.33.13. Cada uno tuvo 23 o 44 éxitos en la muestra
de CI. Se usaron un directorio, un enlace simbólico al directorio,
montajes bind de ambos, tmpfs y ext4 en un dispositivo de bucle.
Los controles de solo lectura exigieron un error real del sistema de
archivos. No quedaron rutas, dispositivos de bucle ni montajes de prueba.

Los dos [controles de Block](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volumemode.go#L112-L144)
tuvieron 23 éxitos de CI cada uno. E46 exige un aprovisionador externo
Ready y un evento ProvisioningFailed con el UID exacto del PVC. Ambas
solicitudes tenían anotaciones estables y beta coincidentes y quedaron
Pending sin PV. Antes, esperar cinco minutos ocultaba la falta del evento.
El entorno exporta un emptyDir y no prueba la E/S de un cliente NFS.

### Política CSI e información del Pod

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `18245ff7` | 1197, 1203 | File cambió los GID raíz de 0 a 3504 y 17159. None conservó el GID 0 pese a la solicitud de 10394. | 0 / 0 |
| `18245ff7` | 1239, 1240, 1243, 1244 | Seis consumidores recibieron el contexto esperado en ambas transiciones de PodInfoOnMount, sin CSIDriver y con false explícito. | 0 / 0 |

Ambas versiones incluyen estas pruebas. Cada una tuvo 44 éxitos en CI.
Use la propagación temporal de montajes de 1177. Los nueve consumidores
funcionaron con raíces de montaje visibles en el nodo y llamadas de
publicación y retirada asociadas al UID. En 1197 el archivo original
conservó el GID 3504. Solo la comprobación de Kubernetes observó el
archivo efímero con None.

La API quedó limpia, pero la verificación inicial de los invitados
devolvió 1 por dos y cuatro sockets inactivos respectivamente. Aplique
las comprobaciones de cierre de 1177 a cada socket registrado tras la
baja del controlador. La eliminación protegida, las verificaciones
finales en los tres invitados y el cierre devolvieron 0.

### Resultados de nodos e Ingress

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `ad7a0a3a` | 554, 556, 557, 835, 838, 883, 884 | Pasaron cinco. Ambas esperas eliminaron el contenedor a tiempo pero la API mantuvo Running. | 1 / 1 |
| `9e743b71` | 322, 324, 533, 534, 569, 571–575 | Pasaron los diez. Dos solicitudes con nombres de host inválidos devolvieron 422. | 0 / 0 |

Las [esperas de preStop](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/lifecycle_hook.go#L594-L688)
también aparecen en v1.33.13 y cada una tuvo 53 éxitos en CI. La retirada
tardó 30.095 y 50.105 segundos. Ninguno de los Pods retenidos informó
finishedAt. Se acreditan solo 554 por alias, 835 por eliminación ordenada,
838 por expulsión con 10 MiB frente al límite de 5 MiB y 883–884 por la
disponibilidad de los contenedores auxiliares durante la terminación.
La limpieza de la API y del runtime fue correcta.

Ambos comandos de nombre de host coincidieron. Los valores fueron 2 CPU y
67108864 o 446910464 bytes, el último según la memoria asignable del nodo.
Ingress eligió la única clase predeterminada o ingressclass1 en caso de
empate. Queda sin verificar la rama con marcas de tiempo distintas.

### Retirada de controladores y referencia de admisión

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `8dff3155` | 1012, 1013, 1015–1017, 1019, 1022, 1040 | Interrupción tras dos esperas agotadas al limpiar ResourceSlice. Sin JUnit en vivo. | 1 / 1 |
| `8dff3155` | 1036 | Containerd superó la comprobación del entorno y conservó un segmento del nodo durante 120 segundos. | 1 / 1 |
| `bc156823` | 80, 81 | La referencia anterior se detuvo tras 1203.81 segundos en 80. El ejecutor no llegó a 81. | 1 / 1 |

En la primera ejecución, 1040 liberó su reserva y 1012 eliminó la
solicitud generada. Ambos liberaron los dispositivos y dejaron tres
segmentos cada uno. 1017 mostró una marca de éxito y tres liberaciones.
1015 se interrumpió durante la preparación. Ninguno de los ocho recibe
crédito. Fallaron ambas limpiezas de la API de DRA. Se liberaron los
invitados, los sockets, los archivos CDI y los puertos. El control de
containerd conservó la línea final esperada sin modificar el comando
ni el entorno.

La referencia de 80 tomó 236 muestras de la política tras establecerse
la CRD, sin observar el estado. La limpieza funcionó. Se conservan los
éxitos ya registrados en `ad7a0a3a`.

### Cambios pendientes de verificación en vivo

- `e3a07ad8` separa 2577 de las pruebas del cliente NFS nativo.
  `760eff0c` registra la hora de los cambios de fase del PV.
  `4a743628` completa los recursos del Pod tras admitir los contenedores
  en 810. `5e2f6cf3` usa esas solicitudes para calcular la utilización
  del Pod en 208. Una muestra local de 250m sobre 500m con objetivo
  del 20% recomendó tres réplicas.
- `ca7fd609` y `6cb37045` retiran los EndpointSlices sin IP de servicio
  y liberan las rutas del proxy al cambiar el proveedor (455–456).
- `f1521083` valida fileKeyRef en 545–546 y `e40bffe7` lee asignaciones
  entre comillas en cada arranque desde un emptyDir preparado y visible
  en el nodo. El archivo se limita a 1 MiB. Las pruebas de
  [file_key.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/file_key.go)
  son posteriores a v1.33.13. Hay 159 resultados sin especificar por caso.
- `e0179b0e` aplica políticas individuales de reinicio y reglas por código
  de salida para 120, 711, 712 y 714. `536394b5` comunica las salidas
  observadas antes de la retirada en 556–557. `5c49a10b` agrega dos rutas
  fijas de métricas del kubelet para 292 y 295. `4419e2cf` cuenta salidas
  confirmadas en 512.
- `7511b13f` publica los cupos nominales de APF y `c18e4f5e` actualiza
  la condición Dangling de FlowSchema en 8. Para 27, una prueba local
  con kubectl 1.36.1 solo falló con la caché de descubrimiento obsoleta.
  Repita primero con caché vacía y el cliente fijado.
- `0879b74a` respeta nombres de solicitud nulos explícitos en 971 y 1026.
  `4e9e9efb` concede el [intervalo de reinicio de 30 segundos](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/cm/dra/manager.go#L63-L75)
  antes de eliminar segmentos sin cambios controlados por el nodo que
  informa. Un cambio de sesión cancela la limpieza pendiente.
  `4cdf2821` añade el selector CRI estándar por UID de Pod para localizar
  la carga en 1306. E47 aún exige un montaje CSI real y su restauración.

### Decisiones de alcance

El [registro](../../../compat/nonconformance-scope-v1.37.3.csv) conserva
los resultados originales, las fuentes y los criterios de reapertura.

- `2901eff3` separa 12 comprobaciones de publicación UDP. El caso TCP
  448 sigue abierto.
- `ea73e3ef` separa dos enlaces Block locales no admitidos y 16 casos
  de interrupción sin los montajes iniciales identificables por UID.
- `5b3caf5e` separa la recolección de StorageVersion por identidad (79),
  tareas específicas de inicio (86), adaptadores sin verificación TLS
  (190, 223), ComponentStatus obsoleto (243) e histogramas nativos (298).
  El adaptador de Kubernetes desactiva la verificación del certificado.
  Mantenga el transporte verificado para la identidad del autoescalador.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `9e743b71` | `23d59334d769032a142abf91ae59c5dfb397b441` | `d05825f4e17ad83295aa443c8c831b9f842200ea31821aedb095a1dfb91c38b7` |
| `6cb37045` | `493b044fb5a3cb9b5b4b8c7225cfcf27bac2fc67` | `ec793e0967572bd243251c02a2a2d137bca201a4637e666e76b08192effcc923` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| 80,81 bc156823 | `/var/tmp/lkvap.sBXKo3lE/CONTENTS.sha256` | `29beaba50a29f9a6bb57212eb20893457c1aa0a16bd6a9be97399aba9ea36627` |
| Local subPath (+) d715b365 | `/var/tmp/lksub.CJBwHH2C/CONTENTS.sha256` | `a2f5fab5f327e1f68704979fd0d03fdb5ed8499c68204866139ca9082091485e` |
| Local subPath RO d715b365 | `/var/tmp/lk-readonly.jscHJIOs/CONTENTS.sha256` | `32884ed27018142f3b93974ea140d258f562938e7358acd3c970688a863aad2a` |
| PGO 9e743b71 | `/var/tmp/lk13a-9e743b71.OWF5ExT5/CONTENTS.sha256` | `5658edf96781cc51c200b97691acdaef974b802b37e3899301fe1000aaad314f` |
| 2328,2391 ad7a0a3a | `/var/tmp/lknfs-ad7a0a3a.PwFYiqSQ/CONTENTS.sha256` | `fcb79267ecc029b19898c157226f99d84734a2c21a17b8b608a23cbcf7ee37ed` |
| MAP 1197,1203 18245ff7 | `/var/tmp/lk-fspolicy.yGCyTXXP/CONTENTS.sha256` | `65fdf6de863847a4f47c5a2f8017e1a8464455a5c92126ca6da385b6afead2f1` |
| 1016,1015,1019,1017,1012,1013,1040,1022 8dff3155 | `/var/tmp/lk-claims.CmetIVGd/CONTENTS.sha256` | `e65f557fdf9acb0b6b91e7e468e52bc4b1f88741e50e2b7cc13121d0678a4b6b` |
| 554,835,838,556,557,883,884 ad7a0a3a | `/var/tmp/lknode-ad7a0a3a.6AJJ8tiA/CONTENTS.sha256` | `93870c8fd40f657a6b5060daf1bb9cb3cba6bbe1aead53ddebdf6102e587d7b0` |
| PGO 6cb37045 | `/var/tmp/lk13a-6cb37045.mQgN8AVn/CONTENTS.sha256` | `7d348169839fb9529687f1907f76c86e7c6b73ede031815839a325230a525ff3` |
| CRI 1036 8dff3155 | `/var/tmp/lk1036.cgz7cPbZ/CONTENTS.sha256` | `60139a1a0423f6173ac88d54f62e0439784c7be2155f1e06e10cd3eac17231c5` |
| 569,571,572,573,574,575,533,534,322,324 9e743b71 | `/var/tmp/lkhost-9e743b71.bpUdG9sY/CONTENTS.sha256` | `714860c4c3f8aa108d299ca35ce4b9e6de24d1aa60c606f6a36fbce21132d222` |
| MAP 1239,1240,1243,1244 18245ff7 | `/var/tmp/lk-context.FHIOtsof/CONTENTS.sha256` | `21c63ed46242dfee890b80489323ba35d913cb64835ec3ca81f2cee159f8e634` |

### Decimosexto punto de control

**1.114 candidatos distintos de litek8s, 1.379 exclusiones y 251 casos abiertos.**
De los 366 éxitos de la campaña, 113 coinciden con los 861
[históricos](../../../compat/NONCONFORMANCE.md). De los 1.777 originales,
147 tienen nuevos resultados positivos y 1.379 tienen decisiones de alcance.
Las cifras combinan varias revisiones. No se ejecutó la batería completa.

| Ruta | Con éxito | Sin éxito registrado | Total |
| --- | ---: | ---: | ---: |
| Integrada | 940 | 255 | 1.195 |
| Ampliada | 174 | 145 | 319 |
| Subtotal planificado | 1.114 | 400 | 1.514 |
| Revisión | 0 | 1.230 | 1.230 |

## 2026-12-29 · Publicación CSI y orden de cambios de tamaño

Estas ejecuciones específicas de v1.37.3 usaron invitados aislados en
Fedora, un proceso y la semilla 137003. Los pares de códigos corresponden
al ejecutor y al verificador en vivo. Una selección fallida sigue siendo
fallida aunque se hayan completado comprobaciones individuales.

### Volúmenes CSI publicados

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `18245ff7` | 1198, 1199, 1200, 1201, 1202, 1204, 1205 | Pasaron siete pruebas de políticas y cambios de fsGroup con 12 consumidores. | 0 / 0 |
| `18245ff7` | 1210, 1214 | Preparación, publicación, Running, despublicación y retirada. El volumen reutilizado completó la secuencia dos veces. | 0 / 0 |
| `18245ff7` | 1217, 1218, 1219, 1220 | La clave del token apareció solo en secretos, solo en el contexto y en ninguno de los dos en ambos controles. | 0 / 0 |
| `18245ff7` | 1178, 1179, 1180 | Los tres Pods funcionaron. El nombre calculado devolvió 404 en 25 observaciones entre lecturas del objeto conectado. | 1 / 1 |

Las cuatro selecciones usaron la configuración temporal de propagación
y verificaron las raíces de montaje y las RPC de publicación por UID
del Pod. Los observadores confirmaron los 12 GID de directorios y 11 de
archivos. Solo la comprobación original cubrió el segundo archivo de
1200. En 1214 la primera retirada terminó a las 22:23:57.103 UTC y la
segunda preparación empezó a las 22:23:59.036. Del token solo se registró
la ubicación de la clave. La API quedó limpia, pero las comprobaciones
iniciales fallaron por 7, 2, 4 y 3 sockets obsoletos respectivamente.
La eliminación con comprobaciones previas y los controles originales de
los invitados pasaron antes de desmontar el entorno.

La [búsqueda original](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/volume/fixtures.go#L222-L235)
calcula un hash del identificador, el controlador y el nodo. Ambas
versiones la usan sin CSIDriver, con conexión explícita y con un reclamo
efímero genérico. Cada caso tuvo 44 éxitos en la CI de Kubernetes. El
reclamo generado en 1180 tenía el UID de controlador correcto. Se conservan
los nombres únicos para evitar aplicar parches de estado tardíos a otro
objeto. `7d2eb199` y `e54c6853` excluyen estos tres casos y las dos
transiciones de política anteriores, 1176 y 1181. Ninguno cuenta como éxito.

### Controles locales y cambios de tamaño diferidos

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `6cb37045` | 2064, 2065 | Ambos reclamos Filesystem se enlazaron. El primer Pod quedó Pending con la incompatibilidad exacta de volumeDevices. El segundo funcionó sin usar el reclamo. | 0 / 0 |
| `6cb37045` | 2577 | El servidor NFS exportó /exports. El PV sin reclamo figuraba como Available con hora de transición. No se solicitó un montaje cliente. | 0 / 0 |
| `6cb37045` | 717 | Las solicitudes llegaron en orden 4, 3, 2, 5. La API y los cgroups confirmaron la asignación en orden 2, 3, 4, 5. | 0 / 0 |
| `6cb37045` | 27 | El descubrimiento empezó sin archivos en caché. La descripción del campo personalizado pasó la prueba de explain y se eliminó la CRD de prueba. | 0 / 0 |
| `6cb37045` | 57, 58, 64, 92, 455, 456, 810 | Pasaron los siete, incluidas la liberación de cuota, MissingJob, la retirada del proxy y los valores predeterminados del Pod. | 0 / 0 |
| `d715b365` | 2081, 2082, 2119, 2120, 2156, 2157, 2193, 2194, 2230, 2231, 2305, 2306 | Las sesiones del anfitrión terminaron con código 143. El concentrador privado desapareció durante 2231. El ejecutor omitió 2230. | 1 / 1 |

La [incompatibilidad de modo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volumemode.go#L299-L353)
permite agotar la espera del evento. Ambas API de eventos solo mostraron
Scheduled. Del par solo se cuenta 2065. `d71c92c7` informa de la
incompatibilidad local como FailedMount en ambos sentidos. Se exige una
advertencia en vivo para 2064. Se eliminaron los dispositivos de bucle y
sus archivos. La [prueba de orden](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/pod_resize.go#L821-L1042)
verificó `bb0d916c` con un Pod de prioridad 1000, uno Guaranteed y dos
Burstable. Desaparecieron todos los cgroups de prueba.

La versión anterior incluye 27, los tres casos de cuota, 92 y ambos
casos de proxy. En la muestra hay 159 resultados sin especificar para
27, 53 éxitos por prueba de cuota y de CronJob y 44 por prueba del proxy.
El uso de cuota por afinidad entre espacios de nombres pasó de cero a
dos y volvió a cero. El proxy dejó de enrutar los segmentos sin IP de
servicio y recuperó el servicio al retirar la etiqueta de proveedor.
El caso 810 conservó 50m y 50Mi tras una actualización.

Cada uno de los diez casos completados tuvo dos reinicios, el mismo UID
e inodo y 62–63 segundos de recuperación estable. La selección interrumpida
falló la verificación estricta. Los recursos restantes desaparecieron
solo al destruir los invitados. Se espera la revisión individual de JUnit
y se repite únicamente el par de directorio pendiente.

### Decisiones de alcance y configuración

- El ServiceCIDR secundario de 433 se almacenó sin reconciliarse.
  La condición Ready de diagnóstico tampoco permitió usar su VIP.
  En 439 se envía tráfico a una externalIP sin asignar. El proxy
  integrado carece de una política para aceptar esos destinos.
- `f3bd6346` conserva el fallo observado en 448. El puente integrado
  permite que los Pods accedan por el NodePort vecino a un destino
  en terminación que aún presta servicio. Allí se rechazó al cliente
  externo independiente. S11 exige el acceso entre nodos para Pods con
  destinos listos. Reabrir si cambia esa política y repetir ambas rutas.
- El caso 831 necesita recolección de Pods terminados con umbral 100.
  La ejecución anterior conservó 1.000. En 1533 faltan tanto el rol del
  aprovisionador como el enlace y la recuperación de NFS nativo.
  Rechazar reclamos Block en 2328 y 2391 no demuestra el enlace de un
  sistema de archivos.
- Los controles sin información de salud y sin etiqueta 1112 y 1137
  esperan Running. Sus interceptores eligen el simulador integrado que
  crea un directorio sin montarlo. Conservar la comprobación del montaje.
  En 1112 verificar una llamada real a NodeGetVolumeStats cuando se
  disponga del entorno necesario.
- `54d14993` permite seleccionar seis pruebas de lectura local y tres
  de recuperación CSI predeterminada. Mantener entornos separados.
  Se exige control real del servicio de cada nodo, un PID nuevo y un
  latido posterior al reinicio.

### Cambios pendientes de verificación en vivo

- `7195e92e` publica mediciones de salud de la API en /metrics/slis.
  `2d40f0bb`, `e249d13f` y `de77d998` exponen estadísticas del sistema
  de archivos, capacidad de bloque y recuentos de publicaciones CSI
  verificadas. Comprobar tamaños en Linux y recuentos tras reiniciar.
  Los inodos corresponden al sistema de archivos subyacente.
- `a27a859c` conserva condiciones de PVC locales y `202639bf` registra
  Unused. `878abd8b`, `e765e42d` y `a9cc9fe7` filtran, puntúan y
  reintentan reclamos diferidos según la capacidad CSI. `b313fd42` cuenta
  identificadores distintos conectados o solicitados y `79e60181`
  reintenta al desaparecer una conexión. Comprobar asignación y competencia
  reales antes de contar los casos.
- `59712c8e`, `044e2b73` y `e6028cdb` abordan el [caso del PV retenido](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L595-L745).
  Se reprodujeron localmente el informe prematuro de 6Gi en vez de 1Gi,
  la fase Released al quitar claimRef y una marca de tamaño obsoleta.
  Exigir una nueva llamada a NodeExpandVolume antes de aceptar el aumento.
  `f9c3c6c1` permite el enlace previo explícito de Block local estático
  y rechaza usos incompatibles antes de acceder a la ruta.
- `d7ceb17a` informa de fallos de preparación DRA y `5ae348ce` rechaza
  claves de recursos de contenedor inválidas. `a98e1d90` admite reenvío de
  puertos por WebSocket v4 directo y `afbc1b5a` conserva la entrada
  estándar persistente tras desconectarse. Comprobar los bytes reales y
  la duración del proceso en Linux.
- `aff32ff2` reinicia los contenedores del Pod al coincidir el código de
  salida. Verificar juntos el orden de inicialización, los reinicios de
  los demás contenedores, la retirada de la condición y la prevención
  de bucles en nodos con las nuevas etiquetas de generación.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `4cdf2821` | `affd6dd2d2fe596fd69e2ea5539b02384d1e247d` | `75ca8368510e4f55a282ca569871b58e2d3e37824fec84fe733b63a7cff807a0` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| MAP 1198,1199,1200,1201,1202,1204,1205 18245ff7 | `/var/tmp/lk-fsgroup7.tTOPe6wL/CONTENTS.sha256` | `0c09938e7bf933eb3032a7ce0a1b1e971ca01a5e7b69126144bf72dc4391172c` |
| Local subPath restart d715b365 | `/var/tmp/lkrestart.eSRXWm1V/CONTENTS.sha256` | `026c5d526c5b92de9281feb207e23b33a3c6455c34cf3601411d348fb70efa53` |
| MAP 1210,1214 18245ff7 | `/var/tmp/lk-stage.vofbYHsJ/CONTENTS.sha256` | `083c51c3a7a483bb634062c222deeacc467ce9f6248ee89fc7288348f8631c38` |
| MAP 1217,1218,1219,1220 18245ff7 | `/var/tmp/lk-service.HTDsshoB/CONTENTS.sha256` | `b96f5864cd03cae2379236b1d9b42fb2f718874755f8a4f185d7dbc67eab62a5` |
| PGO 4cdf2821 | `/var/tmp/lk13a-4cdf2821.qrXkabD5/CONTENTS.sha256` | `082c4fe77381231a1593f1b286fae9e741023b83e19ad574e83c89d31241a612` |
| MAP 1178,1179,1180 18245ff7 | `/var/tmp/lk-attach3.TJxu9WAd/CONTENTS.sha256` | `d697ff00d7ba9e90f09ac958c39dddaef3d4f5ac2973edce55e7a3f6451786ce` |
| 2064,2065 6cb37045 | `/var/tmp/lk-loop.0MfJxm0q/CONTENTS.sha256` | `17d6f5a8d5437b156ba94718d3b8dcad8e67a4bd98e4d0542e01e89a42c124e4` |
| 717 6cb37045 | `/var/tmp/lk717-retest.JMiWxsAf/CONTENTS.sha256` | `73b90f13957b0c2722ccbc13eead667006ae02126ab004754966980e2d154be0` |
| 57,58,64,92,455,456,810 6cb37045 | `/var/tmp/lkquota.EfLhkgtv/CONTENTS.sha256` | `04c853366d150a15384e55cf9c47fb6b54c519d5e938c94723ff2408cedf0db8` |
| 2577 6cb37045 | `/var/tmp/lk-nfs2577.a4COYtSR/CONTENTS.sha256` | `e91379b4ca405d80acd48f9ae881221dbf7f5475891be9a773352a9d9c680cde` |
| 27 6cb37045 | `/var/tmp/lk-crd27.up4f9C0i/CONTENTS.sha256` | `c41ae0f5acb81c58f557bce8637e586c299f03f7eee168e1faf2880a3fde59fa` |

### Decimoséptimo punto de control

**1.138 candidatos distintos de litek8s, 1.391 exclusiones y 215 casos abiertos.**
De los 390 éxitos de la campaña, 113 coinciden con los 861
[históricos](../../../compat/NONCONFORMANCE.md). De los 1.777 originales,
171 tienen nuevos resultados positivos y 1.391 tienen decisiones de alcance.
Las cifras combinan varias revisiones. No se ejecutó la batería completa.

| Ruta | Con éxito | Sin éxito registrado | Total |
| --- | ---: | ---: | ---: |
| Integrada | 951 | 249 | 1.200 |
| Ampliada | 187 | 157 | 344 |
| Subtotal planificado | 1.138 | 406 | 1.544 |
| Revisión | 0 | 1.200 | 1.200 |

## 2026-12-29 · Limpieza de dispositivos y cargas programadas

Todas las selecciones usaron v1.37.3 con semilla 137003, un proceso
de prueba y tres máquinas aisladas en Fedora. Los pares indican las
salidas del ejecutor y del verificador en vivo. La prueba original de
clasificación de la API comprobó los objetos personalizados. La captura
independiente de cabeceras solo cubrió las clases iniciales.

### Comprobaciones de servicios y cargas

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `4cdf2821` | 8, 292, 295, 556, 557 | Pasaron la clasificación y ambas rutas de métricas de kubelet. Los dos Pods terminaron con código 0 y el finalizador presente, uno al vencer el plazo reducido y otro tras su acción de 50 segundos. | 0 / 0 |
| `4cdf2821` | 120, 711, 712, 714 | El Job tuvo éxito en el segundo intento del mismo Pod. Always, Never y la regla para el código 42 produjeron uno, cero y un reinicio respectivamente. | 0 / 0 |
| `6cb37045` | 436, 437, 452, 453 | El destino en terminación siguió atendiendo peticiones. El segundo Service siguió disponible mientras cambiaban los demás. NodePort y ClusterIP cambiaron de destino tras uno y cuatro intervalos de inactividad de unos 130 segundos. | 0 / 0 |

Hay que permitir más de 300 segundos para la limpieza de 436. La revisión
a los 240 segundos terminó con código 2 dentro del periodo de gracia
del Pod. La siguiente terminó con código 0 tras la eliminación natural.
No se modificaron los ajustes de afinidad ni de terminación.

### Solicitudes de dispositivos y limpieza

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `6cb37045` | 971, 1026 | El planificador cambió las versiones de los Pods de 187 a 188 y de 235 a 236 antes de UpdateStatus. Ambas solicitudes dieron conflicto. En 1026 también quedó un ResourceSlice del nodo. | 1 / 1 |
| `4e9e9efb` | 1012, 1017, 1040 | Se eliminó la solicitud generada, nueve entradas CDI se asignaron a los contenedores previstos y se liberó la reserva con nombre. Cinco solicitudes completaron la preparación y su reversión. Se eliminaron los siete ResourceSlices. | 0 / 0 |
| `4e9e9efb` | 1011, 1036 | Con containerd ambos superaron la comprobación del entorno. El ResourceSlice de 1036 desapareció 33,814 segundos tras retirar el socket. El Pod anterior de 1011 seguía visible. | 1 / 1 |

El intento completo con containerd sigue fallido. Hay que separar 1036
del entorno integrado y verificar su limpieza individual antes de
contabilizarlo.

### Eliminación forzada y propiedad de dispositivos

La [prueba de eliminación forzada](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L510-L588)
requiere kubelet 1.34 o posterior. Pasó en Kubernetes v1.37.3 estándar.
En litek8s el primer GET tras la eliminación incumplió la condición
NotFound. Tras doce fallos inducidos de reversión v1 quedaron el Pod
anterior, su reserva, el archivo CDI, el registro local y el espacio
de nombres en terminación hasta destruir las máquinas. Desaparecieron
ambos ResourceSlices. No se llegó al reemplazo.

`59d81f67` conserva el fallo de 1011 como capacidad pendiente. El
[contrato de limpieza](../dra.md) mantiene la reserva hasta recibir
confirmación. Se podrá reabrir cuando la propiedad sobreviva a la
eliminación de los objetos de la API y al reinicio del nodo. Hay que
verificar ambos UID, el bloqueo del reemplazo y la recuperación.

### Cambios pendientes de verificación con las pruebas originales

- `b265703f` y `60bb4af4` tratan 49 y 47. El cliente Go conservó
  los 24 grupos integrados tras la conversión de ida y vuelta con
  observabilidad activa. OpenAPI v3 agregado solicita los esquemas
  disponibles bajo demanda con límites de cinco segundos y 8 MiB.
  Falta comprobar una extensión en vivo.
- `fd39c88b` indica errores de evaluación de selectores en 987 y 1021.
  `0b6b72db` admite Pods preasignados con solicitudes directas en 1018
  sin cambiar la autorización del nodo. Pueden quedar Pending y
  consumir cuota. `a0437e15` indica las plantillas ausentes con un
  Event para que la [actualización de estado de 971 y 1026](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L1594-L1611)
  pueda usar la versión original del Pod. La prueba reprodujo el cambio
  de 68 a 69 antes de la corrección.
- `517f4132` rechaza zonas inválidas en CronJob para 94. Ambas versiones
  solo comprueban el rechazo. El controlador ya respeta las zonas
  válidas. Hay que probar los cambios de hora por separado y actualizar
  los datos IANA incorporados. Las zonas antes ignoradas pueden cambiar
  la hora de inicio.
- `b1ef1725` comprueba el error numérico 8 de conexión CSI en el enlace
  vigente tras esperar 123 segundos al montaje en 2562. Solo los drivers
  que activan la función pueden provocar el rechazo. `de069611` respeta
  la reserva administrativa del PV de 1290 aunque difieran las clases.
  Ambas versiones indican las dos clases explícitamente. Falta verificar
  que eliminar el segundo consumidor no interrumpa el primer montaje.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `4e9e9efb` | `f98ccb1f6db063042e601c498e9cfa82452fb769` | `432f60e44326e897c1cced0ff86f4f716b6b04a134e02d97d4daf5c47d5ee656` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| PGO 4e9e9efb | `/var/tmp/lk13a-4e9e9efb.34RLbiEw/CONTENTS.sha256` | `224939aa8a546d1921aebc5082b6e87a12efb4103ac487a53985420863a856ba` |
| 971,1026 6cb37045 | `/var/tmp/lknil.Df0ptDWs/CONTENTS.sha256` | `76295f8bca4f71b14a698e9fb5584ed254ef29ec5dac84b3464917982da9095b` |
| 436,437,452,453 6cb37045 | `/var/tmp/lk-affinity.Ic93v6CI/CONTENTS.sha256` | `f42a49d6ce85f6389d22fb782ef262fcb3b6bb379197264e38ff2bf89336c21d` |
| 8,292,295,556,557 4cdf2821 | `/var/tmp/lk-five.ZhEklU9Z/CONTENTS.sha256` | `9e39d94ff1baab9ededb842fda441df9b7c51420bbf30b0c3fb408853a6f1385` |
| 120,711,712,714 4cdf2821 | `/var/tmp/lk-restart.wHxAoquZ/CONTENTS.sha256` | `366855f2d45571f8dec396fc925a9c622e163b5279e9c7a8f248d08e3e42b453` |
| 1011,1036 4e9e9efb | `/var/tmp/lkforce.bep7R7CX/CONTENTS.sha256` | `ff2e5dbd2c75fe16215801021fbff64f0ada4406db52a66e182a465ecf268cfe` |
| 1012,1017,1040 4e9e9efb | `/var/tmp/lk-edra.7ybAFhV9/CONTENTS.sha256` | `c73eb270c0b0ba2d4d46a56a9bdb79824043971dfbc2c1c06de4c4a9555da66a` |

### Decimoctavo punto de control

**1.154 candidatos distintos de litek8s, 1.392 exclusiones y 198 casos abiertos.**
De los 406 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1.777
casos originales, 187 tienen nuevos éxitos y 1.392 tienen decisiones
de alcance. Las cifras abarcan varias revisiones. No se ejecutó la
batería completa.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrada | 964 | 236 | 1.200 |
| Ampliada | 190 | 154 | 344 |
| Subtotal planificado | 1.154 | 390 | 1.544 |
| Revisión | 0 | 1.200 | 1.200 |

## 2026-12-29 · Límites de Pod, archivos de entorno y recuperación de almacenamiento

Las ejecuciones usaron el binario v1.37.3, semilla 137003 y un proceso
en tres máquinas desechables. Los códigos corresponden al controlador y
al verificador en vivo. Cada grupo conserva sus códigos originales.

### Cargas y almacenamiento

| Revisión | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `4cdf2821` | 537–543, 545–548 | Pasaron las once pruebas de EnvFiles. Se ejecutaron ambos ganchos. La clave ausente impidió el arranque en 543, los dos Pods no válidos devolvieron 422 y se omitieron las claves opcionales. | 0 / 0 |
| `4cdf2821` | 702, 809, 814, 822, 824, 827 | Los seis Pods llegaron a Ready con la QoS correcta. Solo pasó el control 822 con solicitudes sin límites. A los otros cinco les faltaban límites del contenedor o del grupo padre. Se eliminaron todos los cgroups. | 1 / 1 |
| `18245ff7` | 1188–1190, 1196, 1237 | Los cinco consumidores conservaron los ID y montajes sin reinicios. Tres crecieron de 1 a 6 GiB. En 1196 la asignación llegó a 4 GiB antes que la capacidad. El control sin límites no solicitó ampliaciones. | 0 / 0 |
| `4cdf2821` | 2562 | El controlador de conexión devolvió el código entero 8 con un periodo de actualización de diez segundos. El registro sin conexión omitió attached. El Pod siguió Pending durante cuatro minutos sin montaje. | 1 / 1 |
| `4cdf2821` | 2241 | Ambos nodos superaron las comprobaciones de SSH y reinicio. El filtro de proveedor omitió la prueba antes de crear el Pod. | 0 / 1 |

El observador de EnvFiles obtuvo seis hashes directos. Los comandos de
inicio, códigos de salida y resultados del entorno cubrieron los demás
casos. Los cuerpos de las dos respuestas 422 no estaban disponibles.
El grupo CSI terminó con código 1 en la primera verificación. Tras
comprobar su identidad se eliminaron cinco sockets inactivos. Las
mismas comprobaciones finales, la limpieza de la API y el desmontaje
terminaron con código 0.

### Solicitudes en línea con containerd

La revisión de solo lectura de la [solicitud en línea](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L1613-L1626)
en `4e9e9efb` verificó 9.250 entradas del manifiesto. El caso 1036 apareció
una sola vez en JUnit en vivo, pasó en 41,41 segundos sin reintentos y
liberó el dispositivo, registro, archivo CDI, sockets, solicitud y segmento.
Su espacio de nombres desapareció antes del inicio de 1011. Se acredita
1036 solo para containerd externo. La ejecución mixta sigue fallida.
Aún no se ha repetido por separado.

### Selección de reinicios de nodos

Ambas versiones de Kubernetes incluyen local en ProvidersWithSSH.
`ef3375a0` permite `--provider=local` para diagnósticos específicos con
un entorno explícito en vivo. El valor predeterminado sigue siendo
skeleton. El ejecutor registra el proveedor y lo usa en la comprobación
previa y ambas fases en vivo. Pasaron las 69 pruebas de compatibilidad
y las selecciones exactas sin clúster de 14 casos de reinicio. Se exige
un reinicio real del nodo y la comprobación original de datos o limpieza
para acreditar cada caso.

### Cambios pendientes de verificación en vivo

Para 702, `0dd14435` aplica los límites heredados a los contenedores.
Para 809, 814, 824 y 827, `ac1c23eb` configura los controladores de CPU
y memoria del grupo padre. Las 32 pruebas específicas usaron controles
locales. Verifique la delegación de escritura en cgroup v2 y conserve
822 como control sin límites. Repita 2562 con `b1ef1725` después de
los 123 segundos de espera del volumen.

Para el caso 500 de escala DNS, `f1b3071b` indexa la titularidad de las
IP de Service. Una muestra local de depuración de 16 asignaciones y
comprobaciones de escritura con 10.000 Services existentes tardó
2,22 segundos antes y 40,54 ms después. Pasaron 52 pruebas específicas
y la prueba de memoria existente necesitaba su propio entorno.
El caso en vivo de 10.000 Services sigue abierto.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| PGO 5ae348ce | `/var/tmp/lk13a-5ae348ce.7R3sz4f9/CONTENTS.sha256` | `0d7877ca8ad9db1e9d535e2b124d8a107efb2e3c8011d2d4560e68d289a997c3` |
| 537,538,539,540,541,542,543,545,546,547,548 4cdf2821 | `/var/tmp/lk-envfiles.ahNcRIiG/CONTENTS.sha256` | `8e949f9911da68b4dc1dab8c02652125e11ee83e963fa006d71ef2d8b5a43ed0` |
| 702,809,814,822,824,827 4cdf2821 | `/var/tmp/lkcg.N2bmLVKU/CONTENTS.sha256` | `e499b6843a9fb39d41cc2454ecd376d121252f9fef1655a21be77220902708b4` |
| MAP 1188,1189,1190,1196,1237 18245ff7 | `/var/tmp/lk-expand.VtCSd2yt/CONTENTS.sha256` | `f960e92812f8ae78743afcee05f0540f92a73f87a197140ce13acd41797a7f85` |
| 2241 4cdf2821 | `/var/tmp/lk2241.mSe3TPYn/CONTENTS.sha256` | `00acb89cb7f6f2d1eac9be7ed2d9100f534126b1a9ef92ad2e4db146eb7d981d` |
| 2562 4cdf2821 | `/var/tmp/lk-2562.tkDKxh3j/CONTENTS.sha256` | `e9527d1f0b004d3d9049bf56495882ff72be8c3a34951d508c45e8495fac7d7e` |
| 1036 evidence only | `/var/tmp/lkforce.bep7R7CX/CONTENTS.sha256` | `ff2e5dbd2c75fe16215801021fbff64f0ada4406db52a66e182a465ecf268cfe` |

### Decimonoveno punto de control

**1.172 candidatos distintos de litek8s, 1.392 exclusiones y 180 casos abiertos.**
De los 424 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1.777
casos iniciales, 205 tienen éxitos nuevos y 1.392 una decisión de alcance.
Las cifras abarcan varias revisiones. No se ejecutó la batería completa.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrada | 976 | 224 | 1.200 |
| Ampliada | 196 | 148 | 344 |
| Subtotal planificado | 1.172 | 372 | 1.544 |
| Revisión | 0 | 1.200 | 1.200 |

## 2026-12-29 · Recuperación del nodo y direcciones de origen de LoadBalancer

Los diagnósticos de v1.37.3 usaron la semilla 137003 y un proceso.
Los códigos corresponden al ejecutor y al verificador en vivo. Cada
prueba usó un clúster desechable o compartió un entorno aislado con su grupo.

### Recuperación de volúmenes locales

| Revisión | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `4cdf2821` | 2230, 2231 | Ambos volúmenes estáticos reales conservaron dispositivo e inodo tras dos reinicios por la sonda de actividad. Los consumidores del directorio y del archivo permanecieron Ready durante 63 y 62 segundos respectivamente. | 0 / 0 |
| `4cdf2821` | 2241 | Con `ef3375a0` y el proveedor local, el PID del agente pasó de 3126 a 3437. El mismo Pod y contenedor conservaron el PID 3261. Los 64 bytes coincidieron tras 20 segundos. | 0 / 0 |

La ejecución conservada de `d715b365` sigue fallida. Una auditoría de
solo lectura confirmó un éxito en vivo por nombre exacto sin reintentos
y pruebas de limpieza para 2081, 2082, 2119, 2120, 2156, 2157, 2193,
2194, 2305 y 2306. Solo hubo que repetir 2230 y 2231.

En 2241 se usaron identidades SSH temporales en la red aislada.
El alias de systemd controló el agente real en lk3. La API siguió
disponible y avanzó el latido Ready. El controlador registró
`--provider=local` en el comando y los metadatos.

### Clientes externos y de Pod

Ambas versiones comprueban el origen que observa el servidor HTTP real.
Compare el [cliente externo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/loadbalancer.go#L1016-L1078)
y el [cliente de Pod](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/loadbalancer.go#L1221-L1284).
Ambos usaron la política Local y la VIP de lk1 con un destino local
listo. Esta ubicación no prueba la conmutación por error.

| Revisión | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `4cdf2821` | 331 | Una ruta interna de las máquinas situó al cliente fuera del /16 de los nodos. El servidor vio la dirección original 172.30.77.99. Todos los nodos liberaron el puerto de salud 30001. | 0 / 0 |
| `4cdf2821` | 332 | Las 301 peticiones de 10.42.1.2 en lk2 llegaron a 10.42.0.2 con origen 192.168.77.82. El enmascaramiento de salida ocurrió antes de llegar a la VIP de lk1. | 1 / 1 |

Mantenga abierto 332. Eliminar el enmascaramiento de forma general
afectaría a otro tráfico de salida. Compare el [plano de datos externo](../kubernetes-integrations.md#reenvío-externo-de-tráfico-de-services)
antes de cambiar la política, el propietario del puerto o las rutas de retorno.

### Evento de modo de volumen y métricas de instantáneas

| Revisión | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `79e60181` | 2064 | Se vinculó la solicitud Filesystem y se asignó el consumidor. El evento FailedMount del UID indicó el uso incompatible de volumeDevices. Se liberaron todos los dispositivos de bucle. | 0 / 0 |
| `4e9e9efb` | 1221, 1222 | Las instantáneas dinámica y preaprovisionada llegaron a Ready. CreateSnapshot, CreateSnapshotAndReady y DeleteSnapshot aumentaron en uno para cada controlador. Dos PV en Released conservaron los finalizadores del aprovisionador externo. | 0 / 0 |

El caso 2064 verifica `d71c92c7`. El agente rechaza el modo incompatible
antes de acceder al volumen. El observador tomó 17 muestras del dispositivo
vinculado, pero ninguna durante los 23 ms de vida del Pod. El muestreo
por sí solo no descarta un montaje transitorio.

Mantenga abiertos 1221 y 1222. La verificación original del entorno
terminó con código 1 y la limpieza de la API con código 2. Tras verificar
la identidad y eliminar dos clases propias y dos sockets inactivos,
las máquinas pasaron los controles. Los PV persistieron hasta destruir
el entorno. Las [pruebas de métricas](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_snapshot.go#L349-L382)
no añaden la PVC a la lista que usa la [limpieza del simulador](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/base.go#L233-L253).
Compare la secuencia con Kubernetes original antes de decidir el alcance.
Conserve los finalizadores del aprovisionador externo.

### Frontal externo con comprobaciones de salud

El [caso 329](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/loadbalancer.go#L1081-L1172)
conserva una dirección de entrada antes de mover el único destino.
Use `--loadbalancer-owner=external` con el reenvío integrado de Services.
Abra el puerto en la máquina dedicada antes de publicar la dirección.
Envíe TCP al NodePort solo en nodos que devuelvan 200 en el puerto
de salud. Obtenga ambos puertos del Service. Nunca elija un destino
directamente a partir de la carga de prueba.

| Revisión | ID | Observación | Códigos |
| --- | --- | --- | --- |
| `5ae348ce` | 329 | Primer éxito. La VIP permaneció en 192.168.77.90:8081 al pasar por lk1, lk2 y lk3. Las nueve respuestas HTTP devolvieron 200. | 0 / 0 |
| `5ae348ce` | 329 | Segundo éxito. El puerto de salud 30001 seleccionó el nodo correcto para las nueve peticiones por el NodePort 30000. | 0 / 0 |
| `5ae348ce` | 329 | Tercer éxito. Volvieron a pasar las nueve peticiones. El controlador retiró los puertos y se limpió la API. | 0 / 0 |

Se reutilizaron los tres nodos con máquinas nuevas para el frontal y el
ejecutor. Se acredita 329 una vez en este entorno ampliado. El controlador
integrado publica un nodo independientemente de la ubicación del destino.
El filtro del plan de `e1792199` excluye los ID verificados de los grupos abiertos.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `79e60181` | `b676d62796ac671d3f2da169e0b3e7dbe5fe18e5` | `b91e59cd2fd92a957a3d4524a04ce159b977a5e4c7bf4e9a4e48578e933ac62a` |
| `aff32ff2` | `d753b44943cec7d7c86382da4bfd871b9b52c385` | `1201990ae1468826ecd8a177a9b17e4e4e54102fc71afba34dbefd4c50141bb5` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| 2230,2231 4cdf2821 | `/var/tmp/lkbindpair.1CNIZOTr/CONTENTS.sha256` | `7d9c07a511dfa069aeebfa1f60d0609e61973dd73631b36a6aec7dd3931bb767` |
| PGO 79e60181 | `/var/tmp/lk13a-79e60181.Cju8gg96/CONTENTS.sha256` | `a27586682244c08823504bd2800db9617447e4c26d1ead027e417fcb0e4140ba` |
| 332 4cdf2821 | `/var/tmp/lk-lb332.FTRH0lVp/CONTENTS.sha256` | `993058ca9e37ca7832af4c1b11bde7433fbeb07d4865c8ba671523e5eb4642c3` |
| 331 4cdf2821 | `/var/tmp/lk-lb331.lqguZm4L/CONTENTS.sha256` | `0373eb1b3ed7841aa5db3844af1c815b8f231bdd3e04c5e869e59c056425a661` |
| PGO aff32ff2 | `/var/tmp/lk13a-aff32ff2.oiVe8zxq/CONTENTS.sha256` | `f758282c8cc8f5a73d052633cdca3a10079203e7681567701dc1412e4048de63` |
| 1221,1222 4e9e9efb | `/var/tmp/lk-snapmetrics.Tw2VVCN6/CONTENTS.sha256` | `83bf655d4b9c84b514e76292685b4fb844e20ba4280214a5cb744daf7e17977f` |
| 329 5ae348ce | `/var/tmp/lk-elb329.ujkscmgy/CONTENTS.sha256` | `69463dc0cae42911765ea7503cb25ab0eedd6c8b4ebc89521c98487649f30308` |
| 2241 local 4cdf2821 | `/var/tmp/lk2241local.BfXuoVbB/CONTENTS.sha256` | `c586da83de77fa5dd05ffb858a89a9505413c6734ad63ad3c084f46be25d73cd` |
| 2064 79e60181 | `/var/tmp/lk-2064.0A9EtDZa/CONTENTS.sha256` | `9cb834a086e74280abb26dd293667de578c4c77a329c84099791a9d1b20ffc5c` |

### Vigésimo punto de control

**1.188 candidatos distintos de litek8s, 1.392 exclusiones y 164 casos abiertos.**
De los 440 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1.777
casos iniciales, 221 tienen éxitos nuevos y 1.392 una decisión de alcance.
Las cifras abarcan varias revisiones. No se ejecutó la batería completa.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrada | 990 | 209 | 1.199 |
| Ampliada | 198 | 147 | 345 |
| Subtotal planificado | 1.188 | 356 | 1.544 |
| Revisión | 0 | 1.200 | 1.200 |

## 2026-12-29 · Recuperación de volúmenes y reenvío externo

Los diagnósticos v1.37.3 usaron un proceso y la semilla 137003 en
máquinas desechables de Fedora. Los pares de códigos corresponden al
ejecutor y al verificador en vivo. El [plan de ejecución](../../specs/13a-nonconformance-plan-v1.37.3.csv)
separa los entornos de la IP virtual externa y del complemento de
dispositivos de ejemplo.

### Persistencia tras el reinicio de un nodo

El proveedor local detuvo el servicio del nodo mediante su alias de
systemd. La API en lk1 conservó el PID 2120. Se actualizó la señal
Ready de cada nodo tras reiniciar. El UID del Pod, la identidad del
contenedor, el inodo y el resumen de los 64 bytes escritos antes del
reinicio coincidieron tras la espera de 20 segundos de la prueba.
No quedaron dispositivos de bucle ni montajes.

| Revisión | ID | Volumen local | Nodo y PID del agente | Lectura | Salidas |
| --- | --- | --- | --- | ---: | --- |
| `79e60181` | 2093 | blockfs | lk2, 3623 → 3953 | 22.40 s | 0 / 0 |
| `79e60181` | 2130 | dir-bindmounted | lk3, 3850 → 4169 | 22.64 s | 0 / 0 |
| `79e60181` | 2167 | dir-link-bindmounted | lk2, 3296 → 3623 | 22.82 s | 0 / 0 |
| `79e60181` | 2204 | dir-link | lk3, 3230 → 3542 | 22.48 s | 0 / 0 |
| `79e60181` | 2317 | tmpfs | lk3, 3542 → 3850 | 22.40 s | 0 / 0 |

### IP virtual externa con un Pod cliente

El caso 332 pasó en `79e60181` con código 0 en el ejecutor y el
verificador en vivo. E60 combina un frontal externo con comprobaciones
de estado y reenvío de Services exclusivamente mediante kube-proxy
v1.33.13 en los tres nodos. La [solicitud del Pod](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/loadbalancer.go#L1221-L1284)
a 192.168.77.90:80 pasó por DNAT en el cliente y WireGuard.
El servidor 10.42.0.2 en lk1 vio 10.42.1.2 en lk2. Se verificó por
separado el reenvío a través del puerto externo. No hubo una muestra
con ambos Pods en el mismo nodo.

En la ejecución integrada anterior se perdió el origen del Pod en
cada solicitud. Acreditar el resultado solo en E60. Un cambio global
del enmascaramiento también afectaría a otras salidas. Instalar
`ipset` antes de ejecutar. Su ausencia causó el código 1 en la
limpieza del proxy. Tras retirar las cadenas restantes del entorno,
todas las máquinas pasaron los controles de limpieza IPv4 e IPv6 y
el desmontaje devolvió 0.

### Capacidad CSI y montajes obsoletos

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `5ae348ce` | 1225, 1226, 1227 | Con storageCapacity falso o ausente, lk2 aceptó al consumidor sin objeto de capacidad. Con storageCapacity activo, lk1 anunció 100 GiB y ejecutó al consumidor. | 0 / 0 |
| `4e9e9efb` | 1306 | Con containerd y crictl, el volumen hostpath se vinculó y se adjuntó. El nivel SELinux solicitado `s0:c0,c1` provocó CreateContainerConfigError antes de la parada de la prueba. | 1 / 1 |

Cada caso de capacidad verificó la topología, la conexión del volumen,
un montaje visible en el nodo y llamadas de publicación y retirada
para el UID correcto. Tres sockets inactivos causaron el código 1 en
la primera comprobación de máquinas y en el proceso global. Tras la
limpieza protegida del entorno, los mismos controles y el desmontaje
devolvieron 0.

En 1306 el consumidor nunca arrancó. Quedaba un socket inactivo antes
de destruir las máquinas. Mantener la exclusión por capacidad de
`18a9e3f2` hasta que el entorno aislado CRI, los contenedores y los
montajes CSI admitan el contexto solicitado. El motor integrado también
carece del punto de acceso CRI para la [prueba de recuperación](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/subpath.go#L366).

### Recursos ampliados

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `5ae348ce` | 944, 1001 | La API rechazó el nombre de recurso inválido con 422. El Pod asignado al nodo sin controlador notificó FailedPrepareDynamicResources. Ambos casos paralelos pasaron. | 1 / 1 |
| `5ae348ce` | 941 | El complemento obtuvo la asignación. Su Dev-1 existía solo dentro del complemento. El consumidor agotó el plazo de 300 segundos con CreateContainerError. | 1 / 1 |
| `4cdf2821` | 1091, 1092 | 1091 pasó. Diez Pods de carga por nodo dejaron ocho bytes asignables. El Pod adicional notificó almacenamiento efímero insuficiente. En 1092 ambas escrituras de estado del nodo devolvieron 409 antes de crear la RuntimeClass o contabilizar la sobrecarga. | 1 / 1 |

Se limpiaron ambas ejecuciones mixtas. En 941 quedaron metadatos del
complemento y cero dispositivos asignables hasta destruir las máquinas.
Verificar el [cambio del entorno](#archivos-del-complemento-de-dispositivos-de-ejemplo)
de `67b986a9` antes de acreditar el caso.

El [caso 1092](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/scheduling/predicates.go#L218-L314)
usa la versión de recurso cero para añadir y quitar capacidad manual.
`90c1ce66` acepta esa versión al actualizar el estado del nodo por PUT,
comprueba el UID y conserva la especificación vigente. `6e1784d6`
publica la capacidad manual como asignable en cada latido. Al principio
la regresión no encontró ningún valor asignable para 1.000 unidades.
Pasaron las 50 pruebas específicas. Comprobar el consumo de 700 unidades
y el rechazo de un Pod de 200 unidades con una sobrecarga de 250.
Verificar que ambos campos queden limpios al terminar.

### Métricas de terminación

El caso 512 pasó en `4e9e9efb` con códigos 0 / 0. El comando terminó
explícitamente con 139. Solo lk1 registró la terminación del contenedor
con motivo Error. El contador siguió en uno tras la eliminación. Ningún
contenedor se reinició y las 378 lecturas por proxy devolvieron HTTP 200.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `4cdf2821` | `affd6dd2d2fe596fd69e2ea5539b02384d1e247d` | `75ca8368510e4f55a282ca569871b58e2d3e37824fec84fe733b63a7cff807a0` |
| `4e9e9efb` | `f98ccb1f6db063042e601c498e9cfa82452fb769` | `432f60e44326e897c1cced0ff86f4f716b6b04a134e02d97d4daf5c47d5ee656` |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `79e60181` | `b676d62796ac671d3f2da169e0b3e7dbe5fe18e5` | `b91e59cd2fd92a957a3d4524a04ce159b977a5e4c7bf4e9a4e48578e933ac62a` |
| `a0437e15` | `c422277bb7ba118644b7e469ab2e7ebf0c67ba32` | `f3d0d97251a8f8b29ffebe213bce9d4139d8a24dd38b0faf4c756c10a8441c59` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| 1091,1092 4cdf2821 | `/var/tmp/lk-sched1091.OXP3N57e/CONTENTS.sha256` | `4e8ed39ba9deae92955f9a32c6ace801aaf364c849648edaf2d89d420d26d249` |
| 512 4e9e9efb | `/var/tmp/lk-term512.ROaRjZSl/CONTENTS.sha256` | `653cf3c5bd20cd596cc254b4d8c91f6a06e2fd894a6cf229b5cb763f4106e8d2` |
| PGO a0437e15 | `/var/tmp/lk13a-a0437e15.pZC84fJK/CONTENTS.sha256` | `2265ad349a506e39bcf49bf58517d2a1d12289661ce247279f5e2ec3517a9454` |
| 1306 4e9e9efb | `/var/tmp/lk1306.XaY6YVKI/CONTENTS.sha256` | `45ebe26216720a3336eab855c9ffb74f8cad4d6178dbbc4f15442bb4cd5f7c9f` |
| 941,944,1001 5ae348ce | `/var/tmp/lkedra3.ZunRZosE/CONTENTS.sha256` | `ec16d99344b7703a168c12814dc95b7ba5ddc348fe8bb08699892e4f8479325e` |
| MAP 1225,1226,1227 5ae348ce | `/var/tmp/lk1225.YLXYMSgW/CONTENTS.sha256` | `7d734cef3556a82c8e472cc40492b21a50dde3f6709144faaf5a3d40cf1826a8` |
| 332 79e60181 | `/var/tmp/lk-external332.hMrjzrzv/CONTENTS.sha256` | `e24e0a29fd270d1a71a6d628ead7f2f614b117106c1331cce4f9a04bcd09959e` |
| 2093,2130,2167,2204,2317 local 79e60181 | `/var/tmp/lkworker5.rCsOkCA0/CONTENTS.sha256` | `903eab10f5099e436758d94a337de722abf26dad473b2633dfa0454f1f2fe2bc` |

### Vigésimo primer punto de control

**1.201 candidatos distintos de litek8s, 1.393 exclusiones y 150 casos abiertos.**
De los 453 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1.777
casos iniciales, 234 tienen éxitos nuevos y 1.393 una decisión de alcance.
Las cifras abarcan varias revisiones. No se ejecutó la batería completa.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrada | 992 | 206 | 1.198 |
| Ampliada | 209 | 137 | 346 |
| Subtotal planificado | 1.201 | 343 | 1.544 |
| Revisión | 0 | 1.200 | 1.200 |

## 2026-12-29 · Reinicios con CSI y rechazo por capacidad

El ejecutor v1.37.3 usó un proceso y la semilla 137003. Los pares de
códigos corresponden al ejecutor y al verificador en vivo. Las pruebas
usaron máquinas desechables en Fedora con redes privadas y credenciales
propias de cada ejecución.

### Reinicio de nodo con volúmenes CSI reales

| Revisión | IDs | Observación | Salidas |
| --- | --- | --- | --- |
| `79e60181` | 1552, 1553, 1554 | En lk2 el primer Pod conservó su UID, contenedor, inodo y resumen de 64 bytes tras 22,50 segundos. Tanto la eliminación gradual como la inmediata con el agente parado retiraron el montaje del UID correcto tras la recuperación. | 0 / 0 |

Cada reinicio cambió el PID del agente y actualizó el latido del nodo.
Los cuatro contenedores del controlador hostpath mantuvieron su
identidad. La comprobación inicial del directorio devolvió 1 porque
el controlador conservó un `state.json` vacío. La revisión posterior
confirmó la ausencia de volúmenes, conexiones y montajes residuales.
La limpieza y el desmontaje devolvieron 0.

Los casos 1255 y 1335 pasaron por separado en `79e60181` con códigos
0 / 0. Tras reiniciar el nodo, el dispositivo de bloque (7:0) y el
volumen ext4 devolvieron resúmenes idénticos de 64 bytes tras 22,33 y
22,36 segundos. Los PID de las cargas, UID de los Pods e identificadores
de los contenedores se mantuvieron mientras cambiaron los PID de los
agentes. Ambos nodos actualizaron su latido Ready.

En 1238 el controlador CSI de prueba y la política de propagación
pasaron en `79e60181` con códigos 0 / 0. La solicitud en eliminación
siguió protegida. El consumidor montado y su proceso sobrevivieron.
Las lecturas del historial RPC tuvieron éxito cuatro veces antes
del reinicio y 93 después. Una falló durante el reinicio. No hubo
NodeUnpublishVolume prematuro. La revisión inicial de las máquinas y
el proceso global devolvieron 1. Tras retirar con comprobaciones un
socket inactivo en lk2, todos los controles y el desmontaje devolvieron 0.

En la misma revisión, 1317 y 1318 pasaron con códigos 0 / 0. Las
eliminaciones con cero y 30 segundos de gracia respectivamente se
solicitaron con el agente de lk2 parado. Tanto los montajes normales
como los de subPath coincidieron con los del contenedor y desaparecieron
tras la recuperación. El PID del agente pasó de 3329 a 3939 y a 4835.

### Rechazo por capacidad

Con el seguimiento activo, los casos 1228–1230 pasaron en `5ae348ce`
con códigos 0 / 0. Para una solicitud de 1 GiB el controlador de prueba
anunció 1 MiB, ninguna capacidad y 1 MiB por nodo, respectivamente.
Cada UID de Pod tuvo un evento FailedScheduling y una condición
Unschedulable por almacenamiento insuficiente. No apareció ningún
PV, conexión de volumen ni montaje del consumidor. La primera revisión
de las máquinas y el proceso global devolvieron 1 por tres sockets
inactivos. La limpieza protegida, los controles repetidos y el
desmontaje tuvieron éxito.

### Puntuación por capacidad

Los casos 1231–1233 pasaron en `5ae348ce` con códigos 0 / 0. Los cuatro
consumidores tuvieron solicitudes vinculadas, raíces de montaje visibles
en los nodos y llamadas correspondientes de publicación y retirada.
La primera comprobación y el proceso global volvieron a devolver 1 por
tres sockets inactivos. La limpieza protegida, los controles finales
y el desmontaje tuvieron éxito.

| ID | lk1 | lk2 | lk3 | Ubicación |
| --- | ---: | ---: | ---: | --- |
| 1231 | 10 GiB | 100 GiB | 10 GiB | lk2 |
| 1232 | 200 GiB | 20 GiB | 20 GiB | lk1 |
| 1233 | 10 GiB | 10 GiB | 100 GiB | lk3 × 2 |

La mayor capacidad coincidió con el único nodo con controlador
admisible y afinidad obligatoria. Mantener estos casos como regresiones
de ubicación y montaje. Para aislar la puntuación, ejecutar las tres
pruebas `controllers::scheduler::tests::csi_capacity`. Todas pasaron.
Con ambos destinos admisibles, la prueba de competencia eligió el nodo
más ocupado con 100 GiB y cambió al otro tras aumentar su capacidad de
10 a 200 GiB.

### Comparación de instantáneas con Kubernetes original

Los [casos de métricas](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_snapshot.go#L349-L382)
crean la solicitud sin añadirla a la lista de [limpieza del controlador](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/base.go#L242-L253).
Ambas versiones fijadas siguen ese orden. Los casos 1221 y 1222 en
Kubernetes v1.37.3 original pasaron con códigos 0 / 0 y coincidieron
los tres incrementos de métricas. Los aprovisionadores terminaron
12,258 y 12,291 segundos antes de retirar las PVC. En litek8s los Pods
del controlador desaparecieron 1,845 y 1,774 segundos antes de la
retirada. Se desconoce el instante exacto de salida de sus procesos.

Ambos entornos conservaron dos clases de instantáneas y dos PV en
Released. Kubernetes original conservó ambos finalizadores de PV sin
marca de eliminación. En litek8s los volúmenes tenían marcas de
eliminación y solo el finalizador del aprovisionador externo. No aparece
DeleteVolume en los registros disponibles. Mantener las comprobaciones
como diagnósticos desechables. `ffb02fee` las excluye de las ejecuciones
repetibles hasta que el controlador activo pueda recuperar los volúmenes.

### Jobs que nunca terminaron

En `4e9e9efb` los casos 89 y 94 fallaron con códigos 1 / 1. Durante
cinco minutos reales el CronJob de 89 creó cinco Jobs activos. Cada
uno tenía un límite de un reintento. El comando terminó con código 1
y se reinició hasta cinco veces. No había un Job fallido para limpiar
el historial. El caso 94 almacenó un CronJob con `bad-time-zone` y
devolvió HTTP 201. Ambos entornos quedaron limpios.

El [controlador de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/job/job_controller.go#L1666-L1689)
cuenta los reinicios de contenedores normales y de inicio en Pods
Running y Pending de Jobs OnFailure. La misma regla aparece en
v1.33.13. Una regresión local mostró la ausencia de FailureTarget.
`c0972547` guarda esa decisión antes de eliminar los Pods y espera a
que se detengan. Pasaron las 53 pruebas específicas de Job y CronJob.
Repetir 89 al cambiar los minutos reales y 94 con la validación de
zonas de `517f4132`.

### Desalojo por prioridad durante una parada gradual

El [caso 1100](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/scheduling/preemption.go#L314-L470)
falló en `4e9e9efb` con códigos 1 / 1. La prueba de v1.32 usa una
espera preStop de 79 segundos y 80 segundos de gracia. Los 30 Pods
de prioridad baja se ejecutaron y fueron desalojados. Ninguno de los
15 Pods de prioridad alta recibió una nominación antes de expirar
el plazo. Solo siete recibieron alguna. Los 15 llegaron a ejecutarse,
pero también se desalojaron 13 Pods de prioridad media. Se eliminaron
los 75 Pods y los recursos sintéticos.

Una reproducción con dos plazas dejó el segundo Pod de prioridad
media sin nominación. `be095a00` evita contar dos veces a la víctima
y a su sustituto al simular el desalojo. La asignación real sigue
esperando la liberación del dispositivo. Pasaron las 104 pruebas
específicas. Repetir con 75 Pods y verificar cada nominación antes
de acreditar el caso.

### Control local de bloque

El caso 2215 pasó en `aff32ff2` con códigos 0 / 0. El volumen estático
Block se vinculó antes de crear el Pod. La afinidad eligió lk2.
El agente notificó FailedMount para el UID correcto porque los
dispositivos de bloque sin formato requieren un controlador CSI.
No se inició ningún contenedor ni se publicó ningún volumen.

### Requisitos de red

El caso 327 se omitió en `4e9e9efb` con códigos 0 / 1. El cliente
y el servidor se ejecutaron en nodos diferentes. El núcleo
6.8.0-147-generic carecía de CONFIG_NF_CONNTRACK_PROCFS y falló la
comprobación `which conntrack` del ejecutor. El ajuste de la máquina
era de 60 segundos. No se midió el temporizador real de CLOSE_WAIT
frente a los 3.600 segundos esperados.

La consulta de ruta de 426 devolvió Network is unreachable en Fedora,
código 2. No se enviaron paquetes. `15c1c2e8` conserva el fallo anterior
hasta que un entorno de doble pila pueda alcanzar el destino IPv6 público.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `4e9e9efb` | `f98ccb1f6db063042e601c498e9cfa82452fb769` | `432f60e44326e897c1cced0ff86f4f716b6b04a134e02d97d4daf5c47d5ee656` |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `79e60181` | `b676d62796ac671d3f2da169e0b3e7dbe5fe18e5` | `b91e59cd2fd92a957a3d4524a04ce159b977a5e4c7bf4e9a4e48578e933ac62a` |
| `aff32ff2` | `d753b44943cec7d7c86382da4bfd871b9b52c385` | `1201990ae1468826ecd8a177a9b17e4e4e54102fc71afba34dbefd4c50141bb5` |
| `de069611` | `5512a13d7795b7b26c4bc56fcf2e2c298737c412` | `dd567f885d2ee84d569f53411d20c988900a087e927bee528d3710aa6d58b859` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| 89,94 4e9e9efb | `/var/tmp/lk-cron89.q4kth1dH/CONTENTS.sha256` | `67111b5a2a674ce12d1a3f841212a98549b9838d421be4fbdd5159710bff50a9` |
| 1100 4e9e9efb | `/var/tmp/lk-preempt1100.13yL4J26/CONTENTS.sha256` | `2ade1903b5b0a5ea5d27366b956b8cc9c15cc5556898a4ad5231d76fbc42d0f7` |
| 327 4e9e9efb | `/var/tmp/lk-close327.GhIY92Nn/CONTENTS.sha256` | `9db0a8e18bc04d052fedf356e7804b3a766674953b38e02eac75929558aa0b5f` |
| PGO de069611 | `/var/tmp/lk13a-de069611.QvEeM7K3/CONTENTS.sha256` | `243861af6326c413a088b3f4f29a6de179e853463df2d232bd7cd7e7dd976e25` |
| 1228,1229,1230 5ae348ce | `/var/tmp/lk1228.BbVusIZr/CONTENTS.sha256` | `711d9d9ee877ac236e1c1bea4eb46eadb19cee76c5d849f4557eebda0dee9d4f` |
| MAP 1231,1232,1233 5ae348ce | `/var/tmp/lk1231.Cmg6yCAo/CONTENTS.sha256` | `22e354cba738b6a7a3e0e38e9a4eb188ca67a090f2120193f47a8b7ae7094303` |
| Estándar 1221,1222 | `/var/tmp/lk-stock-snap.jeB8LFon/CONTENTS.sha256` | `d4f670fba91b8cfd0950116f58ee817acfd65a5a84922e10cfb265099b665127` |
| 1552,1553,1554 local 79e60181 | `/var/tmp/lkcsirestart.pW6envUZ/CONTENTS.sha256` | `5b2f610bbb09aeacbe6933eb6cd62c3b9e01526b8c9bffb47c857d40ca2c95b5` |
| 1255,1335 local 79e60181 | `/var/tmp/lkcsiblock.69QKKZMH/CONTENTS.sha256` | `0851497ae2b71d08054d6b7ba0944a67d979c13d2f956c5b4acf5e71691cde5f` |
| 1238 local 79e60181 | `/var/tmp/lk1238.1LjUXBti/CONTENTS.sha256` | `e1e007959091c2b3a542dc9c50ffa34307e665b2396db12760776acafc04bb46` |
| 1317,1318 local 79e60181 | `/var/tmp/lk1317.li5cxf45/CONTENTS.sha256` | `e9a11be31e82d892a30eebe26b02b4893ab9cd93458f003f9558ac21b92d7c94` |
| 2215 aff32ff2 | `/var/tmp/lk2215.RWX4juRJ/CONTENTS.sha256` | `9ba0b0d1d307a9cbc52619e39ae98b4c426113dc9a90ff2b695c6b855eeb631f` |

### Vigésimo segundo punto de control

**1.216 candidatos distintos de litek8s, 1.396 exclusiones y 132 casos abiertos.**
De los 468 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1.777
casos iniciales, 249 tienen éxitos nuevos y 1.396 una decisión de alcance.
Las cifras abarcan varias revisiones. No se ejecutó la batería completa.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrada | 993 | 205 | 1.198 |
| Ampliada | 223 | 123 | 346 |
| Subtotal planificado | 1.216 | 328 | 1.544 |
| Revisión | 0 | 1.200 | 1.200 |

## 2026-12-30 · Asignación de dispositivos y verificación de nodos

Los diagnósticos v1.37.3 usaron la semilla 137003 y un proceso en
máquinas aisladas de Fedora. Los pares de códigos corresponden al
ejecutor y al verificador en vivo.

### Complemento de dispositivos de ejemplo

Con el [entorno desechable](#archivos-del-complemento-de-dispositivos-de-ejemplo)
de `67b986a9`, el caso 941 pasó en `5ae348ce` con códigos 0 / 0.
La comprobación previa rechazó inicialmente los paquetes de instalación
fijados. Tras corregirla, se ejecutó la prueba una sola vez. El
complemento obtuvo la asignación con diez dispositivos DRA disponibles
en lk1. Las 58 observaciones confirmaron el dispositivo e inodo
64769/85146 en el complemento, la máquina y el consumidor en ejecución.
No apareció ningún estado de solicitud de recurso ampliado.

Tras la limpieza no quedaban asignaciones pendientes, sockets activos
del ejemplo ni entradas CDI. Dev-1, los metadatos y una capacidad de
dos con cero asignables permanecieron hasta destruir las máquinas.
Mantener este caso aislado.

### Programación de solicitudes y disponibilidad del nodo

Los cinco casos pasaron en `a0437e15` con códigos 0 / 0. Los restos
temporales desaparecieron sin intervención. No quedaron registros de
controladores, entradas CDI, objetos de prueba ni tareas pendientes
en el diario.

| IDs | Corrección | Verificación |
| --- | --- | --- |
| 971, 1026 | `a0437e15` | Ambas actualizaciones de estado tuvieron éxito antes de la programación. Los Pods se ejecutaron sin solicitudes generadas. |
| 987, 1021 | `fd39c88b` | Ambos Pods quedaron sin programar e informaron del error de ejecución de CEL para el selector original. |
| 1018 | `0b6b72db` | El Pod asignado quedó Pending durante 20,013 segundos sin asignación de dispositivos, preparación correcta ni inicio de contenedor. |

### Reinicio de todos los contenedores

Los casos 705–709 pasaron en `aff32ff2` con códigos 0 / 0. Cada Pod
conservó su UID, IP y espacios de nombres de red e IPC. La condición
AllContainersRestarting desapareció tras un único ciclo en 95–197 ms.
No quedaron procesos ni auxiliares.

| ID | Causa | Resultado verificado |
| --- | --- | --- |
| 705 | Salida 42 | Dos contenedores se reiniciaron una vez cada uno. |
| 706 | Salida 1 y después 42 | El contenedor de origen se reinició dos veces y su compañero una. |
| 707 | Contenedor normal con salida 42 | Se reiniciaron los cuatro contenedores. |
| 708 | Contenedor auxiliar con salida 42 | Se reiniciaron los cuatro contenedores. |
| 709 | Contenedor de inicio con salida 42 | Se repitió el inicio de los contenedores de inicio y auxiliar antes del arranque normal. |

### Nueva vinculación y ampliación de un volumen retenido

El caso 1187 pasó en `aff32ff2` con códigos 0 / 0. Ambos consumidores
verificaron raíces de montaje reales y llamadas de publicación y
retirada por UID. El volumen retenido pasó de Released a Available.
La solicitud vinculada de nuevo indicó primero 1 GiB y llegó a 6 GiB
tras NodeExpandVolume. Se retiraron las condiciones de ampliación y
la anotación de capacidad anterior. Un socket inactivo en lk1 provocó
el código 1 en el primer control de las máquinas y en el proceso
global. La limpieza protegida, los mismos controles y el desmontaje
tuvieron éxito.

### OpenAPI agregado y CBOR

Los casos 49, 47 y 12 pasaron en `a0437e15` con salidas 0 / 0 y
observabilidad activa. Tras `b265703f`, el caso 49 verificó la ida y
vuelta de las 25 versiones elegibles de las 27 entradas del índice,
incluida metrics.k8s.io/v1beta1. Tras `60bb4af4`, el 47 verificó los
esquemas reales v1beta1 de Flunder, FlunderList, FlunderSpec y
FlunderStatus. El registro desapareció antes de la prueba siguiente.

Ambos casos en serie usaron sample-apiserver:1.29.2 con etcd:3.7.0-0
y ningún reinicio. La etiqueta 1.17 del caso 12 es histórica. El
[manifiesto de v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/utils/image/manifest.go#L228)
y el [de v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/utils/image/manifest.go#L216)
seleccionan la misma imagen. `e6a77f59` corrige las instrucciones.
Tanto el cliente generado como el dinámico recibieron un 415 y la
siguiente simulación tuvo éxito. Se recuperó el índice original byte
por byte. Conservar el antecedente de tiempo agotado en el despliegue
hasta completar los otros dos intentos de B36.

### Rechazo de Block local con cinco tipos de almacenamiento

Los casos 2066, 2104, 2141, 2178 y 2290 pasaron en `aff32ff2` con
salidas 0 / 0. Faltaba un script de verificación en la primera
comprobación, que se detuvo antes de Ginkgo. El entorno de reemplazo
ejecutó cada caso una sola vez.

| ID | Almacenamiento local |
| --- | --- |
| 2066 | ext4 en un dispositivo de bucle |
| 2104 | Directorio con montaje de enlace |
| 2141 | Enlace a un directorio con montaje de enlace |
| 2178 | Enlace a un directorio |
| 2290 | tmpfs |

Las cinco solicitudes Block estáticas se enlazaron antes de crear el
Pod. En el nodo elegido por afinidad, cada consumidor quedó en Pending
con FailedMount porque los volúmenes de bloque sin formato requieren
un controlador CSI. No se publicó ningún volumen. Se liberaron todos
los dispositivos de bucle, montajes y archivos de respaldo. Usar estos
casos junto con el control de directorio 2215 solo para verificar el rechazo.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `aff32ff2` | `d753b44943cec7d7c86382da4bfd871b9b52c385` | `1201990ae1468826ecd8a177a9b17e4e4e54102fc71afba34dbefd4c50141bb5` |
| `a0437e15` | `c422277bb7ba118644b7e469ab2e7ebf0c67ba32` | `f3d0d97251a8f8b29ffebe213bce9d4139d8a24dd38b0faf4c756c10a8441c59` |
| `ac1c23eb` | `51c171997dc846b3cc2307c386a545d42de6db0b` | `e5879938814fd409757fba0f5d142248331b17600726dd1beee2e087443b5dcd` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| PGO ac1c23eb | `/var/tmp/lk13a-ac1c23eb.7wVEzGbn/CONTENTS.sha256` | `13ff4c0ef701f265287cdb98a0ecaba9bbae00c712e9384892e40dffa24bcc8f` |
| 705,706,707,708,709 aff32ff2 | `/var/tmp/lk-restart705.oKBTqoV8/CONTENTS.sha256` | `d5e58521f65266c6c91aac74906b6cb7b0c39ffd2304bc84090e11be6be18708` |
| MAP 1187 aff32ff2 | `/var/tmp/lk-1187.jl1KtGGQ/CONTENTS.sha256` | `9cfd54f7c33f8f9788ea0a562a555ac54c4d488b89b37489799473ece3345d0a` |
| 941 5ae348ce | `/var/tmp/lk941.bYvDDFfC/CONTENTS.sha256` | `59477d674bbe251c7ae06e768586945fe931fea383e4615648d1dc07558eed66` |
| 12,47,49 a0437e15 | `/var/tmp/lk-openapi49.ZIGWaovs/CONTENTS.sha256` | `7e8fed4e211a26efb39a92ef60a2f4d5d2879c245b89ecb186dc0246834266ae` |
| 971,987,1018,1021,1026 a0437e15 | `/var/tmp/lkdra5.m3mivf63/CONTENTS.sha256` | `e374d3dd3bdeb3be34369d7fcd8f90e1b932655e1a7fd362cdd57adc7f9cbf16` |
| 2066,2104,2141,2178,2290 aff32ff2 | `/var/tmp/lk-block5.Mz5B4qAb/CONTENTS.sha256` | `2d9f2502deee98edf2235f65337b6e9ae1d218efd1d607e90f034ef5876cc06f` |

### Vigésimo tercer punto de control

**1.236 candidatos distintos de litek8s, 1.396 exclusiones y 112 casos abiertos.**
De los 488 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1.777
casos iniciales, 269 tienen éxitos nuevos y 1.396 una decisión de alcance.
Las cifras abarcan varias revisiones. No se ejecutó la batería completa.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrada | 1.008 | 190 | 1.198 |
| Ampliada | 228 | 118 | 346 |
| Subtotal planificado | 1.236 | 308 | 1.544 |
| Revisión | 0 | 1.200 | 1.200 |

## 2026-12-30 · Planificación y comprobaciones de entorno

Estos diagnósticos de v1.37.3 usaron la semilla 137003 y un solo
proceso de prueba en máquinas aisladas de Fedora. Los pares de códigos
de salida corresponden al ejecutor y al verificador en vivo.

### Zona horaria de CronJob

Tras `517f4132`, el caso 94 pasó por separado en `de069611` con
salidas 0 / 0. El único POST devolvió HTTP 422 e IsInvalid pasó
para bad-time-zone. El código fuente situó el error en spec.timeZone.
No se conservó el cuerpo de la respuesta. No se guardó ningún CronJob,
Job, Pod ni evento y se eliminó el espacio de nombres. El caso solo
comprueba el rechazo.

### Ciclo de vida del controlador DRA

Cinco casos pasaron en `4e9e9efb` con crun y salidas 0 / 0.
Se revirtió la preparación de las seis solicitudes y desaparecieron
los 11 ResourceSlices.

| ID | Observación |
| --- | --- |
| 1016 | Los tres segmentos de los nodos coincidieron con sus UID y dispositivos. |
| 1015 | El complemento preparó una solicitud que ningún contenedor usó. |
| 1019 | La preparación tuvo éxito tras el fallo provocado. La prueba suma las llamadas v1 y v1beta1. No se obtuvieron recuentos individuales. |
| 1013 | La misma solicitud sobrevivió a dos reinicios y tres identificadores de contenedor. |
| 1022 | Cada nodo ejecutó un consumidor con su dispositivo local. |

### Presupuestos de Pod en crun

Tras `0dd14435` y `ac1c23eb` los seis casos pasaron con salidas
0 / 0 y delegación de escritura en cgroup v2. Se comprobaron recursos
admitidos, cgroups hijos y estado de los contenedores. Todos llegaron
a Ready sin reinicios. No quedaron cgroups de Pod.

| ID | QoS | cpu.max | cpu.weight | memory.max |
| --- | --- | --- | ---: | ---: |
| 702 | Guaranteed | 20000 100000 | 8 | 268435456 |
| 809 | Guaranteed | 10000 100000 | 4 | 104857600 |
| 814 | Burstable | 10000 100000 | 2 | 104857600 |
| 822 | Burstable | max 100000 | 4 | max |
| 824 | Guaranteed | 12000 100000 | 5 | 125829120 |
| 827 | Guaranteed | 10000 100000 | 4 | 104857600 |

Son los valores del cgroup padre. En el caso 702 no hubo evento
ResizeCompleted al crear el Pod. Se repitió el 822 como control del
cambio en el padre. Ambos hijos conservaron CPU y memoria sin límite.
Solo se contabilizan cinco éxitos nuevos.

### Escalado automático con solicitudes del Pod

Tras `5e2f6cf3` el caso 208 pasó en `4e9e9efb` con salidas 0 / 0.
Usar tres máquinas con crun integrado, dos CPU y 2.560 MiB cada una
para E12. Los cinco Pods solicitaron 500m de CPU solo a nivel de Pod.
Con un objetivo del 20 %, el uso total de 249,8m produjo un 50 % de
utilización y las réplicas Ready pasaron de una a tres. Con 700,5m y
46 % llegaron a cinco. Ambos eventos de escalado tuvieron éxito sin
errores de métricas. Mantener separado el entorno histórico con containerd.

En otra ejecución en serie de los casos 812, 813, 815–819, 825, 826
y 828–830 en `ac1c23eb` pasaron los 12 con salidas 0 / 0. Los 24
contenedores llegaron a Ready sin reinicios. Coincidieron QoS, recursos
predeterminados, límites y pesos del padre y de los hijos. No quedaron
cgroups. Todos los Pods mantuvieron la generación observada en uno.
Esto solo verifica la creación y la aplicación de valores predeterminados.

### Capacidad de conexión CSI agotada

El caso 2562 pasó en `de069611` tras `b1ef1725` con salidas 0 / 0.
El componente de conexión activó MutableCSINodeAllocatableCount, el
controlador pidió actualizaciones cada diez segundos y CSINode carecía
de valor allocatable. Las 296 lecturas coincidieron en el UID de
VolumeAttachment, PV, solicitud, nodo y controlador. Todas devolvieron
ResourceExhausted con código 8 y omitieron attached. Tras 124,503 segundos
el Pod falló con VolumeAttachmentLimitExceeded. No hubo montaje ni
arranque de contenedores. El socket del proxy desapareció sin intervención
y todas las máquinas pasaron los controles finales.

### Observación de conntrack

La auditoría del caso 327 verificó las 319 entradas del manifiesto
anterior. Los núcleos 6.8.0-147-generic y 6.8.0-155-generic carecen
de CONFIG_NF_CONNTRACK_PROCFS. La prueba descartó los dos errores
de detección. La inspección independiente de la única capa de
distroless-iptables:v0.9.10 para linux/amd64 confirmó que faltan
`which` y `conntrack`. La biblioteca compartida está presente.

| Artefacto | SHA-256 |
| --- | --- |
| amd64 | `89f0db4ef87c640d97e77fb8cf2ec6cb48bcb9644c76e2e2e0ccafee1e8dc4d1` |
| tar.gz | `efb3db7d4bb7fc1fa2e3de3f3aa9193d7ea99a24ce46ed06cf3298d851b16da6` |

`99adc427` conserva la omisión y los 44 éxitos de CI de Kubernetes.
Reabrir con un núcleo o imagen oficial que permita la comprobación
original. Verificar el temporizador real de la conexión sin cambiar
los valores globales.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `4e9e9efb` | `f98ccb1f6db063042e601c498e9cfa82452fb769` | `432f60e44326e897c1cced0ff86f4f716b6b04a134e02d97d4daf5c47d5ee656` |
| `de069611` | `5512a13d7795b7b26c4bc56fcf2e2c298737c412` | `dd567f885d2ee84d569f53411d20c988900a087e927bee528d3710aa6d58b859` |
| `ac1c23eb` | `51c171997dc846b3cc2307c386a545d42de6db0b` | `e5879938814fd409757fba0f5d142248331b17600726dd1beee2e087443b5dcd` |
| `6e1784d6` | `912f400ecfa352bf93d222910e6b4716c8c847f0` | `c215d7cc9933ec4f21b3b5ea338a99ce1f02849b903e983d1511a9da9ff399c2` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| 1016,1015,1019,1013,1022 4e9e9efb | `/var/tmp/lkdralife.7qEC85p1/CONTENTS.sha256` | `1df2fa60218a0cf12a8cdf0e5eea447f1c81bb4d8e2742a29af8981a99f72831` |
| 208 4e9e9efb | `/var/tmp/lk208.bHqxXzSg/CONTENTS.sha256` | `9650fd2650eb63bd02f6bbc3c0c8bb8c473488673d735226b5b3d4f43d2ef1fa` |
| PGO 6e1784d6 | `/var/tmp/lk13a-6e1784d6.GQwOTR5C/CONTENTS.sha256` | `d144cd5f3fa91b4c035bfe2610bac9992cfdcc89e6ae95067a96287d90f58496` |
| 94 de069611 | `/var/tmp/lk-cron94.A0muYUPw/CONTENTS.sha256` | `2839e346b869b6c191893fc07b5c36394707356176b67e3cc3b3604bed280260` |
| 2562 de069611 | `/var/tmp/lk-2562-de.jSzFipDK/CONTENTS.sha256` | `90f90b5f0df6acd6354d4fcc2d212a68c1fadf0df58fa6aa3f8924dfe4abe517` |
| Audit 327 | `/var/tmp/lk-327-audit.GpnUER24/CONTENTS.sha256` | `890a29dd1ba579315b41a48ddc8a608cb59e0448f4717d2e11d6709d3ce3daf2` |
| 702,809,814,822,824,827 ac1c23eb | `/var/tmp/lk-plr702.iUqV8AhB/CONTENTS.sha256` | `5511a380be2ec4f0c052315e1b3e9e9f6d0d691a9a314c2b351bff01b5b8af77` |
| 812,813,815,816,817,818,819,825,826,828,829,830 ac1c23eb | `/var/tmp/lk-plr812.8f3EgzSq/CONTENTS.sha256` | `d6175d642ee3dcfdcb00ded06185f8f3a69206b5f6e706c9474a491aa795d929` |

### Vigésimo cuarto punto de control

**1.261 candidatos distintos de litek8s, 1.397 exclusiones y 86 casos abiertos.**
De los 513 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1.777
casos iniciales, 294 tienen éxitos nuevos y 1.397 una decisión de alcance.
Las cifras abarcan varias revisiones. No se ejecutó la batería completa.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrada | 1.026 | 172 | 1.198 |
| Ampliada | 235 | 111 | 346 |
| Subtotal planificado | 1.261 | 283 | 1.544 |
| Revisión | 0 | 1.200 | 1.200 |

## 2026-12-30 · Entornos de almacenamiento y dispositivos

Estos diagnósticos de v1.37.3 usaron la semilla 137003 y un solo
proceso de prueba en máquinas aisladas de Fedora. Los pares de códigos
de salida corresponden al ejecutor y al verificador en vivo.

### Dos PV con el mismo identificador CSI

El caso 1290 pasó en `de069611` con salidas 0 / 0. El PV reservado
con Retain se enlazó a la segunda solicitud sin cambiar los nombres
distintos de las clases. Ambos consumidores en lk3 usaron montajes
separados del mismo volumen. El segundo montaje desapareció primero
y la recuperación Delete acabó tras desaparecer el primero. Se limpió
el estado de la API y del volumen. Quedó un socket inactivo del
controlador hasta destruir la máquina.

**Control independiente, salida 1.** Ambos consumidores compartieron
un marcador. El primero mantuvo lectura y escritura tras retirar el
segundo Pod y su solicitud. Mientras siguió el primer montaje, el
componente de conexión rechazó liberar el segundo PV. Retirar el primer
Pod permitió finalizar la limpieza con salida 0. Mantener la protección.
El éxito de la prueba original no demuestra que se pueda seguir leyendo
y escribiendo tras eliminar por completo el segundo PV.

### Métricas de volúmenes

Los seis controles de E52 pasaron en `5ae348ce` con salidas 0 / 0.
Los casos 2684–2686 usaron volúmenes efímeros genéricos y 2690–2692
usaron PVC. Las identidades de Pod y PVC, las medidas del sistema de
archivos y los tamaños de los dos dispositivos de bloque de 2 GiB
coincidieron con los de las máquinas. Se retiraron métricas, montajes
y archivos de bucle. Quedaron seis sockets CSI inactivos hasta
destruir las máquinas.

### Métricas de salud de la API

El caso 297 pasó tras `7195e92e` en `5ae348ce` con salidas 0 / 0.
La prueba original analizó métricas no vacías. Consultas independientes
antes y después devolvieron HTTP 200 con process_start_time_seconds,
kubernetes_healthcheck y kubernetes_healthchecks_total.

### Metadatos de dispositivos por nombre de solicitud

La ejecución con crun en `4e9e9efb` pasó cinco de siete con salidas
1 / 1. Los 12 montajes observados eran de solo lectura y coincidieron
con los inodos y resúmenes SHA-256 del nodo. Desaparecieron los ocho
ResourceSlices. El caso 1054 mantuvo dos controladores separados. Los
casos 1055, 1057, 1058 y 1060 verificaron la decodificación v1beta1
y la visibilidad de las solicitudes por contenedor.

Los casos 1056 y 1059 fallaron en
[dra.go:981](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L981).
El controlador montó los metadatos con el nombre generado en lugar
del alias del Pod. `cedd528a` sigue al
[controlador de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/resourceclaim/controller.go#L1083-L1087)
y añade resource.kubernetes.io/pod-claim-name a las solicitudes nuevas.
Antes del cambio fallaron dos pruebas por alias ausente y obsoleto.
Tras el cambio pasaron las 48 pruebas específicas de Rust. Repetir ambos
casos en un entorno nuevo.

### DRA con containerd externo

Los casos 1047–1049, 1051 y 1020 pasaron en `5ae348ce` con salidas
0 / 0. Mantener el grupo en E-DRA-CRI. En cada caso con dos
controladores ambos se registraron en los tres nodos, se prepararon
cuatro solicitudes y aparecieron los marcadores CDI esperados.
Las pruebas ofrecieron ambas versiones RPC, solo v1 y solo v1beta1.
Los registros no distinguieron los espacios de nombres de 1047 y
1048 ni mostraron directamente la versión negociada. `266631ef`
separa estos requisitos de la versión de la API de solicitudes.

El caso 1051 usó una plantilla v1beta1 en el Pod. En el 1020 el
controlador revirtió la preparación de la solicitud externa en
1,29 segundos tras eliminar el Pod. Desaparecieron las 14 solicitudes
y los 20 segmentos.

### Entrada local y diversidad de destinos

El caso 339 falló en `5ae348ce` con salidas 1 / 1. Las tres réplicas
estaban Ready, una por nodo. La entrada en lk1 solo podía usar el
destino local. Tras cambiar de ClientIP a None, las 4.530 respuestas
llegaron de ese único destino. No se alcanzó el retorno a ClientIP.
El vaciado y el desmontaje tuvieron éxito. Verificar con más de un
destino elegible en el nodo de entrada antes de atribuir el fallo
a la afinidad.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `4e9e9efb` | `f98ccb1f6db063042e601c498e9cfa82452fb769` | `432f60e44326e897c1cced0ff86f4f716b6b04a134e02d97d4daf5c47d5ee656` |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `de069611` | `5512a13d7795b7b26c4bc56fcf2e2c298737c412` | `dd567f885d2ee84d569f53411d20c988900a087e927bee528d3710aa6d58b859` |
| `c0972547` | `4e3a16e36ce0fda2d51250c9accb0bda7ff07756` | `e6d7a20c0131e9a65a4940590addf5c4c17307a79d3054dde29f3a3f124e512a` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| 1054,1055,1056,1057,1058,1059,1060 4e9e9efb | `/var/tmp/lkdrameta.EPiRZsNs/CONTENTS.sha256` | `1a5b03d38e7bdac93d276ab93839d3e645f868273c3703940ea2569087ea4c8c` |
| 297 5ae348ce | `/var/tmp/lk-sli297.8shCjiqI/CONTENTS.sha256` | `b14a371c6097a778beaff990d4ecb1e0e45f4e8b18f4c06e8fa2b89fe1928d21` |
| 339 5ae348ce | `/var/tmp/lk-lb339.y19L3deN/CONTENTS.sha256` | `5bcc4c8cb3985f077a784c8775c7f46b8e09867b01978197cc3c8c33749309ad` |
| 2684,2685,2686,2690,2691,2692 5ae348ce | `/var/tmp/lk-e52.vEOfGMeO/CONTENTS.sha256` | `e9f5ae36361486dd41c1945f53a26dfcc86b7bc1377d54aa600e429ef6adbdf9` |
| 1047,1048,1049,1051,1020 5ae348ce | `/var/tmp/lkdracri.ZV2upC4J/CONTENTS.sha256` | `e974be469165a90381e4b7d52b185ddce1760c989bc0b8fe3028de2c79cc7b0d` |
| PGO c0972547 | `/var/tmp/lk13a-c0972547.7Kj0KwXY/CONTENTS.sha256` | `043a945b6ac0c80ac8f9c9d9b0eba585c919ee5e85986187c16ce3e36b36cfa5` |
| 1290 de069611 | `/var/tmp/lk-1290.asb4FmdL/CONTENTS.sha256` | `451285b57d9d95d50afe4532a64385db1cc41672d33f196ef6a9e69882380d0f` |

### Vigésimo quinto punto de control

**1.279 candidatos distintos de litek8s, 1.397 exclusiones y 68 casos abiertos.**
De los 531 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1.777
casos iniciales, 312 tienen éxitos nuevos y 1.397 una decisión de alcance.
Las cifras abarcan varias revisiones. No se ejecutó la batería completa.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrada | 1.027 | 171 | 1.198 |
| Ampliada | 252 | 94 | 346 |
| Subtotal planificado | 1.279 | 265 | 1.544 |
| Revisión | 0 | 1.200 | 1.200 |

## 2026-12-30 · Ciclo de vida del almacenamiento y planificación

Estos diagnósticos de v1.37.3 usaron la semilla 137003 y un solo
proceso de prueba en máquinas aisladas de Fedora. Los pares de códigos
de salida corresponden al ejecutor y al verificador en vivo.

### PVC Unused con montajes reales

Tras `202639bf`, los casos 1113 y 1116–1119 pasaron en `5ae348ce`
con salidas 0 / 0 y la política temporal de propagación. Cubrieron
consumidores en ejecución y terminados, referencias múltiples,
eliminación y reutilización. Los seis consumidores llegaron a Running
con montajes visibles en los nodos y llamadas de publicación y retirada
que coincidieron con los UID de Pod. La muestra adicional del espacio
de nombres del contenedor no captó el Pod de corta duración.

El espejo no tenía pause:3.10.2. El resumen de la imagen alternativa
coincidió con el índice fijado. Cinco sockets inactivos provocaron el
código 1 en los primeros controles y el proceso global. La retirada
protegida, los mismos controles en las tres máquinas y el desmontaje
tuvieron éxito.

Los casos 1114 y 1115 pasaron por separado en la misma revisión sin
la política, con salidas 0 / 0. La solicitud enlazada sin referencias
indicó Unused=True. Un Pod Pending sin asignar cambió el valor a False
y su eliminación restauró True. En ninguno de los dos casos hubo conexión,
preparación ni publicación de volumen. Dos sockets inactivos provocaron
el código 1 del control inicial y del proceso global. La retirada protegida,
los controles finales y el desmontaje tuvieron éxito.

### Sobrecarga de RuntimeClass en un recurso manual

El caso 1092 pasó en `6e1784d6` con salidas 0 / 0 tras corregir la
actualización de estado de Node en `90c1ce66` y el latido en
`6e1784d6`. La actualización con versión cero anunció 1.000 unidades
de example.com/beardsecond en la versión 191. La cantidad asignable
se actualizó en la 199. El consumidor de 700 unidades se ejecutó.
Una solicitud de 200 con una sobrecarga de 250 quedó en Pending por
falta de unidades de ese recurso.

El primer control del entorno y el proceso global devolvieron 1.
La cantidad asignable todavía mostraba 1k justo después de retirar la
capacidad. Ambos campos quedaron limpios en el siguiente latido, versión
261. Desaparecieron RuntimeClass, Pods y eventos. Comprobar ambos campos
tras la convergencia en ejecuciones posteriores.

### Consumidores de DRA en containerd

Los siete casos de E61 pasaron en `5ae348ce` con salidas 0 / 0.
Se verificaron 21 configuraciones OCI en 11 Pods de prueba. Los avisos
transitorios de planificación se resolvieron sin intervención.
Se retiraron las siete solicitudes, nueve segmentos, sockets de los
complementos y archivos CDI.

| ID | Comportamiento verificado |
| --- | --- |
| 1027, 1035 | Parámetros de clase y solicitud y solicitud externa simple. |
| 1029, 1030 | Una solicitud compartida entre nueve contenedores y tres reservas simultáneas de Pods. |
| 1031, 1046 | Contenedores de inicio con solicitudes en el Pod y externas. |
| 1032 | Una solicitud en el Pod compartida entre tres contenedores. |

### Historial de fallos de CronJob

El caso 89 pasó en `c0972547` con salidas 0 / 0 en 112,072 segundos.
A las 01:27 y 01:28 UTC los contenedores de los Pods con OnFailure
salieron con código 1 y se reiniciaron una vez. Ambos Jobs registraron
FailureTarget y después Failed con BackoffLimitExceeded pese a tener
cero Pods fallidos. El primer Pod desapareció antes de que su Job
llegara a Failed. El primer Job desapareció tras fallar el segundo.
Quedó un único Job fallido hasta retirar el CronJob. El inventario
final coincidió con el inicial.

### Límites CSI durante la planificación

Los casos 1206–1208 pasaron en `79e60181` tras `b313fd42` con
salidas 0 / 0. El simulador desplegado usó la política temporal de
propagación. Los tres competidores recibieron el rechazo esperado
por cantidad de volúmenes mientras el controlador estaba al límite.

| ID | Límite | Ocupantes | Competidor tras liberarse una plaza |
| --- | --- | --- | --- |
| 1206 | 1 | Persistente | Efímero, conectado sin publicación |
| 1207 | 1 | Efímero | Persistente, conectado sin publicación |
| 1208 | 2 | Dos persistentes | Se ejecutó y después se retiró la publicación |

El control adicional devolvió 1 en los tres casos. Exigía que cada
competidor siguiera sin asignar durante toda la limpieza. La primera
discrepancia apareció en 1207 en la versión 346. La prueba original
termina al comprobar la condición de límite de volúmenes. Cuando
se libera una plaza es correcto volver a planificar. Conservar el
resultado del control excesivo y comprobar el rechazo solo mientras
no quede capacidad. Tres sockets inactivos provocaron el fallo inicial
del entorno. La retirada protegida, los controles finales y el desmontaje
tuvieron éxito.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `79e60181` | `b676d62796ac671d3f2da169e0b3e7dbe5fe18e5` | `b91e59cd2fd92a957a3d4524a04ce159b977a5e4c7bf4e9a4e48578e933ac62a` |
| `6e1784d6` | `912f400ecfa352bf93d222910e6b4716c8c847f0` | `c215d7cc9933ec4f21b3b5ea338a99ce1f02849b903e983d1511a9da9ff399c2` |
| `c0972547` | `4e3a16e36ce0fda2d51250c9accb0bda7ff07756` | `e6d7a20c0131e9a65a4940590addf5c4c17307a79d3054dde29f3a3f124e512a` |
| `ffb02fee` | `2f37042aece8a6c29bfb73517c829b90f05df082` | `53d28c1b3ffdc2ed6265e641cba94a11f065de1bb8ca0264702a163449433375` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| MAP 1113,1116,1117,1118,1119 5ae348ce | `/var/tmp/lk-unused.Q3mcuCoa/CONTENTS.sha256` | `54207c11699e8a3851c861da8209ff27fb0fdfb0371002810f0aa0ef0566d8ab` |
| 1114,1115 5ae348ce | `/var/tmp/lk-pending.tqMqMRpH/CONTENTS.sha256` | `021845ae128a97e5ee4b7f067a3e57e73189cb7a9304fc6e8391ac12c2cb3d15` |
| 1027,1029,1030,1031,1032,1035,1046 5ae348ce | `/var/tmp/lkdraclaims.DamI1CJd/CONTENTS.sha256` | `d78438d09f037bead0210de0173afdea40fba3bdaadf2517ed0a73e8a2e1b4ff` |
| MAP 1206,1207,1208 79e60181 | `/var/tmp/lk-limits.KQhqpgRf/CONTENTS.sha256` | `213413078af7536969dfb307c8ab48fa458270e2d93dfbac0f51e53ceb67885e` |
| PGO ffb02fee | `/var/tmp/lk13a-ffb02fee.uX8yijRo/CONTENTS.sha256` | `38f2c51253d41c0df4df675374c9067339d37870bf9de359a696482987f98db5` |
| 1092 6e1784d6 | `/var/tmp/lk-over1092.vs3POrli/CONTENTS.sha256` | `7c8472b5fa52cb6974a472e6ab2234b232f6fe884991dbd9004c41a1cbb49240` |
| 89 c0972547 | `/var/tmp/lk-cron89.H9a10M03/CONTENTS.sha256` | `711d9a3c4309a62ad92e81f4ec6c5be7997f64b67a83616094ebfa69fbd0b40a` |

### Vigésimo sexto punto de control

**1.298 candidatos distintos de litek8s, 1.397 exclusiones y 49 casos abiertos.**
De los 550 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1.777
casos iniciales, 331 tienen éxitos nuevos y 1.397 una decisión de alcance.
Las cifras abarcan varias revisiones. No se ejecutó la batería completa.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrada | 1.029 | 169 | 1.198 |
| Ampliada | 269 | 77 | 346 |
| Subtotal planificado | 1.298 | 246 | 1.544 |
| Revisión | 0 | 1.200 | 1.200 |

## 2026-12-30 · Uso compartido y recuperación

Estos diagnósticos de v1.37.3 usaron la semilla 137003 y un solo
proceso de prueba en máquinas aisladas de Fedora. Los pares de códigos
de salida corresponden al ejecutor y al verificador en vivo.

### Reutilización de DRA en containerd

Los seis casos de E62 pasaron en `5ae348ce` con salidas 0 / 0.
Se verificaron seis registros, configuraciones CDI de 15 Pods y
la preparación y liberación. Se retiraron las 11 solicitudes, seis
segmentos, sockets, archivos CDI y espacios de nombres.

| ID | Observación |
| --- | --- |
| 1023 | Se liberó la asignación antes de retirar la solicitud. |
| 1024 | Crear la DeviceClass ausente permitió la planificación. |
| 1025 | Restaurar el selector permitió la planificación. |
| 1033 | Las cinco asignaciones consecutivas no se solaparon. |
| 1034 | Una solicitud mantuvo cinco reservas simultáneas. |
| 1037 | El consumidor recibió tanto la solicitud existente como la nueva. |

### CockroachDB en máquinas de mayor capacidad

El caso 153 pasó en `5ae348ce` en 294,734 segundos con salidas 0 / 0.
En la ejecución anterior se agotó la memoria de una máquina. Usar
tres máquinas con la configuración integrada, dos CPU y 2.560 MiB cada
una. Las muestras registraron al menos 1.638 MiB de memoria disponible.
No se observaron avisos ni terminaciones por falta de memoria.

Los tres miembros enlazaron solicitudes local-path distintas de 1 GiB,
se descubrieron mediante DNS sin IP de servicio y llegaron a Ready
antes y después del reinicio. Pasaron el UPSERT en el miembro 0 y
la lectura en el 2. No se conservó la salida de cada consulta SQL.
No quedaron Pods, volúmenes, solicitudes ni espacios de nombres de prueba.

### Desalojo por prioridad bajo carga

Tras `be095a00` el caso 1100 pasó en `ffb02fee` con salidas 0 / 0.
Los 30 Pods de prioridad baja llegaron a Ready y fueron seleccionados
para desalojo con período de gracia. Los 15 de prioridad alta recibieron
nominaciones antes de la eliminación forzada y después llegaron a Ready.
De los de prioridad media, 15 fueron asignados y 15 quedaron sin asignar.
Ninguno sufrió desalojo.

Se corrigió la preparación del ejecutor antes de la prueba. La espera
auxiliar de un cambio de fecha en Ready agotó el tiempo. Las renovaciones
de Lease confirmaron los latidos y la capacidad y cantidad asignable
volvieron al valor inicial. Se retiraron los 75 Pods, las PriorityClasses
y los contenedores de la prueba.

### Sustitución del controlador DRA

Los cinco casos de E63 pasaron en `5ae348ce` con containerd y salidas
0 / 0. En 1014 el controlador anterior siguió funcionando tras una
actualización fallida. El caso 1041 cambió de controlador con éxito
y 1042 lo hizo con una ruta de socket de 105 bytes. En 1043 el Pod
pendiente se recuperó tras el registro. El caso 1044 reutilizó las
rutas de los sockets con inodos nuevos tras una pausa de 2,16 segundos.

Se distinguieron 11 UID de Pods de controladores, se verificó CDI en
los cinco consumidores y se observó la preparación y la liberación sin
reinicios en los contenedores. Se eliminaron las cinco solicitudes,
los siete ResourceSlices, los sockets, los archivos CDI y los espacios
de nombres. Los casos 1041 y 1043 siguen siendo prioritarios tras su
traslado desde E08.

### Reenvío directo de puertos por WebSocket

Los casos 227 y 231 pasaron en `79e60181` con salidas 0 / 0 mediante
`v4.channel.k8s.io` en `0.0.0.0:80` y `localhost:80`. Ambos servidores
registraron `def`. El observador se recuperó antes de los intercambios
y vio ambos anuncios del puerto y una respuesta de diez bytes en el
canal 0. Su conexión SSH se cerró durante el desmontaje. Se liberaron
todos los puertos de la prueba.

**Usar estos casos solo para la conexión y el intercambio inicial.** La
[comparación de la versión fijada](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/kubectl/portforward.go#L494-L508)
devuelve un error si hay igualdad. Ambos clientes se detuvieron en el
primer fragmento. Ninguno demostró la recepción de los 100 bytes.
Complementarlos con la prueba local de `28b9cdb5` que verificó diez
fragmentos ordenados con contrapresión y un cierre normal. Pasaron
las cuatro pruebas específicas de Rust.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `79e60181` | `b676d62796ac671d3f2da169e0b3e7dbe5fe18e5` | `b91e59cd2fd92a957a3d4524a04ce159b977a5e4c7bf4e9a4e48578e933ac62a` |
| `ffb02fee` | `2f37042aece8a6c29bfb73517c829b90f05df082` | `53d28c1b3ffdc2ed6265e641cba94a11f065de1bb8ca0264702a163449433375` |
| `cedd528a` | `9b22f1a1b9773a8d68cb9503ed548a96ed661525` | `c4ec205194047cc4ea60ca6e26ff21f1f578dc947ad953b8bdb04de3a394422c` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| 1023,1024,1025,1033,1034,1037 5ae348ce | `/var/tmp/lkdrareuse.YF5ZseLd/CONTENTS.sha256` | `5c35e739c676984971e7b322b26953b44d7be17c71fde029c9eaa06ba26a8ca2` |
| 1014,1041,1042,1043,1044 5ae348ce | `/var/tmp/lkdraswap.9bL3QIFP/CONTENTS.sha256` | `e3843995303d3a33370d1e7632799f479a89d3e7a4d7a4ab30af1faad11378aa` |
| 153 5ae348ce | `/var/tmp/lk-db153.OuyqrBzX/CONTENTS.sha256` | `56a6cfe0371168a8aba122e972c9c7d7afe971d418e10d256674137f40ee8484` |
| 227,231 79e60181 | `/var/tmp/lk-ws227.VTYwtrD3/CONTENTS.sha256` | `b809388fa84ac23970414e8cdb83779d4599f5ecd1b96ebf6335040da4bfc4c7` |
| PGO cedd528a | `/var/tmp/lk13a-cedd528a.RDvrMJeQ/CONTENTS.sha256` | `3691478d03d3a962d3bc90f7d7d6baa08eaba4cbc09314692365d37d7f8af702` |
| 1100 ffb02fee | `/var/tmp/lk-1100.FLGu8ONQ/CONTENTS.sha256` | `25bd8b67ac1a7aeb1ec55a6fc9c1179a4da413d2f83d5d1f2dbbd5b88e844c38` |

### Vigésimo séptimo punto de control

**1.313 candidatos distintos de litek8s, 1.397 exclusiones y 34 casos abiertos.**
De los 565 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1.777
casos iniciales, 346 tienen éxitos nuevos y 1.397 una decisión de alcance.
Las cifras abarcan varias revisiones. No se ejecutó la batería completa.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrada | 1.033 | 165 | 1.198 |
| Ampliada | 280 | 66 | 346 |
| Subtotal planificado | 1.313 | 231 | 1.544 |
| Revisión | 0 | 1.200 | 1.200 |

## 2026-12-30 · Comprobación de entornos

Estos diagnósticos de v1.37.3 usaron máquinas aisladas en Fedora,
un proceso y la semilla 137003. Los pares de salidas corresponden
al ejecutor y al verificador en vivo.

### Límite de volúmenes de hostpath

El caso 1346 pasó en `79e60181` con salidas 0 / 0. El controlador
y CSINode anunciaron diez plazas. Se enlazaron las 11 solicitudes,
se montaron diez sistemas de archivos a la vez y el undécimo Pod
quedó Pending con un evento de límite de volúmenes. Se descartó
así una demora de aprovisionamiento. La prueba eliminó ese Pod
antes de que se liberara una plaza, por lo que no verificó su
reprogramación. El inventario de la API volvió al estado inicial.
Un socket inactivo permaneció hasta la destrucción del disco.

### Un Pod con las dos interfaces de dispositivos

El caso 1028 pasó en 47,51 segundos en `5ae348ce` con containerd,
el [complemento de ejemplo](#archivos-del-complemento-de-dispositivos-de-ejemplo)
y salidas 0 / 0. El mismo Pod en Running usó la asignación del
complemento y una solicitud externa de DRA preparada. En 41 muestras
el complemento, la máquina y el consumidor vieron el mismo dispositivo
e inodo de `/tmp/Dev-1`. Se verificaron CDI, la reserva y unprepare.
El campo `extendedResourceClaimStatus` permaneció ausente.

Se eliminaron el vínculo y la política en ese orden. No quedaron sockets
activos, asignaciones, archivos CDI ni recursos DRA. El archivo vacío,
los registros históricos de sockets y la capacidad de dos con cero
asignables persistieron hasta la destrucción de la máquina. Ejecutar
1028 por separado en E64.

### Metadatos de solicitudes de plantilla en crun

Los casos 1056 y 1059 fallaron en `4e9e9efb` porque el controlador
usó el nombre generado de la solicitud para los metadatos. El Pod no
encontró la ruta de la plantilla. `cedd528a` fija el nombre local al
crear la solicitud incluso si la plantilla tenía un valor obsoleto.
Dos pruebas de regresión fallaron antes de la corrección y las 48
pruebas específicas pasaron después. Conviene publicar el cambio para
estabilizar las rutas. El riesgo es bajo y se limita a solicitudes
nuevas de plantilla. Las existentes conservan sus anotaciones.

Ambos casos pasaron en `cedd528a` con salidas 0 / 0. El caso 1056
ofrecía v1beta1 y v1alpha1, y 1059 solo v1beta1. Ambas solicitudes
tenían el Pod propietario correcto y `resource.kubernetes.io/pod-claim-name`
con valor `my-inline-claim`. El archivo de solo lectura bajo
`resourceclaimtemplates/my-inline-claim/my-request` coincidía en
controlador, inodo, resumen y generación 1 de v1beta1. Se completaron
unprepare y la limpieza. No se repitieron los cinco controles que ya
habían pasado.

### Entrada estándar y reinicios con kubectl

Los casos 253, 254, 266 y 267 pasaron en `79e60181` con salidas 0 / 0.
Ambos casos OnFailure entregaron “abcd1234” con `stdinOnce=true`,
terminaron con código 42 y se reiniciaron. El tiempo de espera de la
CLI venció como se esperaba tras 120,28 y 120,43 segundos respectivamente.
El caso 254 también verificó la eliminación con `--rm`. El inicio
tardío de la traza dejó sin confirmar el transporte de ese caso.

Tras `afbc1b5a`, los casos 266 y 267 verificaron la entrada estándar,
EOF, los registros y la entrada abierta tras desconectarse. Las seis
conexiones en línea usaron WebSocket v5. No se observó el uso alternativo
de SPDY. El inventario final coincidió con el inicial.

### Repetición de CBOR

El caso 12 completó tres éxitos con la misma capacidad en `a0437e15`.
En los dos intentos restantes el Deployment estuvo listo en 23,704 y
23,568 segundos. Ambos usaron sample-apiserver:1.29.2 y etcd 3.7.0-0
sin reinicios. Cada uno registró dos respuestas HTTP 415 y dos HTTP 201
entre los clientes generado y dinámico, salidas 0 / 0 y la recuperación
completa del inventario de la API. No volvió a agotarse el tiempo de
despliegue. Las repeticiones no suman candidatos. Se dejaron fuera los
casos 47 y 49.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `79e60181` | `b676d62796ac671d3f2da169e0b3e7dbe5fe18e5` | `b91e59cd2fd92a957a3d4524a04ce159b977a5e4c7bf4e9a4e48578e933ac62a` |
| `a0437e15` | `c422277bb7ba118644b7e469ab2e7ebf0c67ba32` | `f3d0d97251a8f8b29ffebe213bce9d4139d8a24dd38b0faf4c756c10a8441c59` |
| `cedd528a` | `9b22f1a1b9773a8d68cb9503ed548a96ed661525` | `c4ec205194047cc4ea60ca6e26ff21f1f578dc947ad953b8bdb04de3a394422c` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| 1028 5ae348ce | `/var/tmp/lkdracoexist.JhorLVD9/CONTENTS.sha256` | `c052151c98dbdbc359f310e02baefd9672ca784890e826724781873131804734` |
| 253,254,266,267 79e60181 | `/var/tmp/lk-cli253.UucmjczM/CONTENTS.sha256` | `7d43e65b1d17d5feaed3f27259b0bb03d59f61e180668e5ac3ddd2cdce01c414` |
| 1346 79e60181 | `/var/tmp/lk-1346.gg5ZG4YE/CONTENTS.sha256` | `34bdf852c84e3742f2009b7836b8735b1ba08269dd8a89d8f05ae5f346367a47` |
| 12 a0437e15 | `/var/tmp/b36.jHlcQkVJ/CONTENTS.sha256` | `5f65cb87e91da7efcfc62fc9285138a3a336f78f9ba4d1f40d2f56d201072ddc` |
| 1056,1059 cedd528a | `/var/tmp/lkdratpl.rIHs1iAl/CONTENTS.sha256` | `dd9f8efaded0c00561fc7b28708dfebc50637bbaaf5c781839fb7af7d41cd962` |

### Vigésimo octavo punto de control

**1.321 candidatos distintos de litek8s, 1.397 exclusiones y 26 casos abiertos.**
De los 573 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1.777
casos iniciales, 354 tienen éxitos nuevos y 1.397 una decisión de alcance.
Las cifras abarcan varias revisiones. No se ejecutó la batería completa.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrada | 1.037 | 161 | 1.198 |
| Ampliada | 284 | 62 | 346 |
| Subtotal planificado | 1.321 | 223 | 1.544 |
| Revisión | 0 | 1.200 | 1.200 |

## 2026-12-30 · Tráfico de LoadBalancer

Estos diagnósticos de v1.37.3 usaron un proceso, la semilla 137003 y
máquinas aisladas en Fedora. Los pares de salidas corresponden al
ejecutor y al verificador en vivo.

### Afinidad Local con tres destinos elegibles

El caso 339 pasó en `5ae348ce` con salidas 0 / 0. La misma compilación
había devuelto un único destino en las 4.530 peticiones con un Pod por
nodo. La política Local solo permitía el Pod del nodo de entrada.

Para B70 use `SPEC12_BUNDLED_HA=1` en tres máquinas desechables.
Verifique que cada una sirva una API sana y lista con Raft y el mismo
UID de clúster. Antes de la ejecución reserve lk2 y lk3 mediante
`node-role.kubernetes.io/control-plane:NoSchedule`. Confirme que lk1 tenga
la dirección de entrada y los tres destinos Ready. Retire ambas marcas
antes del desmontaje. Mantenga el Service y las réplicas sin cambios.

El primer lote tras cada transición conservó el comportamiento previo.
En los lotes de confirmación, los registros de los destinos mostraron
9, 5 y 1 peticiones con None y las 15 en el segundo destino con ClientIP.
El informe del cliente omitió las respuestas individuales. Se retiraron
ambas marcas y se eliminaron todas las máquinas.

### Tráfico durante la actualización con Cluster

El caso 343 pasó en `cedd528a` con salidas 0 / 0. Ninguna de las 51
muestras del host mostró otras máquinas o compilaciones en competencia.
La capacidad libre antes de la prueba era de 26,55 de 28 CPU, justo por
debajo del corte anterior de 26,6. En las máquinas superaba el 99 %.
Las comprobaciones HTTP inicial y final pasaron. Cada revisión alcanzó
tres Pods Ready. Cada intervalo cumplió por separado el requisito del
95 % de Kubernetes sin errores HTTP.

| Revisión | Éxitos / total | Errores de red | Éxito |
| --- | ---: | ---: | ---: |
| 1 | 4013 / 4035 | 22 | 99,45 % |
| 2 | 2219 / 2240 | 21 | 99,06 % |
| 3 | 3891 / 3909 | 18 | 99,54 % |
| 4 | 2276 / 2293 | 17 | 99,26 % |
| 5 | 3382 / 3395 | 13 | 99,62 % |

Los datos provienen de los contadores de Kubernetes. Se desconoce la
causa de los 91 errores de red. Las muestras mostraron dos o tres
destinos Ready durante las actualizaciones. El observador de la LAN
registró 13 restablecimientos TCP en esos intervalos sin coincidencia
sistemática con los cambios de destino. Los contadores conservados
carecen de horas y errores por petición. En la ejecución de publicación
se deben capturar los errores del cliente junto con los cambios de
destino antes de atribuir las pérdidas. No se agotó la memoria y se
liberaron todas las máquinas y los puertos privados.

### Selección de regresión

El [entorno de afinidad Local](#afinidad-local-con-tres-destinos-elegibles)
traslada 339 de B20 a B70. El binario fijado seleccionó exactamente
44 casos en B20 y uno en B70. `19653ee6` distingue la ubicación de
los destinos con Local y Cluster en el catálogo. Aislar el entorno de
alta disponibilidad de las cargas que requieren varios nodos disponibles.

### Casos de almacenamiento local sin verificar

Cada uno de los 23 casos pendientes de B18 tiene 23 éxitos y 136
entradas sin especificar en los 159 informes archivados de Kubernetes.
Solo son resultados de Kubernetes. Según el catálogo de litek8s, la
vinculación del volumen bloqueó el primer intento en `25422ea4`. En
`e6a3b3da`, un rechazo genérico del montaje produjo éxitos en JUnit sin
demostrar el comportamiento requerido. El último intento se detuvo antes
de la ejecución. Los demás éxitos de estos casos en los informes locales
conservados tienen `DryRun=true` y solo confirman la selección. Mantener
los casos abiertos hasta disponer de evidencia independiente de los ID
exactos, las comprobaciones y la limpieza.

### Motivos de las 1.397 exclusiones del conjunto de regresión

Son decisiones de alcance. Incluyen 694 casos P0 que conservan su
prioridad si cambia algún requisito. El [registro de decisiones](../../../compat/nonconformance-scope-v1.37.3.csv)
indica la fuente y la condición de reapertura de cada ID. Por ejemplo,
un volumen CSI local no valida la migración de Azure Disk. Un entorno
de migración operativo justificaría reabrir las pruebas afectadas.

| Estado | Casos | P0 | Ejemplo de motivo |
| --- | ---: | ---: | --- |
| `fixture` | 721 | 426 | El controlador de Kubernetes requiere un proveedor específico y operaciones reales de almacenamiento. |
| `capability` | 340 | 126 | NFS e iSCSI nativos requieren operaciones de volumen que el nodo aún no implementa. |
| `pattern` | 168 | 131 | Una prueba de recreación excluye volúmenes preaprovisionados. |
| `opt_in` | 89 | 3 | La función viene desactivada en Kubernetes y falta la contabilidad de DRA o la API requerida. |
| `component` | 64 | 7 | La prueba recoge métricas de un Pod independiente de controller-manager. |
| `legacy` | 8 | 1 | El nodo no instala ejecutables de FlexVolume. |
| `disabled` | 5 | 0 | Una omisión incondicional de Kubernetes impide la comprobación. |
| `removed` | 2 | 0 | La tabla de descubrimiento menciona versiones retiradas de SelfSubjectReview. |

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `5ae348ce` | `a4884f40eae9284a08d6a03a9df1750784cf2571` | `6195784f22e04a9a73f2721b9bf5fdde7c9f56122dc9e89e4b50e803f6afb599` |
| `cedd528a` | `9b22f1a1b9773a8d68cb9503ed548a96ed661525` | `c4ec205194047cc4ea60ca6e26ff21f1f578dc947ad953b8bdb04de3a394422c` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| 339 5ae348ce | `/var/tmp/lk-ha339.1xPhE5oz/CONTENTS.sha256` | `2b66bb540fc169ded0cb88af9fa1b9fcad3672d11d5bfd2fd0736f52edbec09d` |
| 343 cedd528a | `/var/tmp/lk-cedd343.KwIzqfRf/CONTENTS.sha256` | `ea950969c48ac29cd24b649198df2923eccc92dd2edfcf03ef7ade2d76b2c6d3` |

### Vigésimo noveno punto de control

**1.323 candidatos distintos de litek8s, 1.397 exclusiones y 24 casos abiertos.**
De los 575 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1.777
casos iniciales, 356 tienen éxitos nuevos y 1.397 una decisión de alcance.
Las cifras abarcan varias revisiones. No se ejecutó la batería completa.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrada | 1.039 | 159 | 1.198 |
| Ampliada | 284 | 62 | 346 |
| Subtotal planificado | 1.323 | 221 | 1.544 |
| Revisión | 0 | 1.200 | 1.200 |

## 2026-12-30 · DNS a escala

El caso 500 aparece tanto en [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/network/dns_scale_records.go#L59-L102)
como en [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/dns_scale_records.go#L59-L102).
Las 159 entradas archivadas de CI carecían de resultado específico.
Un único proceso crea Services alternando dos espacios de nombres hasta
llegar a 5.000 en cada uno. La prueba consulta entonces 500 nombres.
Cada uno debe resolver únicamente a su ClusterIP asignada. La creación
de Services por sí sola no verifica DNS.

El intento anterior en `25422ea4` se detuvo cerca de 2.769 Services
tras 1.200 segundos. `f1b3071b` indexó las direcciones asignadas para
evitar decodificar todos los Services al asignar y confirmar cada
dirección. La repetición específica usó `cedd528a`, un proceso y la
semilla 137003.

### Capacidad y aislamiento

La primera comprobación previa verificó tres nodos Ready, DNS del
clúster operativo y 65.532 direcciones libres de Service. La comprobación
de uso exclusivo del host detectó otras tres máquinas en las 117 muestras
de 116 minutos. Consumían entre 0,82 y 14,49 CPU lógicas. Se desmontó el
entorno y se liberaron los puertos. El ejecutor no llegó a iniciarse.
No se creó ni se consultó ningún Service de la prueba.

Otra comprobación detectó siete núcleos físicos con poca actividad,
30,1 GiB de memoria disponible y 477 GiB de almacenamiento libre. Las
otras máquinas podían usar cualquier CPU. Una prueba funcional con
afinidad de CPU en las nuevas máquinas permite verificar las respuestas
DNS en esas condiciones. Reservar las comparaciones de velocidad y
recursos para un host dedicado.

### Resultado funcional

El caso 500 pasó con crun integrado mientras otras tres máquinas
compartían el host. Cada nodo KVM tenía dos CPU virtuales, 2.560 MiB
de RAM y discos independientes de 48 GiB para el sistema y los datos.
El ejecutor tenía dos CPU virtuales, 3.072 MiB y un disco de 48 GiB.
Los pares de CPU de los nodos eran 3/5, 4/11 y 7/13. El ejecutor usó
9/23. Solo las máquinas de prueba recibieron afinidad y una prioridad
inferior de CPU y de E/S. Quedaron al menos 25,3 GiB disponibles en
el host. No se agotó la memoria de las máquinas.

El observador registró en orden los 10.000 Services numerados con
10.000 direcciones distintas, 5.000 por espacio de nombres. La ventana
de creación duró 497,736 segundos. Pasaron las 500 comprobaciones DNS,
con 500 conexiones exec a Pods en los 23,797 segundos de la fase de
consultas. El ejecutor, Ginkgo en serie, el verificador en vivo, la
validación JUnit, el vaciado y el desmontaje terminaron con código 0.

### Límites de la evidencia

Los observadores de Services y espacios de nombres se detuvieron
durante la eliminación masiva. Las comprobaciones independientes del
estado final confirmaron los UID y direcciones originales de los
Services y la salud del clúster. La prueba validó cada respuesta DNS
internamente. No se registraron las respuestas individuales por separado.
Se liberaron todas las máquinas, procesos y 11 puertos privados.

Usar este caso para regresión funcional en un clúster ampliado.
El éxito junto con el inventario comprueba la unicidad de direcciones
y la resolución DNS bajo carga. Mantener las mediciones de tiempo
separadas de las referencias de rendimiento en un host dedicado.

### Evidencia privada

Se verificaron los árboles de Git por contenido al aplicar los parches en Fedora.
La compilación de producción para Linux musl usó Rust 1.100.1 y PGO.
El SHA-256 del proceso auxiliar independiente fue
`e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4`.

| Revisión | Árbol | SHA-256 del servidor |
| --- | --- | --- |
| `cedd528a` | `9b22f1a1b9773a8d68cb9503ed548a96ed661525` | `c4ec205194047cc4ea60ca6e26ff21f1f578dc947ad953b8bdb04de3a394422c` |

| Ejecución | Manifiesto en Fedora | SHA-256 |
| --- | --- | --- |
| Comprobación previa 500 cedd528a | `/var/tmp/lk-cedd500.8wCECoKP/CONTENTS.sha256` | `2a5399695394fecf93ed036a38afe2d14171dce6b57c96ffa44445b2e3e1b4d2` |
| 500 cedd528a | `/var/tmp/lk-func500.v9RxC50k/CONTENTS.sha256` | `d9c2af475dda41d0df31f9b360368fbe13f6fdf567cbb1b7e555d9d827d34c16` |

## 2026-12-30 · Ciclo de vida de NodePort externo

Tres nodos desechables de Fedora ejecutaron litek8s `cedd528a` con
enrutamiento exclusivo de Services mediante kube-proxy v1.33.13 en modo
iptables. La suite v1.37.3 sin modificar seleccionó 303, 308 y 448 con
la semilla 137003 y un ejecutor. No hubo omisiones.

| Perfil | ID | Resultado real | Ejecutor / verificador |
| --- | --- | --- | --- |
| E-proxy | 303, 308, 448 | Falló 303. Pasaron las aserciones de 308 y 448. | 1 / 1 |

- **303.** Service, EndpointSlice y DNAT cambiaron al puerto 9090. El
  cliente siguió recibiendo respuestas desde 8080 y ninguna desde 9090.
  Un cliente UDP que reutiliza su puerto de origen puede seguir llegando
  al puerto anterior. La [limpieza de v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/proxy/conntrack/cleanup.go#L108-L144)
  solo compara la IP de respuesta de NodePort. La
  [limpieza de v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/proxy/conntrack/cleanup.go#L112-L154)
  también comprueba el puerto. Comparar ambas versiones con la misma
  compilación de litek8s. Ambas usan netlink. La falta de la herramienta
  conntrack en el invitado limita la observación.
- **308.** El mismo cliente pasó de `pod-server-1` a `pod-server-2`
  cuando cambió el servidor.
- **448.** El destino local en terminación siguió atendiendo y recibió
  diez solicitudes de nombre de host. Separar el enrutamiento externo del
  acceso entre nodos de S11 con el proxy integrado.

Ginkgo, el resumen y la validación estricta de JUnit también devolvieron
1. El vaciado, las comprobaciones del entorno y el desmontaje devolvieron
0. Faltaba `ipset` en lk1 durante la limpieza del proxy. Se verificaron la
destrucción de los invitados y la liberación de recursos. Instalar
`ipset` en los tres nodos antes de repetir. No se acreditan éxitos de
esta ejecución mixta.

El manifiesto privado de Fedora `/var/tmp/lk-eproxy.JkTHAn31/CONTENTS.sha256`
cubre 313 entradas. SHA-256
`ad2dd284fe9e3ebb5483ce0889ed50df8cdec6902d47d676a412802e40a7a026`.

### kube-proxy externo v1.37.3

Tres selecciones independientes de Kubernetes v1.37.3 pasaron en Fedora
x86_64 con litek8s `cedd528a`, semilla 137003 y un ejecutor. Los tres
invitados desechables con crun usaron `--service-dataplane=external`,
conexiones directas a la API, iptables y el CIDR de Pods `10.42.0.0/16`.
Instale ipset 7.19 antes del arranque. Compruebe que solo el proxy
gestione los Services, sincronice las reglas y no se reinicie.

| Perfil | ID | Transición observada | Ejecutor / verificador |
| --- | --- | --- | --- |
| E-proxy-137 | 303 | Las respuestas UDP a un origen fijo pasaron de 8080 a 9090 en el mismo destino. | 0 / 0 |
| E-proxy-137 | 308 | Las respuestas UDP pasaron de `pod-server-1` a `pod-server-2`. | 0 / 0 |
| E-proxy-137 | 448 | El destino local en terminación siguió atendiendo diez solicitudes TCP de nombre de host. | 0 / 0 |

Ginkgo, JUnit estricto, el resumen y el vaciado terminaron con código 0
sin omisiones. La limpieza del proxy y la retirada de los invitados
tuvieron éxito. Se acreditan tres éxitos externos. Persisten la limitación
UDP y el comportamiento S11 del proxy integrado. Los [registros de
repetición](../../../compat/nonconformance-replays-v1.37.3.csv) conservan
esos límites. Use `pass_config` para seleccionar el entorno verificado.
El filtro del plan rechaza el proxy integrado y la versión externa anterior.

| Artefacto | SHA-256 |
| --- | --- |
| Servidor | `c4ec205194047cc4ea60ca6e26ff21f1f578dc947ad953b8bdb04de3a394422c` |
| Shim | `e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4` |
| kube-proxy v1.37.3 | `d7b43ad09a18b5e32c92b804a33a3775d865bda1f09a8a2a56aee47844fcc1c7` |
| Fedora `/var/tmp/lk-proxy137.r0NnGeUm/CONTENTS.sha256` (552 entradas) | `fee63f427cfb5a99191a30d95d164c7b04391f088022fee62dc023216f8840e4` |

### Requisitos de dispositivos y volúmenes locales

Pasaron seis controles específicos de Rust en `7e32e0ca`. No se
acreditan nuevos éxitos ni exclusiones de Kubernetes por estos controles.

- **1011.** La [prueba para 1.34 y posteriores](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L509-L568)
  pasó en 10 informes de CI archivados. Exige la desaparición inmediata
  del Pod, el borrado de la solicitud y su sustitución con el mismo nombre
  mientras el dispositivo anterior sigue preparado. El registro del nodo
  bloquea el UID nuevo tras reiniciar. El [controlador](../../../src/kube/controllers/dra.rs#L1144-L1192)
  libera la reserva cuando desaparece el Pod protegido. Retirar el
  finalizador antes de tiempo podría permitir que otra solicitud reserve
  un dispositivo en uso. Mantenga el fallo abierto hasta que el
  planificador pueda conservar la asignación durante el borrado y el
  reinicio sin depender del Pod ni de la solicitud. Se verificaron la
  recuperación del registro, la liberación tras retirar el finalizador
  y la contención tras reproducir el WAL.
- **2609–2615.** Tanto [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/persistent_volumes-local.go#L92-L108)
  como [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/persistent_volumes-local.go#L92-L108)
  entregan un dispositivo de bucle vacío en modo Filesystem. Se registraron
  44 éxitos de CI por caso en 2609–2611 y 2614–2615 y 23 en 2612–2613.
  [Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/local/local.go#L354-L380)
  formatea y monta el dispositivo. La [ruta local estática](../../../src/kube/controllers/local_volume.rs#L288-L308)
  exige un directorio. Formatear de antemano repetiría los casos ya
  cubiertos con sistemas de archivos preparados. Los controles verificaron
  el UID de la solicitud, el nodo, el rechazo de soportes incompatibles
  y el rechazo independiente del modo Block. No se modificaron discos.
  Empiece con 2610 en un dispositivo de bucle desechable asignado
  expresamente. Siga con 2615 para persistencia, 2609 y 2614 para lectura
  y uso compartido y 2611–2613 para grupos. Verifique el uso exclusivo,
  la identidad del dispositivo, que esté vacío antes de formatearlo, que
  se reutilice sin formatear y que se libere tras el último usuario.

### Verificación de llamadas CSI integradas

Cuatro selecciones independientes de v1.37.3 pasaron en invitados KVM
aislados de Fedora con litek8s `cedd528a`, el [entorno de montaje](#simulador-csi-integrado-con-un-sistema-de-archivos-desechable)
de `4d7777ef`, semilla 137003 y un ejecutor. Conserve las llamadas
originales de [fsGroup](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_fsgroup_mount.go#L40-L86)
y [reintentos](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_node_stage_error_cases.go#L55-L170).
La muestra de CI archivada contiene 44 éxitos por caso de grupo y 23
por caso de reintento.

| Perfil | ID | Comportamiento observado | Ejecutor / verificador |
| --- | --- | --- | --- |
| E-mock-hook | 1124 | La preparación y la publicación recibieron el grupo 18825 del Pod. | 0 / 0 |
| E-mock-hook | 1123 | Ambas RPC omitieron el grupo. El sistema de archivos montado tenía el grupo 11806 del Pod. | 0 / 0 |
| E-mock-hook | 1212 | Tres respuestas `DeadlineExceeded` durante la preparación y luego éxito. | 0 / 0 |
| E-mock-hook | 1213 | Tres respuestas `InvalidArgument` durante la preparación y luego éxito. | 0 / 0 |

Todos los Pods llegaron a Running. El dispositivo y el inodo coincidieron
en el origen, el destino del montaje y el consumidor. Ginkgo y JUnit
estricto pasaron sin omisiones. Se deshicieron la publicación y la
preparación antes del cierre ordenado del auxiliar. Se liberaron las
políticas, los invitados, los discos, las credenciales y los 11 puertos.
Solo se acreditan estas cuatro selecciones con el auxiliar. El simulador
integrado habitual sigue creando un directorio sin montaje.

En Fedora `/var/tmp/lk-csihook.AUzQQbvm/CONTENTS.sha256` cubre 659 archivos.
SHA-256 `a807d07cb95c2acff88908b95b9e9d3dea57d1d391775d4e51ad923b59dc503d`.

### Entrega y retirada de NodePort UDP

Las [comprobaciones detalladas](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/networking.go#L162-L526)
y la [actualización con dos protocolos](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L1350-L1415)
también figuran en las pruebas de [red](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/network/networking.go#L162-L526)
y [Services](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/network/service.go#L1314-L1379)
de v1.33.13. La muestra de CI contiene 68 éxitos por caso salvo 421
(47) y 438 (44). Ejecute cada caso por separado con el [proxy externo](#kube-proxy-externo-v1373).
Tres invitados nuevos con crun en Fedora ejecutaron `cedd528a` con
una vCPU, 512 MiB de RAM y dos discos de 8 GiB cada uno. La suite
v1.37.3 usó la semilla 137003 y un ejecutor.

| Perfil | ID | Tráfico verificado | Ejecutor / verificador |
| --- | --- | --- | --- |
| E-proxy-137 | 415 | El Pod alcanzó los tres destinos UDP por ClusterIP y después por NodePort. | 0 / 0 |
| E-proxy-137 | 412 | El cliente de la red del nodo alcanzó los tres por ambas rutas. | 0 / 0 |
| E-proxy-137 | 408 | El cliente que también era destino alcanzó los tres, incluido él mismo. | 0 / 0 |
| E-proxy-137 | 417 | El cliente de la red del nodo alcanzó los Pods normales por NodePort UDP. | 0 / 0 |
| E-proxy-137 | 421 | Todos respondieron antes del borrado. Ninguna de las diez solicitudes posteriores obtuvo respuesta. | 0 / 0 |
| E-proxy-137 | 416 | HTTP y UDP alcanzaron los tres destinos de la red del nodo por ambas rutas. | 0 / 0 |
| E-proxy-137 | 438 | TCP conservó el NodePort 30000 y UDP recibió el 30001. Ambos funcionaron en el puerto 80 del Service. | 0 / 0 |

Pasaron los siete casos en Ginkgo, la verificación en vivo y JUnit
estricto. Se limpió el proxy y se liberaron los invitados y los 13
puertos del entorno. Conserve los fallos integrados y los requisitos
independientes de LoadBalancer para 334, 336 y 337. En Fedora
`/var/tmp/lk-nodeport.ZCXEiKB4/CONTENTS.sha256` cubre 1.055 entradas.
SHA-256 `c8e150215949960d46dcebad354721ecc79a42e9b139b21ba245da9c18f89277`.

### Control de sustitución de VolumeAttachment

Los casos 1176 y 1178–1181 usan un [nombre calculado](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/volume/fixtures.go#L213-L235)
que se repite al volver a conectar el mismo volumen al mismo nodo.
El [control local](../../../src/kube/controllers/csi.rs)
`late_status_patch_cannot_mark_a_reattached_volume_ready` retira la primera
conexión y crea otra con la misma especificación y un UID distinto.
Un parche de estado sin versión dirigido al nombre anterior recibió 404
y dejó intacta la nueva conexión. El mismo parche dirigido al nombre
vigente estableció `attached=true`. Se conserva el nombre único por
conexión. Este control no acredita ninguno de los cinco casos.

### Recuperación de capacidad CSI

Las [pruebas de v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_storage_capacity.go#L60-L72)
también cubren las tres variantes de vinculación. Cada una tiene 44 éxitos
de CI archivados. Las [comprobaciones de v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_storage_capacity.go#L252-L282)
pueden aceptar una observación incompleta sin verificar la anotación.
Exija el historial completo de `volume.kubernetes.io/selected-node` por
UID y versión de la solicitud hasta su eliminación.

Tres ejecuciones independientes en Fedora usaron `cedd528a` con el
[auxiliar de montaje](#simulador-csi-integrado-con-un-sistema-de-archivos-desechable)
de `4d7777ef`, semilla 137003 y un ejecutor. Ambas observaciones
coincidieron en todos los UID y versiones. La primera llamada CreateVolume
de cada prueba devolvió `ResourceExhausted`. Cada reintento tuvo éxito y
el Pod llegó a Running. La identidad del montaje coincidió en el origen,
el destino de publicación y el consumidor.

| Perfil | ID | Observación de PVC | Ejecutor / verificador |
| --- | --- | --- | --- |
| E-mock-hook | 1234 | Vinculación inmediata, 12 eventos. No se anotó ningún nodo. | 0 / 0 |
| E-mock-hook | 1235 | Vinculación tardía sin topología, 12 eventos. Se seleccionó lk1 en la versión 537 y se conservó hasta el borrado. | 0 / 0 |
| E-mock-hook | 1236 | Vinculación tardía con topología, 14 eventos. Se eligió lk1 en 821, se retiró en 827 y se volvió a elegir en 828. | 0 / 0 |

La reprogramación en 1236 permitió elegir el mismo nodo. Los tres casos
pasaron Ginkgo y JUnit estricto. La eliminación tuvo éxito, incluidas dos
llamadas DeleteVolume correctas por caso en 1234 y 1236. Se liberaron las
políticas, los invitados y los 11 puertos del entorno. En Fedora
`/var/tmp/lk-capacity.b1ChTXby/CONTENTS.sha256` cubre 574 entradas.
SHA-256 `5f322ca8085ea785aa1400c07058e0a611bdbde77d0931f3b848039ce9c184f1`.

### Limpieza CSI tras un error al retirar el volumen

Tanto [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_node_stage_error_cases.go#L237-L306)
como [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_node_stage_error_cases.go#L236-L320)
esperan el borrado del primer Pod antes de crear otro con la misma
solicitud. El simulador rechaza NodeUnstageVolume hasta que se ejecute
el segundo Pod. El caso 1215 usa InvalidArgument y el 1216 usa
DeadlineExceeded. Cada uno tiene 23 éxitos de CI archivados. Ambas
selecciones sin conexión coincidieron con una sola prueba.

En Fedora, el caso 1215 falló con `cedd528a`, el auxiliar de montaje de
`4d7777ef`, la semilla 137003 y un ejecutor. El primer Pod llegó a
Running. La identidad del montaje coincidió en el origen, el destino y
el consumidor. NodeUnpublishVolume tuvo éxito y desapareció el destino.
Quedó el directorio de preparación. Tras 73 respuestas InvalidArgument,
`storage.litek8s.dev/csi-pod-cleanup` seguía bloqueando el borrado. La
espera agotó los 300 segundos sin crear el segundo Pod. El ejecutor,
Ginkgo, el verificador en vivo, el resumen y JUnit estricto terminaron
con código 1. Se interrumpió la limpieza posterior al fallo y quedaron
recursos en la API. Sin retirar finalizadores, se eliminaron la política,
los invitados y sus discos y se liberaron los 11 puertos. El manifiesto
de Fedora `/var/tmp/lk-unstage.XEaTXblW/CONTENTS.sha256` contiene 339 entradas.
SHA-256 `d19dbcfe4696bb5dffdc625b5d7011506f9d5fd9da302a91aa6fe9bcdd30c5eb`.

El caso 1216 no se ejecutó. Ambos siguen en revisión. Sin VolumeAttachment,
el [controlador](../../../src/kube/controllers/csi.rs) usa el Pod protegido
para impedir que el volumen se recupere antes de tiempo. Antes de liberar
el Pod hay que conservar esa protección en el PV y el PVC durante los
reinicios hasta que el nodo confirme la retirada o transfiera el uso
al siguiente consumidor.

Dos [pruebas locales de regresión](../../../src/kube/agent/csi/block_tests.rs)
cubren ambos errores. Antes de `f0ad4eca`, un error de retirada dejaba
publicado otro volumen independiente. La limpieza ya libera ese volumen
y conserva la operación fallida para reintentarla tras el reinicio.
El control de `4fab15c0` muestra que si un segundo consumidor llega
al nodo, vuelve a preparar el mismo volumen. Repetir la limpieza del
primero conserva el montaje hasta que lo libera el segundo. Pasaron las
34 pruebas CSI locales del nodo. Ningún control verifica el borrado en
la API ni un montaje real.

### Contención de subPath en volúmenes locales (B18)

Los 23 casos B18 previamente abiertos de contención de `subPath` en
volúmenes locales pasaron en Fedora x86_64 con una compilación de
producción limpia de `300eaf6d` (árbol `923d50dd002e055db44e91a75689f8caefa12f95`,
`rust:1.100.1-alpine`, locked, PGO, proceso auxiliar independiente).
No fueron necesarios cambios de código en tiempo de ejecución. Tres
nodos KVM desechables de Spec 12 integrados (`lk1`, `lk2`, `lk3`,
Ubuntu 24.04.5 LTS, `v1.37.3+litek8s`, `crun://1.14.1`,
`bundled-wireguard`, 1 vCPU, 512 MiB de RAM, disco de sistema de 8 GiB
y disco de datos de 8 GiB cada uno) ejecutaron la suite fijada de
Kubernetes v1.37.3 con `--nodes 1 --no-serial`.

| Ejecución | Perfil | ID | Resultado (`DryRun=false`) | Semilla | Duración |
| --- | --- | --- | --- | ---: | --- |
| `b18-run1` | B18 | `2068–2071` (`blockfs`), `2106–2109` (`dir-bindmounted`), `2143–2146` (`dir-link-bindmounted`), `2180–2183` (`dir-link`), `2217, 2219, 2220` (`dir`), `2292–2295` (`tmpfs`) + control `2224` | 24/24 éxitos (0 fallos, 0 omisiones, 0 ausentes; salida paralela 0) | 137018 | 149,9 s (165 s total) |
| `b18-controls` | Controles B18 | `2075`, `2113`, `2150`, `2187`, `2224`, `2299` (control positivo `subPath should support existing directory` en los 6 tipos de soporte) | 6/6 éxitos (0 fallos, 0 omisiones, 0 ausentes; salida paralela 0) | 137019 | 40 s |

El éxito de los seis controles positivos de directorio `subPath` en el
mismo clúster descarta el rechazo genérico de `subPath` observado antes
en `e6a3b3da` para todos los tipos de soporte local. Las comprobaciones
posteriores confirmaron cero PV, PVC, Pods, espacios de nombres,
dispositivos de bucle (`losetup -a`) ni montajes de volúmenes locales
residuales en `lk1`–`lk3`. Se retiraron limpiamente todos los invitados
desechables, los túneles SSH y `lanhub`. Se acreditan los 23 ID de B18
a `300eaf6d` en el [historial de casos](../../../compat/nonconformance-history-v1.37.3.csv).

| Artefacto | SHA-256 |
| --- | --- |
| Servidor (`litek8s`, `300eaf6d`) | `f1e2eb11f87c79c7936c58fe532fd84c7ee96bd8e681067fb6c524d5f5cf5fbc` |
| Shim (`litek8s-shim`, `300eaf6d`) | `8aa9da13c107ef8e30a1ebe28c642b57a2664994abff4eac52e3a41f3cf58b97` |
| Archivo de evidencia (`target/spec13a/b18-300eaf6d/b18-evidence-300eaf6d.tar.gz`; Fedora `/var/tmp/lk-b18.E2AQz3/b18-evidence-300eaf6d.tar.gz`) | `c5ac4558ae7593acc1b2f67648609e177fa0f5eb7a6bf60eb9d38426ba6cdb17` |

### Ampliación CSI sin redimensionador

El caso 1185 tiene 44 éxitos de CI archivados. Tanto [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_volume_expansion.go#L112-L161)
como [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L117-L166)
solicitan 6Gi tras el arranque del consumidor. Las [opciones del simulador](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/base.go#L211-L214)
omiten el [manifiesto del redimensionador](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi.go#L583-L585).
La configuración del catálogo de `1c3a309a` conserva el aprovisionador y
la ampliación de la StorageClass y retira el redimensionador solo en
este control.

La aserción busca `PersistentVolumeClaimResizing`, pero el
[valor de la API](https://github.com/kubernetes/kubernetes/blob/v1.37.3/staging/src/k8s.io/api/core/v1/types.go#L660)
es `Resizing`. Exija observaciones completas del PV y el PVC vinculados
durante dos minutos tras la solicitud, sin cambios de capacidad, sin
condición de redimensionamiento ni llamadas RPC de ampliación. La
selección sin conexión coincidió con una prueba.

En Fedora, el caso 1185 pasó con `cedd528a`, el auxiliar de montaje de
`4d7777ef`, semilla 137003 y un ejecutor. El aprovisionador y el encargado
de la conexión estaban presentes. La identidad del montaje coincidió y
el Pod llegó a Running antes de aumentar la solicitud de 1Gi a 6Gi. Ambas
capacidades se mantuvieron en 1Gi durante 121 segundos, con 58 muestras
independientes y sin condiciones ni llamadas de ampliación. Los historiales
completos coincidieron en 11 eventos de PV, 13 de PVC y 5 de conexión.

El [simulador](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi-test/mock/service/controller.go#L583-L590)
anunció `EXPAND_VOLUME`. El éxito cubre la ausencia del redimensionador.
El control local de `150f3cc8` verifica ambas capacidades y las condiciones
de la API tras dos ciclos de reconciliación. Pasaron las 43 pruebas del
controlador CSI.

El ejecutor, Ginkgo, el verificador en vivo y JUnit estricto terminaron
con código 0. Se verificaron la retirada de la publicación y del montaje,
la desconexión y la eliminación. Se liberaron la política, los invitados,
sus discos y los 11 puertos. En Fedora
`/var/tmp/lk-noexpand.4nnPm7lM/CONTENTS.sha256` cubre 334 entradas.
SHA-256 `4ac99e577095b26792a90ca38c764b0d8516078d3e0eef925ee0bb01525d4376`.

### Requisitos P0 de discos y reinicios

Los [casos de discos vacíos](#requisitos-de-dispositivos-y-volúmenes-locales)
2609–2615 requieren preparación nativa del sistema de archivos. En
`89065557` el filtro de configuración distingue estos siete fallos de los
directorios y los sistemas de archivos ya formateados. Se conserva el
perfil integrado histórico.

Las funciones de [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/utils/utils.go#L241-L310)
y [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/utils/utils.go#L242-L311)
inspeccionan los enlaces de dispositivos de cada Pod antes de parar el
agente. Los casos 1253 y 1254 tienen 22 éxitos de CI archivados cada uno.
El nodo integrado publica en el directorio del complemento sin esos enlaces.
La recuperación de las referencias de dispositivo pasó los
[controles independientes](#controles-de-reinicio-h03). El filtro de
`9dc5158f` distingue esos requisitos de los de lectura de datos, retirada
de subPath y comprobación de SELinux tras reiniciar.

El caso 467 también tiene 22 éxitos de CI archivados. Tanto [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/network/service.go#L1204-L1242)
como [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L1240-L1278)
requieren permiso para eliminar los Pods del servidor de API. La
[prueba local](../../../src/kube/server.rs) de `94b58a0a` vuelve a abrir
el almacenamiento persistente, verifica el rechazo de una ClusterIP
duplicada, asigna otra dirección y comprueba ambos UID y direcciones
tras otro reinicio. Pasaron diez controles de Rust. Ni los controles
ni las correcciones de configuración añaden éxitos de la batería original.

### Ampliación del controlador CSI sin reiniciar el Pod

El caso 1184 tiene 44 éxitos de CI archivados. Tanto [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_volume_expansion.go#L90-L179)
como [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L95-L184)
activan el redimensionamiento sin ampliación en el nodo. En Fedora se
usaron `cedd528a`, el auxiliar de montaje de `4d7777ef`, semilla 137003
y un ejecutor. Estaban presentes el aprovisionador, el encargado de
conexión y el redimensionador externo v2.2.0.

La solicitud creció de 1Gi a 6Gi en la versión de recurso 330. El PVC
indicó `Resizing` en 331. El PV alcanzó 6Gi en 334 y el PVC en 335.
Una llamada ControllerExpandVolume devolvió 6.442.450.944 bytes con
`node_expansion_required=false`. No hubo llamadas NodeExpandVolume.
Se conservaron el UID del Pod, el ID del contenedor y la identidad del
montaje. Esta prueba comprueba la capacidad que informa el simulador CSI.
No mide el crecimiento físico del sistema de archivos.

El ejecutor, Ginkgo, el verificador en vivo y JUnit estricto terminaron
con código 0. Se verificaron la retirada de la publicación y del montaje,
la desconexión y la eliminación. Se liberaron la política, los invitados
y los 11 puertos. En Fedora `/var/tmp/lk-expand.5adW26re/CONTENTS.sha256`
cubre 332 entradas. SHA-256
`7a629c303d74ab3e0de666090fec716894428775738584080bbcfbe2abca01a1`.

### Comprobaciones P0 que dependen de componentes de Kubernetes

El filtro de preparación de `39a3c799` identifica el componente que falta
en cada caso. Además del servidor de API gestionado como Pod para 467,
el caso 429 (46 éxitos históricos en CI) comprueba el enrutamiento de
kube-proxy y la cadena `KUBE-IPTABLES-HINT` de kubelet en [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/network/networking.go#L548-L625)
y [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/networking.go#L548-L624).
El proxy integrado gestiona otras cadenas. El caso 559 (44 éxitos en CI)
requiere un kubelet independiente para comprobar el espacio de nombres
de montajes al final. La [búsqueda directa](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/node/mount_propagation.go#L191-L199)
pasó a una [función auxiliar](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/kubelet.go#L793-L805)
que sigue ejecutando `pidof kubelet`. Se mantienen los tres resultados.

### Ampliación CSI en el nodo y sustitución del Pod

Los casos 1182 (sin conexión al nodo) y 1183 (con conexión) tienen
44 éxitos históricos en CI cada uno. Tanto [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_volume_expansion.go#L96-L199)
como [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L101-L204)
crean un segundo Pod con el mismo PVC y comprueban la capacidad sin
esperar a que arranque. La [función de espera](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volume_expand.go#L556-L580)
acepta tanto una ampliación pendiente del sistema de archivos como la
ausencia de condiciones de ampliación.

El [control local](../../../src/kube/agent/csi/expansion.rs) de `d7956c18`
sustituye al escritor durante la ampliación y conserva el nombre con un
UID nuevo. Un aviso tardío del UID anterior deja intacta la capacidad.
El sustituto retoma el plan y confirma el nuevo tamaño. Pasaron las 35
pruebas del agente CSI. Este control no suma éxitos de Kubernetes.

Ambos casos pasaron por separado en entornos nuevos de Fedora con
`cedd528a` y el auxiliar de montaje `4d7777ef`. En cada ejecución el
controlador devolvió `node_expansion_required=true`. NodeExpandVolume
tuvo éxito, el PV y el PVC crecieron de 1Gi a 6Gi y las condiciones
de ampliación desaparecieron antes del borrado del Pod original.
La traza de la solicitud se cortó a los 256 bytes. El registro en vivo
y el sistema de archivos confirmaron la ruta completa de preparación
y la identidad del montaje.

| Caso | Conexión del volumen | Sustituto con el mismo PVC |
| --- | --- | --- |
| 1183 | Conexión y desconexión | UID nuevo, sin nodo asignado, borrado en Pending |
| 1182 | `attachRequired=false`, sin RPC de conexión | UID nuevo, asignado a `lk2`, borrado en Pending |

Ambos casos cuentan como ampliación en línea con el controlador simulado.
Ninguno demostró la publicación del volumen ni el arranque de un contenedor
en el segundo Pod, ni el crecimiento físico del sistema de archivos.
El controlador de pruebas, Ginkgo, el verificador en vivo y JUnit estricto
terminaron con código 0 en ambos casos. Ambos entornos quedaron vacíos y
se liberaron las políticas, máquinas virtuales, discos y puertos. Los
manifiestos de Fedora tienen los siguientes valores SHA-256.

- 1183 `/var/tmp/lk-nodeexpand.cbvWdolO/CONTENTS.sha256`
  `3100a2e23d20e8bd5de3b3693245d5ea8add088ef97518b269628cf200701a4e`
- 1182 `/var/tmp/lk-nodeexpand-off.jNaJ7fKx/CONTENTS.sha256`
  `71b9eb3f30dcfaa13e3f5b0c69cb095823f48be16696e8aeccbcb13c4e1e5938`

### Credenciales proyectadas y propiedad de archivos

Los casos 172, 179 y 189 requieren la misma opción alfa que 12 casos de
almacenamiento con ConfigMaps, Secrets y archivos de la API descendente,
directos y proyectados. Los 159 informes de CI no especifican el resultado
de ninguno. La opción no existía en v1.33.13 y [está desactivada por defecto en v1.37](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/features/kube_features.go#L1366-L1368).
El [servidor de API](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/api/pod/util.go#L1657-L1703)
descarta esos campos en los Pods nuevos cuando está desactivada. El
[nodo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/projected/projected.go#L472-L486)
también debe respetar la prioridad de `user` de cada elemento sobre
`defaultUser`. El filtro de `9fc6a068` distingue estos casos del 178.

La revisión detectó otro problema con la propiedad ordinaria de los
archivos del Pod. Para un único UID efectivo el [escritor nativo](../../../src/kube/agent/volumes.rs)
publicaba las credenciales privadas con modo 0644 en lugar de 0600.
En `c43045b0` crun y containerd aplican las mismas reglas a tokens,
archivos PodCertificate y ClusterTrustBundles, incluido 0640 con fsGroup.
Un agente en proceso con un entorno de ejecución simulado comprobó cinco
archivos al publicarlos y tras la rotación de las anclas de confianza.
Pasaron las 33 pruebas de Rust. Los 15 casos opcionales siguen sin crédito.

### Ruta de preparación CSI durante la ampliación en el nodo

El caso 1186 tiene 44 éxitos históricos en CI. Tanto [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_volume_expansion.go#L659-L668)
como [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L938-L951)
rechazan una ruta de preparación vacía. La [prueba actual](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L185-L204)
solicita el borrado sin esperar a que termine el primer Pod.

En Fedora con `cedd528a`, auxiliar `4d7777ef`, semilla 137003 y un proceso,
ambos UID de Pod llegaron a Running en `lk2` con el mismo PVC, dispositivo
e inodo. El controlador solicitó la ampliación en el nodo, que terminó
1,948 segundos antes del primer evento de borrado. El PV alcanzó 6Gi en
la versión de recurso 339 y el PVC alcanzó 6Gi sin condiciones pendientes
en la 344. La traza de NodeExpandVolume capturó 103 de los 160 bytes de
la ruta. La ruta completa coincidió con el registro, el sistema de archivos
y las llamadas de preparación, publicación y retirada. Ambos montajes se
publicaron y liberaron.

El controlador de pruebas, Ginkgo, el verificador en vivo y JUnit estricto
terminaron con código 0. Se verificaron la desconexión, el borrado, la
retirada de la política y la liberación de las máquinas y los 11 puertos.
En Fedora `/var/tmp/lk-stagepath.esI7lW9H/CONTENTS.sha256` cubre 336 entradas.
SHA-256 `c52f3f247dc906e2a692b9fd1eef02258db829126b533ff824112e0448e671e6`.

### Cuota de PVC durante la recuperación de una ampliación

Los casos 1191–1195 tienen 44 éxitos históricos en CI cada uno. La
[matriz de v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_volume_expansion.go#L410-L454)
ya inyectaba errores finales y de inviabilidad en el controlador o el nodo.
La [matriz de v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L431-L590)
también comprueba la cuota final tras una recuperación exitosa. No comprueba
la admisión mientras sigue vigente una asignación mayor. El [evaluador de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/quota/v1/evaluator/core/persistent_volume_claims.go#L218-L247)
contabiliza en bytes enteros el mayor valor entre la solicitud y la asignación.

Tres [pruebas de cuota](../../../src/kube/quota.rs) independientes reprodujeron
defectos de la API local. Estos controles no suman éxitos de Kubernetes.

- `4970f235` mantiene el cargo de 9Gi si la solicitud baja a 5Gi mientras
  el controlador aún reserva 9Gi. Otro PVC debe esperar a que haya espacio.
- `479b6ced` comprueba los aumentos de uso tras la admisión. Un parche en
  simulación que elevaba el total de dos PVC por encima de 6Gi antes
  devolvía HTTP 200. Se rechazan aumentos excesivos en parches reales,
  cambios de asignación y traslados a clases llenas. Se permiten la
  recuperación y los recuentos sin cambios.
- `d9d21f55` contabiliza 2 bytes por solicitud de 1001m y compara límites
  grandes sin redondeo de coma flotante. Pasaron las 23 pruebas de cuota,
  incluida una con límite de 9.007.199.254.740.993 bytes.

En un entorno nuevo de Fedora con crun en `cedd528a`, auxiliar `4d7777ef`,
semilla 137003 y un ejecutor por selección, los tres consumidores llegaron
a Running. Coincidieron dispositivo e inodo en origen, Pod y contenedor.
El controlador de pruebas, Ginkgo, la verificación en vivo y JUnit estricto
coincidieron en cada resultado.

- **1191 falló.** El primer PermissionDenied se produjo 1,865 segundos
  antes del cambio de 9Gi a 5Gi. Las 14 llamadas al nodo pidieron 9Gi.
  Sin ampliación del controlador, el PV y la asignación quedaron en 9Gi,
  el PVC en 1Gi y el estado en NodeResizeInProgress hasta [agotar el plazo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_expansion.go#L845-L856).
- **1192 pasó.** Tras cuatro respuestas InvalidArgument a 9Gi el nodo
  logró ampliar a 5Gi sin ampliación del controlador. PV, PVC y asignación
  convergieron en 5Gi y se borraron las condiciones de ampliación.
- **1193 pasó.** Cinco llamadas al controlador tuvieron éxito a 9Gi.
  Cuatro llamadas al nodo devolvieron InvalidArgument. La solicitud de 5Gi
  no pudo revertir la ampliación del controlador. El PV y la asignación
  siguieron en 9Gi, la capacidad del PVC en 1Gi y NodeResizeError persistió
  hasta el borrado. Este caso no crea cuota.

Los registros mostraron una liberación prematura de cuota en ambos casos
de ampliación exclusiva en el nodo. En 1191 el uso bajó a 5Gi en la versión
353 con 9Gi aún asignados. En 1192 bajó en 1037 antes del cambio de
asignación en 1040. Estas ejecuciones preceden a las tres correcciones
de cuota. La limpieza liberó montajes, políticas, sockets, máquinas
virtuales, discos, procesos y los 11 puertos.
En Fedora `/var/tmp/lk-recovery.bqx1Y8OL/CONTENTS.sha256` abarca 658 archivos.
SHA-256 `ccb8b0eb2c86a99bfe61416a85e092543e26ecb5f08a229517bd1e5d96fdb8b8`.

### Ampliación de bloques y política de StorageClass

Los casos 1250–1252 y 1362 tienen 44 éxitos históricos en CI cada uno.
Tanto [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/testsuites/volume_expand.go#L156-L261)
como [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volume_expand.go#L164-L349)
cubren ampliaciones con y sin consumidor en ejecución. La matriz más
reciente añade la recreación en el mismo nodo tras la ampliación del
controlador (1251). Las pruebas de volúmenes efímeros genéricos
[anteriores](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/testsuites/ephemeral.go#L225-L260)
y [actuales](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/ephemeral.go#L226-L277)
también amplían un PVC del Pod (1362). Los cuatro casos requieren
soporte para dispositivos de bloques sin formato. La [llamada al nodo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/expander.go#L104-L116)
usa la ruta del dispositivo. El agente actual requiere un sistema de
archivos montado. Excluir estos casos hasta que un controlador demuestre
el aumento real de capacidad del dispositivo y la conservación de datos.
El filtro en `1ac1f30c` registra este requisito y el componente de
ampliación para los PVC efímeros genéricos.

Los controles negativos 1275 y 1320 solo comprueban Forbidden tras
arrancar el consumidor con la ampliación desactivada. Una prueba de API
local detectó una respuesta engañosa en modo de bloques. En `2003da1e`
ambos modos informan primero de la [política de la clase](https://github.com/kubernetes/kubernetes/blob/v1.37.3/plugin/pkg/admission/storage/persistentvolume/resize/admission.go#L95-L126).
Al activar la ampliación se acepta la solicitud del sistema de archivos
y se sigue rechazando la de bloques. Pasaron las 145 pruebas específicas
de Rust. Volver a verificar el motivo en ambos candidatos históricos en
la ejecución final. Esta revisión no suma éxitos en vivo.

### Exclusiones confirmadas de pruebas desactivadas y API retiradas

- **9 y 10.** Ambas versiones omiten las pruebas de carga por
  inestabilidad antes de comprobar equidad o prioridad. Véase
  `test/e2e/apimachinery/flowcontrol.go` en las líneas 107 y 192 de
  v1.33.13 y 109 y 194 de v1.37.3.
- **401 y 411.** Ambas versiones omiten SCTP desde el nodo antes de la
  primera solicitud porque DialFromNode carece de soporte (incidencia
  96482). El soporte del núcleo no cambia esto. Las comprobaciones
  desde Pods son independientes.
- **2743.** En v1.33.13 la prueba de reinicio de Windows seleccionaba un
  nodo. En v1.37.3 `test/e2e/windows/reboot_node.go:56` omite la prueba
  sin condiciones antes de la selección, incluso en Windows.
- **175 y 176.** Ambas versiones conservan las omisiones de descubrimiento
  en `test/e2e/auth/selfsubjectreviews.go:73,90,106`. Ambos módulos de API
  sitúan la retirada de v1alpha1 en 1.32 y la de v1beta1 en 1.33. Mantener
  el recurso v1 servido por el [registro](../../../src/kube/registry.rs).

El archivo de CI registra 44 omisiones con motivo por caso para 9, 10,
175 y 176. Las 159 entradas de cada uno de los casos 401, 411 y 2743
carecen de resultado específico. Las omisiones incondicionales del
código de referencia justifican esas exclusiones. Estas siete revisiones
del código no añaden resultados en vivo.

### Exclusiones confirmadas de patrones de almacenamiento

En los 163 casos de patrones de la cola de confirmación, una condición
de Kubernetes excluye la combinación concreta de controlador y prueba.
Las [decisiones de alcance](../../../compat/nonconformance-scope-v1.37.3.csv)
indican cada condición y cuándo reabrir el caso. Los cinco casos activos
sobre nombres de adjuntos pertenecen a la misma categoría y siguen en revisión.

- **27 de CSI hostpath.** Se cotejaron capacidades, modo de volumen,
  tipo de instantánea, enlace y origen con el código de cada prueba.
  Admitir instantáneas no aporta el SnapshotType ausente en 1344.
- **14 de iSCSI y 66 locales.** La batería excluye pares preaprovisionados,
  reserva los modos mixtos para patrones de bloques o requiere uso
  compartido, clonación o instantáneas sin soporte. En 2597–2599 se omite
  fsGroup en bloques locales después de la preparación. Un fallo de
  preparación no alcanza la comprobación.
- **28 de NFS.** v1.33.13 registraba un controlador integrado de NFS.
  v1.37.3 separa v3 y v4.0. Ninguno declara instantáneas, clonación ni
  ampliación en línea. El origen arbitrario requiere CSI y la prueba de
  varios volúmenes efímeros excluye el enlace inmediato.
- **12 en línea.** Seis solicitudes de origen de solo lectura devuelven
  nil. Cuatro pruebas de reconstrucción excluyen hostPath por nombre.
  Las pruebas más recientes de interrupción de red 1897 y 1918 también
  excluyen ambas variantes de hostPath.
- **16 combinaciones de proveedores.** v1.33.13 comprobaba el proveedor
  y SSH en ejecución. En v1.37.3 se exige cada etiqueta de proveedor.
  Ni OpenStack ni vSphere figuran en la lista de la batería disruptiva.

La revisión comparó ambas versiones y verificó los 163 ID en v1.37.3.
De ellos, 102 tienen omisiones históricas con motivo y 61 solo entradas
sin resultado específico. No se infieren éxitos ni omisiones en vivo.

### Exclusiones confirmadas de funciones heredadas

Las ocho pruebas existen en v1.33.13 y v1.37.3. Varias aún pasan en
clústeres de Kubernetes. La decisión depende de la implementación exigida.

- **243** enumera los ComponentStatus y consulta cada nombre. La API
  está obsoleta desde 1.19. El plano de control integrado carece de los
  servicios de salud separados del planificador y el gestor de
  controladores que usan las sondas. El archivo registra 44 éxitos.
- **1546** comprueba montajes de GitRepo. La opción se desactivó por
  defecto en 1.33 y quedó bloqueada en 1.36. Un contenedor de inicio
  ejercita otro ciclo de vida del volumen.
- **1550, 1551, 2700–2702** requieren ejecutables FlexVolume para el
  montaje, la conexión, la desconexión o la ampliación. El agente nativo
  rechaza este origen obsoleto. El caso 1551 tiene 24 éxitos históricos
  y 20 omisiones con motivo.
- **2573** tiene 44 éxitos históricos. La prueba escribe un marcador,
  borra el PVC, espera que el mismo PV de NFS integrado vuelva a
  Available, enlaza otro PVC y comprueba que el directorio esté vacío.
  Faltan el complemento NFS y el controlador obsoleto Recycle.

El [control del agente](../../../src/kube/agent/volumes.rs)
`unsupported_volume_sources_never_substitute_scratch_storage` pasó para
NFS y FlexVolume. No ejercita las comprobaciones de Kubernetes. Se han
verificado las 178 exclusiones de la cola de confirmación. La selección
vacía de `--revisit confirm` devuelve un código distinto de cero por diseño.

### Recuperación de la ampliación CSI tras un error final

Kubernetes [distingue los errores finales de CSI](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/csi/csi_client.go#L899-L920)
de los resultados inciertos. Tras un [cambio de solicitud](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/util/operationexecutor/node_expander.go#L90-L98)
otro [fallo final](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/volume/util/operationexecutor/node_expander.go#L182-L199)
puede devolver la recuperación al componente de ampliación. La prueba
local de regresión de 1191 falló antes de `b9ab2673`. El [agente y la API](../../../src/kube/agent/csi/expansion.rs)
ahora registran NodeResizeError tras un fallo final. Si cambia la
solicitud y se repite el fallo final, NodeResizeInfeasible permite
al componente externo reconsiderar la asignación. El agente nunca la
reduce directamente. Los resultados inciertos se vuelven a intentar.
Actualizar el servidor antes del agente para procesar el nuevo informe.
Pasaron las 36 pruebas del agente CSI.

En Fedora la compilación de `cedd528a` con el parche coincidió con el árbol
de código nativo de `b9ab2673` (`6b7612e0df59d3ff4d2febbcb524e494ba3d8fb7`).
El entorno crun utilizó el auxiliar `4d7777ef`, la batería v1.37.3 sin
modificar, la semilla 137003 y un ejecutor. El primer fallo de cada caso
precedió a la solicitud menor en al menos 1,89 segundos.

- **1191 pasó.** Dos llamadas al nodo devolvieron PermissionDenied a 9Gi.
  La segunda provocó NodeResizeInfeasible. La ampliación en el nodo
  tuvo éxito a 5Gi sin una llamada de ampliación al controlador.
- **1194 pasó.** Cinco llamadas al controlador devolvieron PermissionDenied
  a 11Gi con ControllerResizeInProgress. El controlador y el nodo
  ampliaron después a 4Gi.
- **1195 pasó.** Dos llamadas al controlador devolvieron InvalidArgument
  a 11Gi con ControllerResizeInfeasible. Ambas etapas tuvieron éxito a 4Gi.

La cuota se mantuvo hasta que cambió la asignación. Cada fila muestra
las versiones de recurso observadas. El cargo final cubrió un PVC.
Las capacidades de PV y PVC coincidieron con la asignación y se borraron
las condiciones de ampliación.

| ID | Solicitud menor | Nueva asignación | Cuota reducida | Tamaño final |
| --- | ---: | ---: | ---: | ---: |
| 1191 | 354 | 358 | 359 | 5Gi |
| 1194 | 768 | 771 | 772 | 4Gi |
| 1195 | 1170 | 1171 | 1172 | 4Gi |

Los tres consumidores se ejecutaron en lk1. Coincidieron dispositivo
e inodo en origen, publicación y contenedor. El controlador de pruebas,
Ginkgo, la verificación en vivo y JUnit estricto devolvieron 0 para cada
ID. Se verificaron la retirada de la publicación, el desmontaje, la
desconexión, la limpieza y la liberación de los 11 puertos. No hubo
eventos OOM en las máquinas virtuales.
En Fedora `/var/tmp/lk-final.b7IZ5TDY/CONTENTS.sha256` abarca 659 archivos.
SHA-256 `5cf84e73d15512e18172bc84bd28b2753afeed5c326049f203844ed9b0a3e76a`.

### Pruebas reabiertas que dependen de nombres y componentes de Kubernetes

La segunda revisión confirma 31 exclusiones, incluidos seis fallos P0.
Los resultados originales, las referencias al código y las condiciones
de reapertura se conservan en la [revisión por caso](../../../compat/nonconformance_review.py).
Estas decisiones no añaden éxitos en vivo.

| ID | Comparación de Kubernetes v1.33.13 y v1.37.3 | Por qué no se puede ejecutar aquí la comprobación original |
| --- | --- | --- |
| 1176, 1178–1181 | Las pruebas [anteriores](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_attach_volume.go#L93) y [actuales](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_attach_volume.go#L92) calculan el nombre a partir del identificador del volumen, el controlador y el nodo. La versión posterior añade el cambio de política de 1181. | Reutilizar un nombre permite que un parche de estado tardío sin versión afecte al objeto nuevo. Las cinco búsquedas fallaron en litek8s. Las pruebas locales de cambio de política y parche tardío pasaron en `e8f95aca`. |
| 429, 559 | Ambas versiones exigen comprobaciones específicas de kubelet. | El kube-proxy externo no proporciona la cadena de identificación de kubelet. El espacio de nombres real del agente pasó el control independiente de montajes, pero la búsqueda original exige el PID de kubelet. |
| 100, 467, 2679 | Ambas versiones requieren respectivamente un proceso kubelet por SSH, Pods eliminables de kube-apiserver o [manifiestos estáticos de kind](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/static_pods.go#L115-L139). | Reiniciar el agente integrado o el servidor probaría otro ciclo de vida. |
| 553, 1078–1081, 1083 | La [prueba del espacio de nombres de usuario](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/kubelet_in_userns.go#L45-L54) no figura en v1.33.13. Ambas versiones consultan [registros de la unidad kubelet](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/kubelet.go#L493-L569). | El agente carece de PID y diario de kubelet. Dos resultados filtrados vacíos e idénticos no aportarían evidencia. |
| 294, 296, 2681–2683, 2687–2689, 2693–2699 | Ambas versiones buscan [Pods del plano de control](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/metrics/metrics_grabber.go#L102-L142). Las [pruebas de almacenamiento](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/volume_metrics.go#L386-L558) consultan al gestor de controladores. | El planificador y los controladores de volúmenes se ejecutan en el servidor. Un controlador HPA independiente no puede proporcionar las métricas de su trabajo. |

El archivo de CI registra 46 éxitos para 429, 23 para cada caso 1176
y 1181 y 22 para cada caso 100 y 467. Los casos 553, 1078–1081, 1083,
2679, 2694 y 2699 solo tienen entradas sin resultado específico.
Los otros 17 casos tienen 44 éxitos cada uno. Las exclusiones se basan
en los requisitos anteriores.

### Requisitos de proveedor y hardware

La segunda revisión confirmó 472 exclusiones por requisitos del entorno,
incluidos 272 casos P0. Cada ID conserva un motivo, una referencia al
código y una condición de reapertura en el [registro de decisiones](../../../compat/nonconformance-scope-v1.37.3.csv).
Los resultados originales fueron 458 incompatibles y 14 omitidos. No se
añadieron éxitos en vivo. Las cuentas de nube externas quedan fuera del
plan local de pruebas.

Para 434 ID, la intersección de todas las listas de proveedores excluye
el entorno local. Kubernetes v1.33.13 comprobaba los proveedores durante
la ejecución. En v1.37.3 el [marco de pruebas](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/ginkgowrapper.go#L353-L364)
aplica cada lista. En 98, 101 y 568 la lista de SSH admite el entorno
local y una segunda comprobación lo excluye.

| Casos | Evidencia necesaria y cobertura histórica |
| --- | --- |
| 119 Azure Disk, 61 Azure File, 100 vSphere | Los controladores [anteriores](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/drivers/in_tree.go#L965) y [actuales](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/in_tree.go#L970) seleccionan aprovisionadores integrados. Reabrir con migración CSI del proveedor y almacenamiento operativo. La simulación de Hetzner no proporciona ninguno de los dos. Hay omisiones con motivo para 101, 52 y 88 ID respectivamente. |
| 138 discos persistentes de GCE | Ambas versiones usan [el controlador CSI de PD](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/csi.go#L981-L1016). Reabrir con operaciones observables de PD. 84 ID tienen 22 éxitos de CI cada uno, 24 tienen omisiones con motivo y 30 carecen de resultado específico. |
| 38 SSD locales de GCE | Ambas versiones seleccionan un SSD SCSI con sistema de archivos montado en [el directorio de dispositivos de GCE](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/utils/local.go#L278-L281). Un directorio en el disco virtual no verifica este hardware. 34 ID tienen 22 omisiones con motivo cada uno y cuatro carecen de resultado específico. |
| 16 pruebas de otros proveedores | 37, 38, 87, 98 y 101 necesitan operaciones del plano de control. 104, 140, 142, 316, 568 y 1071 requieren red, registro o nodos del proveedor. 1065–1067 necesitan hardware NVIDIA, 1535 requiere rechazo de EBS y 2703 recuperación de PD tras un apagado. Trece tienen éxitos en Kubernetes. |

La [prueba local de migración](#requisito-de-migración-de-cinder) cubre los 93 casos de OpenStack y Cinder.

### Funciones opcionales y controles predeterminados

La segunda revisión confirmó 89 exclusiones en 15 opciones. Cada prueba
exige la función activa y falta su implementación en litek8s.
Los [valores predeterminados de v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/features/kube_features.go)
desactivan las 15. Solo la elección coordinada, los registros separados
del Pod y la salud de CSI figuran también en la [tabla de v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/features/kube_features.go).
Los 159 informes carecen de resultado específico para cada ID. La decisión
se basa en los requisitos del código. No se modificaron resultados en vivo.

| ID | Implementación necesaria |
| --- | --- |
| 172, 179, 189, 1521–1522, 1528–1529, 2662–2663, 2667–2668, 2672–2673, 2677–2678 | Propietarios explícitos en la escritura atómica de archivos, con prioridad por elemento. La propiedad ordinaria del Pod se comprueba por separado. |
| 21–26, 125–126, 132, 996–998, 1009–1010, 1085–1086, 1104–1108 | Elección mediante LeaseCandidate o API Workload y PodGroup con controladores y planificación. El [registro](../../../src/kube/registry.rs) ofrece Lease y PriorityClass. |
| 513–530, 934, 936–937, 955–963, 984–986, 999–1000, 1002–1003 | Contabilidad de dispositivos frente a recursos asignables, solicitudes de estado de conjuntos, grupos de compatibilidad u operaciones opcionales del nodo. El [asignador](../../../src/kube/controllers/dra.rs) filtra asignaciones, contadores y omisiones no admitidos. Mantener aparte el control 1001 sin valor explícito. |
| 165–167, 715, 806–808, 1537–1538 | Recreate de StatefulSet, desalojo por prioridad durante el cambio de tamaño, ajuste de volúmenes en memoria o modos explícitos de emptyDir. Una sustitución gradual o [ajustar solo el contenedor](../../../src/kube/resize.rs) no realiza esas operaciones. |
| 703–704, 850, 1084 | Vista de Pods asignados, [sonda HTTP/2 sin cifrado](../../../src/kube/agent/probe.rs) o flujos independientes de registros de contenedor. |
| 1109–1111 | Llamadas de salud del almacenamiento y del volumen CSI con transiciones de estado. El caso 1112 exige por separado una llamada de estadísticas con la salud del volumen desactivada. |

Reabrir cada grupo cuando la API y sus consumidores admitan la opción.
Conservar la configuración original en los controles predeterminados.

### Recuperación de NodeUnstageVolume

E75 repitió [1215 tras agotarse la espera de borrado](#limpieza-csi-tras-un-error-al-retirar-el-volumen)
y ejecutó 1216 por primera vez con el auxiliar de montaje. Tanto
[v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_node_stage_error_cases.go#L236-L320)
como [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_node_stage_error_cases.go#L236-L320)
requieren que el sustituto arranque antes de que el controlador pueda
retirar el volumen. Cada caso tiene 23 éxitos archivados de CI. En
`cedd528a`, esperar la retirada mantuvo el primer Pod durante los 300
segundos de espera en 1215.

En Fedora, `e8f95aca` trasladó la limpieza pendiente al PV tras retirar
la publicación. En cada caso fallaron dos llamadas a NodeUnstageVolume.
El PVC seguía protegido cuando desapareció el primer Pod. Dos UID de Pod
distintos llegaron a Running en lk1. Coincidieron las identidades del
almacenamiento, la publicación y el montaje del contenedor. El segundo
Pod volvió a preparar el mismo volumen. Al final se retiraron con éxito
la publicación y el volumen. No hubo llamadas de conexión del controlador.

| ID | Error | Dispositivo e inodo | Versiones en orden, retención del PV → borrado del primer Pod → publicación retirada → borrado del PVC |
| --- | --- | --- | --- |
| 1215 | InvalidArgument | `64769:262225` | 292 → 293 → 319 → 321 |
| 1216 | DeadlineExceeded | `64769:262226` | 607 → 608 → 633 → 635 |

Los eventos de borrado conservaron las listas de finalizadores anteriores.
Verificar la liberación mediante la retirada de la publicación, el borrado
efectivo y los inventarios vacíos. Actualizar los controladores antes que
los agentes y eliminar las retenciones antes de revertir la actualización.
Un controlador anterior podría ignorar una retención pendiente. La pérdida
de un nodo puede retrasar la liberación del PVC.

Ambas ejecuciones ampliadas usaron musl PGO con shim separado, auxiliar
`4d7777ef`, v1.37.3 sin cambios, semilla 137003 y un proceso. El controlador,
Ginkgo, las comprobaciones en vivo y JUnit estricto terminaron con código 0.
Se retiraron la política, su vínculo, los montajes, los sockets, las máquinas
y los discos. El manifiesto privado
`/var/tmp/lk-unstage.TB3oACve/CONTENTS.sha256` cubre 504 archivos.
Su SHA-256 es `b94264a14f372ae3c3966eff7530d7f6de28ba3190bb81181afe9d5112614698`.

### Requisito de migración de Cinder

Los 89 [casos del controlador Cinder](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/drivers/in_tree.go#L765-L820)
y las dos combinaciones de parámetros de OpenStack en [1534](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/volume_provisioning.go#L183-L211)
usan `kubernetes.io/cinder`. Tanto [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/pkg/controller/volume/persistentvolume/pv_controller.go)
como [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/volume/persistentvolume/pv_controller.go#L1815-L1832)
traducen ese nombre antes de avisar al aprovisionador. De los 89 casos,
79 tienen omisiones justificadas en CI y diez carecen de resultados
específicos. En 1534 el éxito local anterior no ejecutó ninguna
combinación aplicable. Los 159 informes de CI carecen de resultado.

Un servidor de API desechable en `23086f62` con CSI activo, sin nodos
ni aprovisionador recibió dos clases Immediate y dos solicitudes de
sistema de archivos de 1 GiB. Ambas quedaron Pending como se esperaba.
El [controlador](../../../src/kube/controllers/csi.rs) copió literalmente
el aprovisionador de cada clase en las anotaciones estable y beta.
La solicitud integrada conservó `kubernetes.io/cinder`. Solo el control
nativo anunció `cinder.csi.openstack.org`. Ninguna solicitud tenía
anotación de migración.

Se confirman estas 90 exclusiones de entorno. DevStack por sí solo no
aporta la traducción. Antes de ejecutar estos casos en OpenStack, verificar
la migración, la conexión, los datos tras reconectar y la recuperación
del volumen. Siguen activos 1530–1532. Exigen un proveedor admitido pero
la clase predeterminada puede usar CSI nativo. No se añadió ningún éxito.

### Requisitos del nodo Windows

El [agente](../../../src/kube/agent/mod.rs) en `23086f62` registra Linux.
En `node_admission_rejects_a_preassigned_pod_for_another_os`, el Pod
Linux arrancó y el Pod Windows falló con PodOSNotSupported antes de
crear el entorno aislado. La [prueba de WSL 2](../platforms.md) usó
contenedores Linux. Esta revisión carece del soporte nativo de containerd
y HNS de `65fd08b5` y `1e352f04` en `feat/native-platforms`.

Se confirman 41 exclusiones de entorno para esta revisión. Ambas versiones
de Kubernetes requieren un [nodo Windows para los registros de eventos](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/kubelet.go#L580-L623)
en 1075, 1076 y 1082. Los casos 2705–2742 [exigen Windows](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/windows/framework.go#L31-L45),
incluso el cliente Linux de [2707](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/windows/hybrid_network.go#L43-L85).
Los archivos correspondientes en v1.33.13 también lo exigen, salvo el
[nuevo caso 2740 de limpieza de subPath](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/windows/subpath_cleanup.go#L40-L44).
De los 41 casos, 25 tienen nueve éxitos archivados de CI cada uno, tres
solo tienen omisiones justificadas y resultados sin especificar, y 13
carecen de resultados específicos.

Reabrir con una compilación que verifique un Pod Windows nativo, CRI y
redes. Revisar los requisitos adicionales de cada caso en el registro de
decisiones, incluidos los registros de eventos, HostProcess, DirectX y la
pertenencia a un dominio cuando corresponda. No se acreditó ninguna
ejecución en Windows ni ningún éxito de Kubernetes.

### Controles de dispositivos locales tras admitir la vinculación explícita

En `23086f62`, una API aislada sin nodo recibió tres PVC, cada uno seguido
de un PV local estático compatible con afinidad de nombre de nodo.
La solicitud Filesystem se vinculó automáticamente. También se vinculó
la solicitud Block que nombraba su PV. La solicitud Block sin nombre de
volumen quedó Pending. Cinco pruebas verificaron afinidad, UID, validación
del soporte, vinculación explícita y rechazo del dispositivo antes de
preparar la ruta. No se abrió ni formateó ningún disco.

Se confirman 45 exclusiones para la [implementación local estática](../../../src/kube/controllers/local_volume.rs).
Todos tienen éxitos archivados, 22 casos en 44 ejecuciones cada uno, 16
en 23 y siete en 22. Los siete fallos en 2609–2615 conservan sus
resultados originales. Los otros 38 eran incompatibles.

| Casos | Comportamiento requerido y decisión |
| --- | --- |
| 2025, 2026 | Tanto la [versión anterior](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/framework/volume_resource.go) como la [actual](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/framework/volume_resource.go#L266-L287) omiten el nombre de volumen y llaman a [CreatePVCPV](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/pv/pv.go#L346-L376) sin vinculación previa. Necesitan vinculación automática Block antes de comprobar el modo incorrecto o el dispositivo sin usar. Conservar los controles Filesystem 2064 y 2065 y el de vinculación explícita 2066. |
| 2013–2015, 2020, 2022, 2027, 2595–2596, 2600–2601 | Necesitan publicación y limpieza reales de dispositivos de bloques. La vinculación por sí sola no permite E/S. Reservar la selección automática para dispositivos que el nodo pueda publicar. |
| 32 casos con dispositivos vacíos en modo Filesystem, incluidos 2609–2615 | Ambas versiones [entregan un dispositivo de bucle](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/utils/local.go#L147-L157). El [agente](../../../src/kube/agent/volumes.rs) exige un directorio existente. Reabrir cuando se verifiquen identidad, propiedad exclusiva, detección de discos vacíos y recuperación al volver a montar. El formateo previo omitiría el primer montaje. |
| 2585 | Exige [ampliar el sistema de archivos local](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/local_volume_resize.go#L89-L133) tras ampliar el dispositivo. Verificar la capacidad después de volver a montar. |

### Revisión de dispositivos locales nativos · 2026-12-30

`32621467` reabrió los 45 casos H01 originales, incluidos 34 P0. La
[revisión](../../../compat/nonconformance_review.py) conserva 2.744 ID únicos.
Los siete fallos de 2609–2615 y los 38 resultados incompatibles anteriores
siguen como evidencia histórica. No se volvió a acreditar ningún éxito.
**Batería oficial v1.37.3 con 45 previstos, 0 intentados, 0 éxitos,
0 fallos, 0 omisiones y 45 sin ejecutar.** El entorno Fedora vinculado era
visible, pero SSH denegó el acceso y la ejecución remota delegada requería
autorización. No hubo compilación en Fedora, asignación de KVM, semilla
oficial, JUnit, código de salida del ejecutor ni comprobación en vivo.

| Grupo sin ejecutar | ID |
| --- | --- |
| Block · 12 | 2013–2015, 2020, 2022, 2025–2027, 2595–2596, 2600–2601 |
| Filesystem vacío · 32 | 2028–2049, 2054, 2059, 2061, 2609–2615 |
| Ampliación · 1 | 2585 |

**Solo controles complementarios.** La compilación cruzada del Mac se ejecutó
en Ubuntu arm64 bajo QEMU HVF con 1 vCPU, 512 MiB, imágenes separadas de 8 GiB
para sistema y datos y un disco adicional de 1 GiB para pruebas. Un script
de preparación sobrescribió por accidente la primera imagen desechable del
sistema y se descartó. Todos los controles en vivo registrados usaron otro
invitado, núcleo 6.8.0-155, crun 1.14.1, sin CSI, espacio de nombres
`pv-o7umgtxl`, API privada y dos dispositivos de bucle de 20 MiB separados.
El hash del ejecutable final en uso coincidió antes y después del reinicio.

| SHA-256 | |
| --- | --- |
| Ubuntu Noble arm64 | `988fa609ca9078ab9374d7574adb0c86ff108340a1afd24e1131018dcf9fb6c5` |
| BusyBox 1.37.0 | `049bef498eca568213ceea298e0548f7c0fdf95aa5fd4e5e69688b8fc4b723a4` |
| litek8s · `0a221e5b` | `9ae3f83a1a89ce4ab4e4019eb3e421dd76d655f99eaf1a9c3f76ce64e7da3a66` |
| litek8s-shim | `a27ebb2b12cde9866ff7a82c0cd5b084833e7a9308ba3d9a0f36acb8429f3120` |
| Linux · local-media | `3f6b38c3f5796b3e2b2b0578813914d3a9e5f7a9fb0fc47d389878ca158b7cef` |

- `29e1a314` y `7f153a46` cubren la vinculación inmediata y diferida de
  Block. `2e71e35c` y `a96ca6d1` incorporan [dispositivos asignados](../local-volumes.md#dispositivos-locales-dedicados-en-linux).
  Los datos en bloque persistieron, dos lectores rechazaron escrituras,
  el modo incorrecto produjo FailedMount y el dispositivo sin usar estuvo
  ausente. El bucle vacío pasó a ext4. El directorio y el disco preformateado
  tuvieron controles separados.
- `817e79cd` corrigió la pérdida de opciones de montaje y el acceso de un
  lector junto a un escritor con subPath activo. Dos consumidores sin
  privilegios compartieron el grupo 1234. Otro Pod posterior verificó el
  grupo 2345. Al reiniciar el proceso integrado final se conservaron las
  identidades de los tres Pods y contenedores y los datos del bloque, ext4
  y directorio. Falta verificar la eliminación con el nodo detenido.
- `888a3288` y `eed14d90` ampliaron el mismo disco (secuencia 24) de 20 a 30
  y 40 MiB. Se conservó el UUID de ext4. Los bloques de 4 KiB pasaron de
  5.120 a 7.680 y 10.240. Los archivos persistieron tras volver a montar.
  El Pod final indicó 35.560 KiB. [2585](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/local_volume_resize.go#L55)
  usa un [directorio ya montado](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/utils/local.go#L176-L189).
  Sigue pendiente hasta poder autorizar ese montaje por separado y conciliar
  su tamaño físico con la capacidad solicitada.
- En el Mac pasaron 2.063 pruebas predeterminadas con cinco exclusiones
  existentes tras limitar la activación del redimensionamiento y corregir
  una regresión en los reintentos del entorno aislado. Pasaron las 102
  pruebas de Python y 16 de Linux, incluidas la contención del bloqueo,
  el rechazo de particiones, la cancelación y la conservación de datos.
  Usa `bench/fixture-tests.sh local-media` con `LITEK8S_MEDIA_SCRATCH`
  en un montaje dedicado de un invitado desechable. Se verificó la ausencia
  de montajes de Pods, dispositivos de bucle asociados y objetos de prueba.
  Se retiraron los invitados y discos. Los registros privados y los resultados
  por ID están en `target/spec13a/local-pv.O7umGTxl/`.

**Próxima ejecución.** Verifica los cambios del Mac y el binario en invitados
KVM aislados en Fedora. Asocia cada bucle de la batería oficial al UID exacto
del PV solo tras comprobar el archivo de respaldo. Usa las selecciones
separadas de `f3ba91a9`, primero 2027, 2025–2026, después 2615 y 2609.
Exige nombres JUnit exactos, aserciones, éxito del ejecutor y del comprobador
y limpieza completa antes de acreditar resultados. Separa las pruebas
disruptivas por SSH y los controles ya acreditados.

### Recursos del Pod en la API de redimensionamiento

La [matriz de recursos del Pod](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/pod_level_resources_resize.go)
no figura en v1.33.13. Su [opción](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/features/kube_features.go#L1693-L1696)
era alfa en 1.35 y se activó por defecto en 1.36. Cada uno de los
69 casos excluidos tiene 23 éxitos archivados en CI y un fallo local.

En un servidor de API desechable compilado desde `23086f62`, un parche
de fusión estratégica en `pods/resize` cambió la solicitud de CPU de un
contenedor de 100m a 150m. La [misma API](../../../src/kube/resize.rs)
rechazó tanto cambiar la solicitud del Pod de 200m a 300m como añadir
300m a un Pod sin solicitud propia. Ambas especificaciones almacenadas
quedaron intactas. Así se aísla la admisión del comportamiento del nodo.
También pasaron cinco pruebas locales de redimensionamiento.

Se confirma la falta de soporte en el entorno de ejecución. Los 36 casos
Guaranteed y 28 Burstable de la matriz requieren asignaciones separadas
para Pod y contenedores, gestión de reinicios y reversión. Los casos
694–697 cubren ajustes equivalentes y solicitudes o límites ausentes.
El 698 requiere admisión seguida del rechazo en el nodo por reducir la
memoria por debajo del uso actual y posterior recuperación. Retirar la
restricción permitiría aceptar un límite sin aplicarlo. Reabrir cuando se
actualice el cgroup padre, se informe de la asignación y se recupere el
estado tras reiniciar. Mantener aparte los [controles de contenedores](#redimensionamiento-y-reversión-de-contenedores)
y el 702.

### Estadísticas CSI sin salud del volumen

La rama desactivada de `test/e2e/storage/csimock/csi_node_volume_health.go`
en [1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/csimock/csi_node_volume_health.go#L70-L132)
y [1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_node_volume_health.go#L80-L132)
exige una consulta de estadísticas correcta. Los 159 resultados archivados
eran indeterminados. El auxiliar de montaje resuelve el bloqueo de
publicación del controlador integrado. El agente de `ef51d475` consulta
los sistemas de archivos publicados si el controlador lo permite.

E76 ejecutó solo el 1112 en tres invitados nuevos sobre Fedora con
el auxiliar `4d7777ef`, musl PGO, shim separado, crun, semilla 137003
y un proceso. El consumidor Running en lk2 compartía dispositivo e inodo
`64769:262225` con el origen y la ruta publicada. Tras 21,8 segundos
una llamada NodeGetVolumeStats devolvió OK para el identificador 4
en la ruta del Pod. Las tres trazas mostraron cero llamadas a
NodeGetVolumeHealth. Se completaron la retirada, el desmontaje, la
desconexión y el borrado. Pasaron la comprobación en vivo y JUnit
estricto. La limpieza retiró la política, montajes, sockets e invitados.
Solo se acredita el control desactivado. El SHA-256 del informe es
`9da85b25dda081c17b257dfda4f41dcea8949fa2de6ae025b524b44a3804e4ed`.
El SHA-256 del manifiesto de 354 archivos es
`e22cdb290ff6fc658e941e078c6e5eeaa2cd78ba65544bbf7a3ce6e7c60150e4`.

### Requisitos de complementos, espacios de usuario y etiquetas del nodo

Se revisaron 93 exclusiones con Kubernetes 1.33.13 y 1.37.3 y litek8s
`23086f62`. Los 159 resultados archivados eran indeterminados para
92 casos. La excepción es el 1306 con 22 éxitos y 137 indeterminados.
Se conservan los fallos, las omisiones y la interrupción originales.
No se acreditan nuevos éxitos de la batería oficial.

| Casos | Comportamiento requerido y decisión |
| --- | --- |
| 549 | Ambas versiones identifican la [prueba de proveedor externo de v1.24](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/image_credential_provider.go#L47-L80). Requiere un ejecutable de nodo y descargar una imagen privada con Always. El [agente](../../../src/kube/agent/pull_secrets.rs) lee secretos de descarga del Pod. Pasaron cuatro pruebas locales de esa ruta. Reabrir con el complemento y un registro de prueba que lo utilice. |
| 910–912, 932 | Ambas versiones exigen asignaciones distintas a las del host y dentro de rangos subordinados para 911 y 912. Solo la nueva incluye estas variantes de [contadores de arranque](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/security_context.go#L388) y [Pod con perfil Restricted](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/common/node/security_context.go#L928). El [entorno común](../../../src/kube/agent/runtime.rs) rechaza `hostUsers=false` antes del arranque. Pasó el control local de admisión por versión. Las asignaciones reales, la limpieza y los contadores requieren soporte del nodo. |
| 924–926 | Ambas versiones comprueban el [reetiquetado de emptyDir](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/security_context.go#L224-L321) en Pods ordinarios, con hostIPC y con hostPID. La comprobación final de denegación depende del modo obligatorio. Exigir ese modo y observar las etiquetas de procesos y volúmenes. |
| 1135–1136, 1138–1149 | Ambas versiones incluyen estos [14 escenarios de montaje](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_selinux_mount.go#L55-L410). Incluso el 1136 con la opción desactivada en el controlador solicita un Pod etiquetado. Reabrir con etiquetas verificadas, reetiquetado recursivo y preparación según la política. Conservar la interrupción del 1138. El 1137 sin etiqueta es independiente. |
| 1150–1175 | Ambas versiones comprueban [contadores de volúmenes y eventos del controlador](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_selinux_mount.go#L418-L443). La ausencia del recolector no demuestra una variación nula. Exigir detección real de conflictos, contadores y avisos. |
| 1306 | Ambas versiones solicitan el nivel `s0:c0,c1`. Con containerd se conectó el volumen y falló la [validación de etiquetas CRI](../../../src/kube/agent/cri.rs). Exigir propagación de etiquetas al entorno, al consumidor y al volumen antes de comprobar la recuperación de subPath. |
| 44 [combinaciones de reinicio](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/disruptive.go#L209-L279) | Ambas versiones varían el borrado y la reutilización de etiquetas. Los controles 1331–1334 verificaron recuperación con SELinux inactivo. El crun integrado carece de propagación de etiquetas. Reabrir en modo obligatorio y demostrar conservación o transición de etiquetas en cada tipo de almacenamiento. |

Faltan componentes o requisitos previos. Mantener las protecciones de
arranque. Una opción de distribución no proporciona las etiquetas. El
fallo P0 que sigue en revisión es el 1011. El borrado forzado necesita
una reserva independiente del dispositivo hasta completar la limpieza
del nodo.

### Controles de enlace de NFS e iSCSI nativos

Tanto [1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/storage/in_tree_volumes.go#L29-L35)
como [1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/in_tree_volumes.go#L29-L35)
registran estos controladores. La segunda separa NFS v3 y v4. Los 104
casos NFS tuvieron de 22 a 44 éxitos históricos cada uno. Los 159
informes fueron indeterminados para cada uno de los 61 casos iSCSI.

En un servidor de API aislado de `23086f62`, cinco solicitudes de 1500Mi
indicaron PV estáticos compatibles. Se enlazó el par hostPath de sistema
de archivos. NFS e iSCSI quedaron Pending tanto en modo de sistema de
archivos como en Block, con PV Available y sin referencias a las
solicitudes en dos muestras. El [controlador local](../../../src/kube/controllers/local_volume.rs)
acepta fuentes local y hostPath. Ninguna fuente de red incluye el campo de
controlador CSI. Dos [pruebas del agente](../../../src/kube/agent/volumes.rs)
también verificaron el rechazo de fuentes sin soporte en PV y en línea.
El control no montó dispositivos ni exportaciones de red.

- El 1533 requiere [aprovisionamiento externo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/volume_provisioning.go#L269-L337).
  Añadir el rol ausente deja pendientes el enlace y la recuperación
  del volumen. Ese caso no necesita montaje de cliente.
- Los [casos negativos Block estáticos y los volúmenes sin uso](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volumemode.go#L201-L255)
  requieren enlace antes de comprobar el montaje o un Pod en ejecución.
  Las [pruebas de marcas de tiempo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/persistent_volumes.go#L255-L297)
  2574 y 2575 también llaman al escritor. Conservar el crédito de los
  rechazos dinámicos 2328 y 2391 y del PV sin solicitud del 2577.
- Los 76 casos subPath y las comprobaciones de datos, uso compartido y
  recuperación requieren montajes nativos reales. Reabrir con soporte
  de cliente, identidad verificada de la exportación o dispositivo,
  recuperación y limpieza. Sustituir por CSI cambia la fuente probada.
  Conservar en el registro las 165 decisiones y los fallos originales.

### Ampliación de bloques y rutas de montaje del nodo

- **1250–1252 y 1362.** Cada uno tiene 44 éxitos archivados. Ambas
  versiones cubren ampliación sin conexión, en línea y efímera. La
  [recreación en el mismo nodo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/volume_expand.go#L349-L405)
  del 1251 es posterior a 1.33.13. El [control de admisión](../../../src/kube/controllers/csi.rs)
  rechazó el crecimiento de Block incluso tras habilitarlo en la clase.
  La solicitud de sistema de archivos tuvo éxito. Pasaron las diez
  pruebas de enlace, ampliación y recuperación en `23086f62`. Mantener
  los cuatro fallos. Reabrir con ampliación por ruta de dispositivo y
  comprobaciones independientes de capacidad y datos. El crecimiento
  simulado de CSI hostpath no demuestra un dispositivo más grande.
- **23 casos de reinicio.** Cada uno tiene 22 éxitos archivados. Ambas
  versiones buscan enlaces de dispositivo con UID de Pod (1253–1254) o
  dos tipos de montaje con UID antes del borrado normal o forzado
  (14 casos). Las siete [pruebas de montajes obsoletos](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/testsuites/subpath.go#L1093-L1155)
  posteriores a 1.33.13 también usan crictl. Los [destinos de bloque](../../../src/kube/agent/csi/mod.rs)
  están bajo plugins. [crun](../../../src/kube/agent/crun/subpath.rs)
  prepara subrutas en el directorio del contenedor. [CRI](../../../src/kube/agent/cri.rs)
  pasa la ruta de origen preparada. Ninguno ofrece el par de montajes
  del host exigido. Pasaron cuatro pruebas de recuperación del registro
  y subrutas en `f1813c21`. Conservar la [evidencia independiente](#controles-de-reinicio-h03).
  Reabrir cuando se puedan verificar los enlaces o montajes reales antes
  de la interrupción y tras el reinicio. Rutas ficticias ocultarían fugas.

### Asignación de dispositivos tras corregir las tolerancias

Los 25 casos siguientes fallaron y cada uno tuvo diez éxitos históricos.
Se compararon [1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/dra/dra.go)
y [1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go)
con el [asignador](../../../src/kube/controllers/dra.rs) de `f1813c21`.
Pasaron las 51 pruebas específicas, incluidas las de programación, límites
de solicitudes, uso administrativo compartido, recuperación de reservas
y negociación del controlador.

| Casos | Requisito ausente y condición para repetir |
| --- | --- |
| 938–940, 942–943, 945–949, 951–954 | Las pruebas de recursos extendidos desde 1.34 requieren solicitudes generadas, asignaciones por contenedor, contención y liberación. El planificador consume solicitudes explícitas y plantillas. Repetir con traducción y contabilidad del ciclo de vida. Mantener separados los controles de prioridad del complemento y nombres no válidos. |
| 990, 1004 | La batería posterior comprueba capacidad parcial y contadores compartidos. El acceso administrativo conserva las reservas ordinarias. Exigir contabilidad cuantitativa hasta la liberación antes de admitir estos dispositivos. |
| 991 | Ambas versiones requieren el desalojo de un consumidor existente y la condición de borrado. Comprobar la programación no permite desalojar. |
| 1005–1008, 1050 | Ambas versiones cubren alternativas ordenadas. Exigir asignación firstAvailable, evaluación de restricciones y configuración limitada a la subsolicitud elegida. |
| 1045 | El caso de salud desde 1.36 requiere NodeWatchResources y cambios de mensaje en allocatedResourcesStatus. El nodo solo gestiona la preparación y su retirada. |
| 1052, 1053 | Ambas versiones prueban la API v1beta2. El [registro](../../../src/kube/registry.rs) ofrece v1 y v1beta1. Exigir objetos v1beta2 y alternativas ordenadas para el 1052. |

Se confirman estos límites del perfil de programación actual. Mantener
separados 992 y 994. La versión anterior prueba NoSchedule con Exists.
Los casos nuevos distinguen NoExecute y NoSchedule. Ninguno prueba el
desalojo. Mantener activa la investigación del 1011 sobre la duración
de las reservas.

### Diagnósticos de API, autoescalado y almacenamiento predeterminado

En un servidor de API aislado de `23086f62`, las tres consultas detalladas
de salud devolvieron `ok`. El descubrimiento no incluyó internal.apiserver.k8s.io.
Las métricas incluían intervalos clásicos de
`litek8s_apiserver_request_duration_seconds`. Pasaron seis controles en
`f1813c21` de medición de salud, métricas de nodo, entradas del escalador
y selección de clase predeterminada.

| Casos | Evidencia y alcance |
| --- | --- |
| 79, 86 | Ambas versiones necesitan recolección de identidades de StorageVersion y comprobaciones específicas de salud del plano de control, respectivamente. La muestra tuvo 24 y 44 éxitos. Reabrir con la API interna y recolección para 79 o los procesos reales indicados para 86. |
| 298 | Posterior a 1.33.13 con 44 éxitos. El [servidor](../../../src/kube/server.rs) siempre emite texto. Exigir rangos nativos junto con intervalos clásicos en protobuf delimitado. |
| 431, 432, 1072 | Ambas versiones solicitan registros del host por el proxy de nodo o el recuento real de runningpods antes y después del borrado. Cada caso tiene 44 éxitos. Las consultas permitidas ofrecen inventario y métricas. Conservar los fallos hasta disponer de las rutas y controles de acceso requeridos. |
| 550–552 | Ambas versiones necesitan muestras de contenedores del sistema incluso sin Pods adicionales. Reabrir con estadísticas reales y capacidad para las variantes de 100 Pods. |
| 190, 223 | Posteriores a 1.33.13. El [adaptador de prueba](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/autoscaling/autoscaling_utils.go#L874) desactiva la verificación TLS. Conservar el [transporte verificado](../../../src/kube/aggregator.rs) y exigir un entorno de confianza. El 223 también necesita aceptar el mínimo cero y recuperarse desde cero. Todos los informes de estos dos y 550–552 fueron indeterminados. |
| 1530–1532 | Ambas versiones limitan [el grupo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/volume_provisioning.go#L333-L397) a cinco proveedores. La muestra registró 22, 22 y 23 omisiones explícitas, respectivamente. La selección local asignó la clase solo a la solicitud pendiente apta. Exigir un proveedor admitido y una clase dinámica funcional para las pruebas oficiales. |

### Recolección de Pods terminados a escala

Ambas versiones [crean 1.000 Pods y exigen que queden 100](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/pod_gc.go#L35-L109).
Las 159 entradas históricas de 831 carecían de resultado. En
`25422ea4` quedaron los 1.000. Solo para S04, iniciar un clúster
B-scale vacío con `SPEC12_BUNDLED_OPTIONS=--terminated-pod-gc-threshold=100`.
Verificar el argumento del servidor y excluir otras cargas terminadas
porque el umbral se aplica a todos los espacios de nombres en conjunto.

En `23086f62` dos observadores coincidieron en los 3.000 eventos. La primera
eliminación ocurrió 20,003 s tras el primer fallo. El recolector eliminó
900 Pods en 83,770 s. Una consulta independiente en RV 3125 identificó los
100 Pods Failed que después eliminó la limpieza del espacio de nombres.
El límite superior del p95 de creación y actualización fue de 2,5 ms.
El RSS máximo observado del servidor fue de 54,85 MiB. Ninguna máquina
registró OOM. Solo se ejecutó 831 en tres máquinas Fedora nuevas con crun,
semilla 137003 y un trabajador. Pasaron la comprobación en vivo, JUnit
estricto y el desmontaje. SHA-256 del informe
`6476731a1a886b6510514c70f30059ef2bb141c60d8fbae5ee2df4e7f3c11aa8`.

### Límites del entorno de red

Se revisaron 13 exclusiones en v1.33.13 y v1.37.3. Cuatro controles
específicos en `9154b67d` verificaron la selección de DNS del Pod y la
gestión externa del estado de LoadBalancer. Se conservan los fallos y
omisiones originales.

| Casos | Evidencia y condiciones para repetir |
| --- | --- |
| 224, 225 | Ambas versiones necesitan un Deployment de DNS escalable. El primero sustituye y elimina la configuración del escalador y comprueba la recuperación. El segundo también exige que crezca el clúster. Las máquinas fijas carecen de ambos escaladores. Los 159 informes de cada caso carecían de resultado. |
| 312–314 | Cada uno tiene 22 éxitos históricos. [El cliente](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/dns_common.go#L73-L129) usa el resolvedor predeterminado para dominios delegados, PTR y nombres externos. El [servidor integrado](../../../src/kube/dns.rs) ignora el Corefile. Un Pod DNS aparte por sí solo no redirige ClusterFirst. Exigir un complemento DNS predeterminado operativo, cambios en las respuestas y restauración de la configuración tras reiniciar. |
| 327, 426 | El primero tiene 44 éxitos históricos pero ninguno de los dos núcleos expone la tabla necesaria y faltan las herramientas en la imagen fijada. El segundo necesita una ruta IPv6 pública, ausente en Fedora. Todos sus informes carecían de resultado. |
| 334, 336, 337, 340 | Solo 334 y 340 tuvieron éxitos históricos, 23 cada uno. Ambas versiones necesitan un proveedor real de LoadBalancer. Para los tres primeros, comprobar UDP al cambiar el tipo de Service o sustituir el servidor. Para 340 comprobar la limpieza del proveedor y la retirada del finalizador. kube-proxy externo por sí solo no gestiona la entrada ni la limpieza del proveedor. |
| 433 | 44 éxitos históricos. Incluso con el estado Ready de diagnóstico el segundo rango siguió inutilizable. Exigir reconciliación de ServiceCIDR, asignación y tráfico por ambos rangos. |
| 470 | 44 omisiones explícitas. La [prueba de capacidad](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/topology_hints.go#L55) usa Auto y zonas con igual CPU. Exigir un asignador y cinco respuestas locales consecutivas. Las preferencias explícitas de trafficDistribution de 471–476 son independientes. |

### Control CSI sin etiqueta

El caso 1137 pasó por separado en `23086f62` con el ayudante E-mock-hook
`4d7777ef`, semilla 137003 y un trabajador. Ambas versiones comprueban
[la ausencia de opciones de montaje](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_selinux_mount.go#L283-L316)
sin solicitar contexto para el Pod ni para el contenedor. Las 159
entradas históricas carecían de resultado. Fedora alojó máquinas nuevas
con Ubuntu 24.04.5 LTS. El parámetro de distribución coincidió con las
máquinas. AppArmor estaba activo y SELinux inactivo. Este resultado
solo cubre el control sin etiqueta.

El volumen ReadWriteOncePod usó un controlador con `attachRequired=false`
y `seLinuxMount=true`. Las solicitudes de preparación y publicación del
volumen 4 indicaron ext4 sin opciones y devolvieron OK. En lk2 el
contenedor en Running, la publicación y el respaldo compartieron
dispositivo e inodo 64769:262225. No hubo RPC de conexión. La retirada
de la publicación y el desmontaje se completaron tras iniciar la
eliminación. Pasaron las comprobaciones en vivo, JUnit estricto y la
limpieza. SHA-256 del informe
`9fb7f23efc681c620daf27e40a28895449f9195bb0fc743e2baafd6575606679`.

### Limpieza de dispositivos ante fallos parciales

El [caso de eliminación forzada](#requisitos-de-dispositivos-y-volúmenes-locales)
1011 sigue fallando. El UID anterior en el registro del nodo puede
retrasar un reemplazo local. No impide que otra solicitud obtenga el
dispositivo en otro nodo. Las [confirmaciones de terminación](../../../src/kube/server.rs)
también exigen que el UID coincida con un Pod existente. Antes de eliminar
el Pod hay que persistir el nodo, los UID del Pod y de la solicitud y las
asignaciones exclusivas. El planificador debe tener en cuenta esas
asignaciones y el agente debe reenviar las confirmaciones tras reconectar.
Probar reinicios antes y después de la confirmación con otra solicitud
en competencia. Conservar el finalizador hasta disponer de esta transferencia.

Dos [pruebas del agente](../../../src/kube/agent/dra/mod.rs) reprodujeron
fallos independientes durante esta revisión.

- `42bd9d11` excluye de la limpieza los controladores no invocados cuando
  falla una preparación previa. La prueba de reinicio fallaba por la
  ausencia del segundo controlador pese a una sola RPC. Las llamadas
  de resultado incierto siguen necesitando limpieza.
- `5dd00d8c` continúa la limpieza aunque falte un controlador. La prueba
  contaba cero llamadas al siguiente. Ahora verifica un fallo de RPC,
  progreso parcial persistente, retirada de una referencia compartida,
  reinicio y finalización tras reconectar.

Pasaron los 68 controles locales de Rust. Ninguno añade un éxito de la
batería original. Retirar las cargas con dispositivos antes de volver
a una versión anterior.

### Tolerancias de dispositivos DRA

La [batería anterior](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/dra/dra.go#L1371-L1386)
cubría NoSchedule. En v1.37.3 tanto [NoSchedule](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L2888)
como [NoExecute](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/dra/dra.go#L3069)
comprueban tolerancias Exists sin clave. Cada caso tenía 10 éxitos
históricos. El asignador antes rechazaba las solicitudes. En `f1813c21`
ambos casos pasaron juntos en tres máquinas KVM nuevas de Fedora con
E-DRA-CRI, containerd y CDI, semilla 137003 y un trabajador.

Los diez dispositivos de cada caso tenían el efecto esperado. La
plantilla, la solicitud generada y la asignación conservaron la tolerancia.
El caso 992 usó device-0 en lk3 y el 994 usó device-0 en lk1. Cada
contenedor Ready tenía la marca CDI de su solicitud y `user_a=b`.
Tras la liberación se limpiaron los registros, directorios CDI, sockets
y objetos de la API. Pasaron el verificador en vivo, JUnit estricto y
el desmontaje. Esto cubre la asignación inicial. El desalojo de 991
sigue excluido. La ejecución precede a los [cambios de limpieza](#limpieza-de-dispositivos-ante-fallos-parciales).
SHA-256 del informe `6de5f463db85ea28077d6b3b897e6a4bde442e6eb837a23ce00d31af28654b4d`.

### Métricas de instantáneas con recuperación controlada

Los casos 1221 y 1222 pasaron juntos en `f1813c21` con E-mock-snapshot,
crun, tres máquinas KVM nuevas de Fedora, semilla 137003 y un trabajador.
Las 159 entradas históricas de cada caso carecían de resultado. Ambas
versiones crean [el PVC de origen](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_snapshot.go#L349-L382)
fuera de [la limpieza del simulador](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/base.go#L242-L253).
Las pruebas anteriores en Kubernetes y litek8s dejaron dos PV en Released.

Usar las API de instantáneas y el controlador v8.2.0 de E27. Iniciar el
observador antes de Ginkgo en un clúster desechable vacío. Comprobar
el UID del espacio de nombres nuevo, el controlador, el UID de
`snapshot-test-pvc`, la referencia y el identificador del PV vinculado
y los UID de clase, instantánea y contenido. Exigir instantánea y
contenido listos, protección de origen retirada y ausencia de consumidores
activos. Eliminar solo ese PVC con precondiciones de UID y resourceVersion.
Detenerse ante cualquier diferencia. Conservar los finalizadores, las
métricas y el ciclo de vida del controlador.

La eliminación comenzó 26 y 27 ms después de estar listas. Ambas llamadas
DeleteVolume tuvieron éxito y los PV desaparecieron antes del desmontaje.
El aprovisionamiento previo reutilizó el identificador original. Los éxitos
de CreateSnapshot, CreateSnapshotAndReady y DeleteSnapshot aumentaron
en uno por controlador. Pasaron los controles en vivo, JUnit estricto y el
vaciado del inventario. Aplicar las condiciones de 1224 para la clase si
procede. El control inicial y el grupo salieron con 1 por dos sockets
obsoletos. Su retirada tras verificar propietario y ausencia de escuchas
restauró el inventario. El control final, las tres comprobaciones originales
de las máquinas y el desmontaje salieron con 0. Exigir esos controles.
SHA-256 del informe `a24abf9e3b19bf7daab47629d4847651cd9c1c5dce4a8f3dec40d8b79c206406`.

### IP externa sin asignar con kube-proxy

El caso 439 pasó por separado en `f1813c21` con E-proxy-137. Ambas
versiones [comprueban la conectividad](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/service.go#L1313)
por DNS, ClusterIP y una IP externa sin asignar. Hubo 44 éxitos
históricos. Usar una red aislada y verificar que 203.0.113.250 no esté
asignada. Una omisión por rechazo de admisión no cuenta como éxito.

El arranque inicial se interrumpió al actualizar un ayudante antes de
las pruebas. En máquinas KVM nuevas de Fedora, kube-proxy v1.37.3
gestionó iptables en los tres nodos. Cuatro solicitudes TCP llegaron
al servidor. Los contadores registraron tres paquetes por ClusterIP y
uno por IP externa. No se añadieron direcciones ni rutas. El filtro de
aislamiento de salida contó cero paquetes. Ginkgo, controles en vivo,
JUnit estricto, vaciado y desmontaje pasaron con semilla 137003 y un
trabajador. Persiste la limitación del proxy integrado.
SHA-256 del informe `b9c9621390d8b87267bf819ede651dc823e033bcc4e7f1480c0a69cd0b1d3a73`.

### Recuperación del proxy supervisado

El caso 99 pasó por separado en `f1813c21` con E-proxy-restart. Ambas
versiones usan [la dirección alternativa del nodo](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/node/resource.go#L286)
para alcanzar trabajadores sin ExternalIP. El [bucle de reinicio](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/apps/daemon_restart.go#L361)
necesita destinos reales. Hubo 22 éxitos históricos. Usar el proveedor
local y un kube-proxy v1.37.3 con supervisión independiente en cada
máquina desechable. Permitir un reinicio intencional por instancia.

Diez Pods de pausa llegaron a Ready. SSH alcanzó las tres máquinas.
Tras una señal SIGTERM por instancia, lk1, lk2 y lk3 cambiaron de PID y
recuperaron la salud en 1,396, 1,462 y 1,460 segundos respectivamente.
Los tres se resincronizaron y enrutaron tráfico TLS de Service.
Pasaron los controles en vivo, JUnit estricto, el vaciado, el inventario
y el desmontaje con semilla 137003 y un trabajador.
El resultado solo cubre el proxy externo.
SHA-256 del informe `6db461e793172564bb0b0f5085fbda2b4253667d3dd9f726e561e7b938a73f7e`.

### Distribución de tráfico con kube-proxy externo

Los casos 471–476 pasaron juntos en `9154b67d` con E-proxy-zones.
Tanto [v1.33.13](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/e2e/network/traffic_distribution.go)
como [v1.37.3](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/network/traffic_distribution.go#L52-L158)
exigen tres zonas. Los casos 471, 472 y 475 necesitan al menos dos
nodos programables por zona. Cada caso tenía 44 omisiones explícitas
históricas. El controlador original omitía las pistas de ubicación.
La prueba de regresión detectó que faltaba la zona de un destino
listo. Una comprobación aislada de la API también verificó el cambio
de etiqueta y la retirada de la preferencia.

Usar seis nodos programables con crun en KVM de Fedora. Asignar dos
nodos por valor de `topology.kubernetes.io/zone` antes de iniciar
kube-proxy v1.37.3 externo en modo iptables. Verificar gestión exclusiva,
sincronización de zonas y ausencia de reinicios en cada nodo. Con
semilla 137003 y un trabajador coincidieron las zonas y las pistas
`forZones` de los destinos listos. Solo PreferSameNode solicitó además
`forNodes`. Comprobar las respuestas reales.

| Caso | Preferencia | Clientes | Respuestas registradas |
| --- | --- | ---: | ---: |
| 471 | PreferClose | 4 | 44 |
| 472 | PreferSameZone | 4 | 64 |
| 473 | PreferClose | 3 | 33 |
| 474 | PreferSameZone | 3 | 37 |
| 475 | PreferSameNode con alternativa en la zona | 4 | 44 |
| 476 | PreferSameNode tras perder un destino | 2 | 66 |

En 476 el cliente afectado registró 11 respuestas locales, 11 del
destino alternativo y 11 del reemplazo local. Una respuesta alternativa
llegó durante la convergencia del proxy tras quedar listo el reemplazo.
Pasaron los controles en vivo, JUnit estricto, vaciado y desmontaje.
Ninguna máquina registró OOM. Estos resultados no cubren la limitación
del proxy integrado ni el asignador Auto de 470. SHA-256 del informe
`e13c0484b3ddd57690e0f9a1186ab749b781b9eaa931b3d5009e4127b0a898e7`.

### Reapertura del ajuste de CPU y memoria del Pod

Se reabren los 69 casos de presupuestos del Pod con crun integrado.
Se conserva cada fallo local anterior y sus 23 éxitos en la CI de
Kubernetes. Los 36 casos Guaranteed son 580–585, 590–595, 600–605,
610–615, 620–625 y 630–635. Los 28 casos Burstable son 642–648,
656–662, 670–676 y 684–690. Los casos 694–697 varían valores
equivalentes o ausentes. El 698 reduce el límite de memoria por
debajo del consumo real y después lo restablece.

En `3a27e896` la API rechazaba el ajuste con HTTP 422. La prueba de
regresión ahora modifica e introduce presupuestos mediante
`pods/resize`. La implementación hasta `e9c588f9` separa las asignaciones
del nodo de las solicitudes aplicadas, reduce los límites de los hijos
antes que los del padre y comprueba el consumo antes de reducir la
memoria. La prueba del agente en `a252a69b` recupera un ajuste cuando
solo un hijo ha heredado el nuevo límite y revierte el cambio sin
reemplazar ninguno de los dos contenedores.

La selección sin ejecución de v1.37.3 con semilla 137003 coincidió con
los diez casos piloto y con los 69 identificadores distintos. Se
comprobaron por separado los controles estáticos 702, 809, 814, 822,
824 y 827 y los de contenedores 719–731 y 734–747. La selección y las
pruebas locales no añaden éxitos a la campaña.

#### Primeras ejecuciones en Fedora amd64

En la base de Fedora con el árbol de fuentes de `8d81d419`, 634 y 697
fallaron en la línea 688 de la prueba original antes del parche de
ajuste. Faltaba `status.allocatedResources`. Se esperaban 80m y 95Mi
en 634 y 2m en 697. SHA-256 del informe de referencia
`649eaf983e46a65d4e8efc0a6096ccdee656f0edab29eeb6ccc5ba5c32ab798c`.

En máquinas KVM desechables pasaron los 69 casos y los 33 controles
con los cambios hasta `db662cc0`, y los diez pilotos y los 33 controles
con los cambios hasta `e9c588f9`. Se verificaron la selección JUnit
original, `--check-live`, las salidas y la limpieza. Se descartaron dos
intentos por una colisión de puertos UDP y se repitieron en máquinas
nuevas. Se retiraron los 17 entornos, sin indicios de OOM. El único
cambio en las fuentes frente a esas revisiones era una versión anterior
de `src/kube/agent/dra/mod.rs`. Estos informes se conservan por separado
sin atribuirlos a las revisiones exactas. SHA-256 del resumen
`396e3dd1da2d1e81587c6f7028dbe90d4becdba94c683be91b1d1c7196b1c96b`.

| Casos | SHA-256 del informe inicial | SHA-256 de la repetición |
| --- | --- | --- |
| 580, 581, 630, 631, 632 | `ab13fdf6d7034274fd74dc75aac7758f2687a6e904b94d87f3a1e48d711e9e89` | `08fdeadbdec52a67b213cb44d7df14ed8143d0adbbf5945279f5f911e10afea4` |
| 642, 694, 696, 697 | `7674087d6dc08d09a7475f11428785e7b86235b9dd10627c7390c4ecd593c43f` | `fdb694d7fa83116c0d2e36a72c99face9f0d847ab40ee755bc63ad58775500ea` |
| 698 | `070a543b09367558b7d43607525f1337b062d15b11234902e006b52b1066ea07` | `d1676414be9c2cfa4bc0c542493e96529e61996d58b060ba54c3686dc8b190a8` |
| 582, 590, 594, 602, 610, 614, 622, 633, 644, 648, 659, 670, 674, 685, 689 | `861ce2091ba173a933cb840a9a0770ec264dd04727a787d753ef91c48f30bcbc` | — |
| 583, 591, 595, 603, 611, 615, 623, 634, 645, 656, 660, 671, 675, 686, 690 | `6315c36e43fee17690139496aecb5590cba33d7c068c8a31569b54ca7b22cfc6` | — |
| 584, 592, 600, 604, 612, 620, 624, 635, 646, 657, 661, 672, 676, 687, 695 | `f2bec672775b70cc3229644fb16adc0efd3001beb30fcbada8a0d703697015a2` | — |
| 585, 593, 601, 605, 613, 621, 625, 643, 647, 658, 662, 673, 684, 688 | `e003e8db82221fdc63ab7d344d45e2641383dc27c5ba89700351bdf3f19f6f08` | — |
| 702, 809, 814, 822, 824, 827 | `749dcb183da97dfb3fe15ce42a436147e1bbee4925fb43a1d335db7d17f63923` | `2955fd13bed96fa7474abe580175809ec8a07c3ad87858047c0a51cf8430ebb4` |
| 719–731, 734–747 | `3cedec83c23c3c59c94f7b5bb9738820121475a7fc8ab67e59285ca382abe75a` | `35ef3253df761966e6d4e449f8122076a76b73e67200d48735711790d59d4eb5` |

#### Verificación del ajuste del Pod en `7b2abb3b`

**69 éxitos nuevos y 33 controles correctos, sin fallos, omisiones ni
reintentos.** La batería original de Kubernetes v1.37.3 se ejecutó con
semilla 137003 y un proceso por entorno. Los siete informes de ajuste
cubren el inventario exacto una sola vez (B20, B21 y B22 aportan 17, 31
y 21). Los dos últimos repiten éxitos anteriores. Se conservan los
fallos originales y las muestras de la CI en el catálogo y el historial.

El anfitrión Fedora amd64 compiló un archivo temporal. Las fuentes del
producto y los archivos de compilación coincidieron con `7b2abb3b` antes
y después de compilar en modo release. Otros archivos de la campaña en
ese archivo procedían de una revisión anterior. En nueve clústeres KVM
aislados con nueve máquinas de pruebas, los 27 nodos Ready usaban Ubuntu
24.04.5 amd64, crun 1.14.1, WireGuard, controladores de CPU y memoria de
cgroup v2 delegados con escritura y sin intercambio. Cada nodo tenía
1 vCPU, 512 MiB de RAM y discos de sistema y datos de 8 GiB cada uno.
Se podían asignar 1000m y 446906368–446910464 bytes de memoria. Las 81
comprobaciones de nodos verificaron los binarios en ejecución y la
estabilidad de los PID del servidor. Pasaron la selección JUnit exacta,
los controles en vivo, los códigos de salida, el vaciado y la limpieza.
Se liberaron los 99 puertos. No quedaron máquinas, discos superpuestos,
túneles ni kubeconfigs de prueba. No hubo indicios de OOM.

| Caso y UID del Pod | Cgroups observados del padre y los hijos |
| --- | --- |
| 580 · `4332e0ca-dc2d-475f-9d46-d9cfd72af699` | Las cuotas del padre, la aplicación y el contenedor de inicio reiniciable pasaron de 8000 a 8500 y a 8000 con período 100000 y peso 4. Cada hijo se reinició una vez por cambio. |
| 630 · `5a33a8b7-2de1-4427-9019-232b29f167cb` | Mismas cuotas y peso sin reinicios. |
| 642 · `acb309c2-1986-4674-a599-f6ff89f29e1e` | La cuota del padre cambió de 9000 a 9500 y a 9000 y la memoria de 105 a 110 y a 105 MiB. El hijo conservó la cuota 3000 y 45 MiB sin reiniciarse. |
| 698 · `61746375-f719-41bc-971a-e0e611b7d10d` | Ambos límites de memoria bajaron de 35 a 30 MiB. La asignación de 10 KiB de la generación 3 era inferior a los 1998848 bytes en uso. Ambos límites siguieron en 30 MiB hasta recuperar 35 MiB en la generación 4. |

En 698 el nodo informó de `PodResizeInProgress=True` con motivo `Error`
y emitió `ResizeError`. Al recuperarse emitió `ResizeCompleted`. El
contenedor conservó el ID `crun://eca8c2df848c2b5ff0658d6485be5126`
sin reinicios. Estas ejecuciones cubren crun integrado. Los CRI externos
y las microVM con presupuesto fijo quedan fuera de la ruta verificada.

| Artefacto verificado | Huella |
| --- | --- |
| Árbol Git de `src` | `d5c2ea409e0a6a1288bc32e1f4775cb737761c0c` |
| Archivos de compilación SHA-256 | `140cb327281d088523c84e08edbd1531fa18e1298fa48dd53691b91ba8d473fc` |
| Servidor SHA-256 | `1a4a95fca2c38c48b0fb906d15db88e5fd57b9f50da8623233586b2a3278a77b` |
| Shim SHA-256 | `e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4` |
| Fedora `/var/tmp/lk-plrfinal.4TbBoW6g/FINAL.sha256` SHA-256 | `d54912431f210c975a38ec00ae32b8d47af373617deabe4a67a7573583940b0f` |

| Casos | SHA-256 del informe original |
| --- | --- |
| 580, 581, 630, 631, 632 | `84cedf2e2377b3f31234cb2da4b6fadd965bd4214dac42d19b2145f1d184df32` |
| 582, 590, 594, 602, 610, 614, 622, 633, 644, 648, 659, 670, 674, 685, 689 | `cdb33c2a6d1bebbf50d34fd4d7d135287ea820cb1c0f8d1702c13080ced37ca2` |
| 583, 591, 595, 603, 611, 615, 623, 634, 645, 656, 660, 671, 675, 686, 690 | `cd14d4e14b90d982843957b8c875df5f3f2d8e89176a68a36e92f3f01d864c3f` |
| 584, 592, 600, 604, 612, 620, 624, 635, 646, 657, 661, 672, 676, 687, 695 | `8d2fc6dd9f0088b2dcc5e8c9e2bab5f19a0ee56e5b8e92203d0f1a54df800e34` |
| 585, 593, 601, 605, 613, 621, 625, 643, 647, 658, 662, 673, 684, 688 | `06bc38a7433eb288e7f910912e106d9ad988a756d8c88d191dbb42af421c0e58` |
| 642, 694, 696, 697 | `cc0e491471c3f6be5756b3af66c96836822b71a0f447385235b1f221c7f6d273` |
| 698 | `53b51bf45b92175e9faf2428369d758061ed8807292c391b490a1ad6b8a688e4` |
| 702, 809, 814, 822, 824, 827 | `96cd97e00159010cd3149f305c929503e5ca313aedac599d994e72ef2effafcf` |
| 719–731, 734–747 | `55e5a3ffa46ed6ef8bb5bb5139547e3c31f254d11654a95c2adce31c20693421` |

### Verificación con SELinux en modo obligatorio · 2026-12-30

Las [pruebas por caso](../../../compat/nonconformance-selinux-v1.37.3.csv) registran revisión, fase, procesos y SHA-256 del JUnit real. Los casos del mismo informe comparten su huella. Se reabrieron 88 ID distintos, 61 de SELinux y reinicios, 26 de componentes y uno de CSI. El 1137 se mantuvo como control. La batería original de Kubernetes v1.37.3 para Linux arm64 coincidió con los 2744 nombres y ubicaciones de código. La selección previa conjunta incluyó 63 casos paralelos y 26 en serie. Para cada lote usa `--ids` y `--focus` del catálogo fijado y después `--check-live` con los mismos ID. Semilla 137003, sistema del nodo `custom`, un nodo elegible y compilaciones de diagnóstico. El SHA-256 del archivo oficial fue `cf465aeedf7385879e94e57f512d08502ec4f51d6b41fe8e60502382517eb8da`.

| Grupo | Éxitos nuevos | Pruebas y trabajo pendiente |
| --- | ---: | --- |
| A | 0/3 | 924–926 terminaron correctamente en `712527b3`. La [última comprobación de denegación](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/security_context.go#L310-L320) depende de que el contenedor pueda leer el estado de selinuxfs. No pudo hacerlo. Los controles independientes ordinario, hostIPC y hostPID leyeron el archivo con c0,c1 y recibieron una denegación con c2,c3. Los tres siguen abiertos. |
| B | 14/14 | 1135–1136 y 1138–1149. El registro inicial de 1135 agotó el tiempo antes de preparar el socket. La repetición limpia incluyó 1137, acreditado solo en `23086f62`. El caso 1142 detectó un desmontaje innecesario y luego verificó la conservación del montaje entre publicaciones distintas en `b158ee4c`. |
| C | 15/26 | 1159–1167 y 1170–1175 verificaron contadores del nodo y eventos. 1150–1158 y 1168–1169 terminaron correctamente pero [omiten las métricas del controlador](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_selinux_mount.go#L1054-L1058) si no encuentran kube-controller-manager. Esos 11 siguen abiertos. Un primer consumidor con privilegios ocultó inicialmente el conflicto de 1150. La repetición en `b158ee4c` verificó FailedMount, el contador del nodo y los eventos recíprocos. Las consultas directas comprobaron ambas propiedades de conflicto y su retirada en el servidor integrado. |
| D | 1/1 | 1306 con containerd. El rechazo del dominio privilegiado bloqueó el piloto. Las repeticiones limpias en `0f831e12` usaron CSI hostpath real, consulta CRI y recuperación de subPath. El ID único de montaje cambió de 2147494774 al subyacente 2147484081 y después a 2147495135. |
| E | 28/44 | CSI hostpath 1331–1334, ext4 sobre dispositivo de bucle 2089–2092, montaje enlazado 2126–2129, enlace simbólico a montaje 2163–2166, enlace simbólico 2200–2203, directorio 2237–2240 y tmpfs 2313–2316. Las primeras pruebas locales 2237 y 2240 no encontraron el montaje del agente. La repetición completa usó montajes fijados por Pod en `563ff93f`. Cada cuarteto cubre eliminación normal y forzada, reinicio del agente, conservación de datos y niveles iguales o distintos. |
| Requisitos de E | — | Sin ejecutar. 1997–2000 requieren destino e iniciador iSCSI y gestión nativa de sesiones y montajes. 2050–2053 requieren control exclusivo, formateo y montaje seguro del dispositivo local. 2360–2363 requieren NFSv3 y 2423–2426 NFSv4.0 con exportación, vinculación del PV y montaje nativo. No formatees dispositivos arbitrarios ni los sustituyas por un directorio. |

**Entorno.** No se pudo acceder por SSH al host amd64 compartido. Los invitados locales desechables QEMU/HVF usaron Fedora Cloud Base Generic 45-1.4 aarch64, kernel 7.2.11-300.fc45, política dirigida 45.23-1, container-selinux 2.251.0-1 y policycoreutils 3.11-2. Modo obligatorio permanente, dos CPU virtuales, 1,5–2 GiB de RAM, discos de sistema y datos de 8 GiB cada uno, Btrfs para el sistema, ext4 para el agente y tmpfs. Cada invitado tuvo API, identidad, disco y puerto SSH local privados. Se conservó la política del host. Consulta los [requisitos del runtime](../runtime-integrations.md#selinux-en-nodos-linux).

* E-SEL usó crun 1.29.1 y red integrada. Activa el [adaptador CSI](../../../compat/fixtures/spec13a-csi-hook-mount.yaml) solo en el clúster desechable. Usa `SPEC13A_SELINUX_TMPFS=1` en el auxiliar privilegiado. Prepara solo sockets nuevos y el registro exclusivo de los contenedores auxiliares. Verifica opciones de preparación y publicación, mountinfo, contextos de archivos y procesos y E/S del Pod. SELinuxMount está activo por defecto. Usa `--selinux-mount-rwop-only` solo para 1138, 1140, 1168, 1169, 1174 y 1175. SELinuxChangePolicy y SELinuxMountReadWriteOncePod permanecen activos obligatoriamente.
* E-CSI-CRI, E-CSI-restart y E-local-restart usaron containerd 2.4.3 con SELinux activo, runc 1.6.1, crictl 1.37.0 y CNI del runtime. API y agente fueron servicios separados del mismo invitado. Para los reinicios usa el proveedor local, SSH privado y un alias kubelet.service del agente real. Prepara con container_file_t solo el PV exclusivo vacío o la raíz ext4 recién creada y su lost+found vacío. El agente seleccionó los niveles. Comprueba los procesos, las categorías conservadas y cambiadas (c0,c1 a c98,c99), el latido y los datos. Los procesos privilegiados pueden usar spc_t:s0.
* En `c1bccc4f` ambos runtimes conservaron niveles automáticos distintos por Pod tras el reinicio y coincidieron las etiquetas de inicialización y aplicación. Ubuntu 24.04 con crun 1.14.1 conservó emptyDir y AppArmor en modo obligatorio y rechazó opciones explícitas de SELinux. Estos controles y las consultas nativas no suman éxitos de la batería original.
* Al terminar se exigió la ausencia de Pods, reclamaciones, PV, adjuntos, montajes de prueba, sockets de registro, directorios de Pod y entradas del diario CSI. Retira la política de admisión del adaptador y su vinculación antes de destruir los invitados. La primera ejecución cubrió arm64. No hubo comparación con un clúster estándar.

### SELinux en modo obligatorio en Fedora amd64

La repetición con la compilación de lanzamiento usó tres invitados KVM
desechables en el host Fedora vinculado. Un archivo privado de compilación
basado en el trabajo anterior de redimensionamiento de Pods recibió los
cambios de SELinux mediante T3. El SHA-256 del listado del árbol Git para
las 356 entradas de `src`, `Cargo.toml`, `Cargo.lock`, `build.rs`,
`dev/cargo` y `bench/csi-expansion-proxy` coincidió con `c7f0c665` en
`c302f8a139387a40e2d9b4745f5038a920b001d233e78935aae45b64ce768830`.
La selección previa original de v1.37.3 incluyó 13 casos paralelos y tres
en serie. Esta repetición no añade ID a los 58 acreditados arriba.

* **924–926.** Los tres informes superaron la verificación de selección
  real. La carga no pudo leer el indicador del modo obligatorio. En pruebas
  independientes con Pods ordinarios, hostIPC y hostPID se pudo leer
  `hello` con categorías coincidentes y se obtuvo `Permission denied` con
  categorías distintas. Los tres casos siguen abiertos.
* **1306.** El piloto creó los directorios de los complementos antes de que
  el agente pudiera reclamarlos. Tras corregir el entorno, se observaron
  el montaje enlazado original, el directorio subyacente y un nuevo montaje
  del mismo inodo de origen. La repetición limpia terminó con éxito.
* **1331–1334.** Pasaron los cuatro casos CSI hostpath con cuatro cambios
  de PID del agente, huellas de archivo idénticas entre reemplazos y
  niveles MCS tanto conservados como cambiados. La API y el diario CSI
  quedaron vacíos. Tras la batería quedaron sockets inactivos del
  controlador y directorios de montaje vacíos.
* **1135–1137, 1142 y 1149.** La primera ejecución del simulador se
  interrumpió porque el nuevo ext4 dejó sin etiqueta los enlaces
  simbólicos de las proyecciones y el servicio no pudo entrar en el
  dominio privilegiado del auxiliar. Se restauraron las etiquetas
  predeterminadas de los directorios padre del almacenamiento del invitado
  y se lanzó el auxiliar desde una sesión autorizada. La repetición verificó
  el contexto junto con `noexec` y `noatime`, ambos controles sin contexto,
  una preparación para dos publicaciones con la misma etiqueta y una
  preparación nueva para c98,c99. El caso 1137 se acredita una sola vez.
* **1150, 1153 y 1163.** Los dos primeros siguieron omitiendo la consulta
  al controlador. Las muestras independientes registraron conflictos de
  etiqueta y política de cambio en ambos sentidos, eventos recíprocos,
  FailedMount, contadores de discrepancias del nodo y la retirada del
  indicador. En 1163 no aumentaron las discrepancias.

Tras los reintentos, los 16 casos seleccionados superaron `--check-live`.
Once ejecutaron las comprobaciones previstas, incluido 1137. Los otros
cinco siguen abiertos. Se conservaron las pruebas originales y la política
del host. Se retiraron los sockets inactivos tras comprobar que no había
procesos escuchando, los directorios vacíos y el adaptador de admisión.
Se verificó que no quedaran recursos de API, montajes, sockets de registro,
directorios de Pod ni entradas del diario CSI. Se destruyeron los tres
invitados, las credenciales y los archivos temporales de compilación y se
verificó la liberación de los puertos.

**Reproducción.** Cada invitado Fedora Cloud 45-1.4 usó kernel
7.2.11-300.fc45.x86_64 con política dirigida 45.23-1 en modo obligatorio,
container-selinux 2.251.0-1, policycoreutils 3.11-2, una CPU virtual y
discos separados de 8 GiB para el sistema Btrfs y los datos ext4.
Dos invitados crun 1.29.1 usaron 512 MiB y red integrada. El invitado
containerd 2.4.3 de 2 GiB usó CRI con SELinux activo, runc 1.6.1,
crictl 1.37.0 y CNI de puente. El servicio API separado conservó el PID
2041 durante los reinicios del agente. En 1306 los ID de montaje cambiaron
de 2147486397 a 2147484068 y después a 2147486763 al recuperar el inodo 5801.

La compilación de lanzamiento musl con dependencias fijadas usó rustc
1.100.1 y el perfil PGO de amd64. La política de admisión del simulador
y ambos selectores coincidieron con la revisión indicada. El ejecutor y
la documentación de referencia incorporada procedían del archivo anterior.
Los lotes usaron un proceso, semilla 137003 y sistema del nodo `custom`.
En Fedora, `/var/tmp/lk-selinux.jYJDWyEM/evidence/reports.json` enumera
las huellas de JUnit y ambos pilotos interrumpidos.

| Artefacto | SHA-256 |
| --- | --- |
| litek8s | `eb1e05000c07c66ff3c24656ca9d82d395c91448a88fd6989e3ab35f1f9828d6` |
| litek8s-shim | `e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4` |
| Kubernetes v1.37.3 linux-amd64 | `57a065c5e43fb40a7cc8976290dee761b5563921f5b6641fe774814d28ba9b33` |
| evidence/reports.json | `4699681e4148a5da054cd91a2a919546a1eefcde4ec04b9315949a0d7756f9aa` |
| SHA256SUMS | `072d7c4975461ac334e383229e5bcba30f4acbda889492e5abc9cbb274be24af` |

### Almacenamiento dedicado en un nodo con SELinux obligatorio

Otro invitado Fedora Cloud 45-1.4 aarch64 verificó 16 casos más. Ejecutó
el kernel 7.2.11-300.fc45, política dirigida 45.23-1, container-selinux
2.251.0-1 y policycoreutils 3.11-2 siempre en modo obligatorio. Tenía dos
CPU, 2 GiB de RAM, sistema Btrfs, datos del agente en ext4, containerd
2.4.3 con SELinux, runc 1.6.1, crictl 1.29.0 y CNI de puente. Se fijó el
puerto de transmisión en 127.0.0.1:10010. El primer piloto de dispositivo
local falló con el puerto aleatorio de la distribución. Consulta el
[procedimiento de registro](../runtime-integrations.md#registro-de-sistemas-de-archivos-dedicados).

| Casos | Revisión | Evidencia del invitado desechable |
| --- | --- | --- |
| 2050–2053 | `7f6be4f1` | El entorno verificó el nuevo archivo de respaldo de 20 MiB, su tamaño, contenido de ceros y ausencia de firmas y montajes antes de formatear solo ese dispositivo como ext4. El agente comprobó el UID del PV, la ruta directa y el UUID. Cuatro dispositivos nuevos reutilizaron el mismo número de bucle. |
| 2360–2363, 2423–2426 | `e9ac38e9` | El aprovisionador original v4.0.8 creó ocho exportaciones RWOP dedicadas. Se verificaron la versión del montaje TCP (3 o 4.0), la política de archivos predeterminada `nfs_t:s0`, los niveles de los procesos, la lectura y la recuperación externa. Fedora ya permitía el acceso. No se cambiaron etiquetas NFS ni valores booleanos. Se instaló nfs-utils 2.9.2-1.rc1. |
| 1997–2000 | `1d60f679` | El destino original 2.7 con privilegios creó un LUN desechable por prueba con respaldo en archivo. El administrador del invitado usó iscsi-initiator-utils 6.2.1.12-1 para iniciar sesión por la interfaz de bucle local, registrar el sistema ext2 existente para el controlador ext4, verificar el desmontaje, cerrar la sesión y borrar su registro. La imagen reutilizó un UUID. El agente exigió además el IQN, portal y LUN activos. |

Cada grupo ejecutó las pruebas originales v1.37.3 con semilla 137003,
un nodo, proveedor local y SSH al agente reiniciable por separado con
alias `kubelet.service`. Se probaron ambos modos de eliminación y ambas
transiciones MCS. El reemplazo leyó los 64 bytes originales. El primer
proceso usó `s0:c0,c1` y el siguiente ese nivel o `s0:c98,c99`. Los
contextos de montaje de los dispositivos coincidieron con los consumidores.
NFS conservó su etiqueta. Se comprobaron las paradas del agente, los montajes,
las etiquetas efectivas y la ausencia final de Pods, PVC, PV, adjuntos,
entornos aislados y montajes. Los pilotos con compilaciones mixtas no
recibieron crédito. El [registro de casos](../../../compat/nonconformance-selinux-v1.37.3.csv)
recoge los hashes JUnit verificados. Son compilaciones de desarrollo.

En esa etapa, los tres casos condicionales de emptyDir requerían que el
lector original viera `/sys/fs/selinux/enforce`. La política del invitado permite
que `container_t` busque en directorios de tipo `security_t`, pero no que
lea archivos de ese tipo, como este archivo del kernel. Exponer selinuxfs
no bastaría para activar la comprobación. La evidencia independiente de
denegación se mantiene aparte.

### Métricas autenticadas del controlador SELinux

**85 de 88 verificados.** En seis invitados desechables Fedora 45 amd64 en
modo obligatorio, los casos 1150–1158 y 1168–1169 pasaron las pruebas
originales en serie y `--check-live`. Cada invitado tenía un nodo con crun
1.29.1. El binario de publicación coincidió con la compilación anterior de
`c7f0c665`. Los dos últimos casos usaron `--selinux-mount-rwop-only`.

El recolector original localiza un Pod de controlador por nombre y comprueba
sus registros. Para E-SEL-metrics combina los montajes CSI reales con el
[túnel de descubrimiento](../../../compat/fixtures/spec13a-controller-metrics.yaml).
Compila [el programa Go](../../../bench/csi-expansion-proxy/cmd/metrics-tunnel/main.go)
de forma estática, inclúyelo en una imagen privada basada en scratch e
indica la dirección privada de la API del invitado. El Pod reenvía el puerto
local 10257 a la API integrada en 6443. El cliente original se autentica por
TLS de extremo a extremo. El túnel no genera métricas ni cambia el estado
HTTP. Limita su uso al entorno desechable y elimínalo al terminar.

Los once casos registraron un reenvío correcto del cliente original,
`GET /metrics` autenticado (HTTP 200), tráfico en ambos sentidos, las dos
direcciones de las etiquetas de la métrica, eventos recíprocos y el contador
esperado del nodo. Se ejecutaron todas las comprobaciones del controlador.
La repetición de 1154 captó la métrica transitoria que el primer observador
no vio. Solo se acredita la repetición. Los
[controles separados](../../../compat/nonconformance-selinux-controls-v1.37.3.csv)
conservan las observaciones directas anteriores, el primer 1154 y las
cuatro repeticiones correctas de dispositivos locales en `1d60f679`.
El caso 1137 conserva su crédito original.

El informe de Fedora está en `/var/tmp/lk-kcm.UuXl1vsB/report.md`. Se
verificaron las 416 sumas. El SHA-256 de `evidence/index.json` es
`fa5d34b6ea97432f23153a8565770adee1343ef22e6fb848af3c19c35ccabefc`.
Las denegaciones transitorias al preparar los sockets se resolvieron con
la política existente. Se destruyeron los seis invitados y el invitado
local de almacenamiento. La batería predeterminada de Rust superó 2050
pruebas con cinco omisiones preexistentes. Pasaron las 99 pruebas de
compatibilidad y las pruebas de Go con detección de carreras del túnel
y del programa de montaje simulado.

### Denegaciones en emptyDir con SELinux activo · 2026-12-30

**88 de 88 verificados en varias revisiones.** Las pruebas originales de
v1.37.3 para 924 (normal), 925 (hostIPC) y 926 (hostPID) ejecutaron la
[comprobación condicional de denegación](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/node/security_context.go#L315-L320).
Los resultados anteriores de crun se conservan como controles condicionales.
El caso 1137 mantiene su crédito original. Solo el informe final de los
tres casos aporta éxitos nuevos.

Con un montaje de solo lectura del indicador del núcleo, el proceso
confinado recibió `Permission denied`. En E-SEL-status, la máquina invitada
expone solo el bit de estado actual mediante una
[vista FUSE de solo lectura](../../../compat/fixtures/spec13a-selinux-status.c).
El auxiliar descarta los grupos suplementarios, cambia a un UID y un GID
sin privilegios, queda sin capacidades efectivas y activa `no_new_privs`
antes de abrir el inodo real de selinuxfs. Mide la longitud para los
lectores que consultan el tamaño y vuelve a leer el núcleo en cada
solicitud. No guarda valores en caché ni los sustituye ante errores.
Solo la vista usa `container_file_t:s0`. El archivo del núcleo conservó
`security_t:s0`. Limitar esta visibilidad a una máquina desechable dedicada.

* Fedora Cloud 45 arm64, núcleo `7.2.11-300.fc45.aarch64`, política
  targeted 45.23-1, container-selinux 2.251.0-1, containerd 2.4.3,
  runc 1.6.1 y FUSE 3.18.3. Dos CPU, 2 GiB, Btrfs para los volúmenes
  de kubelet y ext4 para los datos de litek8s. Ejecución diagnóstica en
  `1d60f679` con puente CNI, `runtime/none`, semilla 137003 y un trabajador.
* Instalar `fuse3`, `fuse3-devel`, `gcc`, `pkgconf-pkg-config` y `audit`
  en la máquina invitada. Compilar con
  `gcc -O2 -Wall -Wextra -Werror spec13a-selinux-status.c -o enforcing $(pkg-config --cflags --libs fuse3)`.
  Ejecutar como servicio de systemd con usuario root antes de crear los
  Pods. Comprobar el montaje y comparar los bytes con el archivo del
  núcleo. Para containerd con SELinux activo, usar `ctr oci spec` como
  `base_runtime_spec` con un montaje adicional de `/run/enforce-view` en
  `/sys/fs/selinux` con `bind,ro,nosuid,nodev,noexec`. La vista solo contiene
  `enforce` y rechaza las aperturas de escritura con `EROFS`. No se cambió
  la configuración de producción.
* Capturar `openat` con `auditctl -a always,exit -F arch=b64 -S openat -F subj_type=container_t`.
  Comprobar que la auditoría de tareas esté activa antes de iniciar
  containerd. En tracefs registrar
  `r:lk_selinux/permission selinux_inode_permission result=$retval:s32`
  en `kprobe_events` y activarlo en una instancia nueva con el filtro
  `result == -13`. Recoger solo el intervalo de la prueba. Además de
  `--check-live` para `924,925,926`, ejecutar el
  [verificador](../../../compat/fixtures/spec13a-selinux-verify.py)
  con el registro de auditoría sin procesar, el diario del auxiliar
  (`-o cat`) y la traza de la instancia, en ese orden. Rechazar pérdidas
  de eventos o secuencias incompletas.

Dos ejecuciones de tres casos pasaron ambas comprobaciones. En cada
secuencia el escritor y un segundo Pod leyeron el mismo inodo con
`container_file_t:s0:c0,c1`. Con `container_t:s0:c2,c3` el tercer Pod
leyó el byte `0x31` y recibió `EACCES` al abrir `/mounted_volume/TEST`.
La función de SELinux devolvió `-13` para ese mismo PID. La tabla recoge
las pruebas finales en orden de ejecución.

| Inodo | Auditoría de creación y lecturas | Auditoría del indicador / PID | Auditoría de denegación / PID |
| ---: | --- | --- | --- |
| 73 | 5130, 5187, 5228 | 5303 / 9883 | 5332 / 9903 |
| 42 | 5413, 5470, 5511 | 5586 / 10683 | 5615 / 10702 |
| 165 | 5684, 5741, 5782 | 5915 / 11300 | 5944 / 11319 |

El SHA-256 del JUnit final fue
`e2fa066bf28e584a0dd566eb8789d75dd9e73a5e13d3e1cc5b04ba72db51a7d4`.
SELinux permaneció en modo estricto. Las sumas de la política y los
booleanos coincidieron antes y después. No se perdieron eventos de traza
ni de auditoría. Se eliminaron los Pods, los contenedores y entornos CRI,
los directorios de volúmenes, los PVC, los PV y los VolumeAttachment.
Se retiraron la sonda y la vista y se destruyó la máquina invitada.
El archivo local `selinux-924-926.zip` contiene la salida original,
extractos de auditoría, lecturas del estado, la traza, el código del
entorno y las sumas de comprobación. SHA-256
`09056650d2a9848c7ed251ea36a823ab5a0daff864478eca860ce4300a89928c`.

### Verificación del cliente NFS nativo

El [inventario NFS](../../../compat/nonconformance-nfs-v1.37.3.csv) reabre
los 104 identificadores originales, entre ellos 49 P0. Ninguno de los
tres fallos anteriores era P0. Fallaron 1533 (P1) y 1073–1074 (P2).
Los otros 101 carecían de un entorno compatible. Se conservan la muestra
de CI, los controles de enlace y los motivos de exclusión. Cuando un caso
pasa, su motivo y fuente originales pasan a la tabla de repeticiones.
El [registro de intentos](../../../compat/nonconformance-nfs-attempts-v1.37.3.csv)
incluye los resultados, los hashes del binario y de JUnit y ambos códigos
de salida.

El [plan de repetición de NFS](../../specs/13a-nfs-plan-v1.37.3.csv)
enumera los 102 ID verificados en los pasos E98–E120. Busca el
[entorno](../../specs/13a-nfs-fixtures-v1.37.3.csv) de cada paso por
`config`. La base B es el [entorno de recursos reducidos](../contributing.md#nodos-pequeños).
Estos extractos solo cubren NFS. La opción `--plan` de la herramienta
de revisión requiere el plan completo de 2.744 casos.

| Fecha y revisiones | Salida de revisión | Éxitos acumulados | Casos pendientes en ese momento |
| --- | --- | ---: | --- |
| 2026-12-30 · `f34ad272`, `97a4afd5`, `45109dc1`, `dc769176`, `f88cfe44` | H01, H03 → E98–E118 | 100 | 1073, 1074, 2343, 2406 |
| 2026-12-30 · `4f7946ef` / `e07c63a3` | H01 → E119–E120 | 102 | 1073, 1074 |

**Linux arm64, 2026-12-30.** 34 éxitos distintos (9 P0), tres fallos y
67 sin ejecutar. Ningún caso seleccionado se omitió. Hubo 45 ejecuciones
en 18 sesiones. Los seis intentos fallidos incluyen los primeros de
1533 y 2576 y ambos de 2359. Cinco repeticiones correctas no suman casos.

| Entorno | Nuevos éxitos en `97a4afd5` | Comprobación y almacenamiento |
| --- | --- | --- |
| E98 | 1533 | El aprovisionador externo original creó un PV Filesystem de 1500Mi, se enlazó y liberó, y el aprovisionador lo eliminó. Sin consumidor. |
| E99 | 2329, 2332, 2357, 2375, 2376, 2379, 2380, 2381, 2383, 2384 | NFS v3. Dos PV sobre una exportación, escritura y lectura por otro Pod con opciones de montaje, tamaños y sumas de verificación, PVC efímeras genéricas de enlace inmediato y diferido. |
| E100 | 2392, 2395, 2420, 2438, 2439, 2442, 2443, 2444, 2446, 2447 | Las mismas comprobaciones con el controlador nfs y TCP vers=4.0. |
| E101 | 2574–2576, 2578–2584 | Servidor original en /exports, v3. Marcas de transición, escritura con grupo suplementario 777, enlace previo en ambos sentidos, referencias repetidas a una PVC y cantidades desiguales de PV y PVC. |
| E102 | 2564–2566 | Mismo servidor. El proveedor local detuvo el agente real tres veces por SSH privado. Se verificaron la lectura de 64 bytes, el borrado normal y forzado durante la parada y la desaparición de los montajes por UID. |

El binario v1.37.3 sin modificar se ejecutó con semilla 137003 y un proceso
Ginkgo mediante el controlador de la especificación 13, con una máquina
virtual nueva para cada ejecución. Cada red privada QEMU/HVF tenía tres
invitados Ubuntu arm64 con una vCPU, 512 MiB y dos discos independientes
de 8 GiB. E98–E100 usaron containerd 2.1.6 y E101–E102 crun 1.14.1.
Para el proveedor local, el controlador generó una clave SSH exclusiva
del invitado. Cada trabajador usó un alias de servicio del agente
independiente. Las pruebas no reiniciaron la API. Consulta el
[registro de exportaciones](../runtime-integrations.md#nfs-nativo-en-linux).
Observa la IP del servidor y el UID del PV, instala el permiso exacto en
los nodos aptos y contrasta la exportación, las opciones, la versión y el
UID del Pod con mountinfo. Comprueba la selección, JUnit, ambos códigos de
salida, la recuperación y los inventarios vacíos antes de destruir el entorno.

* En la compilación provisional con crun, Ganesha no pudo obtener el
  identificador de archivo para exportar el directorio en 2359. Con
  containerd en `f34ad272` el volumen se creó y enlazó, pero el inyector
  solicitó una etiqueta SELinux en un nodo sin SELinux. Se mantienen
  los requisitos de llamadas al sistema y etiquetas. El primer entorno
  conservó una StorageClass hasta su destrucción.
* En `f34ad272`, 1533 detectó un modo de PV nulo. La limpieza dejó un
  PV liberado para su retirada manual. La repetición confirmó el borrado
  por el aprovisionador. El primer escritor de 2576 montó v3 pero faltaba
  el grupo 777. Pasó con el grupo del PV. Se repitieron los controles
  2328, 2391 y 2577. 2576 y 2395 volvieron a pasar en `45109dc1`.
* Los clientes en línea de 1073 y 1074 montaron la exportación real.
  Tras detener nfsd, ambos fallaron en kubelet.go:424 porque el borrado
  tuvo éxito. Se exige un error y que el montaje persista hasta la
  recuperación. El agente desmonta su destino tras retirar el contenedor.
  Desaparecieron ambos montajes. Las comprobaciones siguientes también
  requieren NodeExternalIP y rutas específicas de kubelet. Siguen abiertos.

**Solo controles locales.** Un invitado exportó /srv/nfsytj con
root_squash únicamente a dos direcciones. Se verificaron escritura y
lectura entre nodos con ambas versiones, sustitución del Pod, denegación
de escritura, identidad tras reiniciar el agente, protección de PVC,
Retain, cancelación y recuperación durante la caída con otro Pod en marcha.
En `710b4ee3` la prueba privada fijó archivos y directorios, rechazó
subPaths que salían de la exportación y retiró montajes obsoletos tras
el borrado. Con `caab29b6` containerd leyó ambas versiones entre nodos por
subPath. Con `45109dc1` crun mantuvo nosuid, nodev y noexec tanto en el
subPath v4.0 escribible como en la raíz de solo lectura. CRI no garantiza
esas restricciones explícitas. Se eliminaron discos, redes, claves SSH y
kubeconfigs de los invitados del Mac.

| Linux arm64 | SHA-256 |
| --- | --- |
| v1.37.3 archivo de pruebas | `cf465aeedf7385879e94e57f512d08502ec4f51d6b41fe8e60502382517eb8da` |
| kubectl | `da160b41491cc5c5e575d78bb665810fb900f70fad666d834094b24ec56d304f` |
| Ubuntu E98–E101 | `50e24e1fb79e89116e939d90aa7738f7af48c442fa1bc2510131e0b39c50348e` |
| Ubuntu E102, 1073–1074 | `ea34206e23c020547e9545654f3ac9369bfd6e02b5d29e0686b143a14cbe73a7` |
| nfs-provisioner (containerd) | `c825f3d5e28bde099bd7a3daace28772d412c9157ad47fa752a9ad0baafc118d` |
| nfs-provisioner (crun) | `ebc36365e98a5836752b49660918eb130f59e91e1809905870da5718b63bd718` |
| volume/nfs (crun) | `82e749540d1ab6923c8f3f5f2d28412981f6aec36d0870b764043da199b65af2` |
| busybox (containerd) | `690925c6f3493b235eb590113f8c481564dcd4f1962cf7d5b321f185980721ef` |
| busybox (crun) | `ab06da67222b483428ae6f6c48ba213a76b09f988e9544a8c07cbb766e87fa03` |

**KVM de Fedora, Linux amd64, 2026-12-30.** Las primeras ocho ejecuciones
verificadas añadieron 14 casos distintos (10 P0) sin repetir éxitos de
arm64. El binario v1.37.3 sin modificar usó la semilla 137003 y un proceso
de Ginkgo. El ejecutor, la verificación exacta y la limpieza devolvieron
cero. No se omitieron casos seleccionados. La primera preparación de 2359
se detuvo antes de ejecutar la prueba. El siguiente intento falló durante
la escritura porque CRI eligió un puerto aleatorio. La limpieza exigía un
directorio incluso en un nodo sin usar. Se comprobó por separado que no
quedaban recursos ni montajes. Configurar el servicio de transmisión de
containerd en el puerto 10010 de la interfaz local. El primer JUnit de 2367
pasó pero se perdió el código de salida del ejecutor. Solo se contabiliza
la repetición con observaciones independientes.

| Entorno | v3 | v4.0 | Comportamiento verificado |
| --- | --- | --- | --- |
| E103 / E104 | 2359 | 2422 | El primer Pod escribió y comprobó index.html. Otro cliente verificó el contenido en el mismo PV. |
| E103 / E104 | 2367, 2368 | 2430, 2431 | Dos exportaciones distintas, lectura y nueva escritura tras recrear el Pod en otro nodo y en el mismo nodo. |
| E103 / E104 | 2369–2371 | 2432–2434 | Clientes simultáneos en uno o dos nodos. La pareja de solo lectura comprueba el arranque. Los controles estáticos verificaron por separado la denegación de escritura. |
| E105 / E106 | 2364 | 2427 | Proveedor local con SSH, nuevo PID del agente tras el reinicio, mismo PID de la API e identificador de montaje, lectura de 64 bytes generados con semilla. |

Usar tres invitados Fedora Cloud 45-1.4 con una CPU virtual, discos de
sistema y datos de 8 GiB cada uno, 2 GiB de RAM para instalar paquetes y
512 MiB con zram predeterminado para las pruebas. Usar SELinux en modo
obligatorio con container-selinux, containerd 2.4.3 con SELinux, runc
1.6.1 y CNI de puente. Ejecutar cada lote desde un invitado Ubuntu nuevo.
El aprovisionador oficial nfs-provisioner v4.0.8 utilizó Ganesha. Cada
grupo de cuatro casos registró 11 montajes en cinco exportaciones. Los
controles directos y estáticos pasaron con ambas compilaciones, un servidor
Ubuntu KVM dedicado y dos clientes crun. Solo se autorizó a ambos clientes
con escrituras síncronas y root_squash. Tras denegarse la escritura como
root se usaron UID y GID 1000. Se comprobaron la falta de autorización, la
caída del servicio, el arranque de otro Pod, el reinicio, el acceso del
cliente restante y Retain. Se eliminaron invitados, credenciales, túneles y
discos.

Se verificaron el archivo de la primera compilación y el parche inverso.
La segunda aplicó solo los cambios de código fuente de `97a4afd5`. Se
verificaron los cinco pares de objetos modificados y los 343 archivos
fuente intactos. El resto de la compilación procedía de `f34ad272`.
El primer lote no incluía cambios de subPath. El registro y el manifiesto
de Fedora abarcan los informes, el ejecutor, las observaciones, los
resúmenes de los procesos y la limpieza.

| Linux amd64 | SHA-256 |
| --- | --- |
| v1.37.3 | `57a065c5e43fb40a7cc8976290dee761b5563921f5b6641fe774814d28ba9b33` |
| e2e.test | `8cc673218a2768e651d477de460ecb10cf3eed5ac645d64de610f47076075671` |
| f34ad272 tar.gz | `369760927a795f7aa4e4d5de30289d4798c90e6db306584300de17bf9e60cce4` |
| f34ad272..97a4afd5 src | `95fa6d322622cbbc8280deb810416a338c98ef434532a05a93e7745639d8cd6b` |
| Ubuntu | `04e8f2461a16a44e78a370284471f29616cdd9baf1893df25807b71f985b6c94` |
| nfs-provisioner v4.0.8 | `c825f3d5e28bde099bd7a3daace28772d412c9157ad47fa752a9ad0baafc118d` |
| evidence/verified.csv | `7a0091360b1fa4ead720db30b135a54d42d01b8a19c3c629b759c69eebe7a2ef` |
| SHA256SUMS | `bbb91df8e74c65979988da8b5d10ba5fd9a7d890c3085c7a3b67b5bfb58b4cf6` |

**Controles de bloques y referencias obsoletas en arm64.** Otro clúster
Ubuntu utilizó la imagen E102 con crun y el agente de `45109dc1`.
En 2387 y 2450 se enlazaron PV y PVC estáticos en modo Block. Venció
la espera del evento y ambas pruebas comprobaron la fase Pending.
La única causa observada fue el rechazo de la etiqueta SELinux solicitada.
Ambas ejecuciones quedan sin verificar aunque JUnit, el ejecutor y el
comprobador indicaron éxito. Antes de contabilizarlas se debe comprobar
el evento FailedMount del dispositivo solicitado.

Tras reiniciar el conmutador de la red privada e instalar `f2d8cf43`,
otro cliente solicitó un dispositivo de bloques NFS y recibió FailedMount.
Un Pod con volúmenes de bloques y en línea sin usar arrancó sin publicar
ninguno. También se verificaron las restricciones del montaje v4.0, la
denegación de escritura, la liberación y la retención en el servidor.
La prueba Linux reprodujo ESTALE al sustituir un
directorio por un archivo. La corrección `3f76eebc` volvió a comprobar
la identidad del montaje y sustituyó el destino obsoleto en ambas versiones. Las funciones
compartidas pasaron 141 pruebas Linux y tres comprobaciones de montaje
con privilegios. Estos controles no suman éxitos.

Con un cliente activo en crun y `f2d8cf43`, la sustitución del directorio
en el servidor provocó un CreateContainerError temporal al reiniciar,
incluso con números de inodo iguales. Tras actualizar la referencia en
`dc769176`, tres sustituciones por protocolo permitieron leer los nuevos
datos al primer reinicio sin eventos de fallo de arranque. Las seis
pruebas usaron el mismo servidor privado y un nodo autorizado. El SHA-256
del agente final fue
`fc228df6c02d2d32d4a914392059ceb364faab8feb1b548741178a204e81c12f`.
Al finalizar no quedaban montajes ni recursos de las cargas de prueba.

**Segundo lote KVM de Fedora.** Otras ocho ejecuciones con el mismo
perfil de SELinux verificaron 20 casos nuevos (6 P0) en `45109dc1`.
Las ejecuciones individuales usaron un proceso de Ginkgo y las agrupadas
dos. Todas usaron el proveedor skeleton y la semilla 137003. Los tres
códigos de salida fueron cero. Ningún caso seleccionado se omitió.
Coincidieron las 680 sumas de verificación y el parche inverso. La
compilación PGO utilizada empleó 64 unidades de generación de código.
También se compiló la configuración predeterminada sin ejecutar estos
casos con ella.

| Entorno | v3 | v4.0 | Evidencia |
| --- | --- | --- | --- |
| E107 / E108 | 2387 | 2450 | Pares Block enlazados, solicitudes de dispositivo reales, FailedMount por acceso en modo de bloques, sin rechazo de SELinux ni publicación. |
| E109 / E110 | 2358 | 2421 | Ejecución del script suministrado en el volumen aprovisionado dinámicamente. |
| E111 / E112 | 2344–2351 | 2407–2414 | Múltiples subPaths, archivos, directorios existentes y nuevos y montajes de solo lectura. |

Los 18 casos positivos utilizaron 20 UID de Pods consumidores, 18
exportaciones y 28 montajes de subPath. Se retiraron permisos, montajes,
invitados, claves, túneles, conmutadores y discos. Entre arm64 y los
dos primeros lotes de Fedora pasaron 68 casos distintos, 25 de ellos P0.
Fallaron dos y quedaron 34 sin ejecutar. Las dos observaciones de Block
en Ubuntu se mantienen separadas de los éxitos en Fedora. El intento
sin código de salida del ejecutor figura como incompleto.

| Linux amd64 | SHA-256 |
| --- | --- |
| Fedora Cloud 45-1.4 | `50bdc5e70f6a24f540932d15411c1c6ae9fcfa40fb990d876d83c5cc823b2ad0` |
| 45109dc1 tar.gz | `c52249d29023f04a7a08b8716b04668447731df7fb6ef7aaed83c6f8b77ce728` |
| PGO ×64 | `db3fbceb1f997ec0cd583c2b4887133716de1f60c9b3a0195f549c186636de04` |
| PGO ×1 | `5253eb5cbed00cbf7f83266a556e62cd82c89afd88b3f3626ce0e2f1a5de34d0` |
| evidence/attempts.csv | `3f7f627c60ed127082ff435f43cb44ae31941f3dcb0fc1b5eafb431f8c5285cd` |
| SHA256SUMS | `b3f75a32489adce55d5f71ae92433271584d3cd362f551640a7a31f0cac44b6c` |

**Tercer lote KVM de Fedora.** En `dc769176` pasaron 30 de los 32 casos
seleccionados (22 P0). Fallaron dos y no se omitió ninguno en 20
ejecuciones. Se usó el mismo entorno Fedora con SELinux en modo
obligatorio y containerd 2.4.3. Cada ejecución tuvo un invitado Ubuntu
nuevo con dos vCPU y 3 GiB. El binario amd64 v1.37.3 sin modificar usó
la semilla 137003 y el proveedor skeleton, salvo las interrupciones del
nodo con el proveedor local y SSH. Se verificaron 683 entradas del código
y del ejecutor antes y después de las pruebas, el parche inverso, las
sumas de los procesos de nodo y API, JUnit, la selección exacta y la
limpieza. La compilación musl con PGO usó 64 unidades de generación de
código. Pasaron las 12 pruebas unitarias de NFS.

| Entorno | v3 | v4.0 | Comportamiento verificado |
| --- | --- | --- | --- |
| E111 / E112 | 2338–2342 | 2401–2405 | Desmontaje tras borrar el directorio. Los destinos no válidos produjeron CreateContainerConfigError para subPath antes de iniciar el contenedor. |
| E111 / E112 | 2352, 2353, 2356 | 2415, 2416, 2419 | Reinicio y estabilización de clientes de archivos y directorios. Un cliente de solo lectura no pudo escribir. |
| E113 / E114 | 2385, 2386, 2388, 2389 | 2448, 2449, 2451, 2452 | Clientes en línea y estáticos ejecutaron scripts y leyeron index.html con un segundo Pod sobre la misma exportación del servidor del kernel. |
| E115 / E116 | 2374, 2390 | 2437, 2453 | Solicitudes enlazadas, Pods en ejecución sin referencias al volumen y verificación independiente de la ausencia de publicaciones bajo los UID reales. |
| E117 / E118 | 2354 | 2417 | Parada real del agente, borrado forzoso y reinicio. Existían la raíz NFS y el subPath antes del borrado. No quedaron montajes globales ni del UID. |

El conmutador de v3 se detuvo al comprobar la estabilidad tras el
reinicio. Ambos clientes ya se habían reiniciado. Al restaurar el
conmutador privado en su puerto reservado se renovaron las concesiones
y terminó la ejecución original. Se retiraron los invitados, las
credenciales, las redes, los montajes y los discos.

El borrado normal en 2355 y 2418 falló en storage/utils/utils.go:216.
La raíz y el montaje de subPath de NFS ya habían desaparecido. El UID
conservó un emptyDir ext4 de la sonda de actividad hasta la recogida de
huérfanos un minuto después. Al reiniciar, el agente puede recibir un
Pod en proceso de borrado sin preparar los volúmenes. Una prueba de
regresión reprodujo el problema. Con `f88cfe44`, el agente comprueba la
etiqueta con el UID completo y los emptyDirs declarados tras retirar
los contenedores. Pasaron la regresión y otras 15 pruebas de limpieza.
Si falla el inventario del runtime, se mantiene la recogida de huérfanos.

En ese punto quedaban sin ejecutar 2343 y 2406. La prueba original en
testsuites/subpath.go:1093 exige
`/var/lib/kubelet/pods/<UID>/volume-subpaths/*/*/*`. Los destinos
nativos están bajo `pods/<UID>/nfs-volumes/<volume>/volume-subpaths`.
Un control por protocolo retiró solo el montaje del subPath, conservó
la raíz, reinició una vez la aplicación, leyó la marca inicial a través
del montaje recuperado y comprobó una marca nueva desde el servidor.
Ningún control cuenta como éxito de la suite. Antes de repetir la prueba
original hay que evaluar si el agente puede usar las rutas estándar
conservando la propiedad y la recuperación de los montajes existentes.
Para 1073 y 1074, comparar la espera del borrado de la suite con la
limpieza del nodo cuando hay E/S pendiente del cliente. Mantener la
limpieza inmediata al confirmar el runtime la retirada.

| Linux amd64 | SHA-256 |
| --- | --- |
| dc769176 tar.gz | `3802fb6054c51df54bf8bfa7478d2757f4ae586ea2d2cd6dbe4180abccbcfe36` |
| sources.sha256 | `19e7e8c05e90d69b8f5b84c49cfc8b9039f0133f5bd72bcb48b10a64a906efeb` |
| PGO ×64 | `01d0f5a52c388663238c59f8ff439a4f0ddef95ee231ec4c97a7ac5b4ffc87a4` |
| shim | `e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4` |
| evidence/attempts.csv | `f823d9105bbca188939034c8c5bb84bb360a4d5e509424a4faddac4e5781c3da` |
| evidence/index.json | `5b737a45c575c715e3dcb94ce21aee99032769984edabfd3f752de9224e56ec2` |
| SHA256SUMS | `355bd134f7fec3ff38e8ab80acb534a06d3b8c285a2574d5545aace85a5ea495` |

Hasta este lote se ejecutaron 102 de los 104 casos iniciales. Hubo
98 éxitos distintos (47 P0), cuatro fallos (1073, 1074, 2355, 2418),
ninguna omisión entre los seleccionados y dos casos sin ejecutar
(2343, 2406). Los 115 registros incluyen nueve fallos, cinco repeticiones,
dos resultados sin verificar y uno incompleto. Solo se contabilizan los
98 éxitos verificados.

**Borrado normal en Fedora KVM.** La primera repetición de 2355 (E117,
v3) y 2418 (E118, v4.0) pasó en `f88cfe44`. Se usó el perfil del tercer
lote, el proveedor local con SSH, la semilla 137003 y un proceso de
Ginkgo. Las pruebas sin modificar solicitaron 30 segundos de gracia.
El ejecutor, el verificador de la selección y la limpieza devolvieron
cero. Las comprobaciones por SSH no encontraron montajes del UID ni
entradas de subPath. Muestras independientes confirmaron que la raíz
NFS, el subPath y el emptyDir de la sonda seguían montados con el
agente detenido. Las primeras muestras sin los tres montajes se tomaron
2,713 s y 2,380 s después del arranque del servicio, respectivamente.
Cambiaron los PID, avanzaron las concesiones y los montajes no
reaparecieron en los nueve segundos siguientes.

Coincidieron las 683 sumas de los archivos y ambos parches inversos.
Al revertir el cambio en pod.rs se recuperó el código del tercer lote.
Las dos sesiones de compilación terminaron antes de tiempo. Al retomar
los procesos originales se confirmó la salida cero de la compilación
PGO y de la prueba de regresión. No hubo reintentos. Se retiraron todos
los invitados, discos, conmutadores, claves y permisos de la prueba.

**Conjunto NFS original tras el cuarto lote.** De los 104 casos previstos se ejecutaron
102 y pasaron 100 en varias revisiones, incluidos los 49 P0. Fallaron
1073 y 1074. No se omitió ningún caso seleccionado. Quedan sin ejecutar
2343 y 2406. Los 117 registros conservan los nueve intentos fallidos,
cinco repeticiones que incluyen los tres controles externos, dos
resultados sin verificar y una ejecución incompleta.

| Linux amd64 | SHA-256 |
| --- | --- |
| f88cfe44 tar.gz | `22de5b28a3b93031ac92d76cc794ec2fc23a2ec6ab83ad14ea3bc66e8ba812d9` |
| sources.sha256 | `1da186142cc62fc77132d068ede3289a96458f5f14abaf498994c9163caf62e4` |
| PGO ×64 | `1a1209e150295fd9ceba5eb8e1fba5aa6f322b97a57fa98c1da6a66b7d4d63f6` |
| evidence/attempts.csv | `05d8432d5b5deedb2ca0f2caefaf52c3df9e67f585ea6b193f8822bb55d03835` |
| SHA256SUMS | `888170c7612f13833006da1d7a5fc84f14824ea59dd59a83634f9c96975d26ff` |

**Cuatro casos pendientes en Fedora KVM.** Con `4f7946ef` el agente
publica los montajes bind reales de NFS en
`pods/<UID>/volume-subpaths/nfs~<volumen>` bajo el directorio del nodo.
Los montajes anteriores conservan su propietario y ubicación. El montaje
de la exportación y el registro de intención siguen en el árbol privado
de NFS. No se simularon montajes ni se cambió el plazo de limpieza.

Cada uno de los tres invitados nuevos de Fedora 45 tenía una vCPU, 512 MiB,
discos separados de 8 GiB para el sistema y los datos, SELinux en modo
enforcing, containerd 2.4.3 con SELinux y crictl v1.37.0. Los agentes usaron
`--node-dir=/var/lib/kubelet --disable-csi`. El inicio automático de CSI
creaba el directorio de Pods antes de la comprobación del almacén nuevo.
Se mantuvo esa comprobación. La API y los agentes coincidían con el binario
Linux amd64. Se verificaron ambos parches inversos y las 3.393 entradas.
Cada ID se ejecutó por separado con v1.37.3 sin modificar y semilla 137003.
En los cuatro casos, el controlador y el verificador devolvieron 1 y cada
informe JUnit registró un fallo.

* 1073 y 1074 usaron el proveedor local con SSH. Ambos montaron el servidor
  de la prueba por TCP v3. El cliente activo leyó lo escrito (22 bytes en
  el servidor). El otro cliente durmió. Tras detener nfsd, las primeras
  muestras sin montaje ni directorio del UID llegaron 1,232 s y 1,769 s
  después de los respectivos plazos de gracia de la API, medidos en segundos
  enteros. El PID del agente se mantuvo y el servidor seguía caído. Un Pod
  independiente en otro nodo superó 157/157 sondas exec, 52 durante los cortes.
* Ambos casos exigen que DeletePodWithWait falle en
  `test/e2e/node/kubelet.go:424`. El borrado tuvo éxito. No se alcanzaron
  las comprobaciones del montaje persistente, el reinicio del servidor ni la
  limpieza posterior. Mantener abiertos ambos fallos y conservar la retirada
  inmediata cuando el runtime confirme que ha eliminado los contenedores.
* 2343 y 2406 usaron el proveedor skeleton. El aprovisionador original v4.0.8
  inició Ganesha pero SELinux denegó el acceso al enlace del token proyectado.
  Los enlaces `token` y `..data` tenían `container_var_lib_t:s0` y el archivo
  ordinario tenía `container_file_t` y las categorías del Pod. Los PVC agotaron
  el plazo antes de comprobar la recuperación. Se identificaron por UID y se
  eliminaron las dos StorageClasses restantes. No se recogió el contenido de
  los tokens. Se retiraron invitados, permisos, montajes, claves y redes.

El control privilegiado pasó con ambos protocolos tras habilitar v4.0 y
reintentar mountd. Desmontó y volvió a fijar el bind real. Pasaron las 19
pruebas de subPath. En la primera ejecución de NFS pasaron 12/13. La prueba
de limpieza detectó un bloqueo ocupado tras cerrar el descriptor. Pasaron
tres repeticiones en paralelo y una en serie sin cambios. Los controles
y repeticiones no suman éxitos nuevos.

**Seguimiento de la prueba de limpieza.** Un fork controlado en macOS
reprodujo el bloqueo ocupado. Un proceso hijo puede heredar el descriptor
hasta exec, por lo que cerrar el descriptor del padre no siempre libera
el bloqueo. La ejecución original no identificó qué proceso lo retenía.
En `38000115` la prueba conserva un duplicado para simular el auxiliar de
montaje, comprueba que recibe `WouldBlock` y libera explícitamente el
bloqueo mediante el duplicado. Sigue comprobando que la limpieza espere
a que se confirme la retirada de los contenedores. El bloqueo y la
limpieza en producción siguen igual. En Fedora pasaron 13 pruebas de
NFS y 19 de subPath. Pasaron las 100 ejecuciones en paralelo del conjunto
de NFS (1.300 comprobaciones, incluidas 100 de limpieza), sin reintentos
ni omisiones.

| Linux amd64 | SHA-256 |
| --- | --- |
| 4f7946ef tar.gz | `b4c8bcce145f6bbaf2378d1f4596cd097c6f2d4df0f2c85d179662b33acf7f0a` |
| sources.sha256 | `9241598962be0d30f131d69fe9ecbf0f552c965a765beb67d9db5b363a69b10a` |
| PGO ×64 | `3a7f2fc044dcdc9d1fe9a8402920f19da91cda8f853690b4cf6735a3385cb411` |
| evidence/attempts.csv | `7c2a67688671375f7f0ab102f3f8967de256390c05b8490fdb42ffd2de98b69d` |
| evidence/index.json | `d231cdde4de4021c1c31ea56e9a4998bf2e82470dd1ef34fb9e344ffa81691cf` |
| SHA256SUMS | `dcfe1b7e90e2b5c8c08da567de6ac503e861babc0c0f995002d2d542fe2354de` |

**Recuperación con SELinux en modo enforcing.** En `e07c63a3` el escritor
atómico etiqueta sus propios enlaces antes de cambiar de versión. Descarta
las versiones sin publicar si falla el etiquetado. El recorrido genérico
de volúmenes sigue omitiendo los enlaces. Los cuatro aprovisionadores se
ejecutaron confinados. Ambos enlaces y el archivo del token tenían las
categorías del Pod y `container_file_t`. No hubo denegaciones de acceso al
token ni cambios manuales de etiqueta.

El sexto lote usó el mismo perfil de tres nodos con invitados nuevos.
Tras preparar paquetes con 2 GiB, reiniciaron con 512 MiB antes del
despliegue. La compilación PGO pasó tras crear el directorio privado que
faltaba. Se verificaron los dos parches inversos, las 3.393 entradas de
código y los resúmenes de los procesos de la API y los agentes. Pasaron
al primer intento las pruebas Linux de proyección (8), NFS (13) y
subPath (19). Cada una de las cuatro selecciones individuales de v1.37.3
registró un éxito en JUnit y código de salida cero del controlador y del
verificador exacto, con un proceso de prueba y semilla 137003.

| Paso | ID | TCP | ID del montaje raíz | Tiempo entre las primeras muestras de ausencia y recuperación del bind |
| --- | --- | --- | --- | --- |
| E119 | 2343 | v3 | 284 | 925 ms |
| E120 | 2406 | v4.0 | 287 | 816 ms |

El proveedor skeleton ejecutó el auxiliar privilegiado HostExec original.
El muestreo captó `umount --lazy` en 2343 y no alcanzó a registrar el breve
proceso en 2406. En ambos casos desapareció el bind real antes de
`crictl stop` y se mantuvo el montaje base. Linux reutilizó los ID del
bind. Containerd confirmó ambas paradas. El bind se recuperó y cada
contenedor reinició una vez con otro ID. El agente conservó el PID 1608.
Al borrar los Pods desaparecieron ambos directorios de UID y sus montajes.

El proveedor local con SSH repitió con éxito 2355 y 2418. Los reinicios
reales del agente cambiaron el PID de 1608 a 5406 y luego a 7074.
Se reanudaron los latidos y no quedaron montajes de los UID. No suman
éxitos nuevos. Las comprobaciones finales no encontraron contenedores
de carga, entradas de Pods, permisos ni montajes NFS. Se retiraron todos
los invitados, discos, puertos, conmutador, túnel, credenciales y
compilaciones temporales del lote. Se verificaron los 313 archivos de
evidencia y se conservaron intactos los manifiestos anteriores.

**Resultados de NFS hasta el sexto lote.** Se ejecutaron los 104 ID previstos.
Pasaron 102, incluidos los 49 P0. Fallaron 1073 y 1074. No se omitió
ninguno ni quedan casos sin ejecutar. Los 125 registros incluyen 102
primeros éxitos, 13 fallos, siete repeticiones con los controles 2328,
2391 y 2577, dos resultados sin verificar y una ejecución incompleta.
Solo 2343 y 2406 suman éxitos nuevos en este seguimiento.

| Linux amd64 | SHA-256 |
| --- | --- |
| e07c63a3 tar.gz | `9c489fdceb94ea124be196deaa2e0a5c0be05a823a38118f8924d9d16b40f218` |
| sources.sha256 | `bd1680e868260692cd1e85d4e6839a7bfa1e9f90728ce3ec083745b6fa844c85` |
| PGO ×64 | `b3141023a67cf353b2801daf1b8f0281bb585842d97c13776fe104e5162c893e` |
| evidence/attempts.csv | `0a6bfabd5556e68daecbec12558aa0e8c07e4b7155ba2c678d77c34505005771` |
| evidence/index.json | `4067824d2b6c856ad608622f1e1e56872643688de3d78ef231faaaec63b15236` |
| evidence/attestations.json | `73f295422eacec5e08fbbb66941efc8d605daa0f8c15349ffb0af48d869d3ade` |
| SHA256SUMS | `6f804d08926c492d1569b009aab8bd828cae8fdabf5fe70e3573fad536053d0d` |

**Investigación de la interrupción en `eb0a37fa`.** Las pruebas originales
citan la [incidencia 31272 de Kubernetes](https://github.com/kubernetes/kubernetes/issues/31272).
Detienen nfsd, solicitan el borrado de inmediato y esperan un error.
Si la API acepta el borrado, el auxiliar espera hasta cinco minutos a
que desaparezca el Pod. Antes de reiniciar nfsd, las comprobaciones por
SSH exigen tanto el directorio del UID del Pod como un montaje bajo
`volumes/kubernetes.io~nfs`. El destino nativo real es
`nfs-volumes/nfs-vol/mount` bajo el UID. Retrasar solo el borrado en la
API tampoco bastaría para superar las comprobaciones del nodo.

En v1.37.3 el kubelet espera al desmontaje y a la limpieza de las rutas
de los volúmenes en `SyncTerminatedPod` antes de comunicar la finalización.
La limpieza del complemento NFS en Linux comprueba la ruta con `os.Stat`
antes de intentar desmontar. Esa consulta puede requerir al servidor
incluso después de que termine la aplicación. El agente de litek8s
reintenta la retirada hasta que el inventario del runtime no contenga
contenedores ni sandbox de ese UID. Luego comprueba la tabla local de
montajes y retira el destino verificado con
[`MNT_DETACH`](https://man7.org/linux/man-pages/man2/umount.2.html).
Que el montaje desaparezca de la tabla no demuestra que todas las
escrituras pendientes hayan llegado al servidor. El agente comunica la
finalización a la API tras intentar la limpieza. Si falla el desmontaje
local, la recogida de huérfanos puede reintentarlo. Por eso las pruebas
siguientes comprueban el estado del nodo por separado.

El séptimo lote usó tres nodos KVM desechables de Fedora 45 con el
mismo perfil reducido, SELinux en modo enforcing, containerd 2.4.3,
`--node-dir=/var/lib/kubelet` y `--disable-csi`. Se ejecutó cada ID
por separado con el binario original v1.37.3, proveedor local con SSH,
semilla 137003 y un proceso de prueba. Cada informe JUnit contenía solo
el caso seleccionado. El controlador y el verificador devolvieron 1 en
ambos casos porque `kubelet.go:424` esperaba un error. No se alcanzaron
las comprobaciones SSH ni el reinicio del servidor. Ambos usaron el
servidor volume/nfs:1.6.0 de la prueba y montajes hard de /exports por TCP v3.

Segundos desde el primer evento de borrado observado, una ejecución por
fila. El muestreo y las diferencias entre relojes limitan la precisión.
Los cuatro clientes tuvieron 30 segundos de gracia y salieron con código 137.

| Cliente | Salida | Sin montaje | Sin directorio del UID | Borrado en API | Servidor disponible |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1073 activo | 30,35 | 31,80 | 31,80 | 31,81 | Seguía caído |
| 1074 dormido | 30,90 | 31,86 | 31,90 | 31,88 | Seguía caído |
| Control activo | 30,16 | 31,56 | 31,60 | 31,58 | 47,96 |
| Control fsync | 42,06 | 43,17 | 43,21 | 43,19 | 40,84 |

En 1073, cat esperó en `nfs3_proc_getattr` y `rpc_wait_bit_killable`
hasta que el runtime terminó el contenedor. El cliente dormido no mostró
esperas de NFS. Al repetir el bucle activo tras 7,28 segundos de corte
antes del borrado, la misma espera ya estaba presente al solicitarlo.
La limpieza también terminó antes de la recuperación.

En otro control, dd escribió 11 bytes en un archivo abierto previamente
y esperó en `nfs_file_fsync`. El intérprete permaneció en `nfs_file_flush`
con SIGKILL pendiente. La solicitud StopContainer se canceló hacia los
35 segundos. Tras volver el servidor, terminó la tarea y se retiró el
contenedor a los 42,42 segundos. Se demostró una espera real antes del
desmontaje. No se comprobó la persistencia de la escritura ni una espera
de cinco minutos. Pasaron las 291 comprobaciones de un Pod independiente.
Los controles no suman éxitos. Mantener la limpieza inmediata y ambos
casos abiertos. Los 127 intentos incluyen 15 fallos. De los 104 ID
originales siguen pasando 102, incluidos los 49 P0.

Se verificaron las 3.397 entradas y ambos parches inversos. Una interrupción
impidió recuperar el código de salida de Cargo en Linux. El compilador
original terminó y coincidieron el ejecutable enlazado, la copia de
distribución y los binarios de la API y de todos los agentes. No se
duplicaron compilaciones ni pruebas. Se retiraron los invitados, permisos,
montajes, discos, credenciales y redes del lote. Se verificaron los 283
archivos de evidencia conservados.

| Linux amd64 | SHA-256 |
| --- | --- |
| eb0a37fa tar.gz | `9c31301d2bc1bc56315354fe572c4a9d95d8baf4840a669bec2a99cff403d754` |
| sources.sha256 | `6d2b9b086be6d859b9eb7978993ac07ce7ed621b3de5466ed95e3ae75cba7d77` |
| PGO | `0bf29ae2e7bdbb7d1a9c768a66ac7d83f78225566a8009226d3c61cdd7cf03be` |
| evidence/attempts.csv | `fa9d9c4eb993d2d8c9a6f9b30dee9171fc6996927734dfe351ca37b0d15f9d8d` |
| evidence/timings.csv | `3d58140d6a86b4e83c36ac48469d6b1684dc3768c47bf9eb31d49af6e6836ae8` |
| SHA256SUMS | `d48d053235d7834ee8ef8d699abdd98dc528a699b546628aedf7ad9c598b4b85` |

### Repetición de PV locales nativos en Fedora KVM · 2026-12-30

De los [45 casos originales](../../../compat/nonconformance-local-media-v1.37.3.csv)
se ejecutaron **44 con 39 éxitos nuevos (30 P0), cinco fallos, cero omisiones
y uno sin ejecutar**. Los [47 intentos](../../../compat/nonconformance-local-media-attempts-v1.37.3.csv)
incluyen el tiempo agotado en Ubuntu para 2027 con `726aed8f` y los intentos
interrumpidos de 2020 y 2022 sin JUnit final. Los tres pasaron en invitados
Fedora nuevos. Al repetir la comprobación exacta del catálogo coincidieron
los códigos de salida de los 17 informes completos.

El ejecutor original v1.37.3 usó el proveedor local, un proceso de prueba y
la semilla 137003. Cada nodo tenía un disco de prueba de 1 GiB en `/tmp`.
Antes del [registro](../local-volumes.md#dispositivos-locales-dedicados-en-linux),
verifica el espacio de nombres de la solicitud vinculada, UID del PV, nodo,
archivo de bucle, secuencia y capacidad. Comprueba que el medio esté vacío
antes de autorizar ext4 y deja Block intacto. En Fedora Cloud 45 con SELinux
en modo obligatorio, container-selinux 2.251.0 y crun 1.29.1, `eb0a37fa`
verificó la etiqueta de montaje y rechazó etiquetas incompatibles. Ambas
compilaciones superaron 42 controles y cinco pruebas en invitados. El agente
y la API en ejecución coincidieron con el binario instalado.

| Resultado | ID y observaciones |
| --- | --- |
| Bloque · 10 éxitos | 2015, 2020, 2022, 2025–2027, 2595–2596, 2600–2601. El PID del nodo cambió de 1190 a 2935 con la API activa. El mismo Pod leyó los datos. El modo incorrecto produjo FailedMount. El dispositivo sin usar estuvo ausente en el contenedor. |
| Sistema de archivos vacío · 29 éxitos | 2028–2032, 2034–2043, 2046–2049, 2054, 2059, 2061, 2609–2615. Se observaron el UUID asignado, lectura del mismo Pod tras reiniciar, cambios de grupo y montajes simultáneos. En 2042 y 2043 hubo dos reinicios y luego estabilidad. 2020 y 2059 verifican el modo y el arranque. El rechazo de escrituras tiene controles locales separados. |
| Fallos · 5 | 2013 y 2014 exigen enlaces de dispositivos de kubelet antes de detener el nodo. 2044 y 2045 encontraron ext4 pero faltaban entradas de volume-subpaths. 2033 agotó el tiempo antes del desmontaje. Verifica las rutas reales por Pod y la limpieza antes de repetir estas pruebas. |
| Sin ejecutar · 1 | 2585 proporciona un directorio montado y una asignación nominal de 2 GiB sobre un bucle de 20 MiB. Concilia el tamaño real y la autorización del montaje antes de ampliar. Los controles de ampliación directa no suman crédito. |

Las pruebas privadas de Fedora en `litek8s-726aed8f.uDOyWGcM/evidence`
conservan los nombres exactos, registros de compilaciones e imágenes, informes
y registros de limpieza. Pasó la auditoría de 463 archivos. El clúster
interrumpido solo permitió verificación sin conexión. Se comprobó que no
quedaron invitados, discos, claves, túneles ni réplicas de registro propios.


### Limpieza de PV locales durante una interrupción del agente · 2026-12-31

En `479279bc` **pasaron 43 de los 45 casos locales originales, incluidos
los 34 P0**. De los 44 ejecutados, cuatro pasaron por primera vez y 39
repitieron éxitos anteriores. Uno falló, ninguno se omitió y 2585 quedó sin
ejecutar. El [registro de casos](../../../compat/nonconformance-local-media-v1.37.3.csv)
conserva el primer éxito de cada caso. El [registro de intentos](../../../compat/nonconformance-local-media-attempts-v1.37.3.csv)
conserva los 47 anteriores y los 56 de esta ejecución.

| Casos | Observaciones |
| --- | --- |
| 2013 y 2014 · H01 → E121 | El enlace del Pod apuntaba al dispositivo de bucle asignado y el registro global coincidía con el dispositivo y el UID del Pod. Ambos permanecieron al detener el agente y desaparecieron tras reiniciarlo. Se verificó por separado el contenido del registro porque la prueba original solo comprueba el código de salida de find antes de eliminar el Pod. |
| 2044 y 2045 · H01 → E124 | El montaje completo de ext4 y el montaje de enlace del subPath local del Pod seguían visibles con el agente detenido. Ambos desaparecieron tras reiniciarlo. |
| 39 repeticiones | Los demás casos de E121–E125 volvieron a pasar. Los casos 2015 y 2054 leyeron sus datos originales tras cambiar el PID del agente. Los casos 2029–2032 produjeron los errores de configuración de subPath esperados. |
| 2033 · fallo | La prueba encontró y desmontó el enlace. El montaje principal permaneció. Tras 12 reintentos falló la parada mediante `crictl` en `test/e2e/storage/testsuites/subpath.go:1154`. El controlador y el verificador terminaron con código 1. El uso directo de crun no expone una interfaz CRI y la máquina carecía de `crictl`. Repetir cuando los dispositivos locales registrados admitan un entorno CRI real. |
| 2585 · sin ejecutar | Mantener la restricción para directorios montados y exigir pruebas de la capacidad anunciada antes de ampliar. |

La API siguió disponible en las cuatro pruebas de eliminación. Ambas
eliminaciones forzadas terminaron durante la interrupción. Las dos solicitudes
normales comenzaron con el agente detenido y terminaron tras reiniciarlo,
con 30 segundos de gracia. Un control independiente con crun desmontó un
enlace, comprobó su ausencia y detuvo solo el lector. Verificó un nuevo
contenedor y PID, el enlace recuperado y el marcador original en el mismo
Pod y disco. El núcleo reutilizó el identificador de montaje. Este control
no suma éxitos de la batería original.

Usa el [extracto del plan local](../../specs/13a-local-media-plan-v1.37.3.csv)
y la [configuración de las pruebas](../../specs/13a-local-media-fixtures-v1.37.3.csv)
con la [guía de registro](../local-volumes.md). Los extractos cubren los 43
casos acreditados. Para `--plan` usa el plan completo. Cada uno de los tres
clústeres KVM aislados de Fedora 45 tenía tres nodos de 1 vCPU y 512 MiB,
discos de sistema y datos de 8 GiB cada uno y un disco temporal exclusivo
de 1 GiB en `/tmp`. Se usaron WireGuard integrado, SELinux en modo estricto,
crun 1.29.1 y máquinas Ubuntu independientes con la batería v1.37.3 sin
modificar, proveedor local, semilla 137003 y un proceso de pruebas. La
compilación de depuración con musl y dependencias fijadas coincidió con el
archivo del Mac y los 355 archivos de código fuente. Pasaron 45 pruebas
específicas distintas y las cinco pruebas en disco temporal.

Se observaron 56 PV, incluidos 43 con montaje completo y UUID de ext4
verificado, 11 publicaciones de bloque y dos controles de modo incompatible
o dispositivo sin usar. Ningún dispositivo de bloque sin procesar mostró
ext4. Editar el control de memoria del lanzador privado mientras se ejecutaba
provocó la salida 127 tras resultados positivos en JUnit y el verificador
para 2015, 2029–2032 y 2609–2615. El registro conserva estos 12 intentos
sin verificar. Los 12 pasaron con máquinas de pruebas y PV nuevos. Los
15 informes reprodujeron los códigos del verificador. Se comprobó la
limpieza de los nueve nodos antes de destruirlos. No quedaron máquinas,
dispositivos de bucle, montajes, asignaciones, claves, túneles ni puertos
en escucha de esta ejecución.

Las pruebas privadas en `litek8s-media2.bBLVbp9o/evidence` de Fedora incluyen
`attempts.jsonl`, `outages.jsonl`, `publications.jsonl`, `binaries`,
`inputs.sha256` y `mirror-check` con las huellas de las imágenes. El SHA-256
del manifiesto de 496 archivos es
`8c0055f6968fe62186406029a19b3ca8edb2c6edaff08cd6b17a8b1f3bf9588a`.

### Verificación de iSCSI nativo

El 2026-12-31 pasaron los **61 casos originales, incluidos los 39 P0**.
Se conservan las solicitudes anteriores en estado Pending y los resultados
de SELinux con dispositivos ya conectados de 1997–2000. Ninguno de los
61 casos tenía un éxito local previo ni un fallo P0. Las 159 observaciones
de CI por caso carecían de resultado específico. El [registro de casos](../../../compat/nonconformance-iscsi-v1.37.3.csv)
conserva la revisión del primer éxito en ambas plataformas. El
[registro de intentos](../../../compat/nonconformance-iscsi-attempts-v1.37.3.csv)
comienza con 69 resultados de arm64. Hubo 61 primeros éxitos, cuatro
repeticiones, dos fallos y dos resultados sin verificar. No hubo omisiones
ni casos sin ejecutar.

| Paso | Casos | Ejecución |
| --- | ---: | --- |
| E126 | 46 | Primero 1955 y 1957 con volúmenes en línea, después 1994 y 1996 con PV estáticos. El sistema de archivos original persistió entre las sesiones de escritura y lectura. Se comprobaron tamaños, sumas de verificación, ejecución, acceso simultáneo, subPath, rechazo de modos incompatibles y solicitudes sin usar. |
| E127 | 5 | 1972 usó un dispositivo de bloques. 1965 y 1967 lo compartieron. 1970 produjo FailedMount y 1971 se ejecutó sin asignar el dispositivo. No se formateó ningún volumen de bloques. |
| E128 | 3 | En 1958 y 1959 desaparecieron el enlace del Pod y el registro global tras el borrado durante la interrupción. 1960 leyó los datos después del reinicio. Se comprobó el registro porque la prueba original solo verifica el código de salida inicial de find. |
| E129 | 5 | En 1950, 1951, 1989 y 1990 se retiraron ambos montajes al volver el agente. 2001 leyó los bytes originales. |
| E130 | 2 | 1939 y 1978 usaron paradas reales con crictl. El montaje principal etiquetado permaneció activo. Los identificadores únicos de subPath cambiaron de 2147486553 a 2147486884 y de 2147485842 a 2147486173, respectivamente. Cada contenedor se reinició en el mismo Pod. |

Consulta el [extracto del plan](../../specs/13a-iscsi-plan-v1.37.3.csv),
los [entornos](../../specs/13a-iscsi-fixtures-v1.37.3.csv) y la
[guía del agente](../runtime-integrations.md#iscsi-nativo-en-linux).
El ejecutor v1.37.3 usó un proceso, semilla 137003 y una VM Ubuntu arm64
nueva para cada selección. Se reprodujeron los resultados del verificador
en 20 informes. Comprueba JUnit con DryRun=false, ambos códigos de salida,
el medio real y la limpieza. El proveedor local usó SSH y un agente
independiente con alias kubelet.service. La API mantuvo el PID 1239 durante
ocho reinicios del agente, que pasó del PID 1278 al 29277. El resto usó
skeleton.

* El nodo Ubuntu rechazó el nivel SELinux que solicitó el inyector en
  1955 y 1957. Ambos intentos fallaron antes de comprobar los datos.
  Fedora 45 con SELinux en modo obligatorio y container-selinux 2.251.0
  cumplió el requisito.
* En 2008, un montaje temporal que exponía el directorio real de Pods para
  E128 también replicó el sistema de archivos fuera de la raíz del agente.
  El agente rechazó correctamente el uso compartido. Se retiró la réplica
  conservando el montaje 457. Solo cuenta la repetición limpia. El primer
  éxito de 1939 carecía de una traza independiente del desmontaje. Solo
  cuenta el segundo intento con traza.
* En `5b3aaf44`, crun 1.29.1 sumó 58 primeros éxitos. En `3458bfb1`, crun
  añadió 2008 y repitió 1955, 1957, 1972 y 2006. Containerd 2.3.5 con CNI
  del runtime, runc 1.5.2 y crictl 1.37.0 añadió 1939 y 1978. CRI inicializó
  el perfil en un directorio nuevo antes de trasladar los datos del agente
  detenido y sin Pods a /var/lib/kubelet. El montaje del contenedor perdió
  las opciones nosuid y nodev del nodo. Usa crun si son necesarias.

Estos resultados de Linux arm64 proceden de redes privadas QEMU/HVF en
el Mac. Durante esta ejecución se denegó el acceso SSH directo del Mac
al equipo Fedora vinculado.
Cada uno de los cuatro clústeres Fedora tenía tres invitados de 1 vCPU,
512 MiB y discos de sistema y datos de 8 GiB cada uno. Se verificaron el
ejecutable en uso y el shim. El destino privilegiado original
volume/iscsi:2.7 ofreció un LUN ext2 de 126877696 bytes accesible solo por
la interfaz de bucle local. Se comprobaron la asignación LIO, IQN, LUN,
tamaño del archivo y UUID antes de instalar cada autorización y registro
TCP manual. Se usaron iscsi-initiator-utils 6.2.1.12, iscsid, iscsi_tcp y
udev. No se usó almacenamiento externo.

Un destino y un iniciador Ubuntu independientes usaron dos LUN temporales
de 64 MiB. El marcador persistió después de cerrar y volver a abrir la
sesión. Cinco Pods compartieron la sesión 7. Tras tres eliminaciones y el
reinicio del agente del PID 2928 al 4380, los dos Pods restantes conservaron
sus UID e identificadores de contenedor, leyeron los datos originales y
no pudieron escribir. Los bytes del volumen de bloques persistieron en
otra sesión. Una sesión ajena siguió conectada tras el rechazo del Pod.
Estos controles no suman éxitos. Se verificó la limpieza de sesiones,
asignaciones, autorizaciones y destinos propios antes de destruir los
invitados, discos y túneles.

| Componente Linux arm64 | SHA-256 |
| --- | --- |
| Fedora Cloud 45-1.4 | `1632acc8bc14d45b6c9596a0acc71b070d3748d1abdcf1a519be5c983bb0286c` |
| Ubuntu 24.04 | `988fa609ca9078ab9374d7574adb0c86ff108340a1afd24e1131018dcf9fb6c5` |
| Archivo de pruebas v1.37.3 | `cf465aeedf7385879e94e57f512d08502ec4f51d6b41fe8e60502382517eb8da` |
| kubectl | `da160b41491cc5c5e575d78bb665810fb900f70fad666d834094b24ec56d304f` |
| Destino con crun | `cfa45170d9fede9404dce92532bceb66155b3bafda45d2e13532d3781f5ebdac` |
| Destino con containerd | `618c8a744485351dd18e3394b62dc2e7d1dfe3d974a5015e15bb606c811725d8` |
| Shim | `a27ebb2b12cde9866ff7a82c0cd5b084833e7a9308ba3d9a0f36acb8429f3120` |

El registro de intentos incluye las sumas de los binarios musl de depuración
con dependencias fijadas y de JUnit. Los informes privados, trazas, controles
y registros de limpieza están en `target/spec13a/iscsi-tvppfpaq`. El SHA-256
del manifiesto de 306 archivos es
`8b556d831cb4bb113906f0fb8b267ce160706c1c064b449266cbddb3548787e7`.

#### Repetición en KVM con Linux amd64

Los 61 casos volvieron a pasar en el equipo Fedora vinculado. **Cero
éxitos nuevos.** La exportación del Mac coincidió con las 3997 entradas
Git de `bb1442904276d4ca77d508a47a380ebbf2b99ff0`. Fedora verificó los
3981 archivos regulares antes y después de las pruebas. La compilación
musl de depuración con dependencias fijadas superó 12 pruebas de Linux.
Se usaron cuatro clústeres Fedora 45 aislados con SELinux en modo
obligatorio, tres nodos de 1 vCPU y 512 MiB por clúster y discos de
sistema y datos de 8 GiB. Las VM Ubuntu nuevas ejecutaron el binario
original v1.37.3 con semilla 137003 y un proceso. Los 14 lotes limpios
registraron DryRun=false y códigos de salida cero del ejecutor, el
verificador y la limpieza. Los casos sumaron 2868,6 segundos en JUnit.

* crun 1.29.1 ejecutó 59 casos. Tras ocho reinicios del agente, el PID
  pasó de 1346 a 9491. El PID de la API siguió siendo 1365. Los casos
  1970 y 2011 produjeron FailedMount. Ni 1971 ni 2012 iniciaron sesión.
* En 1939 y 1978, crictl 1.37.0 detuvo el contenedor con tiempo de espera
  cero en containerd 2.4.3 y runc 1.6.1. Cada contenedor se reinició en el
  mismo Pod. Se conservaron los montajes principales 2147484930 y
  2147485643. Los montajes subPath desaparecieron y volvieron con los
  identificadores 2147485378 y 2147486091 en lugar de 2147485046 y
  2147485759, respectivamente.
* Se observaron 61 permisos, 66 sesiones, 62 raíces con etiquetas MCS y
  nosuid,nodev, 42 identificadores de montaje subPath y nueve enlaces
  de bloques de Pods. El LUN ext2 original en `/dev/sda` (8:0) tenía
  247808 sectores y UUID `4ce683c3-87a9-4823-a426-858283837a47`. El caso
  1972 escribió ocho sectores en la sesión 3 y leyó 32 sectores más en
  la sesión 4. Los casos 1965 y 1967 compartieron dispositivos de bloques.
  No se montó ningún LUN de bloques.

Un lote anterior de 19 casos en línea pasó las pruebas originales, pero
falló la limpieza. Tras un error de desmontaje por recurso ocupado se
perdió la conexión. Un administrador comprobó la propiedad y la ausencia
de usuarios del dispositivo antes de cerrar la sesión 22. El agente
borró su registro. Los 19 casos pasaron en lotes menores con limpieza
completa, incluido 1941 por separado. La traza no permite atribuir el
fallo a un caso concreto.

La auditoría volvió a comprobar los 862 archivos y ejecutó el verificador
sobre tres informes excluidos. Los 23 casos pasaron el verificador, pero
siguen sin acreditarse. Los 19 de `kvm-inline-path` requirieron limpieza
manual. En 1955, 1957, 1994 y 1996 se perdieron los códigos de salida del
ejecutor y se dejaron vacíos esos campos. En `kvm-static-path` falló la
redirección SSH antes de generar JUnit. El ejecutor y el verificador
terminaron con código 1 y la limpieza con código 0. No se añadió ninguna
fila por ese fallo. Entre ambas arquitecturas, los 153 intentos incluyen
61 primeros éxitos, 65 repeticiones, dos fallos y 25 resultados sin verificar.

Los informes privados de Fedora están en `/var/tmp/lk-iscsi.HRkXlO9Z/evidence`.
El manifiesto de la exportación del Mac y el CSV de repeticiones limpias
están en `target/spec13a/iscsi-kvm-bb144290`. Se eliminaron los invitados,
discos, túneles, credenciales, permisos, registros de nodo, destinos y
sesiones de la ejecución.

| Componente Linux amd64 | SHA-256 |
| --- | --- |
| Paquete Git | `44e1b3e66bb4128390775ae0fd9fb961351f407dd4954222c554ba37b97d3779` |
| Fedora Cloud 45-1.4 | `50bdc5e70f6a24f540932d15411c1c6ae9fcfa40fb990d876d83c5cc823b2ad0` |
| Ubuntu 24.04 | `04e8f2461a16a44e78a370284471f29616cdd9baf1893df25807b71f985b6c94` |
| Archivo de pruebas v1.37.3 | `57a065c5e43fb40a7cc8976290dee761b5563921f5b6641fe774814d28ba9b33` |
| kubectl | `9a1b55af2795b25dd288dbef62387db9b5530087ab918d28c6ad067f2e3cb07c` |
| Destino con crun | `22e25030a78ba4add73bc84b42fa3ec547b172f3e5ef1b038a0ecb9a728cb9b7` |
| Destino con containerd | `618c8a744485351dd18e3394b62dc2e7d1dfe3d974a5015e15bb606c811725d8` |
| Ejecutable | `6e357b2adee375921c80199a383534f95856f091ed711372fe7e46ebddc1fe5a` |
| Shim | `e088f2302491162c5671501d20f8129d467ad3663c9e93657012d5e37e876fe4` |
| CSV de repeticiones limpias | `306374f644c1ad68ded59bc8bc7ad9a6f4602d3a582f22027bf960f5ce5ce214` |
| Manifiesto de 862 archivos | `32680479d970ff854310b1cd952cc466c70150f66e37a90210abfde84b39819b` |

#### Limpieza tras perder el destino

La revisión `4c5682a8` permite cerrar la sesión exacta registrada tras
perder la conexión. La publicación sigue exigiendo una conexión activa.
Fedora verificó las 4005 entradas del paquete antes y después de las
pruebas. La compilación musl con dependencias fijadas superó las 13
pruebas específicas. El invitado KVM aislado usó Fedora Cloud 45-1.4,
SELinux en modo obligatorio, crun 1.29.1, open-iscsi 6.2.1.12, una vCPU,
512 MiB de RAM y dos discos de 8 GiB. LIO solo aceptó conexiones por
la interfaz de bucle local.

En dos pruebas de interrupción, el invitado retiró el destino antes de
eliminar el Pod de bloques.
Desaparecieron la dirección y el puerto activos. Seguían coincidiendo
los identificadores de arranque y sesión, el inodo y el portal persistente.
El agente con PID 1698 ejecutó iscsiadm y eliminó la sesión, el registro,
las referencias del Pod y las asignaciones mientras el destino seguía
ausente. La limpieza tardó 4,463 segundos para la sesión 2 en estado
`FREE` y 3,875 segundos para la sesión 3 en estado `FAILED`. La sesión 4
se cerró normalmente.

Dos Pods de reemplazo leyeron los bytes originales. El dispositivo siguió
en 8:16 mientras su número de secuencia pasó de 9 a 10 y a 11. Una sesión
ajena conservó el identificador 1 y el inodo 32943 durante 30 observaciones
y siete lecturas directas. Este control verificó la corrección del cierre
sin sumar éxitos a la campaña. No reprodujo el solapamiento que causó
`EBUSY` en el sistema de archivos. Se retiraron todos los recursos del
invitado. Las pruebas privadas se conservan en
`/var/tmp/lk-iscsi.vdJO9QrE/evidence` en Fedora y
`target/spec13a/iscsi-loss-4c5682a8` en el Mac.

| Control de limpieza | SHA-256 |
| --- | --- |
| Paquete Git | `4d3d3b7d51165629dc97ed2e6f48ccfe11f9fb5d958a39ee56df8da53ae2b459` |
| Ejecutable en uso | `279a06cd0e52a0ff6b0a0e9178e6dcf46e078c28d759a1cc44d79f2408d3f88f` |
| CSV de intentos excluidos | `e433445c3395bc440d1b4f7cedebccbe34ed9b4b5e5dbd5a0dfd424bf0c02e14` |
| Manifiesto de 74 archivos | `fb44e027404dbd44adc313802d0a1eee767c6e8928b3d2fe2849603f210ade74` |

### Diagnóstico de crun nativo y recuperación de subPath local

El caso 2033 requiere una parada real mediante `crictl` después de que la
prueba desmonte el enlace de subPath local. En `1fa9c9be`, tres agentes
Linux dedicados superaron las 15 comprobaciones autenticadas de kubelet y
las nueve llamadas a PodResources v1. El runtime CRI identificó el contenedor
por UID de Pod. Sin embargo, `crictl` v1.37.0 también llamó a
`ImageService/ImageFsInfo` antes de `ps` e `inspect`. Ambos comandos
fallaron en los tres nodos. El entorno se detuvo antes de ejecutar la
prueba original. Este control no produjo resultados JUnit ni cuenta como
intento de la campaña.

La compilación con dependencias fijadas coincidió con los 365 archivos
fuente del paquete. El SHA-256 del binario fue
`5a4d11734655cebbe957539c385583c455967a496ffe12d837667bd464a1a82b`.
Los controles y registros privados de limpieza se conservan en
`litek8s-2033.YUOzQFuw/evidence` en Fedora. Se retiraron todas las máquinas
virtuales de esta ejecución.

En `607425c0`, el agente respondió a las consultas del servicio de imágenes
desde el almacén nativo. Los 367 archivos fuente coincidieron con el paquete
del Mac. Pasaron tres pruebas específicas de Linux, 39 comprobaciones de CRI,
imágenes y PodResources y 15 comprobaciones autenticadas del proxy. El entorno
interpretó mal al principio el JSON de `crictl imagefsinfo`. Se conservan
tanto el error como los controles corregidos.

**2033 pasó con crun nativo.** [E131](../../specs/13a-local-media-plan-v1.37.3.csv)
seleccionó solo 2033 con el [entorno de interrupción](../../specs/13a-local-media-fixtures-v1.37.3.csv).
La prueba original sin cambios de Kubernetes v1.37.3 usó el proveedor local,
la semilla 137003 y un proceso en la fase paralela. El controlador, la fase y
el verificador finalizaron con código 0. JUnit registró un éxito en 40,34
segundos, sin fallos, omisiones ni casos ausentes. El [registro de intentos](../../../compat/nonconformance-local-media-attempts-v1.37.3.csv)
conserva los hashes del binario y de JUnit y los dos fallos anteriores.

Tres agentes Fedora 45 en KVM usaron crun 1.29.1, SELinux en modo obligatorio
y `crictl` v1.37.0. En lk3, el dispositivo loop vacío de 20 MiB asignado en
un disco temporal dedicado (7:0, secuencia de disco 10) recibió el UUID ext4
`4154a1b7-b7fd-4365-86da-b33c4e6eae40`. El observador registró el desmontaje
de subPath, una parada real mediante `crictl stop`, la recuperación del montaje
y un contenedor nuevo en estado Ready en el mismo Pod con un reinicio. El
volumen principal siguió montado. Ambos procesos vieron el inodo 13. El
directorio estaba vacío, por lo que la prueba solo verifica su identidad.
La lectura anterior del marcador sigue siendo un control independiente.

El [registro de casos](../../../compat/nonconformance-local-media-v1.37.3.csv)
suma 44 éxitos de 45, incluidos los 34 P0. Esta ejecución añadió un éxito y
no repitió los 43 anteriores. El caso 2585 sigue sin ejecutarse hasta que se
pueda demostrar una ampliación segura del mismo dispositivo montado.

El registro privado de Fedora `litek8s-cri.7vxhTxpP/evidence` conserva el
entorno, las comprobaciones, JUnit, la traza de recuperación y la limpieza.
Se retiraron las cuatro máquinas virtuales, dispositivos loop, montajes,
asignaciones, registros, discos temporales, claves, túnel, réplica y hub.
Ambas compilaciones usaron el mismo shim.

| Artefacto | SHA-256 |
| --- | --- |
| `607425c0` · git archive (.tar.gz) | `c051d37408cfbfe4694dc02acda3f7ea1a0f1bbb0d459bf8eba096dfbc8224d4` |
| `src/` · contenido en orden de archivo | `3b6f2d47a6a15140481a547014bb307f96fe26dc62a600de1dd314c4bd512721` |
| crun shim | `9c4193d42a6dc7795d019744f8fd23a01086159333abe607a0ff9769057a8c87` |
| busybox:1.37.0-2 · repo digest | `690925c6f3493b235eb590113f8c481564dcd4f1962cf7d5b321f185980721ef` |
| agnhost:2.66.1 · repo digest | `6e2eef87d0dc77e070a7549bc5fdfa290c0fefe3359eb33c2ad1eda692fe66a4` |
| evidence/SHA256SUMS | `bef27497f77cc04b75b485971936218ce36e085ff8cde018ed01ec2be6fcbfb4` |

### Punto de control

**1.755 candidatos de litek8s, 4 revisiones activas, 0 exclusiones pendientes de confirmación y 0 casos sin clasificar.**
De los 946 éxitos de la campaña, 113 coinciden con los 861
[éxitos históricos](../../../compat/NONCONFORMANCE.md). De los 1.777
casos iniciales, 788 tienen éxitos nuevos y 989 una decisión de alcance.
Las cifras abarcan varias revisiones. No se ejecutó la batería completa.

| Casos pendientes al inicio | Casos |
| --- | ---: |
| Éxitos nuevos | 788 |
| Falta el entorno o la plataforma | 636 |
| Capacidad no admitida | 44 |
| Combinación excluida | 168 |
| Función opcional desactivada de forma predeterminada | 89 |
| Falta un componente | 37 |
| Legado, omisión incondicional o API retirada | 15 |
| **Total** | **1.777** |

De las 989 decisiones de alcance, 985 siguen confirmadas. Continúan en revisión
1 caso de PV local nativo, 2 casos NFS y el
[1011](#limpieza-de-dispositivos-ante-fallos-parciales), pendiente de que
una reserva independiente sobreviva a la eliminación forzada.

El seguimiento anterior desde `b8cc0401` añadió 17 candidatos, uno integrado
y 16 ampliados. En `b4085e4b` pasaron la compilación con dependencias
fijadas y los 350 controles de Rust seleccionados en conjunto. Los
recuentos históricos coincidieron con los 159 informes archivados.
Estas comprobaciones no certifican la versión final.

| Ruta | Con éxito | Sin éxito | Total |
| --- | ---: | ---: | ---: |
| Integrada | 1.133 | 45 | 1.178 |
| Ampliada | 622 | 23 | 645 |
| Subtotal planificado | 1.755 | 68 | 1.823 |
| Revisión | 0 | 921 | 921 |

De los 1.219 casos reabiertos, 408 tienen nuevos éxitos (69 B, 1 B-scale, 2 E-DRA-CRI, 21 E-mock-hook, 2 E-mock-snapshot, 11 E-proxy-137, 1 E-proxy-restart, 6 E-proxy-zones, 29 E-SEL, 1 E-CSI-CRI, 4 E-CSI-restart, 28 E-local-restart, 8 E-NFS-restart, 4 E-iSCSI-restart, 11 E-SEL-metrics, 3 E-SEL-status, 102 de NFS nativo, 44 de PV locales nativos, 61 de iSCSI nativo).
De los 31 fallos P0, solo 1011 sigue en revisión. Los 23 casos B18 previamente
abiertos cuentan con éxitos integrados verificados en `300eaf6d`.

**Siguiente lote.** Revisar 1073 y 1074 si cambia la expectativa de la prueba original o un cliente real bloquea la retirada de contenedores. Mantener el fallo de 1011 hasta independizar la reserva del dispositivo. Repetir 1192 y 1193 por su inestabilidad anterior y 992 y 994 tras los cambios de limpieza de DRA en la compilación final.
