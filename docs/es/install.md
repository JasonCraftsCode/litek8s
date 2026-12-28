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

## Fijar una política de host sin conexión

Usa un script de instalación verificado por separado y un binario de
confianza de litek8s que admita `trust-install`. El operador comprueba
primero la procedencia y el SBOM y aprueba un archivo de distribución
concreto y cada fichero que se instalará. Los campos de evidencias guardan
referencias. El verificador comprueba la firma del operador y los hashes
sin descargar esas referencias.

Guarda este ejemplo como `policy.json` y sustituye los marcadores. Usa
segundos Unix para el vencimiento y hexadecimal en minúsculas para SHA-256
y la clave pública Ed25519 de 32 bytes sin cabecera. Indica la plataforma
exacta (`linux-x86_64`, `linux-aarch64` o `darwin-arm64`). Incluye todos
los ficheros de `bin/` y `share/`, entre ellos el VMM, kernel, imagen raíz,
initrd, lista de paquetes y manifiesto del guest si se distribuyen.

```json
{
  "revision": "release-7",
  "expires": 1800000000,
  "signer": "<PUBLIC_KEY_HEX>",
  "host": {
    "platform": "linux-x86_64",
    "version": "v0.2.29",
    "bundle": "sha256:<ARCHIVE_HASH>",
    "provenance": "file:///evidence/release-7.intoto.jsonl",
    "sbom": "file:///evidence/release-7.cdx.json",
    "files": {
      "bin/litek8s": "sha256:<BINARY_HASH>",
      "bin/litek8s-ui": "sha256:<UI_HASH>",
      "bin/litek8s-shim": "sha256:<SHIM_HASH>"
    }
  }
}
```

Firma los bytes exactos sin conexión con OpenSSL 3. Mantén la clave privada
fuera del nodo. Distribuye juntos `policy.json` y la firma binaria `policy.sig`.

```sh
openssl pkeyutl -sign -rawin -inkey signing.pem -in policy.json -out policy.sig
openssl dgst -sha256 policy.json
```

Aprovisiona por separado un `root.json` controlado por el operador con el
hash fijado y las claves públicas de confianza. Las rutas relativas parten
del directorio de la raíz. Impide que las cargas escriban en la raíz, el
verificador, el directorio de instalación o sus antecesores. Para rotar,
añade una clave, firma una nueva revisión y sustituye la raíz de forma
atómica con el nuevo hash, retirando la clave anterior. Las entradas en
`revoked` anulan la aprobación de una clave, un hash de política o el digest
de un artefacto. Mantén el reloj en hora incluso sin conexión.

```json
{
  "keys": ["<PUBLIC_KEY_HEX>"],
  "policy": "policy.json",
  "pin": "sha256:<POLICY_HASH>",
  "revoked": []
}
```

El campo opcional `scanner` de la raíz indica la ruta absoluta de un
ejecutable. Recibe la ruta y el digest de cada fichero preparado, con el
entorno vacío. Debe devolver cero y emitir JSON sin datos sensibles por
stdout. Un fallo impide activar la versión. `.litek8s-current/trust.json`
registra el hash de la política, las evidencias y los resultados por digest.

```sh
LITEK8S_HOST_TRUST=/etc/litek8s/host/root.json \
LITEK8S_TRUST_VERIFIER=/opt/bootstrap/litek8s \
LITEK8S_VERSION=v0.2.29 LITEK8S_INSTALL_DIR=/opt/site/bin sh install.sh
```

Sin conexión, añade `LITEK8S_DOWNLOAD_URL=file:///media/releases` con el
archivo y `SHA256SUMS`. Empieza con un destino vacío para los lanzadores.
En las siguientes actualizaciones puedes usar el verificador instalado.
El instalador comprueba la política antes de extraer, verifica los bytes y
versiones preparados y vuelve a comprobar el archivo, los ficheros y la
política vigente antes de cambiar un único enlace simbólico. Si falla una
comprobación sigue activa la generación anterior. Se conservan las anteriores
para los procesos en ejecución. Nunca cambies el enlace a mano. Volver a una
versión exige una nueva aprobación y un formato de almacenamiento compatible.

Para actualizar por etapas, conserva la política anterior y su firma en
rutas propias. Sustituye la raíz del operador de forma atómica con el nuevo
hash principal, ambas claves de confianza, las revocaciones vigentes y
una entrada opcional como
`"previous_host":{"policy":"previous.json","pin":"sha256:<HASH_ANTERIOR>"}`.
Un proceso instalado cuyo recibo indique ese hash puede verificar sus
archivos mientras se prepara la versión nueva o si falla su activación.
La firma y la vigencia siguen siendo obligatorias y se aplican las
revocaciones. Solo el hash principal autoriza instalaciones y permisos de
imágenes. Retira la entrada y las claves anteriores cuando hayan terminado
los procesos antiguos. Para agentes sin esta función, conserva su raíz de
servicio y usa otra para la instalación hasta reiniciar.

Para systemd, instala en `/usr/local/bin` y configura `LITEK8S_HOST_TRUST`
por separado en el entorno del servicio para volver a verificar el release
al arrancar, lanzar el shim o iniciar una microVM. Usa las rutas de VM
incluidas. Solo el instalador gestionado hace este cambio atómico. Reiniciar
servicios, instalar dependencias, subir por SSH y migrar datos son operaciones
separadas. Los [permisos de imágenes](registries.md#autorizar-imágenes-de-pods)
son independientes.
