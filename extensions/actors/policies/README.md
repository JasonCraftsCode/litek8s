# Inventory permission checks

[Español](README.es.md) · [Site setup](../deploy/README.md) · [Decision contract](../../../docs/specs/17-actor-extensions.md#decision-and-reason)

The synthetic `shop-8` coordinator uses the embedded CEL Policy YAML catalog by default. For a fresh journal, `"engine": "cedar"` selects the equivalent embedded Cedar policies. Neither setting opens a provider connection.

## Supply a reviewed catalog

Copy [starter.json](starter.json) next to the coordinator settings and use this field in place of `engine`.

```json
{"policyConfig":{"catalog":"starter.json","providers":[]}}
```

Run `litek8s-actors preflight --config coordinator.json` and compare the reported digest and revision with `GET /v1alpha1/integrations`. Paths resolve from the coordinator settings file. Keep exactly one assignment for each check and subject type. The [parent schema](../contract/17-warehouse-input.schema.json) and [rights schema](inventory-rights-v1alpha1.schema.json) cover the synthetic inventory checks. The release binds these checks to the reservation capability. The approved proposal and the connector separately distinguish lookup, reservation and the own-order function.

Local authority `cel` accepts `cel-policy-yaml` or `cel-expression`. Rules have lazy, scoped variables, ordered matches and a required final unconditional output. Each output must be a Boolean expression. The bounded language supports comparisons, membership, lists, Boolean logic, conditionals, integer subtraction, multiplication, division and remainder, `size`, `startsWith`, `endsWith` and `contains`. The limits are 16 KiB per policy, 1 KiB per expression, 512 syntax nodes and 4,096 runtime units. Authority `cedar` accepts `cedar-text` or a serialized `cedar-json` policy set in the `source` string. The coordinator validates both formats against the [Cedar schema](inventory.cedarschema). Any error diagnostic blocks the check.

First enrollment pins the catalog digest. For external assignments, call `Catalog::bind_endpoints` with the `HttpProvider::binding_digest` values to include each origin, CA bundle and public client certificate. The coordinator applies these pins automatically. Restarting with an edited file fails. The library exposes [shadow comparison and review](../src/policy/catalog.rs) through `Change::preview` and [transactional activation](../src/store/mod.rs) through `Site::activate_policy`. An existing independent reviewer must approve the digest under the active rules. Use the [governance API](GOVERNANCE.md) to review a new native catalog. Keep the original file in place across restarts. The journal retains the approved replacement. Rollback requires another reviewed revision.

## Replace one check

For a fresh test journal, change only the `binding` of `parentWarehouseAccess` for `service` in a copy named `trial.json`.

```json
{"authority":"external","configRef":"stock","evaluatorVersion":"1"}
```

The corresponding coordinator field pins the authorized service and client credential. Use a private PEM certificate chain and key dedicated to this provider. The default site network rules deny coordinator egress. A site trial needs a separately reviewed path to the exact provider.

```json
{
  "policyConfig": {
    "catalog": "trial.json",
    "providers": [{
      "configRef": "stock", "evaluatorVersion": "1",
      "origin": "https://policy.example:8443",
      "ca": "stock-ca.pem", "identity": "stock-client.pem",
      "checks": ["parentWarehouseAccess"]
    }]
  }
}
```

Preflight and startup use TLS 1.3 with mutual authentication for `GET /capabilities`. The [private adapter](../src/policy/provider.rs) expects `version` set to `v1alpha1`, `tenant` set to `shop-8`, `action` set to `inventory.reserve@1`, the pinned `evaluatorVersion` and the required `checks`. The provider must pass the site's qualification tests before an operator adds this entry.

`POST /evaluate` receives the verified check input, its digest and revision evidence. Return a [ProviderReply](../src/policy/catalog.rs) with matching version, digest, evaluator version, policy revision, Unix expiry in seconds and [normalized result](../contract/17-policy-result.schema.json). A bare `false` result denies without enabling sponsorship. Every call has a two-second timeout, a 16 KiB reply limit and no redirects or retries. Answers expire within 30 seconds. The coordinator rechecks the entire input, catalog and fact revision inside the journal transaction. Stale or absent evidence blocks authorization. The [separate process test](../src/policy/replacement.rs) exercises this interface with disposable credentials.

## Compare two local catalogs offline

Run the [read-only example](../examples/policy-shadow.rs) from the repository root.

```sh
dev/cargo run --locked --manifest-path extensions/actors/Cargo.toml --example policy-shadow
```

The default run compares the starter CEL catalog with Cedar and recompiles the original rules at a newer rollback revision. To supply two local files, append `-- --current old.json --candidate new.json`. The candidate must have a higher revision. The report lists source digests, reviewer changes, coverage and mismatches for 228 synthetic inputs across 19 assignments. It exits unsuccessfully on a changed decision or reason, an unavailable result or a failed rollback check. Inspect reviewer changes separately. Matching fixture decisions cannot prove that all inputs behave identically.

The comparison rejects external assignments and opens no journal. Its output grants no authority. Activating a revision still requires independently authenticated people and a reviewed change.

## Measure both native catalogs

Run the [local benchmark](../examples/policy-bench.rs) from the checkout. It requires a release build on macOS or Linux. The tests also exercise mismatched answers, incomplete inputs, cross-tenant probes and the Linux memory parser.

```sh
dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --example policy-bench
dev/cargo run --locked --release --manifest-path extensions/actors/Cargo.toml --example policy-bench
```

Each process loads CEL Policy YAML first and Cedar text second, both at revision 27. Each load starts with compact JSON in memory and includes parsing, catalog and schema validation, digest calculation and compilation. `firstLoadNs` records the first compilation of each engine in that process. `reloadNs` covers 30 fresh catalog builds. Both exclude file I/O, JSON generation and executable startup.

The benchmark exercises one allow and one deny for each of 19 check and subject assignments. It verifies the expected result, reason and assignment metadata independently for each engine. A mismatch or unavailable answer fails the run. After one warm-up round, it keeps both catalogs resident and samples process memory once a second for five seconds. Append `-- --idle-seconds 300` for five minutes. Linux requires RSS and PSS from `/proc/self/smaps_rollup`. macOS reports RSS from `ps` and leaves PSS null.

`evaluationNs` covers 200 rounds per catalog, with 3,800 allowed and 3,800 denied checks. Timing includes assignment resolution, input validation, native evaluation and construction of the decision record. Input creation and answer verification are outside the timer. Percentiles use nearest rank. No provider, journal, coordinator, workload or network is involved.

### macOS arm64 sample

The [three release runs](native-inventory-macos-arm64.json) on a shared Apple M4 Max report the following medians of the individual run statistics. All values in the table are microseconds.

| Catalog | First load | Reload p50 | Check p50 | Check p95 | Check p99 |
| --- | ---: | ---: | ---: | ---: | ---: |
| CEL Policy YAML | 631.875 | 141.083 | 5.208 | 5.459 | 6.625 |
| Cedar text | 3,205.958 | 349.458 | 53.417 | 57.958 | 72.209 |

Median idle RSS with both catalogs loaded was 14,768 KiB. Other builds ran on the host. Cedar p95 ranged from 56.333 to 137.542 µs, and one check took 45.108 ms. These short samples characterize the example process only. Whole-site capacity, Linux PSS and claim latency including a journal commit require separate measurements.
