#!/usr/bin/env bash
# Keep checks runnable in a separately released copy of the actor package.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -d ../../docs/specs ]]; then
  for file in contract/17*.json contract/17*.yaml; do
    cmp "$file" "../../docs/specs/${file##*/}"
  done
fi
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
# Cargo compiles examples in the default suite without running their tests.
cargo test --locked --example policy-bench
cargo run --locked -- contract
report=$(mktemp)
trap 'rm -f "$report"' EXIT
cargo run --locked -- rehearse > "$report"
python3 - "$report" <<'PY'
import json, sys
report = json.load(open(sys.argv[1]))
manifest = json.load(open("contract/cases.lock.json"))
runs = report["actors"]["results"]
required = {(engine, case) for engine in ("cel", "cedar") for case in manifest["ids"]}
if len(runs) != 104 or {(r["engine"],r["case"]) for r in runs} != required:
    raise SystemExit("actor rehearsal coverage incomplete")
if len(report["harness"]["results"]) != 22 or report["pilot"]["liveExecution"] is not False:
    raise SystemExit("harness or pilot rehearsal incomplete")
PY
python3 -m unittest discover -s tests/site -v
binary=$(cargo build --locked --bins --message-format=json | python3 -c '
import json,sys
artifacts = [json.loads(line) for line in sys.stdin]
[executable] = [a["executable"] for a in artifacts if a.get("executable") and a.get("target",{}).get("name") == "litek8s-actors"]
print(executable)')
python3 tests/site/management.py "$binary"
python3 -IB tests/site/saas.py "$binary"
python3 -IB tests/site/combined.py "$binary"
python3 -IB tests/site/lifecycle.py "$binary"
python3 -IB tests/site/callback.py "$binary"
python3 -IB tests/site/oversight.py --binary "$binary"
