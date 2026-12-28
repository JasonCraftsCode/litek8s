# Cómo contribuir a litek8s

Gracias por probar litek8s. Los reportes de bugs, las brechas de compatibilidad
("este chart / comando de kubectl funciona en k3s pero no aquí") y los arreglos
pequeños son las contribuciones más útiles en este momento. Para cualquier cosa
más grande, abre primero un issue para que acordemos el enfoque.

Al contribuir aceptas que tu contribución se licencia bajo la Apache License 2.0
(la licencia del proyecto, ver [LICENSE](../../LICENSE)), como lo describe la
sección 5 de la licencia.

## Usar litek8s vs. desarrollarlo

Mantén las dos cosas separadas en tu máquina. **Usa** litek8s desde un release
(`brew install jairoFernandez/tap/litek8s` o install.sh): sus clusters,
`~/.litek8s/docker.sock` y los contextos
`litek8s-<cluster>` son los tuyos. **Desarróllalo** con `dev/lk`, que ejecuta el
binario de este checkout (lo recompila cuando hay un archivo
fuente más nuevo) con `LITEK8S_HOME=~/.litek8s-dev`: su propia VM de desarrollo,
clusters, socket de Docker, configuración, kubeconfig y contextos
`lkdev-<cluster>`. Un build hecho desde un checkout lo indica:
`litek8s --version` y el encabezado de la UI muestran `DEV <commit>` y el
`LITEK8S_HOME` en uso.

```bash
dev/lk build-vm                      # the macOS dev VM's guest from this checkout
eval "$(dev/lk env)"                 # its DOCKER_HOST and KUBECONFIG in this shell
dev/lk dev up && dev/lk ui           # a cluster of the checkout's build, next to the release's
```

