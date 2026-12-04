# Pinned conformance inputs

`checksums.json` records the SHA-256 values published by Kubernetes for the test archives and matching kubectl. The runner checks both artifacts before executing tools, including when using the local download cache.

```sh
curl -fsSL "https://dl.k8s.io/$version/kubernetes-test-$os-$arch.tar.gz.sha256"
curl -fsSL "https://dl.k8s.io/release/$version/bin/$os/$arch/kubectl.sha256"
```

The versioned JSON files contain the sorted `codename` values from the matching upstream conformance YAML. They let the runner verify the inventory offline with Python's standard library. Regenerate a pin from the tagged source with Ruby's YAML parser.

```sh
version=v1.37.3
curl -fsSL "https://raw.githubusercontent.com/kubernetes/kubernetes/$version/test/conformance/testdata/conformance.yaml" -o /tmp/litek8s-conformance.yaml
ruby -ryaml -rjson -e 'puts JSON.pretty_generate(YAML.load_file(ARGV[0]).map { |spec| spec.fetch("codename") }.sort)' \
  /tmp/litek8s-conformance.yaml >"compat/conformance-data/$version.json"
```

The runner removes the source location prefix from each `--list-tests` entry and the single `[It] ` prefix from each Kubernetes JUnit spec. It compares the entire remaining name, including whitespace, tags and any Ginkgo version constraints. The preflight uses Ginkgo's `Serial` label and dry-run JUnit to resolve each phase's selection using the same `--focus` and `--skip` regexes as the live run. For a full run it verifies that the selection matches the pinned inventory, partitioned by the `[Serial]` tag. [v1.33.13 inventory](https://github.com/kubernetes/kubernetes/blob/v1.33.13/test/conformance/testdata/conformance.yaml) · [v1.37.3 inventory](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/conformance/testdata/conformance.yaml) · [v1.37.3 upstream JUnit writer](https://github.com/kubernetes/kubernetes/blob/v1.37.3/test/e2e/framework/internal/junit/junit.go)

## Run and verify

```sh
compat/conformance.sh --version v1.37.3 --qualify --list-only --seed 123
KUBECONFIG=/path/to/fixture.kubeconfig compat/conformance.sh --version v1.37.3 --qualify \
  --target litek8s --revision "$revision" --build-flags "$build_flags" \
  --runtime crun --network-profile bundled --nodes 8 --seed 123
python3 -m unittest discover -s compat -p test_conformance.py
```

`--list-only` verifies the release and selection without cluster access. `--nodes` sets Ginkgo's worker count and the runner records the cluster's separate node count from the matching kubectl. `--focus`, `--skip` and `--no-serial` can narrow diagnostic runs. The runner defaults to v1.37.3. Use `--version v1.33.13` for the historical suite.

Each results directory contains the raw list output, preflight reports, live JUnit and Ginkgo logs where available, and `run.json` and `selection.json` for reproducing the summary. Regenerate it with `python3 compat/conformance_summary.py <results-dir>`. Qualification requires both phases to exit successfully and every selected spec to have a passing outcome in its assigned phase. The filtered skip in the other phase is ignored.

## Bundled Linux fixture

Each litek8s node has 1 vCPU, 512 MiB RAM, an 8 GiB OS disk, and an 8 GiB data disk. The data disk holds the API store, images, container data, and local volumes. The fixture has one schedulable control-plane node and two workers. The separate Linux driver defaults to one Ginkgo worker for the bundled fixture. `BENCH_DATA_DISK=4G` selects a smaller data disk for a separate trial.

```sh
export BENCH_WORK="$(mktemp -d)" BENCH_LAN_PORT=47860 SPEC12_PROFILE=bundled
export LITEK8S_BIN=/absolute/path/to/litek8s
export KUBECONFIG="$BENCH_WORK/spec12.kubeconfig"
bench/spec12-cluster.sh up
bench/spec13-conformance-driver.sh "$BENCH_WORK/conformance" --version v1.37.3 \
  --qualify --target bundled --revision "$revision" --build-flags "$build_flags" \
  --runtime crun --network-profile bundled-wireguard --seed 137003
bench/spec13-conformance-driver.sh "$BENCH_WORK/non-conformance" --version v1.37.3 \
  --target bundled --runtime crun --network-profile bundled-wireguard --seed 137003 \
  --focus='.' --skip='\[Conformance\]'
bench/spec12-cluster.sh down
```

Use a fresh `BENCH_WORK` and cluster for independent runs. Narrow `--focus` for a targeted non-conformance check.

## Pin verification

The released `e2e.test --list-tests` and Ginkgo dry-run JUnit matched both pinned inventories on Darwin arm64, Linux amd64 and Linux arm64. The Linux checks ran in diskless guests without a cluster. Both releases selected 29 serial cases, alongside 390 parallel cases in v1.33.13 and 433 in v1.37.3. The v1.37.3 runner also retained the JUnit and log from a focused setup abort with a deliberately missing kubeconfig and exited with status 1.
