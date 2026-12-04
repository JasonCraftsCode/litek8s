# Conformance: amd64-candidate

**462/462 passed** (0 failed, 0 skipped, 0 missing)

**Qualification passed**

- Suite version: v1.37.3
- Revision: 0489493bb0c95c02f4c873862f5eea6c5361286b
- Build flags: Rust 1.90.0 Alpine x86_64-unknown-linux-musl, dev/cargo build --release --locked, LITEK8S_RELEASE=1, CARGO_PROFILE_RELEASE_STRIP=symbols
- Client platform: linux-amd64
- Runtime: crun
- Network profile: bundled-wireguard
- Node count: 3
- Node platforms: linux-amd64
- Seed: 137003
- Parallel workers: 2
- Serial workers: 1
- Focus: \[Conformance\]
- Seconds: 3197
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
