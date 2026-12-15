#!/bin/sh
# Install litek8s from a GitHub release.
#
#   curl -fsSL https://raw.githubusercontent.com/jairoFernandez/litek8s/main/install.sh | sh
#
# On a Linux server, also run it as a systemd service (like get.k3s.io):
#
#   curl -fsSL .../install.sh | sh -s -- server [apiserver flags...]
#   curl -fsSL .../install.sh | sh -s -- agent --join https://<server>:6443 --token <token>
#
# which installs the binary to /usr/local/bin (with sudo when not root),
# installs crun and iptables with the system's package manager when they
# are missing (LITEK8S_SKIP_DEPS=1 to skip), and runs `litek8s install
# server|agent ...`. LITEK8S_URL and LITEK8S_TOKEN stand for --join and
# --token.
#
# Downloads the archive for this OS and architecture (macOS arm64, Linux
# x86_64 or aarch64), checks it against the release's SHA256SUMS, and
# installs:
#   $LITEK8S_INSTALL_DIR/litek8s               (default ~/.local/bin)
#   $LITEK8S_INSTALL_DIR/litek8s-ui            (terminal client)
#   $LITEK8S_INSTALL_DIR/litek8s-shim          (Linux: crun monitor)
#   <that dir>/../share/litek8s/vm/            (macOS: the dev VM's guest)
#
# Environment:
#   LITEK8S_VERSION      a tag such as v0.1.0 (default: the latest release)
#   LITEK8S_INSTALL_DIR  where the binary goes (default: ~/.local/bin;
#                        /usr/local/bin with server or agent)
#   LITEK8S_REPO         owner/name on GitHub (default: jairoFernandez/litek8s)
#   LITEK8S_DOWNLOAD_URL where the archives and SHA256SUMS are (default: the
#                        release's download URL on GitHub; for mirrors and tests)
#   LITEK8S_HOST_TRUST   operator-provisioned root for a pinned signed release
#   LITEK8S_TRUST_VERIFIER  trusted bootstrap executable (default: installed litek8s)
#   LITEK8S_VERIFY=1     also check the archive's signed build provenance
#                        (`gh attestation verify`: built by this repository's
#                        release workflow from a tag). Needs the GitHub CLI,
#                        logged in; releases from v0.2.23 on.
set -eu

REPO="${LITEK8S_REPO:-jairoFernandez/litek8s}"

say() { printf '%s\n' "$*" >&2; }
die() { say "install.sh: $*"; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "needs $1"; }

# `sh -s -- server|agent [flags...]`: also run litek8s as a service.
mode=""
case "${1:-}" in
  server | agent) mode="$1"; shift ;;
  "") ;;
  *) die "unknown mode $1 (use server or agent, or no argument to only install the binary)" ;;
esac
SUDO=""
if [ -n "$mode" ]; then
  [ "$(uname -s)" = Linux ] || die "\`$mode\` runs litek8s as a systemd service on Linux; on this machine use \`litek8s dev up\`"
  if [ "$(id -u)" != 0 ]; then
    command -v sudo >/dev/null 2>&1 || die "run as root (or install sudo) to set up the $mode service"
    SUDO=sudo
  fi
  BIN_DIR="${LITEK8S_INSTALL_DIR:-/usr/local/bin}"
else
  BIN_DIR="${LITEK8S_INSTALL_DIR:-$HOME/.local/bin}"
fi

