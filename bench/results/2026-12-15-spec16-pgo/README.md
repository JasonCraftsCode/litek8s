# Spec 15 and 16d–16j resource comparison on Linux ARM64

**Memory increased.** With profiles trained separately for each revision,
median server PSS with one Ready Pod rose from 18.27 to 19.25 MiB.
Each pair increased, by 0.76–1.28 MiB. Most of the change was file-backed.
Median CPU rose from 0.124% to 0.140% of one core. The paired CPU changes
spanned zero. The new executable grew by 1.25 MiB.

The candidate stayed within the [proposed core targets](../../../docs/specs/16a-capacity-benchmarks.md)
of 20 MiB idle PSS and less than 1% of a core in the refreshed comparison.
It did **not** meet a strict no-regression requirement. A shared profile
trained before the last changes showed a much larger penalty. The comparison
covers the default server and crun agent. It does not estimate the cost of
an active gateway, HA quorum, backup, microVM or external provider.

**Mitigation tested.** Grouping hot functions during linking reduced the
candidate's median one-Pod PSS by 2.44 MiB to 16.81 MiB. The ordered
baseline still used 0.62 MiB less. Ordered CPU rose in all three pairs.
Keep ordering experimental pending a multi-role comparison. Retrain the
release profiles before drawing a release capacity conclusion.

## Results

Each row summarizes three trials. Memory is in MiB. Idle PSS is the median for the API server and in-process node agent, excluding the separately measured shim. CPU is a percentage of one vCPU with the Pod idle.

| PGO | Revision | Binary | Empty PSS | One Pod PSS | Peak PSS | Idle CPU | Idle shim PSS |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Shared profile | Baseline | 41.22 | 17.22 | 18.49 | 19.14 | 0.048% | 0.52 |
| Shared profile | Eight specs | 44.14 | 21.86 | 23.60 | 24.41 | 0.058% | 0.55 |
| Retrained per revision | Baseline | 41.54 | 16.85 | 18.27 | 18.87 | 0.124% | 0.49 |
| Retrained per revision | Eight specs | 42.79 | 17.88 | 19.25 | 19.74 | 0.140% | 0.55 |
| Retrained + ordered | Baseline | 41.54 | 15.47 | 16.19 | 16.75 | 0.136% | 0.49 |
| Retrained + ordered | Eight specs | 42.79 | 15.91 | 16.81 | 17.38 | 0.170% | 0.56 |

### Paired changes with one Ready Pod

Positive values indicate increases. Each cell gives the median of the within-group differences followed by their range. Guest available memory moves in the opposite direction from memory use.

| PGO | Process PSS | Anonymous PSS | File-backed PSS | Service cgroup | Guest available | CPU points |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Shared profile | +5.11 [+4.68, +5.27] | +0.09 [+0.09, +0.09] | +5.01 [+4.59, +5.18] | +2.06 [+1.55, +6.44] | +2.00 [+1.59, +2.98] | +0.009 [+0.009, +0.011] |
| Retrained per revision | +0.91 [+0.76, +1.28] | +0.09 [+0.07, +0.13] | +0.83 [+0.68, +1.15] | +3.16 [-2.33, +3.84] | +0.56 [-0.24, +5.50] | +0.019 [-0.039, +0.063] |
| Retrained + ordered | +0.62 [+0.61, +0.71] | +0.10 [+0.09, +0.12] | +0.52 [+0.48, +0.62] | +0.84 [-0.27, +1.37] | +0.34 [-1.78, +1.16] | +0.032 [+0.005, +0.034] |

## Evidence

The [procedure](method.md) records the workload, builds, inputs and checks.
The [review and qualification notes](review.md) cover the fixes and the
separate live tests. All 18 measured guests finished the workload and
teardown. No sampled service cgroup recorded an OOM kill.

| Comparison | Measurements | Trial ranges | Profile and build identity | Counters |
| --- | --- | --- | --- | --- |
| Shared profile | [CSV](shared/measurements.csv) | [JSON](shared/summary.json) | [Hashes and counts](shared/profile-info.json) | [Archive](shared/samples.tar.gz) |
| Refreshed profiles, normal and ordered links | [CSV](refreshed/measurements.csv) | [JSON](refreshed/summary.json) | [Hashes and counts](refreshed/profile-info.json) | [Archive](refreshed/samples.tar.gz) |
