
### shim

| Median of three runs | Core PGO | Core and shim PGO | Change | Core PGO min–max | Core and shim PGO min–max |
|---|---:|---:|---:|---:|---:|
| 1 shim total PSS (KiB) | 2953.000 | 2349.000 | -604.000 | 2925.000–2956.000 | 2348.000–2349.000 |
| 1 shim total file-backed PSS (KiB) | 1336.000 | 729.000 | -607.000 | 1305.000–1337.000 | 728.000–729.000 |
| 1 shim total anonymous PSS (KiB) | 1620.000 | 1620.000 | +0.000 | 1616.000–1620.000 | 1620.000–1620.000 |
| 8 shims total PSS (KiB) | 15088.000 | 14372.000 | -716.000 | 15076.000–15092.000 | 14368.000–14372.000 |
| 8 shims total file-backed PSS (KiB) | 2136.000 | 1408.000 | -728.000 | 2128.000–2136.000 | 1408.000–1408.000 |
| 8 shims total anonymous PSS (KiB) | 12952.000 | 12964.000 | +12.000 | 12948.000–12956.000 | 12960.000–12964.000 |
| Mean PSS per shim at eight shims (KiB) | 1886.000 | 1796.500 | -89.500 | 1884.500–1886.500 | 1796.000–1796.500 |

| Executable size | Core PGO | Core and shim PGO | Change |
|---|---:|---:|---:|
| File size (MiB) | 59.248 | 59.118 | -0.130 |