# crun runs the pods and iptables-restore sets up their network.
# shellcheck disable=SC2086 # $missing is a list of packages
install_deps() {
  pod_runtime=crun
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --no-node) return 0 ;;
      --runtime)
        shift
        pod_runtime="${1:-crun}"
        ;;
      --runtime=*) pod_runtime="${1#*=}" ;;
    esac
    [ "$#" -gt 0 ] || break
    shift
  done
  [ "$pod_runtime" != docker ] || return 0
  missing=""
  if [ "$pod_runtime" != cri ]; then
    command -v crun >/dev/null 2>&1 || [ -x /usr/bin/crun ] || [ -x /usr/local/bin/crun ] || missing="$missing crun"
  fi
  command -v iptables-restore >/dev/null 2>&1 || [ -x /usr/sbin/iptables-restore ] || [ -x /sbin/iptables-restore ] || missing="$missing iptables"
  [ -n "$missing" ] || return 0
  say "Installing$missing"
  if command -v apt-get >/dev/null 2>&1; then
    $SUDO env DEBIAN_FRONTEND=noninteractive apt-get update -qq >/dev/null &&
      $SUDO env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq $missing >/dev/null
  elif command -v dnf >/dev/null 2>&1; then
    $SUDO dnf install -y -q $missing
  elif command -v yum >/dev/null 2>&1; then
    $SUDO yum install -y -q $missing
  elif command -v zypper >/dev/null 2>&1; then
    $SUDO zypper --non-interactive install $missing
  elif command -v apk >/dev/null 2>&1; then
    $SUDO apk add $missing
  elif command -v pacman >/dev/null 2>&1; then
    $SUDO pacman -S --noconfirm --needed $missing
  else
    say "no known package manager: install$missing yourself"
    return 0
  fi || say "warning: could not install$missing (litek8s install will say what is missing)"
}

need curl
need tar
need uname

os="$(uname -s)"
arch="$(uname -m)"
case "$os/$arch" in
  Darwin/arm64) target="darwin-arm64" ;;
  Darwin/x86_64)
    # A shell under Rosetta on an Apple silicon Mac reports x86_64.
    if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || echo 0)" = 1 ]; then
      target="darwin-arm64"
    else
      die "Intel Macs are not supported (the dev VM is arm64 only)"
    fi ;;
  Linux/x86_64 | Linux/amd64) target="linux-x86_64" ;;
  Linux/aarch64 | Linux/arm64) target="linux-aarch64" ;;
  *) die "no release for $os/$arch; see https://github.com/$REPO/blob/main/CONTRIBUTING.md#build" ;;
esac

if [ -n "${LITEK8S_VERSION:-}" ]; then
  version="$LITEK8S_VERSION"
else
  # The /releases/latest page redirects to /releases/tag/<tag>; no API token
  # or rate limit involved.
  url="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest")" ||
    die "cannot reach github.com/$REPO (is the repository public, with a published release?)"
  version="${url##*/}"
  case "$version" in
    v*) ;;
    *) die "no published release found at github.com/$REPO/releases" ;;
  esac
fi

case "$version" in
  *[!A-Za-z0-9.+_-]* | "") die "invalid version" ;;
esac
archive="litek8s-$version-$target.tar.gz"
base="${LITEK8S_DOWNLOAD_URL:-https://github.com/$REPO/releases/download/$version}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT INT TERM

say "Downloading litek8s $version for $target"
curl -fSL --progress-bar "$base/$archive" -o "$tmp/$archive" || die "download failed: $base/$archive"
curl -fsSL "$base/SHA256SUMS" -o "$tmp/SHA256SUMS" || die "download failed: $base/SHA256SUMS"

expected="$(awk -v f="$archive" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")"
[ -n "$expected" ] || die "$archive is not in SHA256SUMS"
if command -v sha256sum >/dev/null 2>&1; then
  actual="$(sha256sum "$tmp/$archive" | awk '{ print $1 }')"
elif command -v shasum >/dev/null 2>&1; then
  actual="$(shasum -a 256 "$tmp/$archive" | awk '{ print $1 }')"
else
  die "needs sha256sum or shasum to verify the download"
fi
[ "$expected" = "$actual" ] || die "checksum mismatch for $archive (expected $expected, got $actual)"

