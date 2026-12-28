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
