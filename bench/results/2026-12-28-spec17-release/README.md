# Spec 17 · Optimized release benchmarks

[Español](README.es.md) · [Linux arm64](linux-arm64/README.md) · [Fedora x86_64 · 512 MiB](linux-amd64/small/README.md) · [Fedora x86_64 · Jobs](linux-amd64/jobs/README.md)

The [Spec 17a targets](../../../docs/specs/17a-actor-implementation.md#proposed-engineering-targets) allow 64 MiB for the coordinator, runner, connector and whole gateway. The protected deployment also needs a signing bridge and an independent verifier. Use the six-process figure to budget the extension and the seven-process figure when also running the synthetic inventory application. There is no double counting of Agentgateway.

All measurements here require optimized release builds. Source revision `0abdafee602187344a9c127e8ed54c764b5a95d2` has actor tree `264c961c522f17e162e479be269002688750abf3`. The earlier mixed-build sample is excluded. No unoptimized measurements enter this report.

## Reading the measurements

The memory figures are proportional set size (PSS). Each trial sums the processes at each sample before taking the median of the 301 values. The tables show the median of the three trial medians. The individual role medians need not sum to the aggregate. CPU includes reaped children and is expressed as a percentage of one core. Each installation has two five-minute windows separated by work and cleanup. The drained window retains the installed services.

The load tests run separately. Each scheduled five-minute round sends 3,000 operations at 10/s. Percentiles summarize the three per-run percentiles by their median. The independent inventory client measures application cost. The direct Rust listener is a comparison implementation for tests only. The accounting run exercises SQLite claims and commits locally. None of these is a measurement of Job launch latency.

## Recheck the evidence

From the repository root with Python 3 and its standard library, run the following command.

```sh
python3 -IB bench/results/2026-12-28-spec17-release/verify.py
```

The [offline verifier](verify.py) checks the [file inventory](SHA256SUMS) and recomputes the sampled results. Replaying the stored measurements requires no credentials or running cluster. The checks establish internal consistency. They cannot independently recreate the original environment or rehash executables that are no longer running.
