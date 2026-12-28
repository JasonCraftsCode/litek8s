# Install

macOS (Apple silicon) and Linux (x86_64, aarch64), with Homebrew:

```bash
brew install jairoFernandez/tap/litek8s
```

or with the install script:

```bash
curl -fsSL https://raw.githubusercontent.com/jairoFernandez/litek8s/main/install.sh | sh
```

The script downloads the latest release for your OS and architecture, checks its
SHA-256, and installs `litek8s` and `litek8s-ui` to `~/.local/bin` (on macOS also the dev
VM's guest kernel and root image to `~/.local/share/litek8s/vm`). Options:
`LITEK8S_VERSION=v0.1.0`, `LITEK8S_INSTALL_DIR=/usr/local/bin`. Or
download an archive from the [releases page](https://github.com/jairoFernandez/litek8s/releases)
and check it against `SHA256SUMS`.

## macOS installer signing

A release built with the publisher's Developer ID and Apple notary credentials
includes a signed, notarized `.pkg` alongside the archive. Verify the
installer signature and stapled ticket before installing a downloaded package.

```sh
package=litek8s-VERSION-darwin-arm64.pkg
pkgutil --check-signature "$package"
spctl --assess --type install --verbose "$package"
xcrun stapler validate "$package"
```

The release hashes and artifact attestations cover the final published files.
Checkout builds use an ad-hoc Virtualization entitlement signature.

## Verify a release

Every release archive carries a signed
[artifact attestation](https://docs.github.com/actions/security-for-github-actions/using-artifact-attestations):
SLSA build provenance (the workflow, commit and tag that built it, signed
with Sigstore) and a CycloneDX SBOM of the Rust crates in the binary, also
attached to the release as `litek8s-<version>.cdx.json`. With the
[GitHub CLI](https://cli.github.com) logged in:

```bash
gh attestation verify litek8s-v0.2.23-linux-x86_64.tar.gz --repo jairoFernandez/litek8s
```

or let the install script do it (it fails if the check does):

```bash
curl -fsSL https://raw.githubusercontent.com/jairoFernandez/litek8s/main/install.sh | LITEK8S_VERIFY=1 sh
```

`--predicate-type https://cyclonedx.org/bom` checks the SBOM attestation
instead of the provenance. Releases before v0.2.23 have checksums only.

On Linux, dev clusters run rootless and need `crun`, `uidmap`, `passt`
(or `slirp4netns`), `iproute2` and `iptables`: `litek8s dev setup` checks
everything and says what is missing ([dev.md](dev.md#what-it-needs)), and
`sudo "$(command -v litek8s)" dev setup` installs the missing packages (the
full path because sudo's PATH leaves out `~/.local/bin`).
macOS needs nothing else: no Docker Desktop, no Lima, no sudo.

Running it as a service on Linux servers (`litek8s install server|agent`,
also over SSH) is in [clusters.md](clusters.md); private registries and
mirrors for their nodes (`--registries registries.yaml`) in
[registries.md](registries.md).

Shell completion: Homebrew installs it; otherwise `litek8s completion zsh`
(or bash, fish, powershell, elvish) prints the script, e.g. `source <(litek8s
completion zsh)` in `~/.zshrc`.

To install from source on Linux, clone the repository, set up the
[musl build prerequisites](../CONTRIBUTING.md#build), and run
`dev/cargo install --path . --locked --target "$(dev/cargo --print-target)"`.
On macOS, `cargo install litek8s --locked` builds the host binary. Add
`--features ui-client` to either install command to include the separate TUI. Set up
the VM guest for `litek8s dev` as described in [dev.md](dev.md).

## Pin an offline host policy

Use an independently verified installer script and a trusted build of litek8s
with `trust-install` support. The site operator verifies release provenance
and the SBOM first, then approves a particular archive and every file to
install. The evidence fields record references. The offline verifier checks
the operator's signature and hashes without fetching those references.

For example, save this as `policy.json`. Replace all placeholders. Use Unix
seconds for expiry and lowercase hexadecimal for SHA-256 and the raw 32-byte
Ed25519 public key. Use the exact release platform (`linux-x86_64`,
`linux-aarch64` or `darwin-arm64`). Include every file under `bin/` and
`share/`, including the VMM helper, guest kernel, root image, initrd,
package list and manifest when shipped.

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

Sign the exact bytes offline with OpenSSL 3. Keep the private key off the
node. Deliver `policy.json` and its binary signature `policy.sig` together.

```sh
openssl pkeyutl -sign -rawin -inkey signing.pem -in policy.json -out policy.sig
openssl dgst -sha256 policy.json
```

Provision a separate operator-controlled `root.json` with the pinned policy
hash and trusted public keys. Relative policy paths start beside the root.
Protect the root, verifier, installation directory and their ancestors from
writes by workloads. Rotate by adding a key, signing a new policy revision,
then atomically replacing the root with the new pin and retiring the old
key. Entries in `revoked` override approval of a key, policy hash or artifact
digest. Maintain an accurate clock, including at disconnected sites.

```json
{
  "keys": ["<PUBLIC_KEY_HEX>"],
  "policy": "policy.json",
  "pin": "sha256:<POLICY_HASH>",
  "revoked": []
}
```

An optional `scanner` in the root names an absolute executable. It receives
each staged file path and digest as arguments, with an empty environment.
It must return zero and emit sanitized JSON to stdout. A failure blocks
activation. The installed `.litek8s-current/trust.json` records the policy
pin, release evidence and findings by digest.

```sh
LITEK8S_HOST_TRUST=/etc/litek8s/host/root.json \
LITEK8S_TRUST_VERIFIER=/opt/bootstrap/litek8s \
LITEK8S_VERSION=v0.2.29 LITEK8S_INSTALL_DIR=/opt/site/bin sh install.sh
```

For disconnected installs also set `LITEK8S_DOWNLOAD_URL=file:///media/releases`
with the archive and `SHA256SUMS`. Start with an empty destination for the
launchers. Subsequent updates can use the installed verifier. The installer
checks the policy before extraction, verifies staged bytes and versions,
then rechecks the bundle, files and current policy before switching one
symlink. A failed check leaves the previous generation active. Old generations
are retained for running processes. Never repoint the link manually. Any
rollback needs a fresh policy approval and a compatible storage format.

For a rolling update, keep the old signed policy and signature at their
own paths. Atomically replace the operator root with the new primary pin,
both trusted keys, the current revocations and an optional entry such as
`"previous_host":{"policy":"previous.json","pin":"sha256:<OLD_HASH>"}`.
An installed process whose receipt names this pin can keep verifying its
own files while the candidate is staged or if activation fails. The old
policy must still be signed, current and unrevoked. Only the primary pin
can authorize installation or image grants. Remove the transition entry
and retire old keys after all old processes have stopped. For older agents
without transition support, leave their service root unchanged and use a
separate candidate root until the restart.

For systemd, install to `/usr/local/bin` and configure `LITEK8S_HOST_TRUST`
in the service environment separately to recheck the running release on
startup, shim launches and microVM boots. Use bundled VM paths. Only the
managed installer performs this atomic release switch. Service restarts,
host dependencies, SSH uploads and data migrations are separate operations.
[Image grants](registries.md#authorize-pod-images) are independent.
