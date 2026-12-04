# Conformance: arm64-merged-pgo

**462/462 passed** (0 failed, 0 skipped, 0 missing)

**Qualification passed**

- Suite version: v1.37.3
- Revision: ba5fb2c5614ddfaffe49a532d78638f7ccb4fc39
- Build flags: Rust 1.90.0 Alpine aarch64-unknown-linux-musl, dev/cargo build --release --locked, LITEK8S_RELEASE=1, CARGO_PROFILE_RELEASE_STRIP=symbols; -Cprofile-use=/work/target/musl/pgo-profiles/b082ed4d11277ba2972f4de3ae51c266eb5d2ffa5c12b5f9e2c6a72239ca88e9.profdata; five roles weighted 5:4:3:2:1
- Client platform: linux-arm64
- Runtime: crun
- Network profile: bundled-wireguard
- Node count: 3
- Node platforms: linux-arm64
- Seed: 137003
- Parallel workers: 2
- Serial workers: 1
- Focus: \[Conformance\]
- Seconds: 2896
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
