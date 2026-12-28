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

### Punto de control

En `03161dfc` **pasaron 31 ID de diagnóstico distintos** en 32 ejecuciones
satisfactorias. Dos ID fallaron y siguen en investigación. Otros 2711 no
se han ejecutado en vivo en esta compilación. **Quedan 2713 abiertos**.
No se aceptó ninguna omisión ni exclusión. Los controles de conformidad
y las comparaciones de referencia se contabilizan aparte. No se repitió
el requisito de publicación de 462 casos.

La **siguiente ejecución** corresponde a B06 en un host Fedora sin carga. Ejecute 343
(Cluster) y 344 (Local) por separado con la misma compilación verificada.
Registre por actualización las solicitudes HTTP, los endpoints, la
disponibilidad y la presión de CPU. La prueba fijada exige al menos un
95 % de éxito en cada actualización. Si el host sigue ocupado, continúe
con B08 (665, 738, 739) en invitados separados cuando haya capacidad.
Mantenga B07 abierto para verificar la autorización y los métodos indicados.
