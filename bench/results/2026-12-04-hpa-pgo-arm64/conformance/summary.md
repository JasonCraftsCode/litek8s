# Conformance: hpa-pgo-arm64

**462/462 passed** (0 failed, 0 skipped, 0 missing)

**Qualification passed**

- Suite version: v1.37.3
- Revision: bf8ac05827df3c000d6aebf3bda29e7758b7438f
- Build flags: Rust 1.90.0, aarch64-unknown-linux-musl, strip=symbols, PGO SHA256 6a5cff9bbe91f3cc20c6a3e745af60537051c222dbc30457e778a4eb4c86d937
- Client platform: linux-arm64
- Runtime: crun
- Network profile: bundled-wireguard
- Node count: 3
- Node platforms: linux-arm64
- Seed: 137003
- Parallel workers: 2
- Serial workers: 1
- Focus: \[Conformance\]
- Seconds: 2929
- Parallel selection: 433
- Serial selection: 29
- Exit codes: parallel=0, serial=0

| SIG | passed | failed | skipped | missing |
|---|---:|---:|---:|---:|
| api-machinery | 100 | 0 | 0 | 0 |
| apps | 60 | 0 | 0 | 0 |
| architecture | 1 | 0 | 0 | 0 |
| auth | 27 | 0 | 0 | 0 |
| cli | 17 | 0 | 0 | 0 |
| instrumentation | 4 | 0 | 0 | 0 |
| network | 47 | 0 | 0 | 0 |
| node | 104 | 0 | 0 | 0 |
| scheduling | 11 | 0 | 0 | 0 |
| storage | 91 | 0 | 0 | 0 |
