# Native arm64 Linux actor measurements

[Español](README.es.md) · [Build and probes](environment.json) · [Management matrix](management.json) · [Settlement](accounting.json)

The frozen archive of `956f931d` ran in a fresh six-vCPU, 8 GiB Linux guest on Apple silicon. The build used Rust 1.99.0 and the locked native musl target. The [environment record](environment.json) gives the digests, limits and commands. Reproduction requires an empty private home with separate Colima, Lima and Docker configurations and the profile's verified socket. The VM had no host mounts. After the build and functional checks the test container had only loopback networking.

The stripped executable measured 30,118,352 bytes. A separate local scratch image used 12,959,464 bytes across its compressed layer, configuration and manifest. It passed the same 52-case contract check read-only as UID 65532 without network or capabilities. The image layer contained the verified executable. Image transfer, unpacking and startup costs were outside the timed runs. The lifecycle probe exercised rollback and restart with the same binary in both slots.

## Management

The [matrix](../../../../extensions/actors/tests/site/matrix.py) ran the release binary in the Alpine test container. Each of three trials used fresh application state and local certificates. Startup includes polling through the first authenticated read. The harness did not clear OS caches. After enrollment each trial measured five minutes idle, waves of 1, 5 and 20 concurrent proposal-and-read pairs over mutual TLS, five minutes after cancellation and five more after coordinator removal. All 78 proposals reached pending review. Serial cancellation checks found no remaining requests, receipts or balances.

Median startup took 36.734 ms. Median coordinator PSS was 18,856 KiB idle and 19,688 KiB after cancellation. The highest observed PSS was 21,180 KiB. Idle CPU did not advance by a measurable tick. At concurrency 20, the 60 proposal-and-read pairs had a p95 of 128.327 ms including 16 explicit busy responses. The two lower concurrency levels had none. Median journal and enrollment file growth was 1,734,520 bytes.

The [report](management.json) retains the original summary, hashes of the individual runs and summaries of their synchronized samples. Each five-minute window has 301 observations. Coordinator PSS and CPU cover one process. CPU uses percentages of one core. Guest counters include the client, sampler, Docker and other VM activity. Only guest counters exist after removal. Short waves may span few CPU ticks. Latencies use nearest rank, include bounded retries for explicit pre-admission busy responses and exclude cancellation. With so few observations, high percentiles may equal the maximum.

## Local settlement

The [release example](../../../../extensions/actors/examples/accounting-bench.rs) ran after the matrix, from 10:00:09 to 10:05:12 UTC. Its [unmodified output](accounting.json) covers 3,000 synthetic tenants with preapproved three-unit orders at 100 ms intervals. The direct control used a separate inventory database at a 50 ms offset. Claim time is included in settlement time. The recorded growth covers open SQLite databases, WAL and shared-memory files. All 3,000 settlements verified. P95 was 9109 µs for the committed claim, 26310 µs through settlement and 10288 µs for direct inventory. Of the 3,000 scheduled pairs, 26 managed calls and 17 direct calls missed their 100 ms deadlines. The longest start delays reached 168.214 ms and 165.256 ms respectively. This run does not demonstrate a hard latency bound. The revocation check refused all ten attempts against a different preapproved operation after restart.

These measurements do not qualify a full site, Kubernetes Jobs, a gateway, protected dispatch, an external witness, plugin overhead or the cost of an uninstalled extension. The VM shared its physical host with other work.
