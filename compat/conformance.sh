#!/usr/bin/env bash
# Run the pinned upstream Kubernetes e2e suite. See --help for runner options.
set -euo pipefail
exec python3 "$(dirname "$0")/conformance_runner.py" "$@"