Los detalles, el primer guest en un Mac nuevo y el `dev/stable.sh` fijado, en
[docs/develop-without-docker.md](develop-without-docker.md#usar-litek8s-vs-desarrollarlo).

## Compilar

Usa Rust estable (≥ 1.90) y `dev/cargo` desde el repositorio. En Linux, el
script selecciona el target estático con musl para x86_64 o ARM64. En un
host GNU/Linux, instala `musl-gcc` (`sudo apt-get install musl-tools` en
Debian o Ubuntu) y ejecuta `rustup target add "$(dev/cargo --print-target)"`.
En Alpine, instala `musl-dev gcc g++ make perl`.

```bash
dev/cargo build                      # depuración
dev/cargo build --release            # perfil de release
```

Las compilaciones de release usan Rust 1.100.1. La [imagen de Linux](../../dev/release/rust-musl-image)
fija ambas arquitecturas del servidor. Los binarios de release para Linux usan
`codegen-units = 1` y `opt-level = "s"`. El [script de compilación de Dragonball](../../dev/microvm/build-vmm.sh)
fija estos valores por separado porque compila en el workspace de Kata.

Los builds de release, benchmarks y del guest de Linux usan
`pgo/<target de Rust>.profdata` si el archivo está en el repositorio.
Para ordenar las funciones más usadas del servidor al enlazar, instala Python
3.9 o posterior y ejecuta `rustup component add llvm-tools-preview`. Los
contenedores de compilación instalan estas herramientas automáticamente.
Genera el perfil con la misma revisión, target y toolchain de Rust que el release.
La [guía de PGO](../../bench/PGO.md) describe cómo medir el consumo de
recursos entre revisiones.

En macOS, `litek8s dev up` también necesita el guest de la VM de desarrollo (un
build estático de litek8s para Linux más un kernel y un userland de Alpine):

```bash
dev/lk build-vm                      # needs a Docker API for the musl build
```

Para eso no necesitas Docker ni OrbStack: un litek8s fijado puede proveer la
API de Docker ([docs/develop-without-docker.md](develop-without-docker.md)).

### Componentes opcionales

El binario `litek8s` incluye por defecto MCP, la API Docker Engine y un
comando `ui` que ejecuta `litek8s-ui` desde el mismo directorio. Los paquetes
de distribución incluyen ambos ejecutables. Compílalos por separado para
mantener las dependencias de terminal fuera de la compilación del servidor.

```bash
dev/cargo build --release --bin litek8s
dev/cargo build --release --features ui-client --bin litek8s-ui
```

Usa `--no-default-features` para obtener un servidor mínimo, o selecciona
`docker`, `mcp` y `ui-launcher` según lo que necesites. Añade `--features tui`
para integrar la TUI en el ejecutable principal. Ejecuta
`dev/cargo test --features ui-client` para incluir las pruebas de la TUI.

En Linux, `dev/cargo` compila el monitor de contenedores como un ejecutable
independiente llamado `litek8s-shim`. En AMD64, `litek8s` también se ejecuta
dentro de las microVM como servicio del invitado. El monitor de máquinas
virtuales se ejecuta por separado en el host como `litek8s-microvm-vmm`.

La TUI independiente acepta las mismas opciones que `litek8s ui`. Para operar
los clústeres de desarrollo locales, busca el ejecutable `litek8s` en su
propio directorio y luego en `PATH`. La opción `docker` controla el servidor
de la API. Los clientes pueden seguir usando un motor Docker externo. Para
una VM de desarrollo en macOS, pasa las mismas opciones de Cargo a
`dev/vm/build-guest-binary.sh` al compilar su binario Linux.

## Pruebas

```bash
dev/cargo test                       # pruebas unitarias y de API
dev/cargo nextest run --features ui-client --profile ci   # pruebas en paralelo, como en CI
dev/cargo test discovery_and_default_objects    # una prueba
dev/cargo clippy --features ui-client --all-targets -- -D warnings
cargo fmt
```

- `tests/kube_apiserver.rs`, `tests/audit.rs`, `tests/mcp.rs`, `tests/obs_api.rs` y
  `tests/ha.rs` corren el API server dentro del proceso y no necesitan Docker.
- Las pruebas unitarias viven junto al código (`#[cfg(test)]`). La interfaz de
  terminal se prueba con el TestBackend de ratatui a 80x24 (`src/ui/tests.rs`).
- El código del runtime crun y del sandbox rootless solo corre en Linux;
  `bench/vm.sh` arranca una VM de Ubuntu para probarlo desde un Mac.

Mantén las pruebas activas salvo que se pida explícitamente ignorarlas. Si una
prueba requiere un entorno específico, inclúyela solo en el entorno adecuado.
La ejecución debe fallar con un mensaje claro si falta la preparación necesaria
o se ejecutan menos pruebas de las previstas.

El [flujo manual de integración en Linux](../../.github/workflows/kubernetes-integrations.yml)
ejecuta dos grupos adicionales fuera de las pruebas predeterminadas de Cargo y nextest.

- En un sistema Linux desechable, `bench/fixture-tests.sh mounts` ejecuta las
  pruebas de volúmenes de imagen y montajes bind de CSI. Requiere jq y util-linux.
  Compila con el usuario actual y usa `sudo -n` cuando hace falta para ejecutar
  el binario de pruebas en un espacio de nombres de montaje privado con `CAP_SYS_ADMIN`.
- El [entorno de cifrado de etcd](etcd-encryption.md) ejecuta tres pruebas de
  reescritura tras preparar un servidor mTLS desechable e importar los datos de
  prueba. Ejecuta `bench/etcd-encryption-e2e.sh encrypted /ruta/absoluta/a/litek8s`.

## Corpus de compatibilidad

La vara para medir si "se comporta como Kubernetes" es el corpus de
[compat/](../../compat/README.md): flujos de kubectl y de Helm en los niveles
L0 a L4. Un cambio en el API server, los controladores o el agente de nodo debe
mantenerlo al 100 %:

Usa un cluster desechable del checkout. Selecciona su kubeconfig antes de
arrancar para evitar que un `KUBECONFIG` existente apunte a otro cluster.

```bash
eval "$(dev/lk env)"
dev/lk dev up --name compat
kubectl config current-context      # lkdev-compat
compat/run.sh --tiers L0,L1
compat/run.sh
compat/baseline-k3d.sh
```

Necesitas kubectl, perl, python3 y Helm para L4. Los casos nuevos deben
pasar en k3s con k3d. Para la suite oficial, apunta `KUBECONFIG` al cluster
desechable de prueba y ejecuta `compat/conformance.sh --target litek8s`.
Consulta `compat/conformance.sh --help` para ver las versiones de la suite y
las opciones de validación. [Resultados](../../compat/CONFORMANCE.md)

### Pruebas de Kubernetes fuera de la suite de conformidad

Las [selecciones de v1.37.3](../../compat/conformance-data/nonconformance-v1.37.3.json)
fijan los nombres exactos de las pruebas originales. P0 cubre el control de
acceso, el aislamiento, la retención de datos, la disponibilidad y las
regresiones confirmadas. P1 cubre el uso habitual de la API y la CLI, las
sondas, el tráfico de Services, la planificación y la asignación de
dispositivos. Los casos que fallan siguen en la selección mientras se
investigan. Mantén los resultados de cada perfil separados de los
[462 casos de conformidad](../../compat/CONFORMANCE.md) y del corpus de Helm.

Consulta las opciones con `compat/conformance.sh --help`. Para obtener un
inventario sin cluster, ejecuta
`compat/conformance.sh --non-conformance bundled-access --list-only`.
El ejecutor verifica el inventario completo, incluidos los 2744 nombres
fuera de la suite de conformidad, y comprueba la selección paralela y en
serie mediante una simulación. Cada caso figura una vez en `inventory.csv`.
Una columna de prioridad vacía indica que ninguna suite con esa prioridad
seleccionó el caso.

Usa un cluster nuevo de tres nodos por perfil. Define `LITEK8S_BIN` con
la ruta absoluta del binario de Linux y `BENCH_IMAGE_SHA256` con el hash
de la imagen de Ubuntu según la [guía de VM](../../bench/SPEC13-FOOTPRINT.md).
Reserva un puerto de LAN exclusivo. El ejecutor comprueba el UID del cluster
antes de empezar. Este ejemplo de Bash ejecuta la suite de acceso.

```bash
(
  set -eu
  export BENCH_WORK="$(mktemp -d)" BENCH_LAN_PORT=47860
  export SPEC12_PROFILE=bundled KUBECONFIG="$BENCH_WORK/spec12.kubeconfig"
  bench/spec12-cluster.sh up
  trap 'bench/spec12-cluster.sh down' EXIT
  bench/spec13-conformance-driver.sh "$BENCH_WORK/access" \
    --non-conformance bundled-access --seed 137003 --nodes 1
)
```

| Suite | Configuración antes de crear el cluster |
| --- | --- |
| `bundled-*` | `SPEC12_PROFILE=bundled`, nodos pequeños, crun, red y almacenamiento local integrados |
| `containerd` | `SPEC12_PROFILE=containerd`, CRI y CNI externos, sin pruebas del proveedor de políticas |
| `csi`, `csi-lifecycle`, `csi-conflict` | `SPEC12_PROFILE=csi SPEC12_CSI_DEFAULT=1`, controlador hostpath registrado como único aprovisionador predeterminado |
| `dra` | `SPEC12_PROFILE=bundled`, asignación y liberación en el plano de control con dispositivos simulados y sin plugin de nodo |
| `csi-absent` | `SPEC12_PROFILE=bundled`, conserva local-path como predeterminado y deja sin instalar el controlador CSI de la prueba |

Usa nodos Linux nuevos y compatibles con la configuración predeterminada
de CSI, DRA y plugins de dispositivos. Las ejecuciones reales requieren el
`KUBECONFIG` explícito del cluster de prueba. Comprueban las capacidades
negociadas, el estado de los nodos, el runtime, la clase de almacenamiento
predeterminada y los inventarios de controladores. Para comparar con un
binario anterior al cambio, consulta la [especificación 18](specs/18-event-driven-reconciliation.md).
La suite falla si falta un requisito, se omite un caso, falta un
resultado, se duplica
un resultado o falla una prueba o proceso. Guarda `report/cases.csv`,
`report/run.json`, `report/selection.json` y los archivos JUnit de cada
intento. Usa una ruta de salida nueva para cada repetición. Conserva los
registros originales en privado porque las pruebas pueden imprimir
credenciales. Consulta el [informe de casos](../../compat/NONCONFORMANCE.md).

### Las 2744 pruebas fuera de conformidad

El [catálogo de casos](../../compat/nonconformance-catalog-v1.37.3.csv)
incluye todos los nombres de la versión oficial v1.37.3 fuera de
conformidad. Los identificadores empiezan en cero según el orden de los
nombres y solo sirven para esta versión. El [informe de cobertura](../../compat/NONCONFORMANCE.md)
explica los requisitos y distingue los diagnósticos de las suites
periódicas. Consulta el catálogo localmente o compruébalo con un inventario
nuevo sin usar un cluster.

Usa `--bundled-pass` para consultar los éxitos registrados en Linux x86_64
con crun, la red integrada y el almacenamiento local. Incluye nodos más
grandes y zonas adicionales. `--profile bundled` selecciona el entorno
original con cualquier resultado. Usa `--setup` para agrupar por despliegue y
`--extension` para buscar la integración usada o propuesta. Consulta
`setup_note` y `requirement` antes de ejecutar las pruebas. Una extensión
puede formar parte del entorno sin ser imprescindible para el comportamiento.
Un fallo puede requerir una corrección en litek8s.

El CSV marca `bundled_pass` como `yes` o `unproven`. Usa `--setup bundled`
para las pruebas con componentes incluidos, entre ellas las de DRA sin
plugin de nodo y las de CSI con controlador ausente. Las que requieren un
controlador siguen en `--setup extension`. `--status` y el resumen conservan
el resultado original de `x86_64`. Usa `assessed_outcome` al exportar para
excluir el éxito local sin verificar del caso de aprovisionamiento 1534.
Los filtros solo se aplican a consultas del catálogo. Usa identificadores
explícitos para seleccionar pruebas en vivo y comprobar los informes.

```bash
python3 compat/nonconformance_catalog.py
python3 compat/nonconformance_catalog.py --bundled-pass --priority P0 --csv
python3 compat/nonconformance_catalog.py --setup bundled --csv
python3 compat/nonconformance_catalog.py --extension 'CSI hostpath' --csv
python3 compat/nonconformance_catalog.py --profile bundled --priority P0 --status failed --csv
python3 compat/nonconformance_catalog.py --sig storage --csv
(
  set -eu
  out=$(mktemp -d)
  compat/conformance.sh --list-only --focus '.*' --skip '\[Conformance\]' \
    --seed 137003 --nodes 1 --out "$out/all"
  python3 compat/nonconformance_catalog.py --check-inventory "$out/all"
)
```

Para un diagnóstico, consulta los requisitos con `--ids 181 --csv` y
usa el entorno desechable indicado. Con la configuración del binario y de
la imagen del ejemplo anterior, estos comandos comprueban la admisión por nodo.
Conserva el último comando. Compara JUnit y los códigos
de salida con los identificadores solicitados y falla si se omite o falta
un caso o cambia la selección. El verificador comprueba el informe.
El operador debe verificar el entorno y el binario.

```bash
(
  set -eu
  export BENCH_WORK="$(mktemp -d)" BENCH_LAN_PORT=47860
  export SPEC12_PROFILE=bundled KUBECONFIG="$BENCH_WORK/spec12.kubeconfig"
  bench/spec12-cluster.sh up
  trap 'bench/spec12-cluster.sh down' EXIT
  ids=181
  focus=$(python3 compat/nonconformance_catalog.py --ids "$ids" --focus)
  bench/spec13-conformance-driver.sh "$BENCH_WORK/admission" \
    --focus "$focus" --seed 137003 --nodes 1
  python3 compat/nonconformance_catalog.py --ids "$ids" \
    --check-live "$BENCH_WORK/admission/report"
)
```

## Nodos pequeños

Para los benchmarks de Linux y las pruebas e2e de Kubernetes con los
componentes integrados, asigna por nodo 1 vCPU, 512 MiB de RAM, un disco
de sistema de 8 GiB y otro de datos de 8 GiB. Usa `bench/run.sh kube-crun`
con builds de release equivalentes. Conserva los datos crudos de PSS,
memoria de cgroups, `MemAvailable` del guest, CPU en reposo y tiempo hasta
que los pods estén listos. [Detalles](../../bench/SPEC13-FOOTPRINT.md). Para los
microbenchmarks locales y las pruebas de carga de la API dentro del proceso,
consulta las [pruebas de rendimiento](../../bench/PERF.md).

## Pull requests

- Limita cada PR a un solo cambio, con pruebas donde el código las tenga.
- Ejecuta `cargo fmt`, `dev/cargo clippy --features ui-client --all-targets -- -D warnings` y
  `dev/cargo test`. [CI](ci.md#ci-del-propio-litek8s) usa nextest en Linux
  y macOS, y prueba L0/L1 y los ejemplos de GitHub Actions en Linux.
- Las afirmaciones sobre rendimiento vienen con números y con cómo se midieron;
  los harnesses están en [bench/](../../bench/).
- Los comentarios y la documentación dicen qué hace el código y por qué, en
  oraciones simples.
- Guarda las guías y especificaciones en inglés en `docs/` y sus
  traducciones en `docs/es/` con las mismas rutas relativas. La traducción de la guía de contribución
  está en `docs/es/contributing.md`. Actualiza a la vez los comandos,
  valores predeterminados y enlaces. Registra las guías nuevas en
  `web/docs.manifest.mjs` y sigue las [instrucciones para compilar el sitio
  y comprobar los enlaces](../../web/README.md).

## Releases

Con las credenciales de Apple configuradas, el workflow también genera un
[instalador firmado y notarizado](install.md#firma-del-instalador-de-macos).

Un tag `v*` que coincide con la versión de `Cargo.toml` ejecuta
[.github/workflows/release.yml](../../.github/workflows/release.yml): binarios
estáticos para Linux (x86_64, aarch64), el binario arm64 de macOS (firmado
ad-hoc con el entitlement de Virtualization) con el guest de la VM de
desarrollo, y `SHA256SUMS`, adjuntos a un release en borrador. Ejecutar el
workflow a mano compila los mismos archivos como artifacts sin publicar un
release.
