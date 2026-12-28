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

### Punto de control

En `39f851cb` **pasaron 19 de 23 ID distintos**. Fallaron cuatro (412,
415, 417 y 448) y siguen bajo investigación. Los otros 2721 no tienen
intentos en vivo con esta compilación. **Siguen abiertos 2725**. No
hubo omisiones, casos ausentes, reintentos ni exclusiones aceptadas.
Los resultados de compilaciones anteriores, las comparaciones con
Kubernetes y los controles independientes quedan fuera del recuento.
No se ha repetido la batería de conformidad de 462 casos.

La **siguiente ejecución** es B06 en Fedora sin carga con la compilación
verificada. Ejecutar 343 (Cluster) y 344 (Local) por separado. Registrar
los éxitos HTTP por despliegue frente al umbral del 95 %, la
disponibilidad, la composición de EndpointSlice, la presión de CPU y la
latencia de la API. Repetir la batería recurrente de cambios de recursos
y la cobertura anterior de B01–B11 con la futura versión candidata.

Para B12 ejecutar 112 por separado al menos tres veces en cada plataforma
disponible. Capturar respuestas de desalojo, presión de CPU, latencia de
la API y el presupuesto en cada solicitud. Comparar el número deseado
del ReplicaSet con los Pods coincidentes, listos y en terminación. El
[controlador de presupuestos](../../../src/kube/controllers/misc.rs)
calcula el porcentaje a partir de los Pods activos coincidentes.
Comprobar si la diferencia afecta a la decisión antes de atribuir un fallo
a la carga. Continuar con B13–B16 y los controles ampliados del plan.
