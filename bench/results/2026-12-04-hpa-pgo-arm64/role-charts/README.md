# Idle and peak resources by release and role

All runtime samples are from ARM64 Linux guests with two vCPUs and 2 GiB
of RAM. The table reports the minimum, mean, median, maximum, and number of
observations for each build and phase. For a role with two nodes, the
observations pool both nodes. Empty values in the CSV indicate unrecorded
measurements. [Summary CSV](measurements.csv) · [Chart data](data.json)

## Interactive viewer

Open the [scenario view](viewer/index.html) or the [release and run view](viewer/release.html)
in a browser. The link beside each title opens the other view and carries over
your selections. The release and run page opens with the latest recorded
entry selected. Use the dropdown to view all recorded fixtures and measures
for one entry, including memory, CPU, and executable size. On the scenario
page, each measure uses a shared x-axis across the visible runs. Both pages
run directly from the folder and read the same [data.js](viewer/data.js).
Edit that file and refresh to update either page. The comparison release
filter and the scenario filters open over the chart. Their headings show the
selected and available counts, and their controls list the selections.
Scenario headings can be expanded or collapsed. Collapsing a scenario keeps
its results in the exact data table and preserves the shared scale.
MiB gridlines are 1 MiB apart
when space permits, with wider intervals on smaller plots. Heavier gridlines
mark multiples of 5 and 10 MiB, and CPU uses equivalent percentage intervals
at the displayed scale. The Phase checkboxes independently show idle and
peak measurements for memory and CPU. A single-phase view shows runs with
a measurement for that phase. The Mean labels checkboxes control the
numbers next to the markers. The release filter can toggle a whole
release or a single fixture run. Each graph row shows its fixture and sample
size. When the two phases have different sample counts, the counts are labeled
individually.

Each row describes one release, fixture, scenario, and measure. Edit or
append observations in the two `samples` arrays in the order listed in
`phases`. Memory observations are in MiB and CPU observations are percentages
of one core. The viewer recalculates min, mean, median, and max from the
individual observations. Use an empty array for an unrecorded phase.
Binary size rows use `bytes` instead, with the stripped size first and
`null` for an unrecorded unstripped size. To add a release, append its rows
with a new `build` name and its measurements. The release dropdown orders
entries by their last occurrence in the file, with the newest at the top.

## Fixtures

| Fixture | Topology and workload | Measurements |
|---|---|---|
| Five nodes, Pods on workers | Three dedicated Raft servers and two workers. Three trials per build. | Process PSS and service cgroup memory. Idle CPU is the recorded 15-second service cgroup average. Peak CPU is the largest counter delta per elapsed time between consecutive workload samples, about 0.5 seconds apart. |
| Five nodes, Pods on every node | One leader, two followers, and two workers each hosted a resident BusyBox Pod. One fork-point trial completed before the benchmark was stopped. | Process and resident shim PSS and CPU, plus service cgroup memory and CPU. Idle CPU covers 15 seconds. Peaks are taken from the 24-second sampled workload, with one-second CPU intervals. |
| Archived role-specific runs | Two nodes for the worker runs and three embedded nodes for Raft runs. Three trials per build. | Idle and peak process PSS and idle service cgroup CPU. Peak CPU was unrecorded. |
| Single node | One guest. Three trials per build. | Process PSS and service cgroup memory. The CPU field is the saved idle service cgroup average. |
| Archived shim runs | A single guest starts one shim, then eight. Three trials per build. | Summed PSS at each shim count. CPU was unrecorded. |

Each five-node service cgroup observation is one node's reading. The
distribution pools leaders, followers, and workers. The colocated pilot and
the dedicated-server archive use different workloads and sampling periods.
GNU and musl builds carry separate labels. [Dedicated-server archive](../../2026-12-03-spec12-arm64/dedicated-ha/comparison.md) ·
[Colocated pilot samples](five-node-pilot/) · [Spec 13 role archive](../../2026-12-03-spec13-arm64/pgo-before-after/comparison.md) ·
[Refreshed PGO role archive](../real-pods/comparison.md)

Binary size is disk size in bytes and MiB. The unstripped archive figures
include the symbol tables and any debug sections retained by the original
build. Public v0.2.26, the upstream fork point, and HPA-default PGO have
stripped size only. [Historical executable sizes](../../2026-12-03-spec12-arm64/historical-pgo/historical-comparison.md) ·
[Spec 13 archived sizes](../../2026-12-03-spec13-arm64/pgo-before-after/head-sizes.txt) ·
[Combined release sizes](../../2026-12-03-spec13-arm64/conformance/final-release/arm64-release-sizes.txt)