if [ "${LITEK8S_VERIFY:-}" = 1 ]; then
  command -v gh >/dev/null 2>&1 || die "LITEK8S_VERIFY=1 needs the GitHub CLI (gh), logged in"
  say "Verifying the build provenance of $archive"
  gh attestation verify "$tmp/$archive" --repo "$REPO" \
    --signer-workflow "$REPO/.github/workflows/release.yml" --source-ref "refs/tags/$version" >/dev/null ||
    die "$archive has no valid build provenance from $REPO's release workflow at $version"
  say "Built by $REPO's release workflow from $version"
fi

if [ "${LITEK8S_HOST_TRUST+x}" = x ]; then
  [ -n "$LITEK8S_HOST_TRUST" ] || die "missing host trust root"
  verifier="${LITEK8S_TRUST_VERIFIER:-$BIN_DIR/litek8s}"
  [ -x "$verifier" ] || die "set LITEK8S_TRUST_VERIFIER to an independently trusted litek8s executable"
  $SUDO "$verifier" trust-install --root "$LITEK8S_HOST_TRUST" --archive "$tmp/$archive" --version "$version" --bin-dir "$BIN_DIR"
  say "Activated verified $version for $target"
else
[ ! -L "$BIN_DIR/.litek8s-current" ] || die "managed release requires LITEK8S_HOST_TRUST"
tar -xzf "$tmp/$archive" -C "$tmp"
src="$tmp/litek8s-$version-$target"
[ -x "$src/bin/litek8s" ] || die "unexpected archive layout"

$SUDO mkdir -p "$BIN_DIR"
# Releases predating the separate UI contain the embedded command.
ui="$src/bin/litek8s-ui"
if [ -e "$ui" ] || [ -L "$ui" ]; then
  [ -f "$ui" ] && [ ! -L "$ui" ] && [ -x "$ui" ] || die "invalid litek8s-ui"
  dest="$BIN_DIR/litek8s-ui"
  [ ! -d "$dest" ] || die "cannot replace directory $dest"
  if [ -L "$dest" ] || [ ! -x "$dest" ] || ! $SUDO cmp -s "$ui" "$dest"; then
    staged="$($SUDO mktemp "$BIN_DIR/.litek8s-ui.XXXXXXXX")"
    $SUDO install -m 755 "$ui" "$staged"
    $SUDO mv -f "$staged" "$dest"
    say "Installed $dest"
  fi
fi
microvm="$src/share/litek8s/microvm"
helper="$src/bin/litek8s-microvm-vmm"
microvm_changed=0
# Older releases include their own monitor and have no separate file.
shim="$src/bin/litek8s-shim"
if [ "$os" = Linux ] && { [ -e "$shim" ] || [ -L "$shim" ]; }; then
  [ -f "$shim" ] && [ ! -L "$shim" ] && [ -x "$shim" ] || die "invalid litek8s-shim"
  expected_version="$("$src/bin/litek8s" --version | awk 'NR == 1 { print $2 }')"
  [ -n "$expected_version" ] && [ "$("$shim" --version)" = "litek8s-shim $expected_version" ] || die "litek8s-shim version mismatch"
  dest="$BIN_DIR/litek8s-shim"
  if [ -L "$dest" ] || [ ! -f "$dest" ] || [ "$($SUDO stat -c '%u:%a' "$dest")" != "$($SUDO id -u):755" ] || ! $SUDO cmp -s "$shim" "$dest"; then
    staged="$($SUDO mktemp "$BIN_DIR/.litek8s-shim.XXXXXXXX")"
    $SUDO install -m 755 "$shim" "$staged"
    $SUDO mv -fT "$staged" "$dest"
    say "Installed $dest"
  fi
