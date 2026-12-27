#!/usr/bin/env bash
# Compatibility entry point for existing ARM64 trial commands.
set -euo pipefail
[[ $(uname -m) == arm64 ]] || { echo "Use spec16-native.sh on x86_64 Linux" >&2; exit 2; }
exec "$(dirname "$0")/spec16-native.sh" "$@"
