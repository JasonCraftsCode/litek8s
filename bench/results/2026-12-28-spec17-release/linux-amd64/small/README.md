# Fedora x86_64 · One vCPU and 512 MiB

[Español](README.es.md) · [All results](../../README.md) · [Release records](builds-proof.json) · [Installation hashes](staged.sha256) · [Summary](summary.json) · [Trial 1](small1.tar.xz) · [Trial 2](small2.tar.xz) · [Trial 3](small3.tar.xz)

**All three installations completed.** Each handled 26 proposal/read tasks in waves of 1, 5 and 20 concurrent clients. Each task checked the returned digest and pending status. All proposals were cancelled before one separately reviewed reservation Job ran. All three Jobs recorded signed cleanup, three units and one receipt apiece. No scheduling warnings occurred. The 20-task waves retried 14, 15 and 16 explicit HTTP 429 busy responses. No proposal was counted twice.

The [concurrent Job experiment](../jobs/README.md) used the same verified executable hashes in a larger VM. Comparing the fixtures shows that resident memory varies with the environment. It does not establish which factor caused the difference.

| Trial | Install to ready, s | Idle PSS, four / six / seven processes, MiB | Drained PSS, six, MiB | Job through cleanup, s |
| --- | ---: | ---: | ---: | ---: |
| 1 | 40.29 | 72.94 / 97.75 / 103.71 | 105.61 | 18.366 |
| 2 | 40.74 | 74.83 / 99.73 / 105.90 | 108.08 | 20.609 |
| 3 | 40.14 | 73.68 / 98.58 / 104.70 | 107.97 | 20.212 |

The seven-process idle CPU median was 0.49% of one core. The median idle server PSS was 34.48 MiB and the shims used 1.10 MiB. Guest memory used was 137.18 MiB idle and 141.17 MiB after drain. The largest worker PSS observation was 13.38 MiB.

The trials followed the [ARM workload](../../linux-arm64/README.md) with the same guest sizing. Each fresh Fedora 45 guest used kernel 7.3.9-300.fc45.x86_64, QEMU/KVM, crun, no swap, an 8 GiB OS disk, an 8 GiB encrypted data disk and no external NIC. The live verifier, restricted networking, private registry and two independent echo Pods were present. After the idle window only the coordinator restarted for fresh reviewer assurance. The resident executables and start times stayed stable within each five-minute window. The tests then verified cleanup and removal with the original cluster healthy.

The [separate load comparisons](../load/) ran on the Fedora host after the guests shut down, in isolated loopback network namespaces. Each listener used the same connector integration test built with optimization level 3, four Tokio worker threads and a separate direct inventory control. The [failed Rust attempt](../load/direct-rust-failed.txt) ended at sample 2,060 with HTTP 202 and unknown settlement. A new fixture ran a complete replacement without replaying that request. In the three completed runs, Agentgateway started 17, 41 and 0 requests at least 100 ms late. The Rust test listener started 2, 150 and 168 that late, with up to 5.05 seconds of lag. Request percentiles exclude this lag. The accounting driver missed 5, 0 and 18 managed deadlines.
