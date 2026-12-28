# Standalone monitor PGO

The two arms used identical Rust sources and differed only in monitor PGO.
The monitor was a separate static PIE in both cases. No server or workload
memory contributes to these PSS measurements. Each checkpoint is the median
of four alternating rounds. Startup is the median of each round's median
per-container latency through the checkpoint. Component medians are
independent and may not sum to total PSS.

| Live | Monitor | Total PSS KiB | Anonymous KiB | File KiB | Startup ms | Round medians ms |
|---:|---|---:|---:|---:|---:|---:|
| 1 | Stock | 568 | 88 | 480 | 14.186 | 13.629–30.965 |
| 1 | PGO | 622 | 88 | 534 | 14.104 | 13.932–14.499 |
| 5 | Stock | 997.5 | 436 | 564.5 | 13.819 | 13.438–14.032 |
| 5 | PGO | 1,042 | 448 | 594 | 13.878 | 13.462–14.021 |
| 25 | Stock | 2,716 | 2,162 | 558 | 13.396 | 12.964–14.032 |
| 25 | PGO | 2,826.5 | 2,236 | 591 | 13.219 | 13.017–13.335 |
| 100 | Stock | 9,213.5 | 8,670 | 540.5 | 13.529 | 13.059–13.941 |
| 100 | PGO | 9,539.5 | 8,966 | 574 | 13.217 | 13.154–13.393 |

At 100 containers PGO added 326 KiB of aggregate PSS (+3.54%). The ranges
were 9,140–9,233 KiB for stock and 9,533–9,579 KiB for PGO. Median startup
fell 0.312 ms (2.30%), with overlapping timing ranges.

A fresh Ubuntu 24.04.5 KVM node had one CPU, 512 MiB RAM, two 8 GiB disks
and no swap. All 800 crun 1.28 launches passed stdout and stderr marker
checks, opened the matching memory.events file, and returned the expected
137 exit status. No OOM kills or leftover monitor processes were observed.
The [earlier four-monitor comparison](../2026-12-15-crun-shim/README.md)
used different binaries.

Native Alpine LLVM 20.1.8 merged eight raw profiles with 17,184 total
counts. An independent merge reproduced the digest used by Cargo.

| SHA-256 | Digest |
|---|---|
| Stock | `773d4457c9d9f1150174496fa0010ec671f0a2a27250edfb37de7c244ee39881` |
| PGO | `60aef19759c553662092a44013c517235e1338cdf3decce428d9a6c94afcbb85` |
| Profile | `03ddf4f9748977f6e8c207c0763fd84926bb0cd62ce4c777e53924f1de92fc1f` |

## Why PGO increased memory

| ELF measurement | Stock | PGO |
|---|---:|---:|
| File bytes | 631,456 | 668,320 |
| Code bytes (.text) | 467,190 | 504,470 |
| Read-only data bytes (.rodata) | 61,972 | 64,148 |
| Relocated read-only data bytes (.data.rel.ro) | 14,792 | 15,352 |
| Relative relocations | 868 | 889 |
| Relocated 4 KiB pages in RELRO | 4 | 5 |
| Other relocated pages | 1 | 1 |
| Private dirty executable pages at startup | 20 KiB | 24 KiB |

The static PIE loader writes runtime addresses into the mapped executable.
Each modified page gets a private copy, even after the loader marks it
read-only. The trained layout crossed one additional page boundary.
Isolated processes blocked on `--version` output confirmed that their
anonymous executable pages matched the relocation targets exactly.

One additional page per process predicts 400 KiB across 100 monitors.
The measured median anonymous PSS increased by 296 KiB. The per-round
increases were 284, 268, 372 and 340 KiB. The saved running monitor data
only contains `smaps_rollup`, so the other mappings responsible for the
offset cannot be identified. Median file-backed PSS increased 33.5 KiB.

Keep the unprofiled standalone shim for release. The PGO profile remains
an opt-in experiment given the measured memory cost and overlapping startup
ranges.
