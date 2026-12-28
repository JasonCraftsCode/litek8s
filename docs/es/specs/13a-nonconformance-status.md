# Especificación 13a · Resultados del diagnóstico de Kubernetes v1.37.3

[Punto de control](#punto-de-control) · [English](../../specs/13a-nonconformance-status.md) · [Catálogo fijado](../../../compat/nonconformance-catalog-v1.37.3.csv)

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

### Punto de control

En `a14df2be` **pasaron 43 ID distintos en 46 ejecuciones** en dos
clústeres con configuración integrada. Fueron los 19 casos de disponibilidad,
11 de planificación, 145, 0–7 y 82–85. Se ejecutó 112 tres veces y
3 dos veces. No hubo casos seleccionados fallidos u omitidos, repeticiones
imprevistas ni exclusiones aceptadas. **Quedan abiertos 2701 ID** sin
resultado en vivo en esta compilación. Las ejecuciones anteriores, las
comparaciones con Kubernetes y los controles adicionales no suman éxitos.
Los cuatro controles de conformidad se ejecutaron en `50e1cbd7`. Sigue
pendiente la ejecución completa de los 462 casos de conformidad.

La **siguiente ejecución** es B06 cuando Fedora esté en reposo.
Ejecutar 343 (Cluster) y 344 (Local) por separado en invitados pequeños
verificados. Medir el porcentaje de éxito de HTTP por despliegue frente
al umbral del 95 %, la disponibilidad, la pertenencia a EndpointSlice,
la presión de CPU y la latencia de la API.

Si la comprobación de capacidad sigue fallando, continuar con **B15**
en invitados nuevos con la configuración integrada y sin instalar un
controlador CSI. Los [casos de Kubernetes](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/storage/csimock/csi_volume_limit_scaling.go#L45-L145)
usan un volumen vinculado. Verificar la asignación del Pod cuando el
CSIDriver omite `preventPodSchedulingIfMissing` (1120) y cuando no hay
objeto CSIDriver (1121). Con el campo en true (1122), comprobar el nombre
del controlador ausente y el motivo en el evento `FailedScheduling`.
El [planificador](../../../src/kube/controllers/scheduler.rs) exige
actualmente el registro para cada volumen CSI vinculado. Comparar la
asignación con Kubernetes y conservar las comprobaciones de topología,
conexión y montaje.

Para **B16** empezar por 59 y verificar el consumo de cuota de dispositivos.
En 965–967 comprobar la asignación antes de probar las escrituras de
estado de cada identidad. Repetir B01–B11 en el candidato final, incluidas
la batería recurrente de redimensionamiento y los [casos de Services
pendientes](#comportamiento-de-services-pendiente) 412, 415, 417 y 448.
