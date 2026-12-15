# Instalación

macOS (Apple silicon) y Linux (x86_64, aarch64), con Homebrew:

```bash
brew install jairoFernandez/tap/litek8s
```

o con el script de instalación:

```bash
curl -fsSL https://raw.githubusercontent.com/jairoFernandez/litek8s/main/install.sh | sh
```

El script descarga el último release para tu sistema operativo y arquitectura,
verifica su SHA-256 e instala `litek8s` y `litek8s-ui` en `~/.local/bin` (en macOS también el
kernel guest y la imagen raíz de la VM de desarrollo en
`~/.local/share/litek8s/vm`). Opciones: `LITEK8S_VERSION=v0.1.0`,
`LITEK8S_INSTALL_DIR=/usr/local/bin`. O descarga un archivo desde la
[página de releases](https://github.com/jairoFernandez/litek8s/releases) y
verifícalo contra `SHA256SUMS`.

## Firma del instalador de macOS

Cuando el publicador configura Developer ID y las credenciales de Apple,
el release incluye un paquete `.pkg` firmado y notarizado. Antes de
instalarlo, sustituye `VERSION` por la versión descargada y verifica
la firma y el ticket.

```sh
package=litek8s-VERSION-darwin-arm64.pkg
pkgutil --check-signature "$package"
spctl --assess --type install --verbose "$package"
xcrun stapler validate "$package"
```

## Verificar un release

Cada archivo de un release lleva una
[artifact attestation](https://docs.github.com/actions/security-for-github-actions/using-artifact-attestations)
firmada: la procedencia del build (SLSA: el workflow, commit y tag que lo
construyeron, firmada con Sigstore) y un SBOM CycloneDX de los crates de
Rust del binario, también adjunto al release como
`litek8s-<versión>.cdx.json`. Con la [GitHub CLI](https://cli.github.com)
con sesión iniciada:

```bash
gh attestation verify litek8s-v0.2.23-linux-x86_64.tar.gz --repo jairoFernandez/litek8s
```

o que lo haga el script de instalación (falla si la verificación falla):

```bash
curl -fsSL https://raw.githubusercontent.com/jairoFernandez/litek8s/main/install.sh | LITEK8S_VERIFY=1 sh
```

`--predicate-type https://cyclonedx.org/bom` verifica la attestation del
SBOM en vez de la procedencia. Los releases anteriores a v0.2.23 solo tienen
checksums.

En Linux, los clusters de desarrollo corren rootless y necesitan `crun`,
`uidmap`, `passt` (o `slirp4netns`), `iproute2` e `iptables`: `litek8s dev setup`
lo revisa todo y dice qué falta ([dev.md](dev.md#qué-necesita)), y
`sudo "$(command -v litek8s)" dev setup` instala los paquetes que faltan (la
ruta completa porque el PATH de sudo deja fuera `~/.local/bin`).
macOS no necesita nada más: ni Docker Desktop, ni Lima, ni sudo.

Correrlo como servicio en servidores Linux (`litek8s install server|agent`,
también por SSH) está en [clusters.md](clusters.md); registries privados y
mirrors para sus nodos (`--registries registries.yaml`), en
[registries.md](registries.md).

Autocompletado del shell: Homebrew lo instala; si no, `litek8s completion zsh`
(o bash, fish, powershell, elvish) imprime el script, p. ej. `source <(litek8s
completion zsh)` en `~/.zshrc`.

En Linux, clona el repositorio, instala las
[dependencias de compilación con musl](contributing.md#compilar) y ejecuta
`dev/cargo install --path . --locked --target "$(dev/cargo --print-target)"`.
En macOS, `cargo install litek8s --locked` compila el binario del host. Añade
`--features ui-client` a cualquiera de los dos comandos de instalación para
incluir la TUI independiente. Para
usar `litek8s dev`, prepara el guest de la VM según [dev.md](dev.md).
