# Idle resource cost of built-in HPA

Three matched single-node pairs used the same ARM64 static musl PGO executable
with `--hpa-controller=disabled` and `--hpa-controller=builtin`. Both modes ran
the same real-Pod workload in a two-vCPU, 2-GiB Ubuntu ARM64 guest. Each case
checked the selected controller mode and an empty HPA list before measuring.
Other lab guests were active on the host. All steady Service probes passed.

The median idle process PSS moved from 24.781 to 24.840 MiB. Idle cgroup memory
was 8.105 to 8.098 MiB. Idle CPU moved from 0.030% to 0.035% of one core, and
Pod LIST p99 was 0.790 to 0.810 ms. The min–max ranges overlap for all four
measurements. The enabled workflow score was 100/100, including scale-up and
scale-down with active CPU and memory HPAs. [Matched trials](comparison.md) ·
[Resource chart](hpa-mode.png) · [Enabled workflow](../workflows/bundled-hpa.md)
