# Controlador de nube externo

Establezca `--cloud-provider=external` en cada servidor de API de litek8s para que un controlador de nube externo (CCM) tenga la propiedad de la inicialización de los nodos. Los nuevos nodos de litek8s se registran con `node.cloudprovider.kubernetes.io/uninitialized=true:NoSchedule`. El CCM establece `spec.providerID`, las etiquetas de instancia y topología, y las direcciones de los nodos, y elimina el taint durante la inicialización. Ejecute el CCM con una tolerancia para el taint de bootstrap, para que pueda programar antes de que finalice la inicialización. Los nodos ya registrados conservan sus taints. [Bootstrapping del CCM en Kubernetes v1.33](https://v1-33.docs.kubernetes.io/docs/tasks/administer-cluster/running-cloud-controller/)

Las direcciones explícitas proporcionadas a través de `--node-ip` y `--node-ip-v6` están disponibles para el CCM en el nodo inicial, mediante la anotación `alpha.kubernetes.io/provided-node-ip`. Cuando se proporcionan ambas direcciones, la anotación lista primero las direcciones IPv4, seguidas de las IPv6, separadas por una coma. El agente continúa reportando el estado de ejecución, actualizando sus etiquetas del sistema operativo y arquitectura, y renovando su Arrendamiento. Las reconexiones y la expiración del Arrendamiento preservan el ID del proveedor, las etiquetas de la nube, las direcciones y las condiciones proporcionadas por otros controladores. En caso de una falla del CCM, los nodos inicializados mantienen su estado del proveedor, y los nuevos nodos registrados conservan el taint de inicio (bootstrap taint) hasta que el CCM se recupere.

| Escenario | Predeterminado | Propiedad externa |
| --- | --- | --- |
| `--cloud-provider` | `none` | `external` habilita la inicialización del nodo CCM. |
| `--pod-routes-owner` | `bundled` | `external` desactiva el WireGuard overlay de litek8s. La red externa debe proporcionar la accesibilidad entre Pods a través de nodos. El plano de servicio agrupado continúa utilizando las direcciones de nodo para el reenvío de NodePort. Los nodos con `NetworkUnavailable=True` reciben la tachadura `node.kubernetes.io/network-unavailable:NoSchedule` hasta que las rutas se recuperen. |
| `--loadbalancer-owner` | `bundled` | `external` produce reconciliación de LoadBalancer sin clases y escuchas directas en los puertos de los servicios. El reenvío de NodePort y las comprobaciones de estado permanecen en la capa de datos integrada. |

Estas configuraciones se pueden utilizar de forma independiente y son reportadas por `/litek8s/v1/integrations`. litek8s continúa asignando CIDR de Pod cuando un nodo se une. La configuración de la ruta se transmite en la respuesta de unión y en su caché. Mantener las mismas configuraciones de propiedad en todos los servidores API. Reiniciar y volver a unirse a los agentes al cambiar el propietario de la ruta. Antes de pasar nodos existentes a un propietario de ruta externo, detener y apagar los agentes, eliminar la interfaz antigua `litek8s-wg` y verificar las rutas de reemplazo antes de volver a introducir las cargas de trabajo. Un agente con una interfaz WireGuard antigua se niega a iniciarse en modo de ruta externa. Utilice `install agent --no-wireguard` en los workers que carecen del módulo del kernel, para que el instalador pueda verificar los requisitos previos antes de la primera unión.

Para adoptar nodos ya registrados, verifique que cada uno se mapee correctamente a la instancia de proveedor deseada antes de aplicar la "taint" de inicialización. El CCM inicializa nodos "tainted". Planifique el cambio de propiedad antes de crear los Servicios de Balanceador de Carga. Para revertir, elimine los Servicios de Balanceador de Carga gestionados externamente mientras el CCM pueda seguir comunicándose con el proveedor, espere a que sus finalizadores limpien los recursos del proveedor, y verifique que los recursos del proveedor hayan desaparecido antes de restaurar el propietario original. [Propiedad del servicio](networking.md)

## Validación local de la especificación 12

La configuración local utiliza la imagen de Hetzner Cloud CCM v1.37.0 con el mismo hash (digest) que el perfil de la nube. La capa local ejecuta CCM en la red del host del servicio API y establece `HCLOUD_ENDPOINT=http://127.0.0.1:18442/v1`. La prueba de doble vinculación solo se conecta a la dirección de retorno (loopback) de ese host y solo acepta el token sintético del fixture. Las configuraciones de proxy HTTP y HTTPS de CCM también apuntan allí. El doble rechaza las solicitudes de proxy. Para arrancar los hosts y obtener los controladores y las imágenes "pinned", se requiere acceso a los hosts de artefactos públicos. [Configuración del punto final del proveedor](https://github.com/hetznercloud/hcloud-cloud-controller-manager/blob/v1.37.0/hcloud/cloud.go) · [Fixture local](../../compat/fixtures/spec12/hetzner-ccm/check-local.py)

Desde la raíz del repositorio, utilice el [harnes de VM local de Spec 12](specs/12-workflow-baseline.md) y un binario de Linux construido a partir del candidato. Cada ejecución comienza con nuevas VMs y utiliza su kubeconfig y UID de API dedicado. El perfil local espera que los nodos `lk1`, `lk2` y `lk3` del harness se encuentren en las direcciones `192.168.77.81–83`.

```bash
export LITEK8S_BIN=/absolute/path/to/candidate-linux-litek8s
mkdir -p target
export BENCH_WORK="$(mktemp -d "$PWD/target/spec12-ccm-vms.XXXXXX")"
export SPEC12_BUNDLED_OPTIONS="--cloud-provider=external --pod-routes-owner=bundled --loadbalancer-owner=external"
bench/spec12-cluster.sh up
python3 compat/fixtures/spec12/hetzner-ccm/check-local.py --output "$BENCH_WORK/results"
bench/spec12-cluster.sh down
```

El ejecutor verifica que el taint inicial impida programar los Pods de eco.
Después comprueba los ID del proveedor, el tipo de instancia, la región,
la zona y las direcciones que configura el CCM, así como la eliminación
del taint. Se comprueba que los UID Node y los CIDR Pod sobreviven a la inicialización. El doble registra el UID Service del balanceador de carga, los objetivos del servidor y el destino TCP NodePort. El ejecutor solicita `/hostname` de cada destino configurado en la LAN invitada y verifica que las respuestas provinieron de los Pods de eco. Comprueba la anotación IP proporcionada en los tres Nodes iniciales. Con CCM detenido, registra una condición de controlador de ruta en `lk2` y detiene el agente hasta que expira su Lease. Se comprueba que las condiciones de kubelet se conviertan en `Unknown` mientras la condición de ruta permanece intacta. Reinicia el agente y verifica la renovación del Lease nuevo, el estado de la nube y la ruta sin cambios, el estado estable de Service y el tráfico NodePort restaurado.

El ejecutor elimina el espacio de nombres de la carga de trabajo con CCM detenido y verifica que el espacio de nombres y su Servicio se estén eliminando. Reinicia CCM mientras el proveedor devuelve HTTP 503 para la eliminación del balanceador de carga. Espera un intento de eliminación del proveedor y verifica que el Servicio aún tiene su finalizador de limpieza y que el objeto del proveedor aún existe. La restauración de la eliminación en el doble permite que CCM intente y elimine el objeto del proveedor mediante el UID del Servicio, y luego Kubernetes finaliza la eliminación tanto del Servicio como del espacio de nombres. El directorio de resultados conserva el manifiesto renderizado, instantáneas de la API, respuestas de destino y los registros del proveedor y CCM. En caso de fallo, inspecciona estos resultados antes de apagar los invitados. Utiliza un directorio "scratch" limpio para la siguiente ejecución.

La dirección de entrada sintética es un valor de estado. Las comprobaciones de tráfico se conectan a los NodePorts registrados de los nodos de invitado. Esta cualificación abarca las rutas de Pod agrupadas y los datos de la capa de red del servicio, las solicitudes de API del controlador publicado y el estado del proveedor de la doble. Para la entrada pública, las comprobaciones de salud del proveedor, la limpieza de recursos en la nube reales y la programación de rutas de Pod externas, se requiere evidencia separada. La reproducción nativa a continuación complementa la ejecución local con el reemplazo estratégico de listas de direcciones, la preservación de finalizadores no relacionados, la eliminación de simulaciones y la reutilización de NodePort.

Ejecuta las pruebas simuladas de proveedores HTTP sin invitados.

```bash
python3 -m unittest discover -s compat/fixtures/spec12/hetzner-ccm
```

## Perfil desechable de Hetzner Cloud

La configuración utiliza Hetzner Cloud CCM **v1.37.0** con el archivo `ccm.yaml` publicado, y verifica tanto el checksum del manifiesto de la versión como el digest de la imagen multi-arquitectura. El proveedor lista esta versión para Kubernetes 1.33. Se ejecuta con las rutas de Cloud Routes deshabilitadas, rutas de Pod WireGuard integradas, y balanceadores de carga gestionados por Hetzner, accesibles a través del proxy NodePort integrado. [Publicación del proveedor](https://github.com/hetznercloud/hcloud-cloud-controller-manager/releases/tag/v1.37.0) · [Política de versiones del proveedor](https://github.com/hetznercloud/hcloud-cloud-controller-manager/blob/v1.37.0/docs/reference/version-policy.md)

Utilice un proyecto de Hetzner Cloud desechable con dos servidores Linux IPv4 en `fsn1`, un servidor API con un nodo local y un trabajador, además de una cuota para un balanceador de carga `lb11`.  Asigne la opción `--node-name` a cada servidor de Hetzner Cloud. Utilice las direcciones IPv4 de los nodos que sean accesibles por los objetivos públicos del balanceador de carga del proveedor, y permita el tráfico TCP NodePort desde el balanceador de carga. Permita el tráfico UDP 51820 entre los nodos, TCP 6443 desde el worker y el cliente de prueba, y acceso saliente para CCM y descargas de imágenes. El proyecto requiere un token de API de lectura/escritura entregado como `kube-system/hcloud` con la clave `token`.

Inicie el servidor con `--cloud-provider=external --pod-routes-owner=bundled --loadbalancer-owner=external` y `--runtime=crun`.  Añada el worker con `--runtime=crun` y el token del agente del servidor. Mantenga WireGuard y el plano de datos del servicio agrupado habilitados. El servidor y el worker deben reportar la falta de inicialización de la etiqueta (taint) antes de la instalación de CCM. Un Pod de carga de trabajo normal debe esperar a ser programado.

Desde la raíz del repositorio, apunte kubectl al kubeconfig desechable dedicado y renderice el CCM antes de aplicarlo. Utilice un archivo de token proporcionado por el operador con permisos restringidos. La representación solo obtiene el manifiesto de liberación pública.

```bash
fixture=compat/fixtures/spec12/hetzner-ccm
k() { kubectl --kubeconfig "${PIECE12_KUBECONFIG:?}" "$@"; }
bash "$fixture/render.sh" > "${PIECE12_OUTPUT:?}/ccm.yaml"
k -n kube-system create secret generic hcloud --from-file="token=${HCLOUD_TOKEN_FILE:?}"
k apply -f "$PIECE12_OUTPUT/ccm.yaml"
k -n kube-system rollout status deployment/hcloud-cloud-controller-manager --timeout=180s
k get nodes -o json
k apply -f "$fixture/workload.yaml"
k -n spec12-hetzner-ccm rollout status deployment/echo --timeout=180s
k -n spec12-hetzner-ccm get service echo -o json
```

Verifique que ambos ID de los nodos sean ID con el prefijo `hcloud://` para los servidores deseados. Registre el tipo de instancia, las etiquetas de topología, las direcciones, los CIDR de los Pods y la ausencia de la etiqueta de bootstrap. Registre el UID del Servicio, el NodePort, la IP de entrada y el finalizador `service.kubernetes.io/load-balancer-cleanup`. Solicite `http://<ingress-ip>/hostname` desde fuera del cluster y verifique la respuesta de eco. La anotación `fsn1` en `workload.yaml` controla la ubicación del Load Balancer.

Descongele la implementación de CCM a cero, espere a que su Pod finalice, reinicie el agente trabajador y verifique que los campos del nodo guardados y la eliminación de las etiquetas sobrevivan. Asegúrese de que la IP de entrada existente siga respondiendo y que el estado del servicio permanezca estable. Elimine el comando `echo` con `--wait=false` durante la interrupción. Debe permanecer en estado de eliminación con el finalizador de limpieza. Vuelva a escalar la misma implementación de CCM a uno, espere a que esté disponible y espere a que `service/echo` desaparezca. En Hetzner Cloud, verifique que el balanceador de carga identificado por `hcloud-ccm/service-uid=<service-uid>` ha desaparecido. Elimine el espacio de nombres de prueba y elimine los recursos de CCM y su Secreto solo después de confirmar la limpieza del proveedor. Desmantele los recursos del proyecto desechable al final.

## Comparación en hardware nativo

Ejecuta [check-api.py](../../compat/fixtures/spec12/hetzner-ccm/check-api.py) contra una API de bucle local fresca para cada construcción. Esto reproduce la actualización de Node y la parche de dirección estratégica del controlador v1.33.13, así como la secuencia de añadir, eliminar y recuperación del finalizador de Servicio. Utiliza un archivo de token de prueba sintético y un `LITEK8S_HOME` aislado para cada proceso litek8s. Un `kube-apiserver` nativo puede ejecutarse con etcd de bucle local desechable y su CA TLS. [Controlador de Node](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/cloud-provider/controllers/node/node_controller.go) · [Ayuda para parche de Node](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/component-helpers/node/util/status.go) · [Ayuda para parche de Servicio](https://github.com/kubernetes/kubernetes/blob/v1.33.13/staging/src/k8s.io/cloud-provider/service/helpers/helper.go)

Utilice la referencia fija Spec 12 `9957e58db63f89eb5461bc0b66014456870ce702` como control acumulativo. Utilice `c7b7fcb5398daf674e86fad18e55f5d0802703eb` con `--loadbalancer-owner=external` como control específico. Compare ambos con la versión candidata de Piece 12 y la Kubernetes `v1.33.13` estándar. Para el rendimiento, compare el perfil de compilación nativo idéntico contra ambos controles, utilizando `bench/perf-compare.sh --pairs 3 <sha>` y un directorio `CARGO_TARGET_DIR` local. Verifique el uso de CPU y RSS del proceso API inactivo con opciones e igual número de nodos idénticos, y mida la secuencia de solicitudes CCM contra la versión candidata y la API estándar. El perfil de VM desechable cubre el plano de datos de Pod de Linux y el proceso CCM contra el proveedor. Utilice el perfil de nube desechable para la convergencia real del proveedor y la limpieza de recursos.
