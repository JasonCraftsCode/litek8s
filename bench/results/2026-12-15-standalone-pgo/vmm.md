# Dragonball profile and KVM measurements

The baseline and optimized arms used the same Spec 15 server and guest.
Only the Dragonball launcher changed. Each pair used fresh Ubuntu nodes
with 2 GiB RAM on a shared Fedora KVM host. A warm single-replica workload
ran three paired rounds per topology. All 890 measured rollout requests
succeeded. KVM descriptors and guest identities matched expectations.
All 18 measured helpers and three training helpers exited cleanly.

## Separate medians by build

| Metric | Dedicated stock | Dedicated PGO | Shared stock | Shared PGO |
|---|---:|---:|---:|---:|
| Ready (s) | 13.58 | 13.92 | 13.40 | 11.71 |
| Idle VMM PSS (MiB) | 193.23 | 192.52 | 204.00 | 203.73 |
| Idle working set (MiB) | 190.13 | 189.81 | 201.30 | 201.42 |
| Idle CPU (%) | 3.48 | 3.56 | 3.59 | 3.48 |
| Loaded CPU (ms) | 758 | 838 | 733 | 633 |

VMM PSS includes guest pages. Adding guest PSS would count some of those
pages twice. Two shared PGO nodes had 4 KiB less usable memory despite
identical configured RAM.

## Differences within each pair

| PGO minus stock | Dedicated | Shared |
|---|---:|---:|
| Rollout round 1 (s) | −0.2173 | +0.3951 |
| Rollout round 2 (s) | −0.9055 | +1.1086 |
| Rollout round 3 (s) | −2.4321 | +0.1191 |
| Median loaded peak PSS (MiB) | −0.4375 | −0.4648 |
| Median loaded peak working set (MiB) | −0.0508 | −0.0742 |

Dedicated rollouts improved in every pair and shared rollouts slowed in
every pair. Three rounds give limited timing evidence. The median of paired
differences can differ from the difference between build medians.

## Build evidence

The static PIE shrank from 15,639,680 to 14,677,120 bytes (6.15%). Native
Alpine musl Rust 1.97.1 and LLVM 22.1.6 built the pinned Dragonball revision
`f9cbda4d235b345340bf461e4aaba8c89e841d8d` with the repository's signal
patch. LLVM merged 54,309 functions from two dedicated and one shared VMM
profiles. Optimized IR confirmed positive entry counts for 1,065 Dragonball
and 149 launcher functions. No hash mismatch warnings were observed.

| SHA-256 | Digest |
|---|---|
| Unprofiled VMM | `72a3462b754c62dc0cba19c979293eaf77b96e7ef4294f496d18f5a3c0814ecd` |
| VMM used in measurements | `b9e7116fde67dc0c47f859d40258a522df6753797d804f127d71eb44ec3d525d` |
| Merged profile | `e83a0e4d77af8e6132ed824f667e875af2e73cf9ae4944a3329935daef5b00c2` |
| Reproducible release VMM | `63052b9551dfaa5e3fe48e336ae3fc4d0a7bdd76268ef559343bd08d006f8a27` |

The final wrapper pins OpenSSL's build timestamp and uses the release target
directory. Two clean builds produced identical release binaries. The measured
and release files differ in embedded metadata, paths, build ID and references
to read-only data. The instruction comparison found matching opcodes. The
timings above apply to the measured build.