fi
if [ -d "$microvm" ] || [ -f "$helper" ]; then
  [ -x "$helper" ] || die "missing microVM VMM helper"
  share="$(cd "$BIN_DIR/.." && pwd)/share/litek8s"
  microvm_files='vmlinux root.img initrd.gz PACKAGES.txt manifest.json'
  if ! $SUDO cmp -s "$helper" "$BIN_DIR/litek8s-microvm-vmm" || [ ! -x "$BIN_DIR/litek8s-microvm-vmm" ]; then
    microvm_changed=1
  fi
  for file in $microvm_files; do
    [ -s "$microvm/$file" ] || die "missing microVM asset $file"
    if ! $SUDO cmp -s "$microvm/$file" "$share/microvm/$file"; then
      microvm_changed=1
    fi
  done
  if [ "$microvm_changed" = 1 ]; then
    # The parent includes idle shared guests. Leave their matching agent,
    # VMM and guest files in place until the old release finishes draining.
    vm_cgroup=/sys/fs/cgroup/litek8s/microvms
    if $SUDO test -d "$vm_cgroup"; then
      $SUDO grep -qx 'populated 0' "$vm_cgroup/cgroup.events" ||
        die "drain microVM Pods and wait for idle guests to exit before replacing their release assets"
    fi
    $SUDO mkdir -p "$share"
    asset_stage="$($SUDO mktemp -d "$share/.microvm.XXXXXXXX")"
    for file in $microvm_files; do
      $SUDO install -m 644 "$microvm/$file" "$asset_stage/$file"
    done
    $SUDO chmod 755 "$asset_stage"
    $SUDO install -m 755 "$helper" "$BIN_DIR/.litek8s-microvm-vmm.new"
    $SUDO rm -rf "$share/microvm"
    $SUDO mv "$asset_stage" "$share/microvm"
    $SUDO mv -f "$BIN_DIR/.litek8s-microvm-vmm.new" "$BIN_DIR/litek8s-microvm-vmm"
    say "Installed the bundled microVM assets in $share/microvm"
  fi
fi
# Replace, not overwrite in place: a running litek8s (a dev VM, a server)
# keeps its old inode. The service installer detects that inode change even
# when only the guest assets or helper changed.
if [ "$microvm_changed" = 1 ] || ! $SUDO cmp -s "$src/bin/litek8s" "$BIN_DIR/litek8s" || [ ! -x "$BIN_DIR/litek8s" ]; then
  $SUDO cp "$src/bin/litek8s" "$BIN_DIR/.litek8s.new"
  $SUDO chmod 755 "$BIN_DIR/.litek8s.new"
  $SUDO mv -f "$BIN_DIR/.litek8s.new" "$BIN_DIR/litek8s"
fi
say "Installed $BIN_DIR/litek8s"

if [ -d "$src/share/litek8s/vm" ]; then
  share="$(cd "$BIN_DIR/.." && pwd)/share/litek8s"
  mkdir -p "$share"
  rm -rf "$share/vm.new"
  cp -R "$src/share/litek8s/vm" "$share/vm.new"
  rm -rf "$share/vm"
  mv "$share/vm.new" "$share/vm"
  say "Installed the dev VM guest in $share/vm"
fi
fi

"$BIN_DIR/litek8s" --version >/dev/null 2>&1 || say "warning: $BIN_DIR/litek8s does not run on this machine"

if [ -n "$mode" ]; then
  [ "${LITEK8S_SKIP_DEPS:-}" = 1 ] || install_deps "$@"
  if [ "$mode" = agent ] && [ -n "${LITEK8S_URL:-}" ]; then set -- --join "$LITEK8S_URL" "$@"; fi
  if [ -n "${LITEK8S_TOKEN:-}" ]; then set -- --token "$LITEK8S_TOKEN" "$@"; fi
  say ""
  exec $SUDO "$BIN_DIR/litek8s" install "$mode" "$@"
fi

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) say ""; say "Add $BIN_DIR to your PATH, e.g.:"; say "  echo 'export PATH=\"$BIN_DIR:\$PATH\"' >> ~/.profile" ;;
esac

say ""
if [ "$os" = Linux ]; then
  say "Check the dev cluster's prerequisites (crun, uidmap, passt...):  litek8s dev setup"
  say "Install what is missing (and allow it under AppArmor):  sudo \"$BIN_DIR/litek8s\" dev setup"
fi
say "Start a local cluster:  litek8s dev up && kubectl get nodes"
